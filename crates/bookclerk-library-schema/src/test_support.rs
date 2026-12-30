//! The profile executor and helpers a database test needs below the store.
//!
//! A [`Profile`] is a capability advertisement a database plugin may present;
//! [`ProfileExec`] runs host batches on a bare connection the way an adapter
//! guest would under that advertisement. The library's `test_support` builds
//! its profile store on these, and `bookclerk-db-testkit` its binding and
//! adapter suites.

use std::sync::Mutex;

use async_trait::async_trait;
use bookclerk_db_exec::begin_gate::{with_batch_in_progress, with_uncapped_reads};
use bookclerk_db_exec::{
    execute_typed_envelope_on_connection, AdapterExecuteRequest, AtomicSession, ExecCaps,
};
use bookclerk_plugin_abi::{DbCapabilities, ExecuteReply, ExecuteRequest, PluginError};
use sea_orm::DatabaseConnection;

use crate::error::LibraryError;
use crate::sql_plan::{validate_execute_reply, validate_execute_request};
use crate::typed_atomic_exec::TypedAtomicExec;

pub mod paging;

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
    /// Batches still to step aside once before they run.
    yield_requests: Mutex<u32>,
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
            yield_requests: Mutex::new(0),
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

    /// How many armed lost replies no batch has taken yet, so a test can
    /// tell that its fault reached the write it was meant for.
    #[must_use]
    pub fn replies_left_to_lose(&self) -> u32 {
        *Self::counter(&self.lose_replies)
    }

    /// Arms `n` lock-contention refusals: nothing is applied, the caller
    /// sees `unavailable` naming `SQLITE_BUSY`.
    pub fn lock_next_requests(&self, n: u32) {
        *Self::counter(&self.lock_requests) = n;
    }

    /// Arms `n` batches to step aside once before they run, holding no lock,
    /// so a test that polls the write by hand can let another one go first.
    pub fn yield_next_requests(&self, n: u32) {
        *Self::counter(&self.yield_requests) = n;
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
        if targeted && Self::take(&self.yield_requests) {
            tokio::task::yield_now().await;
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

/// Type-checks one plain SeaORM statement against the host schema, as the
/// plugin host's proxy does before it sends the statement to a database
/// plugin.
///
/// The in-process engines that tests open accept more SQL than
/// `BookclerkSQL` v1 does. They arm this check
/// ([`check_statements`](bookclerk_db_exec::begin_gate::BeginGateHandle::check_statements)),
/// so a query the contract leaves out fails its test instead of failing in
/// production.
///
/// # Errors
///
/// Returns [`sea_orm::DbErr::Custom`] naming what the contract refuses, or
/// the bind that has no wire value.
pub fn check_host_statement(
    statement: &sea_orm::Statement,
    path: bookclerk_db_exec::begin_gate::StatementPath,
) -> std::result::Result<(), sea_orm::DbErr> {
    use bookclerk_db_exec::begin_gate::StatementPath;
    use bookclerk_plugin_abi::DbResultSelection;

    let parameters = statement
        .values
        .iter()
        .flat_map(|values| &values.0)
        .map(bookclerk_db_exec::db_value_from_sea)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sea_orm::DbErr::Custom)?;
    let (kind, result_selection) = match path {
        StatementPath::Query => (
            crate::proxy_read_kind(&statement.sql),
            DbResultSelection::Rows,
        ),
        StatementPath::Execute => (
            crate::proxy_write_kind(&statement.sql),
            DbResultSelection::AffectedRows,
        ),
    };
    let request = bookclerk_plugin_abi::ExecuteRequest {
        operation_id: String::from("check-host-statement"),
        request_hash: String::new(),
        statements: vec![bookclerk_plugin_abi::TypedDbStatement {
            sql: crate::unquote_sea_identifiers(&statement.sql),
            parameters,
            kind,
            max_rows: 0,
            result_selection,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    bookclerk_plugin_abi::typecheck_execute_request(
        &request,
        crate::migrations::host_sql_type_env_ref(),
    )
    .map_err(|err| {
        sea_orm::DbErr::Custom(format!(
            "the SQL contract refuses this host statement: {err} in: {}",
            statement.sql
        ))
    })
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bookclerk_plugin_abi::{LimitExceeded, PluginErrorCode};
    use sea_orm::DbErr;

    use super::*;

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
