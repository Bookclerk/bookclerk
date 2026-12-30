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

use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_db_exec::begin_gate::{BeginGate, BeginGateHandle, ReadCaps};
use bookclerk_db_exec::stamp_adapter_execute;
use bookclerk_plugin_abi::{
    DbCapabilities, ExecuteReply, ExecuteRequest, PluginError, PluginErrorCode,
};
use sea_orm::{Database, DatabaseConnection, DbBackend, ProxyDatabaseTrait};

use crate::atomic_ops::DbAtomicResult;
use crate::atomic_txn::{AtomicTxnBackend, TypedAtomicExec};
use crate::error::{LibraryError, Result};
use crate::named_atomic::{NamedAtomicBackend, NamedAtomicRunner};
use crate::sql_plan::{
    authorize_typed_request, interpret_typed_exec, validate_plan, CompiledAtomic,
};
use crate::store::LibraryStore;

pub mod capped;

pub use crate::backend_migrate::migrate_isolated_fixture;
pub mod postgres;

pub use bookclerk_library_schema::test_support::{
    engine_error, paging, uncapped, Profile, ProfileExec, ReadTally,
    INTERACTIVE_TRANSACTIONS_REFUSED,
};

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
        // The proxy also type-checks each statement against the host schema.
        handle.check_statements(Some(
            bookclerk_library_schema::test_support::check_host_statement,
        ));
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

    /// How many replies armed with [`Self::lose_next_replies`] are not lost
    /// yet: zero once every fault has reached a batch.
    #[must_use]
    pub fn replies_left_to_lose(&self) -> u32 {
        self.exec.replies_left_to_lose()
    }

    /// The next `n` batches are refused with SQLite lock contention before
    /// anything is applied, the way a busy file lock answers.
    pub fn lock_next_requests(&self, n: u32) {
        self.exec.lock_next_requests(n);
    }

    /// The next `n` batches step aside once before they run, holding no
    /// lock. A test that polls a write by hand sees it pending there and can
    /// make another write land first.
    pub fn yield_next_requests(&self, n: u32) {
        self.exec.yield_next_requests(n);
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
pub(crate) mod sqlite;

#[cfg(test)]
mod tests {
    use bookclerk_plugin_abi::{LimitExceeded, PluginErrorCode};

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
}
