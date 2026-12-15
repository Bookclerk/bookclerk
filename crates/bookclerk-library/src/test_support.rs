//! A library store that behaves like one opened on an external database
//! plugin, for tests.
//!
//! Production hosts reach every database through an adapter guest that
//! refuses interactive transactions and enforces the limits it advertised. A
//! plain engine connection does neither, so a test that passes on one can
//! still fail on the hosted demo. [`ProfileStore`] wraps an engine proxy in
//! a [`BeginGate`] and routes every host batch through a [`ProfileExec`]
//! that applies a [`Profile`]'s capability advertisement. Named atomic
//! operations (job claims, outbox writes, user security changes) go the way
//! the plugin host sends them to an adapter: compiled to one typed batch,
//! validated against the profile and run through the same executor
//! ([`ProfileAtomic`]).
//!
//! This module is the engine-neutral core; the `bookclerk-db-testkit` crate
//! opens it on in-memory SQLite and adds fixtures.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bookclerk_db_exec::begin_gate::{
    with_batch_in_progress, with_uncapped_reads, BeginGate, BeginGateHandle, ReadCaps,
};
use bookclerk_db_exec::{
    execute_typed_envelope_on_connection, stamp_adapter_execute, AdapterExecuteRequest,
    AtomicSession, ExecCaps,
};
use bookclerk_plugin_abi::{
    DbCapabilities, ExecuteReply, ExecuteRequest, PluginError, PluginErrorCode,
};
use sea_orm::{Database, DatabaseConnection, DbBackend, ProxyDatabaseTrait};

use crate::atomic_ops::DbAtomicResult;
use crate::atomic_txn::{AtomicTxnBackend, TypedAtomicExec};
use crate::error::{LibraryError, Result};
use crate::named_atomic::{NamedAtomicBackend, NamedAtomicRunner};
use crate::sql_plan::{
    authorize_typed_request, interpret_typed_exec, validate_execute_reply,
    validate_execute_request, validate_plan, CompiledAtomic,
};
use crate::store::LibraryStore;

pub mod capped;

pub use crate::backend_migrate::migrate_isolated_fixture;
pub mod paging;
pub mod postgres;

pub use bookclerk_db_exec::begin_gate::{ReadTally, INTERACTIVE_TRANSACTIONS_REFUSED};

/// A capability advertisement a database plugin may present to the host.
///
/// Host and plugin database code is expected to pass under every profile:
/// what works on the shipped adapters must also work when a plugin
/// advertises only the host minimums.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Profile {
    /// The shipped sqlite and Postgres adapters: 256 KiB inline results,
    /// streamed reads, the first-party statement and bind caps.
    FirstParty,
    /// The smallest advertisement the host connects to
    /// ([`DbCapabilities::host_minimum`], the BookclerkSQL v2 floor):
    /// 128 KiB results, 64 KiB cells, 1,000 rows per statement, streamed
    /// reads at 16 MiB and 100,000 rows.
    Minimum,
}

impl Profile {
    /// Every profile, in the order conformance runs report them.
    pub const ALL: [Profile; 2] = [Profile::FirstParty, Profile::Minimum];

    /// Stable name used in test output and the plugin tooling
    /// (`first-party`, `minimum`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Profile::FirstParty => "first-party",
            Profile::Minimum => "minimum",
        }
    }

    /// Parses [`Self::name`].
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The capability advertisement this profile enforces.
    #[must_use]
    pub fn capabilities(self) -> DbCapabilities {
        match self {
            Profile::FirstParty => DbCapabilities::advertised_sqlite(),
            Profile::Minimum => DbCapabilities::host_minimum(),
        }
    }
}

/// Stands in for a database adapter's `executeAtomic`.
///
/// Each batch is admitted against the profile's capabilities the way the
/// adapter SDK admits it, run as one engine transaction under the profile's
/// result caps, and its reply checked the way the host checks a guest reply.
/// Injected faults are consumed one batch at a time.
#[derive(Debug)]
pub struct ProfileExec {
    /// The store's own connection.
    db: DatabaseConnection,
    /// The profile's advertisement.
    caps: DbCapabilities,
    /// Statement count of every batch, in arrival order.
    sizes: Mutex<Vec<usize>>,
    /// Batches whose reply is still to be lost after they are applied.
    lose_replies: Mutex<u32>,
    /// Batches still to be refused as lock contention.
    lock_requests: Mutex<u32>,
    /// When set, armed faults reach only batches with a statement whose SQL
    /// starts with this text; other batches pass untouched.
    fault_target: Mutex<Option<String>>,
}

impl ProfileExec {
    /// Wraps `db` with `caps`.
    #[must_use]
    pub fn new(db: DatabaseConnection, caps: DbCapabilities) -> Self {
        Self {
            db,
            caps,
            sizes: Mutex::new(Vec::new()),
            lose_replies: Mutex::new(0),
            lock_requests: Mutex::new(0),
            fault_target: Mutex::new(None),
        }
    }

    /// Statement counts of every batch so far, including batches a fault
    /// turned away.
    #[must_use]
    pub fn batch_sizes(&self) -> Vec<usize> {
        self.sizes().clone()
    }

    /// Arms `n` lost replies: the batch is applied, the caller sees
    /// `unavailable`.
    pub fn lose_next_replies(&self, n: u32) {
        *Self::counter(&self.lose_replies) = n;
    }

    /// Arms `n` lock-contention refusals: nothing is applied, the caller
    /// sees `unavailable` naming `SQLITE_BUSY`.
    pub fn lock_next_requests(&self, n: u32) {
        *Self::counter(&self.lock_requests) = n;
    }

    /// Aims armed faults at batches with a statement whose SQL starts with
    /// `prefix`, or at every batch when `None`.
    pub fn aim_faults_at(&self, prefix: Option<&str>) {
        *self.fault_target.lock().unwrap_or_else(|e| e.into_inner()) = prefix.map(str::to_owned);
    }

    /// Whether armed faults reach `request`.
    fn is_fault_target(&self, request: &ExecuteRequest) -> bool {
        let target = self.fault_target.lock().unwrap_or_else(|e| e.into_inner());
        target.as_deref().is_none_or(|prefix| {
            request
                .statements
                .iter()
                .any(|statement| statement.sql.starts_with(prefix))
        })
    }

    /// Takes one armed fault from `counter`, if any remain.
    fn take(counter: &Mutex<u32>) -> bool {
        let mut remaining = Self::counter(counter);
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        true
    }

    /// A fault counter's guard, readable even after a panicking test
    /// poisoned the lock.
    fn counter(counter: &Mutex<u32>) -> std::sync::MutexGuard<'_, u32> {
        counter.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The recorded batch sizes, readable even after a panicking test
    /// poisoned the lock.
    fn sizes(&self) -> std::sync::MutexGuard<'_, Vec<usize>> {
        self.sizes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Maps a library-side admission or reply error onto the error the guest
/// would answer with.
fn to_plugin_error(err: LibraryError) -> PluginError {
    match err {
        LibraryError::LimitExceeded(limit) => PluginError::limit_exceeded(limit),
        other => PluginError::invalid_params(other.to_string()),
    }
}

/// Maps an engine error onto the error the guest would answer with: a
/// typed `limit_exceeded` when the message carries one, `deadline_exceeded`
/// when the batch's deadline elapsed, otherwise the adapter's
/// classification of the failure.
///
/// `bookclerk-db-testkit` maps the engine errors of a plugin-owned binding
/// database the same way.
#[must_use]
pub fn engine_error(err: sea_orm::DbErr) -> PluginError {
    if let sea_orm::DbErr::Custom(message) = &err {
        if message.starts_with("deadline_exceeded") {
            return PluginError::deadline_exceeded(message.clone());
        }
    }
    match LibraryError::from_db_err(err) {
        LibraryError::LimitExceeded(limit) => PluginError::limit_exceeded(limit),
        LibraryError::Conflict(message) => PluginError::conflict(message),
        LibraryError::Unavailable(message) => PluginError::unavailable(message),
        other => PluginError::internal(other.to_string()),
    }
}

#[async_trait]
impl TypedAtomicExec for ProfileExec {
    async fn execute_typed(
        &self,
        envelope: AdapterExecuteRequest,
    ) -> std::result::Result<ExecuteReply, PluginError> {
        self.sizes().push(envelope.request.statements.len());
        validate_execute_request(&envelope.request, &self.caps).map_err(to_plugin_error)?;
        // The plugin host admits the stamped proofs against the adapter's
        // advertisement before dispatch, so the lowered size each
        // statement proves is held to the profile too.
        self.caps
            .admit_proven_execute(&envelope.request, &envelope.proofs)?;
        let targeted = self.is_fault_target(&envelope.request);
        if targeted && Self::take(&self.lock_requests) {
            return Err(PluginError::unavailable(
                "database is locked (SQLITE_BUSY): injected lock contention",
            ));
        }
        // The adapters run the batch under the request's deadline (zero
        // means none), so an expired batch is refused, not committed.
        let deadline =
            (envelope.request.deadline_unix_ms > 0).then_some(envelope.request.deadline_unix_ms);
        let reply = with_batch_in_progress(execute_typed_envelope_on_connection(
            &self.db,
            &envelope,
            ExecCaps::from_capabilities(&self.caps),
            AtomicSession::from_deadline(deadline),
        ))
        .await
        .map_err(engine_error)?;
        validate_execute_reply(&envelope.request, &reply, &self.caps).map_err(to_plugin_error)?;
        if targeted && Self::take(&self.lose_replies) {
            return Err(PluginError::unavailable(
                "injected lost reply: the batch was applied, its reply never arrived",
            ));
        }
        Ok(reply)
    }
}

/// Runs named atomic operations the way the plugin host sends them to a
/// database adapter, through a [`ProfileExec`].
///
/// Each compiled plan is validated against the profile's advertisement,
/// authorized and stamped as the host does for a guest batch, run through
/// the profile executor and interpreted from the typed reply. Nothing here
/// reaches the engine another way, so a named operation that would exceed
/// the profile fails closed in the test as it would on the hosted adapter.
#[derive(Debug)]
pub struct ProfileAtomic {
    /// The executor every batch runs through.
    exec: Arc<ProfileExec>,
    /// The profile's advertisement.
    caps: DbCapabilities,
}

impl ProfileAtomic {
    /// How far ahead of now a batch's deadline is set, in milliseconds; the
    /// host uses the same horizon for its named operations.
    const DEADLINE_MS: u64 = 120_000;

    /// Wraps `exec` with `caps`.
    #[must_use]
    pub fn new(exec: Arc<ProfileExec>, caps: DbCapabilities) -> Self {
        Self { exec, caps }
    }
}

/// Maps the error a guest answered with onto the library error the host
/// reports for a named operation: a typed limit stays a limit, an
/// ambiguous transport outcome (the batch may have been applied) or a
/// rate limit is `Unavailable`, anything else is an operation failure.
fn from_guest_error(err: PluginError) -> LibraryError {
    if let Some(limit) = err.limit() {
        return LibraryError::LimitExceeded(limit);
    }
    match err.code {
        PluginErrorCode::Unavailable
        | PluginErrorCode::Cancelled
        | PluginErrorCode::DeadlineExceeded
        | PluginErrorCode::RateLimited
        | PluginErrorCode::TransactionAborted => LibraryError::Unavailable(err.to_string()),
        PluginErrorCode::InvalidParams
        | PluginErrorCode::Unauthorized
        | PluginErrorCode::Forbidden
        | PluginErrorCode::NotFound
        | PluginErrorCode::Unsupported
        | PluginErrorCode::Internal
        | PluginErrorCode::PayloadTooLarge
        | PluginErrorCode::InvalidCursor
        | PluginErrorCode::Conflict
        | PluginErrorCode::LimitExceeded
        | PluginErrorCode::NetworkNotGranted
        | PluginErrorCode::OutcomeUnknown
        | PluginErrorCode::Unknown => LibraryError::Other(anyhow::anyhow!(err.to_string())),
    }
}

/// Current unix time in milliseconds.
fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[async_trait]
impl NamedAtomicRunner for ProfileAtomic {
    async fn run_compiled(
        &self,
        compiled: CompiledAtomic,
        operation_id: String,
    ) -> Result<DbAtomicResult> {
        validate_plan(&compiled, &self.caps)?;
        let mut typed = compiled.clone().into_typed_request(operation_id);
        typed.deadline_unix_ms = unix_now_ms().saturating_add(Self::DEADLINE_MS);
        authorize_typed_request(&mut typed, &self.caps)?;
        let envelope = stamp_adapter_execute(typed, &crate::migrations::host_sql_type_env())
            .map_err(LibraryError::from_db_err)?;
        let reply = self
            .exec
            .execute_typed(envelope)
            .await
            .map_err(from_guest_error)?;
        Ok(interpret_typed_exec(
            &compiled,
            &reply,
            &compiled.expected_hash,
        ))
    }
}

/// A library store opened on an engine proxy that behaves like an external
/// database plugin under one [`Profile`].
#[derive(Debug)]
pub struct ProfileStore {
    /// The profile this store enforces.
    profile: Profile,
    /// Store wired to [`Self::exec`] with the profile's capabilities.
    store: LibraryStore,
    /// Refusal switch and counter of the begin gate.
    gate: BeginGateHandle,
    /// The profile-enforcing batch executor.
    exec: Arc<ProfileExec>,
}

/// Runs `read`, a test's own look at the tables, past the profile's
/// result limits: the store's reads are held to them, but no plugin
/// serves an assertion in production.
pub async fn uncapped<F, T>(read: F) -> T
where
    F: std::future::Future<Output = T>,
{
    with_uncapped_reads(read).await
}

impl ProfileStore {
    /// Opens `engine` behind a begin gate, applies the host schema and wires
    /// a store that enforces `profile` on every host batch and every named
    /// atomic operation.
    ///
    /// `backend` is the SQL dialect the engine proxy speaks, which SeaORM
    /// needs to render statements; the kit opens sqlite-shaped engines.
    ///
    /// # Errors
    ///
    /// Returns the engine or schema error when the database cannot be opened.
    pub async fn open(
        engine: impl ProxyDatabaseTrait + 'static,
        backend: DbBackend,
        profile: Profile,
    ) -> Result<Self> {
        let caps = profile.capabilities();
        debug_assert_eq!(caps.capability_failure_reason_opt(), None);
        Self::open_with_capabilities(engine, backend, profile, caps).await
    }

    /// Opens `engine` as [`Self::open`] does, but enforcing `caps` instead of
    /// `profile`'s advertisement; `profile` only names the store.
    ///
    /// `caps` may sit below the host minimums, which no adapter can
    /// advertise: tests use it to reach code that splits values into
    /// pieces narrower than any accepted cell.
    ///
    /// # Errors
    ///
    /// Returns the engine or schema error when the database cannot be opened.
    pub async fn open_with_capabilities(
        engine: impl ProxyDatabaseTrait + 'static,
        backend: DbBackend,
        profile: Profile,
        caps: DbCapabilities,
    ) -> Result<Self> {
        let (gate, handle) = BeginGate::new(engine);
        let db = Database::connect_proxy(backend, Arc::new(Box::new(gate)))
            .await
            .map_err(LibraryError::Orm)?;
        db.ping().await.map_err(LibraryError::Orm)?;
        // The host applies its schema through its own transactions before
        // any adapter session exists; the gate starts refusing afterwards.
        crate::apply_host_schema(&db).await?;
        handle.refuse(true);
        // Plain reads are held to the profile's result rows, bytes and cell
        // width from here on, the way the plugin host's proxy holds them.
        handle.cap_reads(Some(ReadCaps::from_capabilities(&caps)));
        let exec = Arc::new(ProfileExec::new(db.clone(), caps.clone()));
        let atomic = NamedAtomicBackend::new(ProfileAtomic::new(Arc::clone(&exec), caps.clone()));
        let store = LibraryStore::from_connection(db)
            .with_db_capabilities(caps)
            .with_typed_exec(Arc::clone(&exec) as Arc<dyn TypedAtomicExec>)
            .with_atomic_txn(Arc::new(atomic) as Arc<dyn AtomicTxnBackend>);
        Ok(Self {
            profile,
            store,
            gate: handle,
            exec,
        })
    }

    /// The enforced profile.
    #[must_use]
    pub fn profile(&self) -> Profile {
        self.profile
    }

    /// The store alone, for fixtures that only need a store that behaves
    /// like one on an external plugin. The gate keeps refusing `begin()`.
    #[must_use]
    pub fn into_store(self) -> LibraryStore {
        self.store
    }

    /// The enforced capability advertisement.
    #[must_use]
    pub fn capabilities(&self) -> &DbCapabilities {
        self.store.db_capabilities()
    }

    /// The library store under test.
    #[must_use]
    pub fn store(&self) -> &LibraryStore {
        &self.store
    }

    /// The begin-refusing connection, for reads a test makes directly.
    #[must_use]
    pub fn connection(&self) -> &DatabaseConnection {
        self.store.db()
    }

    /// How many interactive transactions the code under test tried to open.
    ///
    /// A host write that works on an external adapter leaves this at zero.
    #[must_use]
    pub fn refused_begins(&self) -> u32 {
        self.gate.refused()
    }

    /// Statement counts of every batch sent so far, in arrival order,
    /// including batches a fault turned away.
    #[must_use]
    pub fn batch_sizes(&self) -> Vec<usize> {
        self.exec.batch_sizes()
    }

    /// What the store's plain reads have cost so far (statements, rows
    /// and encoded bytes), leaving out a test's own [`uncapped`] reads.
    /// With [`Self::batch_sizes`], whose length counts the batches, this
    /// is every round trip the store made to the database.
    #[must_use]
    pub fn read_tally(&self) -> ReadTally {
        self.gate.read_tally()
    }

    /// The next `n` batches are applied but their replies are lost: the
    /// caller sees `unavailable`, the way a dropped RPC reply looks, and a
    /// retry with the same operation id must not repeat the write.
    pub fn lose_next_replies(&self, n: u32) {
        self.exec.lose_next_replies(n);
    }

    /// The next `n` batches are refused with SQLite lock contention before
    /// anything is applied, the way a busy file lock answers.
    pub fn lock_next_requests(&self, n: u32) {
        self.exec.lock_next_requests(n);
    }

    /// Aims the armed faults at batches with a statement whose SQL starts
    /// with `prefix`, so a test can fail one step of a multi-batch write;
    /// `None` aims them at every batch again.
    pub fn aim_faults_at(&self, prefix: Option<&str>) {
        self.exec.aim_faults_at(prefix);
    }

    /// Runs one host-authored batch through the profile the way a store
    /// write does: stamped against the host schema, admitted against the
    /// advertisement, run as one transaction, its reply checked.
    ///
    /// # Errors
    ///
    /// Returns the typed `limit_exceeded` error when the request or the
    /// reply exceeds a cap, `invalid_params` when the batch does not
    /// typecheck against the host schema, and `unavailable` for an injected
    /// fault or an engine failure.
    pub async fn execute_batch(
        &self,
        request: ExecuteRequest,
    ) -> std::result::Result<ExecuteReply, PluginError> {
        let envelope = bookclerk_db_exec::stamp_adapter_execute(
            request,
            &crate::migrations::host_sql_type_env(),
        )
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
        self.exec.execute_typed(envelope).await
    }
}

/// Registers `node_id` as a shared node of the library in `store`, as a
/// daemon does at startup, so a test can record its heartbeats (which are
/// written only for a registered node).
///
/// # Panics
///
/// Panics when the insert fails.
pub async fn register_test_node(store: &LibraryStore, node_id: &str) {
    use sea_orm::ConnectionTrait;
    store
        .db()
        .execute_unprepared(&format!(
            "INSERT OR IGNORE INTO nodes (node_id, library_id, created_at, incarnation, \
             heartbeat_at, software_version, schema_state, compatible) \
             VALUES ('{}', 'test-library', '2026-01-01T00:00:00Z', 'test', \
             '2026-01-01T00:00:00Z', 'test', 'test', 1)",
            node_id.replace('\'', "''")
        ))
        .await
        .expect("register a test node");
}

/// In-memory and file-backed SQLite profile stores for this crate's own
/// tests. Sibling crates open theirs through `bookclerk-db-testkit`.
#[cfg(test)]
pub(crate) mod sqlite {
    use bookclerk_plugin_database_sqlite::sqlite::SqliteProxy;
    use sea_orm::DbBackend;

    use super::{Profile, ProfileStore};

    /// An empty in-memory library under `profile`.
    pub(crate) async fn memory(profile: Profile) -> ProfileStore {
        let conn = rusqlite::Connection::open_in_memory().expect("open sqlite memory");
        let engine = SqliteProxy::new(conn).expect("sqlite proxy");
        ProfileStore::open(engine, DbBackend::Sqlite, profile)
            .await
            .expect("profile store")
    }

    /// An empty in-memory library held to `caps`, which may be narrower than
    /// any adapter may advertise (see [`ProfileStore::open_with_capabilities`]).
    pub(crate) async fn memory_with(caps: bookclerk_plugin_abi::DbCapabilities) -> ProfileStore {
        let conn = rusqlite::Connection::open_in_memory().expect("open sqlite memory");
        let engine = SqliteProxy::new(conn).expect("sqlite proxy");
        ProfileStore::open_with_capabilities(engine, DbBackend::Sqlite, Profile::Minimum, caps)
            .await
            .expect("profile store")
    }

    /// The store tests' default: the shipped adapters' advertisement.
    pub(crate) async fn store() -> crate::LibraryStore {
        memory(Profile::FirstParty).await.into_store()
    }

    /// A library on `dir/library.db` behind reply, cell and bind caps a
    /// test sets ([`super::capped::capped_store_over`]).
    pub(crate) async fn capped_store(
        dir: &std::path::Path,
    ) -> (crate::LibraryStore, super::capped::Caps) {
        let conn = rusqlite::Connection::open(dir.join("library.db")).unwrap();
        let inner = SqliteProxy::new(conn).unwrap();
        super::capped::capped_store_over(dir, Box::new(inner)).await
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_plugin_abi::{LimitExceeded, PluginErrorCode};
    use sea_orm::DbErr;

    use super::*;

    #[test]
    fn guest_errors_map_to_the_library_errors_the_host_reports() {
        let limit = LimitExceeded::new("maxResultBytes", 4096, 5000);
        assert!(matches!(
            from_guest_error(PluginError::limit_exceeded(limit.clone())),
            LibraryError::LimitExceeded(got) if got == limit
        ));
        for code in [
            PluginErrorCode::Unavailable,
            PluginErrorCode::Cancelled,
            PluginErrorCode::DeadlineExceeded,
        ] {
            assert!(
                matches!(
                    from_guest_error(PluginError::new(code, "maybe applied")),
                    LibraryError::Unavailable(_)
                ),
                "{code:?} is an ambiguous outcome"
            );
        }
        for code in [PluginErrorCode::Conflict, PluginErrorCode::InvalidParams] {
            assert!(
                matches!(
                    from_guest_error(PluginError::new(code, "refused")),
                    LibraryError::Other(_)
                ),
                "{code:?} is an operation failure"
            );
        }
    }

    #[test]
    fn admission_errors_map_to_the_guest_error_codes() {
        let limit = LimitExceeded::new("maxStatements", 8, 9);
        let err = to_plugin_error(LibraryError::LimitExceeded(limit.clone()));
        assert_eq!(err.code, PluginErrorCode::LimitExceeded);
        assert_eq!(err.limit(), Some(limit));
        let err = to_plugin_error(LibraryError::Other(anyhow::anyhow!(
            "statements must be non-empty"
        )));
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }

    #[test]
    fn engine_errors_map_to_the_guest_error_codes() {
        let limit = LimitExceeded::new("maxResultRows", 1, 2);
        let err = engine_error(DbErr::Custom(limit.to_string()));
        assert_eq!(err.code, PluginErrorCode::LimitExceeded);
        assert_eq!(err.limit(), Some(limit));
        let err = engine_error(DbErr::Custom(
            "SQLITE_CONSTRAINT: UNIQUE constraint failed: t.id".into(),
        ));
        assert_eq!(err.code, PluginErrorCode::Conflict);
        let err = engine_error(DbErr::Custom("database is locked (SQLITE_BUSY)".into()));
        assert_eq!(err.code, PluginErrorCode::Unavailable);
        let err = engine_error(DbErr::Custom("no such table: missing".into()));
        assert_eq!(err.code, PluginErrorCode::Internal);
        let err = engine_error(DbErr::Custom(
            "deadline_exceeded: atomic deadline elapsed".into(),
        ));
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
        // A driver error carries no message prefix to match on.
        let err = engine_error(DbErr::RecordNotFound("jobs".into()));
        assert_eq!(err.code, PluginErrorCode::Internal);
    }

    #[test]
    fn fault_counters_are_consumed_once_each() {
        let counter = Mutex::new(2);
        assert!(ProfileExec::take(&counter));
        assert!(ProfileExec::take(&counter));
        assert!(!ProfileExec::take(&counter));
        assert_eq!(*ProfileExec::counter(&counter), 0);
    }

    #[tokio::test]
    async fn batch_sizes_survive_a_poisoned_lock() {
        let exec = Arc::new(ProfileExec::new(
            bookclerk_plugin_database_sqlite::open_memory_unmigrated()
                .await
                .expect("sqlite"),
            Profile::FirstParty.capabilities(),
        ));
        exec.sizes().push(3);
        let poisoner = Arc::clone(&exec);
        let _ = bookclerk_config::task::thread(move || {
            let _guard = poisoner.sizes.lock().expect("fresh lock");
            panic!("poison the sizes lock");
        })
        .join();
        assert_eq!(exec.batch_sizes(), [3]);
    }
}
