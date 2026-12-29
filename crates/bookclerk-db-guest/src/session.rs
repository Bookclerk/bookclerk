//! Per-process SeaORM connection and transaction workers for a database guest.
//!
//! Each RPC arrives on a new Tokio task. SQLite's in-process proxy leases an
//! open `BEGIN` to the task that called `begin`, so routing statements through
//! a dedicated worker task keeps that lease valid until commit/rollback.
//! D1 guests use typed `execute` batches; SQLite and Postgres run named
//! security ops via host IR envelopes and durable receipts.
//!
//! # Concurrency on the shared library connection
//!
//! Work on the shared library connection takes a [`LibraryPermit`] first,
//! and what that permit is depends on the engine:
//!
//! - **SQLite** has one writer connection, so writes and top-level
//!   transactions take the process-wide writer gate ([`txn_gate`]) and run
//!   one at a time. A batch of plain `SELECT`s runs beside the writer on a
//!   read connection instead (see [`reads_beside_writer`]).
//! - **PostgreSQL** runs each batch or transaction on its own pooled
//!   connection, so the permit is one of a fixed number of *lanes*, one per
//!   connection the pool may open ([`postgres_lane_count`]). Batches,
//!   streamed batches, autocommit statements and backup read views overlap
//!   up to that number; past it they queue, and a request whose deadline
//!   passes while it queues fails with `deadline_exceeded` before it
//!   reaches the database.
//!
//! The writer gate is not what keeps PostgreSQL correct. Several hosts (a
//! shared branch, the CLI beside the daemon) already run their own guest
//! processes against one PostgreSQL library, so every invariant is held by
//! the database itself: guarded statements, `bookclerk_slots` rows and
//! guest receipts claimed in the same transaction as the work. The state
//! the gate used to cover inside one process is per batch already: the
//! request budget (deadline, caps, column metadata) is task-local
//! ([`bookclerk_db_exec::with_exec_budget`]), sticky begin and commit faults
//! are recorded only by the SQLite proxy, and a staged restore runs on its
//! own connection and swaps schemas in one PostgreSQL transaction.

#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::missing_docs_in_private_items,
    dead_code
)]

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};

use crate::sql::{
    guest_statement_to_seaorm, row_to_guest_row, GuestExecResult, GuestQueryResult, GuestRow,
    GuestStatement,
};
use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbCapabilities, DbIdentityHighWater, ExecuteReply, ExecuteStream,
    IsolationReq, PluginError,
};
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_db_err;
use bookclerk_plugin_sdk::{QueryPage, MAX_LIST_PAGE, MAX_SCALAR_BYTES};
use futures::TryStreamExt;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, StreamTrait,
    TransactionSession, TransactionTrait,
};
use tokio::sync::{mpsc, oneshot, Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

/// Guest RPC result; errors are operator-facing strings (no structured code).
type Result<T> = std::result::Result<T, String>;

/// Process-wide SeaORM connection and txn-id → worker routing table.
struct Session {
    /// Opened engine connection; `None` until [`set_connection`] runs.
    conn: Option<DatabaseConnection>,
    /// PostgreSQL library lanes ([`postgres_lane_count`]); `None` on
    /// SQLite (which uses [`txn_gate`]) and before [`set_connection`].
    lanes: Option<Arc<Semaphore>>,
    /// Every live txn id (root and nested) routes to its worker.
    routes: HashMap<String, mpsc::Sender<TxnOp>>,
    /// Root txn ids whose worker ended because its lifetime passed, kept
    /// for [`EXPIRED_TXN_TOMBSTONE`] after the route is retired, so a call
    /// that raced the expiry is told why its transaction is gone (expired,
    /// not lost).
    expired: HashMap<String, tokio::time::Instant>,
}

/// How long [`Session::expired`] remembers an expired transaction.
const EXPIRED_TXN_TOMBSTONE: std::time::Duration = std::time::Duration::from_secs(60);

/// Work item sent to a dedicated transaction worker task.
enum TxnOp {
    /// Runs a read-only statement on the named txn (or nested savepoint).
    Query {
        /// Opaque txn id the host attached to this statement or finish call.
        txn_id: String,
        /// RPC statement DTO (SQL + params) from the host bridge.
        dto: GuestStatement,
        /// Oneshot used to return query rows to the RPC task.
        reply: oneshot::Sender<Result<GuestQueryResult>>,
    },
    /// Paged read: adapter fetches at most `limit + 1` rows.
    QueryPage {
        /// Opaque txn id the host attached to this statement or finish call.
        txn_id: String,
        /// RPC statement DTO (SQL + params) from the host bridge.
        dto: GuestStatement,
        /// Numeric offset cursor (`""` for the first page).
        cursor: String,
        /// Page size; `0` means [`MAX_LIST_PAGE`].
        limit: u32,
        /// Oneshot used to return one bounded page.
        reply: oneshot::Sender<Result<QueryPage>>,
    },
    /// Runs a mutating statement on the named txn (or nested savepoint).
    Execute {
        /// Opaque txn id the host attached to this statement or finish call.
        txn_id: String,
        /// RPC statement DTO (SQL + params) from the host bridge.
        dto: GuestStatement,
        /// Oneshot used to return last-insert id / rows-affected to the RPC task.
        reply: oneshot::Sender<Result<GuestExecResult>>,
    },
    /// Opens a nested savepoint on the parent worker and returns a new txn id.
    BeginNested {
        /// Parent txn id that must be the innermost savepoint on this worker.
        parent_txn_id: String,
        /// Oneshot used to return the nested txn id (or an error string).
        reply: oneshot::Sender<Result<String>>,
    },
    /// Commits the named txn or savepoint; root commit ends the worker.
    Commit {
        /// Opaque txn id the host attached to this statement or finish call.
        txn_id: String,
        /// Oneshot used to return commit/rollback success or an engine error.
        reply: oneshot::Sender<Result<()>>,
    },
    /// Rolls back the named txn or savepoint; root rollback ends the worker.
    Rollback {
        /// Opaque txn id the host attached to this statement or finish call.
        txn_id: String,
        /// Oneshot used to return commit/rollback success or an engine error.
        reply: oneshot::Sender<Result<()>>,
    },
    /// Runs a typed atomic batch on the named txn without BEGIN/COMMIT.
    ExecuteAtomic {
        /// Opaque txn id the host attached to this batch.
        txn_id: String,
        /// Typed envelope (request + optional guest-receipt persist).
        envelope: AdapterExecuteRequest,
        /// Oneshot used to return the typed reply.
        reply:
            oneshot::Sender<std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError>>,
    },
    ExportIdentity {
        txn_id: String,
        reply: oneshot::Sender<Result<Vec<DbIdentityHighWater>>>,
    },
    ImportIdentity {
        txn_id: String,
        rows: Vec<DbIdentityHighWater>,
        reply: oneshot::Sender<Result<()>>,
    },
    ListUserRelations {
        txn_id: String,
        reply: oneshot::Sender<Result<Vec<String>>>,
    },
    PrepareUnitRestore {
        txn_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    DropUserRelations {
        txn_id: String,
        names: Vec<String>,
        reply: oneshot::Sender<Result<()>>,
    },
    AssertRestoreConstraints {
        txn_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Commits a v2 transaction handle's root transaction, classifying the
    /// outcome (committed, confirmed abort, unknown).
    CommitHandle {
        /// The root txn id.
        txn_id: String,
        /// Set just before the engine is asked to commit, so a worker that
        /// ends without replying can be told apart from one that never
        /// sent the commit.
        sent: Arc<std::sync::atomic::AtomicBool>,
        /// Oneshot carrying the typed outcome.
        reply: oneshot::Sender<std::result::Result<(), PluginError>>,
    },
}

/// Process-wide session; one connection and a map of live txn routes.
static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(|| {
    Mutex::new(Session {
        conn: None,
        lanes: None,
        routes: HashMap::new(),
        expired: HashMap::new(),
    })
});

/// Mutex that serializes SQLite's library writes and top-level transactions
/// so its one writer connection never interleaves two of them.
fn txn_gate() -> Arc<Mutex<()>> {
    static GATE: OnceLock<Arc<Mutex<()>>> = OnceLock::new();
    GATE.get_or_init(|| Arc::new(Mutex::new(()))).clone()
}

/// What one operation on the shared library connection holds while it runs
/// (see the module docs).
pub(crate) enum LibraryPermit {
    /// SQLite: the process-wide writer gate.
    Writer(OwnedMutexGuard<()>),
    /// PostgreSQL: one lane of the pool.
    Lane(OwnedSemaphorePermit),
    /// SQLite read view: nothing in this process. The view's transaction
    /// runs on one of the adapter's WAL read connections (see
    /// [`bookclerk_db_exec::with_read_snapshot`]), so writes keep committing
    /// while it is open.
    ReadSnapshot,
}

/// How many PostgreSQL library operations may run at once: the pool's
/// connection limit (at least one).
///
/// A lane holder needs exactly one pooled connection: the columns of a
/// `SELECT` that returned no rows are described on the batch's own
/// connection (see `record_postgres_empty_result_columns` in
/// `bookclerk-db-exec`), never on a second one, so lanes cannot wait on each
/// other inside the pool.
fn postgres_lane_count(conn: &DatabaseConnection) -> usize {
    lanes_for_pool(
        conn.get_postgres_connection_pool()
            .options()
            .get_max_connections(),
    )
}

/// Lanes for a pool of `max_connections`: one per connection, at least one
/// (see [`postgres_lane_count`]).
fn lanes_for_pool(max_connections: u32) -> usize {
    usize::try_from(max_connections).unwrap_or(1).max(1)
}

/// Lanes of one dedicated PostgreSQL connection (a plugin database
/// binding), shared by every session the adapter opens on it.
///
/// A binding's batches no longer queue behind each other in the host, so
/// they take a lane here exactly as library batches do: one per connection of
/// the binding's pool, each batch needing only the connection it runs on. Other engines get no lanes
/// (their bindings keep their own rules).
#[derive(Clone, Debug, Default)]
pub struct ConnectionLanes {
    /// Lane semaphore; `None` when `conn` is not PostgreSQL.
    lanes: Option<Arc<Semaphore>>,
}

/// A held lane of a [`ConnectionLanes`] (released on drop). Empty when the
/// connection has no lanes.
#[derive(Debug)]
pub struct LanePermit {
    /// The lane, while held.
    _lane: Option<OwnedSemaphorePermit>,
}

impl ConnectionLanes {
    /// Lanes sized to `conn`'s pool when it is PostgreSQL, none otherwise.
    #[must_use]
    pub fn for_connection(conn: &DatabaseConnection) -> Self {
        Self {
            lanes: (conn.get_database_backend() == DbBackend::Postgres)
                .then(|| Arc::new(Semaphore::new(postgres_lane_count(conn)))),
        }
    }

    /// Takes a lane, waiting no longer than the request's deadline.
    ///
    /// # Arguments
    ///
    /// * `deadline_unix_ms` - The request's deadline in Unix milliseconds
    ///   (`0` = none).
    ///
    /// # Errors
    ///
    /// `deadline_exceeded` when the deadline passes before a lane frees up
    /// (the request never reaches the database).
    pub async fn enter(
        &self,
        deadline_unix_ms: u64,
    ) -> std::result::Result<LanePermit, PluginError> {
        let lane = match &self.lanes {
            None => None,
            Some(lanes) => Some(
                wait_for_lane(
                    Arc::clone(lanes),
                    (deadline_unix_ms > 0).then_some(deadline_unix_ms),
                )
                .await?,
            ),
        };
        Ok(LanePermit { _lane: lane })
    }

    /// Takes a lane for a backup read view, waiting at most
    /// [`VIEW_LANE_WAIT`].
    ///
    /// A view has no request deadline, and only another view's close frees
    /// a lane that views hold, so the wait is bounded rather than open-ended.
    ///
    /// # Errors
    ///
    /// `unavailable` when no lane frees up in time.
    pub async fn enter_for_view(&self) -> std::result::Result<LanePermit, PluginError> {
        let lane = match &self.lanes {
            None => None,
            Some(lanes) => Some(lane_within(lanes, VIEW_LANE_WAIT).await?),
        };
        Ok(LanePermit { _lane: lane })
    }
}

/// Longest a backup read view waits for a lane before it fails with
/// `unavailable`.
pub const VIEW_LANE_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Longest a consistent read view stays open. Past it the adapter rolls the
/// view back itself and later reads on it fail, so an abandoned or runaway
/// backup cannot hold a connection (or, on SQLite, stall WAL checkpoints)
/// indefinitely.
pub const VIEW_MAX_LIFETIME: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Takes one of `lanes`, waiting at most `wait`.
///
/// # Errors
///
/// `unavailable` when no lane frees up within `wait`.
async fn lane_within(
    lanes: &Arc<Semaphore>,
    wait: std::time::Duration,
) -> std::result::Result<OwnedSemaphorePermit, PluginError> {
    let busy = || {
        PluginError::unavailable(
            "every database connection stayed busy; open the read view again once one frees up",
        )
    };
    tokio::time::timeout(wait, Arc::clone(lanes).acquire_owned())
        .await
        .map_err(|_| busy())?
        .map_err(|_| busy())
}

/// Begins the consistent snapshot of a library read view.
///
/// The view waits up to [`VIEW_LANE_WAIT`] for its permit: a lane on
/// PostgreSQL (see [`ConnectionLanes::enter_for_view`]), the writer gate
/// on SQLite.
///
/// # Errors
///
/// `unavailable` when no lane frees up in time, and the engine's begin
/// failure otherwise.
pub(crate) async fn guest_begin_library_read_view() -> std::result::Result<String, PluginError> {
    if bookclerk_db_exec::consume_begin_injection() {
        return Err(PluginError::internal(
            "database begin failed: injected begin failure",
        ));
    }
    // One wait covers both the lane and the begin (a SQLite read connection,
    // or a PostgreSQL pool checkout).
    let deadline = tokio::time::Instant::now() + VIEW_LANE_WAIT;
    let permit = library_view_permit(VIEW_LANE_WAIT).await?;
    let conn = connection().await.map_err(PluginError::internal)?;
    let begin = guest_begin_conn(
        conn,
        TxnPermit::Library(permit),
        IsolationReq::ConsistentSnapshot,
    );
    // A SQLite view waits for a read connection inside its begin; bound
    // that wait as a lane wait is bounded. A worker whose caller gave up
    // stops waiting and never begins.
    match tokio::time::timeout_at(deadline, begin).await {
        Ok(begun) => {
            begun.map_err(bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine)
        }
        Err(_) => Err(PluginError::unavailable(
            "every library read connection stayed busy; open the read view again once one \
             frees up",
        )),
    }
}

/// The library permit a read view holds while open, waiting at most `wait`:
/// a lane on PostgreSQL; on SQLite nothing here, because the view runs on a
/// WAL read connection beside the writer ([`LibraryPermit::ReadSnapshot`]).
///
/// The lane wait is bounded: a lane held by another view is freed only by
/// that view's close.
///
/// # Errors
///
/// `unavailable` when no lane frees up within `wait`.
async fn library_view_permit(
    wait: std::time::Duration,
) -> std::result::Result<LibraryPermit, PluginError> {
    let lanes = SESSION.lock().await.lanes.clone();
    match lanes {
        Some(lanes) => Ok(LibraryPermit::Lane(lane_within(&lanes, wait).await?)),
        None => Ok(LibraryPermit::ReadSnapshot),
    }
}

/// Waits for the shared library connection's permit.
///
/// # Arguments
///
/// * `deadline_unix_ms` - The request's deadline (`None` = none). A wait
///   that outlives it gives up.
///
/// # Errors
///
/// `deadline_exceeded` when the deadline passes while waiting (the request
/// never reaches the database).
async fn library_permit(
    deadline_unix_ms: Option<u64>,
) -> std::result::Result<LibraryPermit, PluginError> {
    let lanes = SESSION.lock().await.lanes.clone();
    match lanes {
        Some(lanes) => wait_for_lane(lanes, deadline_unix_ms)
            .await
            .map(LibraryPermit::Lane),
        None => wait_for_writer(txn_gate(), deadline_unix_ms)
            .await
            .map(LibraryPermit::Writer),
    }
}

/// Takes the SQLite writer `gate`, waiting no longer than
/// `deadline_unix_ms`.
///
/// A request whose deadline passes while it queues behind another writer
/// gives up without running, exactly as a PostgreSQL lane wait does; one
/// that is cancelled (its future dropped) leaves the queue at once.
///
/// # Errors
///
/// `deadline_exceeded` when the deadline has passed or passes while
/// waiting.
async fn wait_for_writer(
    gate: Arc<Mutex<()>>,
    deadline_unix_ms: Option<u64>,
) -> std::result::Result<OwnedMutexGuard<()>, PluginError> {
    let wait = gate.lock_owned();
    match deadline_unix_ms.and_then(until_unix_ms) {
        Some(left) if left.is_zero() => Err(queued_past_deadline()),
        Some(left) => tokio::time::timeout(left, wait)
            .await
            .map_err(|_| queued_past_deadline()),
        None => Ok(wait.await),
    }
}

/// The error a request gets when its deadline passes before it reaches the
/// database.
fn queued_past_deadline() -> PluginError {
    PluginError::deadline_exceeded(
        "deadline_exceeded: the request's deadline passed while it waited for a database \
         connection",
    )
}

/// Takes one of `lanes`, waiting no longer than `deadline_unix_ms`.
///
/// # Errors
///
/// `deadline_exceeded` when the deadline has passed or passes while
/// waiting, and `internal` if the lanes were closed.
async fn wait_for_lane(
    lanes: Arc<Semaphore>,
    deadline_unix_ms: Option<u64>,
) -> std::result::Result<OwnedSemaphorePermit, PluginError> {
    let expired = queued_past_deadline;
    let wait = lanes.acquire_owned();
    let permit = match deadline_unix_ms.and_then(until_unix_ms) {
        Some(left) if left.is_zero() => return Err(expired()),
        Some(left) => tokio::time::timeout(left, wait)
            .await
            .map_err(|_| expired())?,
        None => wait.await,
    };
    permit.map_err(|_| PluginError::internal("database lanes closed"))
}

/// Time left until `deadline_unix_ms`; zero once it has passed, `None` for
/// no deadline (`0`).
fn until_unix_ms(deadline_unix_ms: u64) -> Option<std::time::Duration> {
    if deadline_unix_ms == 0 {
        return None;
    }
    Some(std::time::Duration::from_millis(
        deadline_unix_ms.saturating_sub(now_unix_ms()),
    ))
}

/// The current time in Unix milliseconds.
fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The earlier of a request deadline and a view's end, both in Unix
/// milliseconds (`None` = none).
fn earliest_deadline(request: Option<u64>, view_end: Option<u64>) -> Option<u64> {
    match (request, view_end) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (one, None) | (None, one) => one,
    }
}

/// [`library_permit`] for the string-error paths.
async fn library_permit_str(deadline_unix_ms: Option<u64>) -> Result<LibraryPermit> {
    library_permit(deadline_unix_ms)
        .await
        .map_err(|err| err.to_string())
}

/// Store the opened engine connection for subsequent ping/query/execute calls.
///
/// A PostgreSQL connection also sizes the library lanes to its pool (see the
/// module docs).
///
/// # Arguments
///
/// * `conn` - Opened SeaORM database connection for this guest process.
pub async fn set_connection(conn: DatabaseConnection) {
    let lanes = ConnectionLanes::for_connection(&conn).lanes;
    let mut session = SESSION.lock().await;
    session.conn = Some(conn);
    session.lanes = lanes;
}

/// Issues a guest `db.ping` RPC against the process-local SeaORM connection.
///
/// # Returns
///
/// `Ok(())` when the engine responds to ping.
///
/// # Errors
///
/// Returns an error string when [`set_connection`] was never called or ping fails.
pub async fn guest_ping() -> Result<()> {
    let _permit = library_permit_str(None).await?;
    let conn = connection().await?;
    conn.ping().await.map_err(|e| e.to_string())
}

/// Begins a top-level transaction or a nested savepoint.
///
/// A top-level begin holds the library permit for the transaction's whole
/// life: on SQLite it waits until no other transaction is open, on
/// PostgreSQL it takes one lane. Nested begins run on the parent worker task.
///
/// # Arguments
///
/// * `parent_txn_id` - Existing txn id to nest under; `None` for top-level.
///
/// # Returns
///
/// Opaque txn id the host must attach to subsequent statements.
///
/// # Errors
///
/// Returns an error string when not connected, the parent is unknown, or the
/// engine rejects `BEGIN`.
pub async fn guest_begin(parent_txn_id: Option<String>) -> Result<String> {
    guest_begin_isolated(parent_txn_id, IsolationReq::AtomicBatch).await
}

/// Begins a top-level transaction realizing `isolation` (or a nested savepoint).
///
/// # Errors
///
/// Returns an error string when not connected, the parent is unknown, or the
/// engine rejects `BEGIN`.
pub async fn guest_begin_isolated(
    parent_txn_id: Option<String>,
    isolation: IsolationReq,
) -> Result<String> {
    if bookclerk_db_exec::consume_begin_injection() {
        return Err("database begin failed: injected begin failure".into());
    }
    if let Some(parent_txn_id) = parent_txn_id {
        let tx = {
            let session = SESSION.lock().await;
            session
                .routes
                .get(&parent_txn_id)
                .cloned()
                .ok_or_else(|| format!("unknown parent txn {parent_txn_id}"))?
        };
        let (reply, rx) = oneshot::channel();
        tx.send(TxnOp::BeginNested {
            parent_txn_id,
            reply,
        })
        .await
        .map_err(|_| WORKER_CLOSED.to_string())?;
        let nested_id = rx.await.map_err(|_| WORKER_CLOSED.to_string())??;
        SESSION.lock().await.routes.insert(nested_id.clone(), tx);
        return Ok(nested_id);
    }

    let permit = library_permit_str(None).await?;
    let conn = connection().await?;
    guest_begin_conn(conn, TxnPermit::Library(permit), isolation).await
}

/// Begins a top-level transaction on an explicit connection (plugin bindings).
///
/// Does not take the process-wide library writer gate; each binding connection
/// is independent.
///
/// # Errors
///
/// Returns an error string when begin fails.
pub async fn guest_begin_on(conn: DatabaseConnection) -> Result<String> {
    guest_begin_on_isolated(conn, IsolationReq::AtomicBatch).await
}

/// [`guest_begin_on`] with an explicit isolation requirement.
///
/// # Errors
///
/// Returns an error string when begin fails.
pub async fn guest_begin_on_isolated(
    conn: DatabaseConnection,
    isolation: IsolationReq,
) -> Result<String> {
    if bookclerk_db_exec::consume_begin_injection() {
        return Err("database begin failed: injected begin failure".into());
    }
    guest_begin_conn(conn, TxnPermit::Own, isolation).await
}

/// Opens a consistent snapshot on a binding's `conn` whose worker holds
/// `lane` for the view's life.
///
/// # Errors
///
/// Returns the engine's error when the snapshot cannot begin.
pub(crate) async fn guest_begin_snapshot_in_lane(
    conn: DatabaseConnection,
    lane: LanePermit,
) -> Result<String> {
    if bookclerk_db_exec::consume_begin_injection() {
        return Err("database begin failed: injected begin failure".into());
    }
    guest_begin_conn(
        conn,
        TxnPermit::Lane(lane),
        IsolationReq::ConsistentSnapshot,
    )
    .await
}

/// What a transaction worker holds until its root transaction ends.
enum TxnPermit {
    /// The shared library connection's permit.
    Library(LibraryPermit),
    /// Nothing: an explicit connection (a binding) is its own.
    Own,
    /// A lane of a binding's connection, held by a read view so the lane
    /// frees when the view ends, whether it is closed or expires.
    Lane(LanePermit),
}

/// Spawn a transaction worker on `conn`, holding `permit`.
async fn guest_begin_conn(
    conn: DatabaseConnection,
    permit: TxnPermit,
    isolation: IsolationReq,
) -> Result<String> {
    let lifetime = match isolation {
        IsolationReq::ConsistentSnapshot => Some(VIEW_MAX_LIFETIME),
        IsolationReq::AtomicBatch | IsolationReq::NestedSavepoint => None,
    };
    spawn_txn_worker(conn, permit, isolation, lifetime).await
}

/// [`guest_begin_conn`] with the root transaction ended after `lifetime`.
async fn spawn_txn_worker(
    conn: DatabaseConnection,
    permit: TxnPermit,
    isolation: IsolationReq,
    lifetime: Option<std::time::Duration>,
) -> Result<String> {
    spawn_txn_worker_with(
        conn,
        WorkerHold {
            permit,
            budget: None,
        },
        TxnMode::Req(isolation),
        lifetime.map(|lifetime| tokio::time::Instant::now() + lifetime),
    )
    .await
}

/// How a transaction worker begins its root transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TxnMode {
    /// A v1 isolation requirement (atomic batch, consistent snapshot).
    Req(IsolationReq),
    /// A v2 read-write transaction handle: serializable (PostgreSQL
    /// `SERIALIZABLE`; SQLite is serializable by its single writer).
    Serializable,
}

/// A held share of the handle budgets (one session slot and one adapter
/// slot), freed when the handle's transaction worker ends, however it ends.
#[derive(Debug)]
pub(crate) struct HandleBudget {
    /// The session's slot.
    pub(crate) _session: OwnedSemaphorePermit,
    /// The adapter process's slot.
    pub(crate) _adapter: OwnedSemaphorePermit,
}

/// What a transaction worker holds until its root transaction ends.
pub(crate) struct WorkerHold {
    /// The connection permit (library writer or lane, binding lane, none).
    permit: TxnPermit,
    /// The handle budget slots of a snapshot or transaction handle.
    budget: Option<HandleBudget>,
}

/// Spawns a transaction worker holding `hold` that begins in `mode` and
/// ends its root transaction at `expires`.
///
/// `expires` is an instant, not a duration, so a worker the scheduler
/// starts late still ends at the deadline its caller was granted.
async fn spawn_txn_worker_with(
    conn: DatabaseConnection,
    hold: WorkerHold,
    mode: TxnMode,
    expires: Option<tokio::time::Instant>,
) -> Result<String> {
    let (op_tx, op_rx) = mpsc::channel(32);
    let (ready_tx, ready_rx) = oneshot::channel();
    // A library read view holds the reader permit; a v2 snapshot handle
    // reads on a reader whatever connection permit it holds (a binding's
    // lane or none), so a write on the same file commits beside it rather
    // than waiting for it. An engine without a read pool ignores the hint
    // and a transaction handle always stays on the writer.
    let on_reader = matches!(hold.permit, TxnPermit::Library(LibraryPermit::ReadSnapshot))
        || (hold.budget.is_some() && mode == TxnMode::Req(IsolationReq::ConsistentSnapshot));
    let worker = txn_worker(conn, hold, (op_tx, op_rx), ready_tx, mode, expires);
    if on_reader {
        // Every statement of the view, its `BEGIN` included, runs on one
        // pooled read connection for the view's whole life.
        tokio::spawn(bookclerk_db_exec::with_read_snapshot(worker));
    } else {
        tokio::spawn(worker);
    }
    // The worker publishes its route before it answers, so the id is
    // routable by the time anyone holds it and no expiry can retire a route
    // that is only inserted afterwards.
    ready_rx.await.map_err(|_| WORKER_CLOSED.to_string())?
}

/// Commits a transaction previously returned by [`guest_begin`].
///
/// # Arguments
///
/// * `txn_id` - Id from [`guest_begin`].
///
/// # Errors
///
/// Returns an error string when the id is unknown or the engine rejects commit.
pub async fn guest_commit(txn_id: String) -> Result<()> {
    finish_txn(txn_id, true).await
}

/// Rolls back a transaction previously returned by [`guest_begin`].
///
/// # Arguments
///
/// * `txn_id` - Id from [`guest_begin`].
///
/// # Errors
///
/// Returns an error string when the id is unknown or the engine rejects rollback.
pub async fn guest_rollback(txn_id: String) -> Result<()> {
    finish_txn(txn_id, false).await
}

async fn send_txn_op<T>(
    txn_id: String,
    make: impl FnOnce(String, oneshot::Sender<Result<T>>) -> TxnOp,
) -> Result<T> {
    let tx = route(&txn_id).await?;
    let (reply, rx) = oneshot::channel();
    tx.send(make(txn_id, reply))
        .await
        .map_err(|_| WORKER_CLOSED.to_string())?;
    rx.await.map_err(|_| WORKER_CLOSED.to_string())?
}

/// Identity high-water on the process-wide connection.
///
/// # Errors
///
/// Returns when not connected or a catalog query fails.
pub async fn guest_export_identity() -> Result<Vec<DbIdentityHighWater>> {
    let conn = connection().await?;
    bookclerk_db_exec::export_identity(&conn)
        .await
        .map_err(|e| e.to_string())
}

/// Identity high-water on `conn`.
///
/// # Errors
///
/// Returns when a catalog query fails.
pub async fn guest_export_identity_on(
    conn: &DatabaseConnection,
) -> Result<Vec<DbIdentityHighWater>> {
    bookclerk_db_exec::export_identity(conn)
        .await
        .map_err(|e| e.to_string())
}

/// Identity high-water on an open guest transaction.
///
/// # Errors
///
/// Returns when the txn id is unknown or a catalog query fails.
pub async fn guest_export_identity_on_txn(txn_id: String) -> Result<Vec<DbIdentityHighWater>> {
    send_txn_op(txn_id, |txn_id, reply| TxnOp::ExportIdentity {
        txn_id,
        reply,
    })
    .await
}

/// Restore identity on the process-wide connection.
///
/// # Errors
///
/// Returns when not connected or a catalog write fails.
pub async fn guest_import_identity(rows: &[DbIdentityHighWater]) -> Result<()> {
    let conn = connection().await?;
    bookclerk_db_exec::import_identity(&conn, rows)
        .await
        .map_err(|e| e.to_string())
}

/// Restore identity on `conn`.
///
/// # Errors
///
/// Returns when a catalog write fails.
pub async fn guest_import_identity_on(
    conn: &DatabaseConnection,
    rows: &[DbIdentityHighWater],
) -> Result<()> {
    bookclerk_db_exec::import_identity(conn, rows)
        .await
        .map_err(|e| e.to_string())
}

/// Restore identity on an open guest transaction.
///
/// # Errors
///
/// Returns when the txn id is unknown or a catalog write fails.
pub async fn guest_import_identity_on_txn(
    txn_id: String,
    rows: Vec<DbIdentityHighWater>,
) -> Result<()> {
    send_txn_op(txn_id, |txn_id, reply| TxnOp::ImportIdentity {
        txn_id,
        rows,
        reply,
    })
    .await
}

/// User-visible relations on the process-wide connection.
///
/// # Errors
///
/// Returns when not connected or the catalog probe fails.
pub async fn guest_list_user_relations() -> Result<Vec<String>> {
    let conn = connection().await?;
    bookclerk_db_exec::list_user_relations(&conn)
        .await
        .map_err(|e| e.to_string())
}

/// User-visible relations on `conn`.
///
/// # Errors
///
/// Returns when the catalog probe fails.
pub async fn guest_list_user_relations_on(conn: &DatabaseConnection) -> Result<Vec<String>> {
    bookclerk_db_exec::list_user_relations(conn)
        .await
        .map_err(|e| e.to_string())
}

/// User-visible relations on an open guest transaction.
///
/// # Errors
///
/// Returns when the txn id is unknown or the catalog probe fails.
pub async fn guest_list_user_relations_on_txn(txn_id: String) -> Result<Vec<String>> {
    send_txn_op(txn_id, |txn_id, reply| TxnOp::ListUserRelations {
        txn_id,
        reply,
    })
    .await
}

/// Prepare restore on the process-wide connection.
///
/// # Errors
///
/// Returns when not connected or the pragma fails.
pub async fn guest_prepare_unit_restore() -> Result<()> {
    let conn = connection().await?;
    bookclerk_db_exec::prepare_unit_restore(&conn)
        .await
        .map_err(|e| e.to_string())
}

/// Prepare restore on `conn`.
///
/// # Errors
///
/// Returns when the pragma fails.
pub async fn guest_prepare_unit_restore_on(conn: &DatabaseConnection) -> Result<()> {
    bookclerk_db_exec::prepare_unit_restore(conn)
        .await
        .map_err(|e| e.to_string())
}

/// Prepare restore on an open guest transaction.
///
/// # Errors
///
/// Returns when the txn id is unknown or the pragma fails.
pub async fn guest_prepare_unit_restore_on_txn(txn_id: String) -> Result<()> {
    send_txn_op(txn_id, |txn_id, reply| TxnOp::PrepareUnitRestore {
        txn_id,
        reply,
    })
    .await
}

/// Drop relations on the process-wide connection.
///
/// # Errors
///
/// Returns when not connected or a drop fails.
pub async fn guest_drop_user_relations(names: &[String]) -> Result<()> {
    let conn = connection().await?;
    bookclerk_db_exec::drop_user_relations(&conn, names)
        .await
        .map_err(|e| e.to_string())
}

/// Drop relations on `conn`.
///
/// # Errors
///
/// Returns when a drop fails.
pub async fn guest_drop_user_relations_on(
    conn: &DatabaseConnection,
    names: &[String],
) -> Result<()> {
    bookclerk_db_exec::drop_user_relations(conn, names)
        .await
        .map_err(|e| e.to_string())
}

/// Drop relations on an open guest transaction.
///
/// # Errors
///
/// Returns when the txn id is unknown or a drop fails.
pub async fn guest_drop_user_relations_on_txn(txn_id: String, names: Vec<String>) -> Result<()> {
    send_txn_op(txn_id, |txn_id, reply| TxnOp::DropUserRelations {
        txn_id,
        names,
        reply,
    })
    .await
}

/// Assert restore constraints on the process-wide connection.
///
/// # Errors
///
/// Returns when not connected or FK violations remain.
pub async fn guest_assert_restore_constraints() -> Result<()> {
    let conn = connection().await?;
    bookclerk_db_exec::assert_restore_constraints(&conn)
        .await
        .map_err(|e| e.to_string())
}

/// Assert restore constraints on `conn`.
///
/// # Errors
///
/// Returns when FK violations remain.
pub async fn guest_assert_restore_constraints_on(conn: &DatabaseConnection) -> Result<()> {
    bookclerk_db_exec::assert_restore_constraints(conn)
        .await
        .map_err(|e| e.to_string())
}

/// Assert restore constraints on an open guest transaction.
///
/// # Errors
///
/// Returns when the txn id is unknown or FK violations remain.
pub async fn guest_assert_restore_constraints_on_txn(txn_id: String) -> Result<()> {
    send_txn_op(txn_id, |txn_id, reply| TxnOp::AssertRestoreConstraints {
        txn_id,
        reply,
    })
    .await
}

/// Typed `AdapterDatabaseSession.capabilities` for the connected engine.
///
/// # Errors
///
/// Returns when no connection has been opened.
pub async fn guest_capabilities(
) -> std::result::Result<DbCapabilities, bookclerk_plugin_abi::PluginError> {
    let conn = connection()
        .await
        .map_err(bookclerk_plugin_abi::PluginError::internal)?;
    Ok(match conn.get_database_backend() {
        DbBackend::Postgres => DbCapabilities::advertised_postgres(),
        DbBackend::Sqlite => DbCapabilities::advertised_sqlite(),
        other => panic!("BookclerkSQL does not support SeaORM backend {other:?}"),
    })
}

/// Bootstrap-only SeaORM proxy metadata for the connected engine.
///
/// # Errors
///
/// Returns when no connection has been opened.
pub async fn guest_bootstrap(
) -> std::result::Result<bookclerk_plugin_abi::DbBootstrap, bookclerk_plugin_abi::PluginError> {
    let conn = connection()
        .await
        .map_err(bookclerk_plugin_abi::PluginError::internal)?;
    Ok(match conn.get_database_backend() {
        DbBackend::Postgres => bookclerk_plugin_abi::DbBootstrap::postgres(),
        DbBackend::Sqlite => bookclerk_plugin_abi::DbBootstrap::sqlite(),
        other => panic!("BookclerkSQL does not support SeaORM backend {other:?}"),
    })
}

/// Library-connection typed session: non-empty `type_env` so catalog snapshot
/// merges live physical tables (host schema) instead of catalog-only bindings.
fn library_typed_session(deadline: Option<u64>) -> bookclerk_db_exec::AtomicSession {
    bookclerk_db_exec::AtomicSession::from_deadline(deadline)
        .with_type_env(bookclerk_plugin_abi::sql_host_bookkeeping_type_env())
}

/// Typed `AdapterDatabaseSession.execute` on the shared library connection.
///
/// Proofs are required. The guest encodes [`ExecuteReply`] before COMMIT;
/// post-commit failures are classified as `unavailable`.
///
/// # Errors
///
/// Returns when no connection is open, proofs are missing, isolation is
/// unsupported, or the engine rejects the work.
pub async fn guest_execute_atomic(
    envelope: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    require_session_isolation(envelope.isolation)?;
    envelope.require_proofs()?;
    let conn = connection()
        .await
        .map_err(bookclerk_plugin_abi::PluginError::internal)?;
    let deadline =
        (envelope.request.deadline_unix_ms > 0).then_some(envelope.request.deadline_unix_ms);
    let caps = bookclerk_db_exec::ExecCaps::from_capabilities(&capabilities_for(&conn));
    let reads = reads_beside_writer(&conn, &envelope);
    // Boxed: the typed batch future is large, and two copies inline would
    // overflow a test thread's stack.
    let batch = Box::pin(guest_execute_typed(
        &conn,
        envelope,
        library_typed_session(deadline),
        caps,
    ));
    if reads {
        return bookclerk_db_exec::with_read_snapshot(batch).await;
    }
    let _permit = library_permit(deadline).await?;
    batch.await
}

/// True when `envelope` may run as a read snapshot beside the writer.
///
/// Only SQLite serves one (its library file and each binding file run in
/// WAL with read connections), and only for a batch whose every statement
/// is a `SELECT` returning rows, with no guest receipt to write and no
/// transaction lock to take (a lock is held by the writer). The host
/// wraps a read-only guest batch without a receipt, so every guest read
/// qualifies. Such a batch skips the writer gate: its
/// `BEGIN` opens on a read connection (see
/// [`bookclerk_db_exec::with_read_snapshot`]), which refuses any write, so a
/// mislabelled statement fails rather than writes outside the gate.
fn reads_beside_writer(conn: &DatabaseConnection, envelope: &AdapterExecuteRequest) -> bool {
    conn.get_database_backend() == DbBackend::Sqlite
        && envelope.guest_receipt.is_absent()
        && envelope.locks.is_empty()
        && !envelope.request.statements.is_empty()
        && envelope.request.statements.iter().all(|stmt| {
            let select = match stmt.kind {
                bookclerk_plugin_abi::DbPlanStatementKind::Select => true,
                bookclerk_plugin_abi::DbPlanStatementKind::Execute
                | bookclerk_plugin_abi::DbPlanStatementKind::Returning => false,
            };
            // Only a statement that returns rows runs as a query; any
            // other selection runs through `execute`, which a read
            // snapshot refuses.
            let rows = match stmt.result_selection {
                bookclerk_plugin_abi::DbResultSelection::Rows => true,
                bookclerk_plugin_abi::DbResultSelection::Discard
                | bookclerk_plugin_abi::DbResultSelection::AffectedRows => false,
            };
            select && rows
        })
}

/// [`guest_execute_atomic`] answered as a streamed reply.
///
/// A batch that only reads ([`bookclerk_db_exec::streams_incrementally`])
/// streams: its rows go out as the engine produces them, a page at a time,
/// through a channel of a few frames, so the guest holds about one page
/// whatever the result's size. Any other
/// batch runs to its commit first and is then framed whole, under the
/// process-wide buffered budget (`GUEST_BUFFERED_STREAM_BYTES`), so a
/// write never reports a result before it committed.
///
/// # Errors
///
/// Returns `unsupported` when this engine advertises no streamed budget, and
/// otherwise what [`guest_execute_atomic`] returns before any frame. Once
/// streaming, a failure is the stream's `Err` frame.
pub async fn guest_execute_streamed_request(
    envelope: AdapterExecuteRequest,
) -> std::result::Result<ExecuteStream, bookclerk_plugin_abi::PluginError> {
    require_session_isolation(envelope.isolation)?;
    envelope.require_proofs()?;
    let conn = connection()
        .await
        .map_err(bookclerk_plugin_abi::PluginError::internal)?;
    let caps = streamed_exec_caps(&conn)?;
    let deadline =
        (envelope.request.deadline_unix_ms > 0).then_some(envelope.request.deadline_unix_ms);
    let reads = reads_beside_writer(&conn, &envelope);
    if bookclerk_db_exec::streams_incrementally(&envelope) {
        let permit = if reads {
            None
        } else {
            Some(library_permit(deadline).await?)
        };
        return Ok(spawn_streamed_read(
            conn,
            envelope,
            library_typed_session(deadline),
            caps,
            (permit, Box::new(())),
            reads,
        ));
    }
    let buffered = buffered_stream_budget(caps, deadline).await?;
    // Boxed for the same reason as in `guest_execute_atomic`.
    let batch = Box::pin(guest_execute_typed(
        &conn,
        envelope,
        library_typed_session(deadline),
        caps,
    ));
    let reply = if reads {
        bookclerk_db_exec::with_read_snapshot(batch).await?
    } else {
        let _permit = library_permit(deadline).await?;
        batch.await?
    };
    Ok(spawn_buffered_reply(reply, buffered, deadline))
}

/// [`guest_execute_atomic_on`] answered as a streamed reply (per-binding
/// sessions); reads stream and other batches are framed after their commit,
/// as in [`guest_execute_streamed_request`].
///
/// # Errors
///
/// Returns `unsupported` when this engine advertises no streamed budget, and
/// otherwise what [`guest_execute_atomic_on`] returns before any frame.
pub async fn guest_execute_streamed_request_on(
    conn: &DatabaseConnection,
    envelope: AdapterExecuteRequest,
) -> std::result::Result<ExecuteStream, bookclerk_plugin_abi::PluginError> {
    guest_execute_streamed_request_holding(conn, envelope, ()).await
}

/// [`guest_execute_streamed_request_on`] that keeps `hold` (such as the
/// lease that keeps `conn`'s pool open, and its lane) until a streamed
/// read's transaction has ended, rather than only until the stream opens.
///
/// # Errors
///
/// As [`guest_execute_streamed_request_on`].
pub async fn guest_execute_streamed_request_holding<H: Send + 'static>(
    conn: &DatabaseConnection,
    envelope: AdapterExecuteRequest,
    hold: H,
) -> std::result::Result<ExecuteStream, bookclerk_plugin_abi::PluginError> {
    require_session_isolation(envelope.isolation)?;
    envelope.require_proofs()?;
    let caps = streamed_exec_caps(conn)?;
    let deadline =
        (envelope.request.deadline_unix_ms > 0).then_some(envelope.request.deadline_unix_ms);
    let reads = reads_beside_writer(conn, &envelope);
    if bookclerk_db_exec::streams_incrementally(&envelope) {
        return Ok(spawn_streamed_read(
            conn.clone(),
            envelope,
            bookclerk_db_exec::AtomicSession::from_deadline(deadline),
            caps,
            (None, Box::new(hold)),
            reads,
        ));
    }
    let buffered = buffered_stream_budget(caps, deadline).await?;
    let batch = Box::pin(guest_execute_typed(
        conn,
        envelope,
        bookclerk_db_exec::AtomicSession::from_deadline(deadline),
        caps,
    ));
    let reply = if reads {
        bookclerk_db_exec::with_read_snapshot(batch).await?
    } else {
        batch.await?
    };
    Ok(spawn_buffered_reply(reply, buffered, deadline))
}

/// Bytes of streamed replies to batches that write (framed after their
/// commit) this guest process holds at once.
///
/// Each such batch reserves its whole streamed budget before it runs, so at
/// most four budget-sized batches run together, and gives back all but its
/// reply's encoded size once it commits; the rest is held until its reader
/// has every frame, at most until the stream's deadline. A read streams
/// instead and reserves nothing here.
pub const GUEST_BUFFERED_STREAM_BYTES: usize = 256 * 1024 * 1024;

/// The process-wide budget behind [`GUEST_BUFFERED_STREAM_BYTES`].
static BUFFERED_STREAM_BYTES: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(GUEST_BUFFERED_STREAM_BYTES)));

/// Reserves a buffered reply's budget: its streamed result budget, at most
/// [`GUEST_BUFFERED_STREAM_BYTES`], waiting no longer than the deadline.
///
/// # Errors
///
/// `deadline_exceeded` when the deadline passes while waiting.
async fn buffered_stream_budget(
    caps: bookclerk_db_exec::ExecCaps,
    deadline_unix_ms: Option<u64>,
) -> std::result::Result<OwnedSemaphorePermit, PluginError> {
    let want = usize::try_from(caps.max_atomic_result_bytes)
        .unwrap_or(usize::MAX)
        .clamp(1, GUEST_BUFFERED_STREAM_BYTES);
    let want = u32::try_from(want).unwrap_or(u32::MAX);
    let wait = Arc::clone(&BUFFERED_STREAM_BYTES).acquire_many_owned(want);
    let acquired = match deadline_unix_ms.and_then(until_unix_ms) {
        Some(left) => tokio::time::timeout(left, wait).await.map_err(|_| {
            PluginError::deadline_exceeded(
                "the streamed reply's buffer budget did not free up before the deadline",
            )
        })?,
        None => wait.await,
    };
    acquired.map_err(|_| PluginError::unavailable("the guest is shutting down"))
}

/// Answers a finished `reply` as a stream: a task frames it into the
/// channel as the reader takes frames.
///
/// `budget` shrinks to the reply's encoded size at once and is given back
/// once the last frame is out, the reader has gone away, or the stream's
/// deadline ([`bookclerk_plugin_abi::stream_deadline_unix_ms`] of
/// `deadline_unix_ms`) passes; the batch has committed either way.
fn spawn_buffered_reply(
    reply: ExecuteReply,
    mut budget: OwnedSemaphorePermit,
    deadline_unix_ms: Option<u64>,
) -> ExecuteStream {
    let held = bookclerk_plugin_abi::encoded_execute_reply_bytes(&reply)
        .map_or(budget.num_permits(), |bytes| bytes.len().max(1));
    if held < budget.num_permits() {
        drop(budget.split(budget.num_permits() - held));
    }
    let deadline = bookclerk_plugin_abi::stream_deadline_unix_ms(deadline_unix_ms.unwrap_or(0));
    let (writer, stream) = bookclerk_plugin_abi::execute_stream_channel();
    tokio::spawn(async move {
        let _budget = budget;
        // A reader that went away only loses the frames; one too slow for
        // the deadline gets `deadline_exceeded` after those it took.
        let left = until_unix_ms(deadline).unwrap_or_default();
        writer
            .reply_by(&reply, tokio::time::Instant::now() + left)
            .await;
    });
    stream
}

/// Streams one read-only batch: a task runs it on `conn` and sends each
/// page of rows as the engine produces it, then the `End` frame once the
/// read transaction ends.
///
/// The stream's life is bounded by the request deadline, or
/// [`bookclerk_plugin_abi::DB_STREAM_MAX_LIFE`] when it set none, slow
/// reader included: a batch still running or still waiting for its reader then is
/// stopped and the stream ends with `deadline_exceeded`. A reader that goes
/// away stops the batch at its next row or send. Either way the read
/// transaction is rolled back and `permit` (a PostgreSQL lane, or the
/// SQLite writer gate when the read cannot run beside the writer, and
/// whatever the caller holds for `conn`, such as a binding pool's lease)
/// is released before the task waits for anything else.
fn spawn_streamed_read(
    conn: DatabaseConnection,
    envelope: AdapterExecuteRequest,
    mut session: bookclerk_db_exec::AtomicSession,
    caps: bookclerk_db_exec::ExecCaps,
    permit: (Option<LibraryPermit>, Box<dyn Send>),
    reads_beside_writer: bool,
) -> ExecuteStream {
    let (writer, stream) = bookclerk_plugin_abi::execute_stream_channel();
    // Bounded even when the request set no deadline, so a reader that holds
    // the stream without reading cannot keep the transaction and lane. The
    // engine is held to the same deadline (SQLite's progress handler, the
    // PostgreSQL statement timeout), so a query that never yields a page
    // stops too rather than outliving the stream.
    let deadline = Some(bookclerk_plugin_abi::stream_deadline_unix_ms(
        session.deadline_unix_ms.unwrap_or(0),
    ));
    session.deadline_unix_ms = deadline;
    // PostgreSQL: each statement's server timeout is the time left, so a
    // later statement cannot outlive the deadline (and the lane) either.
    let session = session.bounding_each_statement();
    tokio::spawn(async move {
        let outcome = {
            let _permit = permit;
            let timing_source = match conn.get_database_backend() {
                DbBackend::Postgres => "postgres_txn",
                DbBackend::Sqlite => "sqlite_txn",
                other => panic!("BookclerkSQL does not support SeaORM backend {other:?}"),
            };
            let batch = Box::pin(bookclerk_db_exec::execute_typed_envelope_streamed(
                bookclerk_db_exec::PhysicalEngine::from_adapter_backend(
                    conn.get_database_backend(),
                ),
                &conn,
                &envelope,
                timing_source,
                caps,
                session,
                &writer,
            ));
            let run = async {
                let reply = if reads_beside_writer {
                    bookclerk_db_exec::with_read_snapshot(batch).await
                } else {
                    batch.await
                };
                reply.map_err(|err| plugin_error_from_db_err(&err))
            };
            // The batch stops itself at the deadline (the engine's budget,
            // the server statement timeout, and its sends to the reader) and
            // rolls back while it still holds its connection, lane and lease.
            // Dropping it is only the backstop for a rollback that hangs,
            // the same grace an abandoned read view gets.
            match deadline.and_then(until_unix_ms) {
                Some(left) => tokio::time::timeout(left + ABANDON_ROLLBACK_WAIT, run)
                    .await
                    .unwrap_or_else(|_| {
                        Err(PluginError::deadline_exceeded(
                            "the streamed read did not finish before its deadline",
                        ))
                    }),
                None => run.await,
            }
        };
        match outcome {
            Ok(reply) => {
                // The transaction is over; only the last frame is left, still
                // bounded by the deadline, past which the stream ends with
                // `deadline_exceeded` instead.
                let left = deadline.and_then(until_unix_ms).unwrap_or_default();
                writer
                    .end_by(&reply.timing, tokio::time::Instant::now() + left)
                    .await;
            }
            Err(err) => writer.fail(&err),
        }
    });
    stream
}

/// The streamed execution caps of `conn`'s engine family.
///
/// # Errors
///
/// Returns `unsupported` when the advertisement has no streamed budget.
fn streamed_exec_caps(
    conn: &DatabaseConnection,
) -> std::result::Result<bookclerk_db_exec::ExecCaps, bookclerk_plugin_abi::PluginError> {
    bookclerk_db_exec::ExecCaps::streamed_from_capabilities(&capabilities_for(conn)).ok_or_else(
        || {
            bookclerk_plugin_abi::PluginError::unsupported(
                "this adapter advertises no streamed result budget",
            )
        },
    )
}

/// Typed `execute` on an explicit connection (per-binding sessions).
///
/// Unlike [`guest_execute_atomic`], no process-wide writer gate applies:
/// plugin database bindings are independent databases, so their transactions
/// never interleave with the shared library connection. A batch that only
/// reads (every statement a `SELECT` returning rows, no guest receipt)
/// runs on the binding file's read connections, beside its writer.
///
/// # Errors
///
/// Returns when the engine rejects the work.
pub async fn guest_execute_atomic_on(
    conn: &DatabaseConnection,
    envelope: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    require_session_isolation(envelope.isolation)?;
    envelope.require_proofs()?;
    let deadline =
        (envelope.request.deadline_unix_ms > 0).then_some(envelope.request.deadline_unix_ms);
    let caps = bookclerk_db_exec::ExecCaps::from_capabilities(&capabilities_for(conn));
    let reads = reads_beside_writer(conn, &envelope);
    let batch = Box::pin(guest_execute_typed(
        conn,
        envelope,
        bookclerk_db_exec::AtomicSession::from_deadline(deadline),
        caps,
    ));
    if reads {
        return bookclerk_db_exec::with_read_snapshot(batch).await;
    }
    batch.await
}

/// Typed `execute` on an explicit connection that holds a host library unit
/// (a staged library restore): statements type against the host bookkeeping
/// schema as on the shared library connection, without the process-wide
/// writer gate (the staged database is private to the restore).
///
/// # Errors
///
/// Returns when the engine rejects the work.
pub async fn guest_execute_atomic_on_library(
    conn: &DatabaseConnection,
    envelope: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    require_session_isolation(envelope.isolation)?;
    envelope.require_proofs()?;
    let deadline =
        (envelope.request.deadline_unix_ms > 0).then_some(envelope.request.deadline_unix_ms);
    let caps = bookclerk_db_exec::ExecCaps::from_capabilities(&capabilities_for(conn));
    guest_execute_typed(conn, envelope, library_typed_session(deadline), caps).await
}

/// First-party adapter execute: proofs required (`require_stamped=true`).
///
/// # Errors
///
/// Returns when no connection is open, proofs are missing, or the engine
/// rejects the work.
pub async fn guest_execute_request(
    request: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    guest_execute_atomic(request).await
}

/// First-party adapter execute on an explicit connection.
///
/// # Errors
///
/// Returns when proofs are missing or the engine rejects the work.
pub async fn guest_execute_request_on(
    conn: &DatabaseConnection,
    request: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    guest_execute_atomic_on(conn, request).await
}

fn require_session_isolation(iso: IsolationReq) -> std::result::Result<(), PluginError> {
    match iso {
        IsolationReq::AtomicBatch => Ok(()),
        IsolationReq::NestedSavepoint => Err(PluginError::unsupported(
            "NestedSavepoint requires an open adapter transaction",
        )),
        IsolationReq::ConsistentSnapshot => Err(PluginError::unsupported(
            "ConsistentSnapshot is not implemented on this session path",
        )),
    }
}

/// Runs a typed envelope with the given session (library vs binding type env)
/// under `caps` (inline or streamed result budgets).
async fn guest_execute_typed(
    conn: &DatabaseConnection,
    envelope: AdapterExecuteRequest,
    session: bookclerk_db_exec::AtomicSession,
    caps: bookclerk_db_exec::ExecCaps,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    let timing_source = match conn.get_database_backend() {
        DbBackend::Postgres => "postgres_txn",
        DbBackend::Sqlite => "sqlite_txn",
        other => panic!("BookclerkSQL does not support SeaORM backend {other:?}"),
    };
    bookclerk_db_exec::execute_typed_envelope(
        bookclerk_db_exec::PhysicalEngine::from_adapter_backend(conn.get_database_backend()),
        conn,
        &envelope,
        timing_source,
        caps,
        session,
    )
    .await
    .map_err(|e| plugin_error_from_db_err(&e))
}

/// Advertised capabilities for an explicit connection's engine family.
#[must_use]
pub fn capabilities_for(conn: &DatabaseConnection) -> DbCapabilities {
    match conn.get_database_backend() {
        DbBackend::Postgres => DbCapabilities::advertised_postgres(),
        DbBackend::Sqlite => DbCapabilities::advertised_sqlite(),
        other => panic!("BookclerkSQL does not support SeaORM backend {other:?}"),
    }
}

/// Bootstrap metadata for an explicit connection's engine family.
#[must_use]
pub fn bootstrap_for(conn: &DatabaseConnection) -> bookclerk_plugin_abi::DbBootstrap {
    match conn.get_database_backend() {
        DbBackend::Postgres => bookclerk_plugin_abi::DbBootstrap::postgres(),
        DbBackend::Sqlite => bookclerk_plugin_abi::DbBootstrap::sqlite(),
        other => panic!("BookclerkSQL does not support SeaORM backend {other:?}"),
    }
}

/// Typed `Transaction.executeAtomic` on an already-open guest transaction.
///
/// Does not BEGIN or COMMIT. The host still owns commit/rollback.
///
/// # Errors
///
/// Returns when the txn id is unknown or the engine rejects the work.
pub async fn guest_execute_atomic_on_txn(
    txn_id: String,
    request: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    guest_execute_atomic_on_txn_envelope(txn_id, request).await
}

/// Typed `Transaction.executeAtomic` with a host-only guest-receipt persist hint.
///
/// # Errors
///
/// Returns when the txn id is unknown or the engine rejects the work.
pub async fn guest_execute_atomic_on_txn_envelope(
    txn_id: String,
    envelope: AdapterExecuteRequest,
) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
    envelope.require_proofs()?;
    match envelope.isolation {
        IsolationReq::NestedSavepoint | IsolationReq::AtomicBatch => {}
        IsolationReq::ConsistentSnapshot => {
            return Err(PluginError::unsupported(
                "ConsistentSnapshot requires a dedicated capture session",
            ));
        }
    }
    let tx = route(&txn_id)
        .await
        .map_err(bookclerk_plugin_abi::PluginError::internal)?;
    let (reply, rx) = oneshot::channel();
    tx.send(TxnOp::ExecuteAtomic {
        txn_id,
        envelope,
        reply,
    })
    .await
    .map_err(|_| bookclerk_plugin_abi::PluginError::internal(WORKER_CLOSED.to_string()))?;
    rx.await
        .map_err(|_| bookclerk_plugin_abi::PluginError::internal(WORKER_CLOSED.to_string()))?
}

/// Runs a read-only SQL query through the guest database bridge.
///
/// # Arguments
///
/// * `dto` - RPC statement DTO from the host bridge.
///
/// # Returns
///
/// Query rows projected into `GuestQueryResult`.
///
/// # Errors
///
/// Returns an error string when not connected or the engine rejects the statement.
pub async fn guest_query(dto: GuestStatement) -> Result<GuestQueryResult> {
    if let Some(txn_id) = dto.txn_id.clone() {
        let tx = route(&txn_id).await?;
        let (reply, rx) = oneshot::channel();
        tx.send(TxnOp::Query { txn_id, dto, reply })
            .await
            .map_err(|_| WORKER_CLOSED.to_string())?;
        return rx.await.map_err(|_| WORKER_CLOSED.to_string())?;
    }
    let _permit = library_permit_str(None).await?;
    let conn = connection().await?;
    query_on(&conn, dto).await
}

/// Runs a read-only statement and returns one bounded page (`limit + 1` fetch).
///
/// The adapter wraps `SELECT`/`WITH` SQL once with `LIMIT`/`OFFSET` so later
/// pages do not rematerialize the full result set. Data-modifying CTEs and
/// `FOR UPDATE`/`FOR SHARE` are rejected with a literal/comment-aware scan.
/// Postgres pins one transaction for create → probe → stream → drop:
/// autocommit pages `BEGIN` + `CREATE TEMP TABLE … ON COMMIT DROP AS` (caller
/// SQL once), then `pg_column_size` and an ordered select from that table.
/// The adapter-private `ROW_NUMBER` column reuses the temp-table UUID as a
/// suffix so it cannot collide with a caller alias such as `_bookclerk_page_ord`.
/// Guest-txn pages reuse the already-pinned `DatabaseTransaction`.
/// `SET TRANSACTION READ ONLY` cannot wrap this path: PostgreSQL rejects
/// `CREATE TABLE` in a read-only transaction. SQLite/D1 issue one
/// `query_all_raw`. Encoding stops at [`MAX_SCALAR_BYTES`]. Cursors are parsed
/// as a bounded `u64` so `offset + page` cannot overflow.
///
/// Huge *server-side* expressions can still stress the engine during
/// materialize; the protocol bound is the decode/scalar cap.
///
/// # Errors
///
/// Returns an error string when not connected, the cursor is invalid, the
/// engine rejects the statement, a row exceeds the scalar budget, or the
/// driver returns more than `limit + 1` rows.
pub async fn guest_query_page(dto: GuestStatement, cursor: &str, limit: u32) -> Result<QueryPage> {
    if let Some(txn_id) = dto.txn_id.clone() {
        let tx = route(&txn_id).await?;
        let (reply, rx) = oneshot::channel();
        tx.send(TxnOp::QueryPage {
            txn_id,
            dto,
            cursor: cursor.to_string(),
            limit,
            reply,
        })
        .await
        .map_err(|_| WORKER_CLOSED.to_string())?;
        return rx.await.map_err(|_| WORKER_CLOSED.to_string())?;
    }
    let _permit = library_permit_str(None).await?;
    let conn = connection().await?;
    query_page_on(
        &conn,
        dto,
        cursor,
        limit,
        PostgresPageIsolation::BeginPinned,
    )
    .await
}

/// Runs a mutating SQL statement through the guest database bridge.
///
/// # Arguments
///
/// * `dto` - RPC statement DTO from the host bridge.
///
/// # Returns
///
/// Last-insert id and rows-affected in a `GuestExecResult`.
///
/// # Errors
///
/// Returns an error string when not connected or the engine rejects the statement.
pub async fn guest_execute(dto: GuestStatement) -> Result<GuestExecResult> {
    if let Some(txn_id) = dto.txn_id.clone() {
        let tx = route(&txn_id).await?;
        let (reply, rx) = oneshot::channel();
        tx.send(TxnOp::Execute { txn_id, dto, reply })
            .await
            .map_err(|_| WORKER_CLOSED.to_string())?;
        return rx.await.map_err(|_| WORKER_CLOSED.to_string())?;
    }
    let _permit = library_permit_str(None).await?;
    let conn = connection().await?;
    execute_on(&conn, dto).await
}

/// Sends commit or rollback to the worker and drops the route on success.
async fn finish_txn(txn_id: String, commit: bool) -> Result<()> {
    let tx = route(&txn_id).await?;
    if commit && bookclerk_db_exec::consume_commit_injection() {
        let (reply, rx) = oneshot::channel();
        tx.send(TxnOp::Rollback {
            txn_id: txn_id.clone(),
            reply,
        })
        .await
        .map_err(|_| WORKER_CLOSED.to_string())?;
        let _ = rx.await;
        SESSION.lock().await.routes.remove(&txn_id);
        return Err("database commit failed: injected commit failure".into());
    }
    let (reply, rx) = oneshot::channel();
    let op = if commit {
        TxnOp::Commit {
            txn_id: txn_id.clone(),
            reply,
        }
    } else {
        TxnOp::Rollback {
            txn_id: txn_id.clone(),
            reply,
        }
    };
    tx.send(op).await.map_err(|_| WORKER_CLOSED.to_string())?;
    rx.await.map_err(|_| WORKER_CLOSED.to_string())??;
    SESSION.lock().await.routes.remove(&txn_id);
    Ok(())
}

/// Ends a read view's transaction. A view that already expired (its worker
/// gone) is released without error.
///
/// # Errors
///
/// The engine's error when a live view cannot roll back.
pub(crate) async fn guest_release_view(txn_id: String) -> Result<()> {
    guest_rollback_txn(txn_id).await.map(|_| ())
}

/// Rolls a worker's transaction back and says whether this call's rollback
/// is the one that ended it.
///
/// # Returns
///
/// `true` when the worker ran this rollback and the engine confirmed it;
/// `false` when the worker was already gone (its lifetime ended it, or it
/// was lost) before or while the rollback was queued, so whatever ended the
/// transaction was not confirmed to this caller.
///
/// # Errors
///
/// The engine's error when a live transaction cannot roll back.
pub(crate) async fn guest_rollback_txn(txn_id: String) -> Result<bool> {
    // One lookup, inside the rollback: a worker that ends at any point
    // before it (route already retired) or during it (worker gone) has
    // already released the transaction.
    match finish_txn(txn_id.clone(), false).await {
        Ok(()) => Ok(true),
        Err(err) if err == WORKER_CLOSED || err == unknown_txn(&txn_id) => {
            SESSION.lock().await.routes.remove(&txn_id);
            Ok(false)
        }
        Err(err) => Err(err),
    }
}

/// The error a call gets when the transaction's worker has ended.
const WORKER_CLOSED: &str = "transaction worker closed";

/// Whether `err` says the transaction worker stopped while the call was
/// queued or running (it expired, or was lost).
pub(crate) fn is_worker_closed(err: &PluginError) -> bool {
    err.message == WORKER_CLOSED
}

/// Looks up the worker channel for a live txn id.
async fn route(txn_id: &str) -> Result<mpsc::Sender<TxnOp>> {
    SESSION
        .lock()
        .await
        .routes
        .get(txn_id)
        .cloned()
        .ok_or_else(|| unknown_txn(txn_id))
}

/// The error a call on a transaction id with no live worker route gets.
fn unknown_txn(txn_id: &str) -> String {
    format!("unknown txn {txn_id}")
}

/// The shared library connection [`set_connection`] installed, for adapter
/// work outside the typed execute path (a staged restore's swap).
///
/// # Errors
///
/// Returns an error string when no connection is open.
pub async fn guest_connection() -> Result<DatabaseConnection> {
    connection().await
}

/// Clones the opened connection, or errors if [`set_connection`] was never called.
async fn connection() -> Result<DatabaseConnection> {
    SESSION
        .lock()
        .await
        .conn
        .clone()
        .ok_or_else(|| "database not connected — open a session first".into())
}

/// Owns one SeaORM transaction and serializes nested ops until the root ends.
async fn txn_worker(
    conn: DatabaseConnection,
    _hold: WorkerHold,
    (route_tx, mut ops): (mpsc::Sender<TxnOp>, mpsc::Receiver<TxnOp>),
    mut ready: oneshot::Sender<Result<String>>,
    mode: TxnMode,
    expires: Option<tokio::time::Instant>,
) {
    // The lifetime ends at an instant fixed by the caller, not after a
    // duration counted from `BEGIN` or from when this worker first ran: a
    // begin that waits (for SQLite's writer, say) or a worker started late
    // spends the lifetime rather than extending it past the deadline the
    // caller was granted.
    let started = tokio::time::Instant::now();
    let started_unix_ms = now_unix_ms();
    // A caller that stops waiting for the view (its open timed out) is
    // noticed during the begin too, so an abandoned open never holds a read
    // connection or starts a snapshot nobody will use.
    let begun = tokio::select! {
        begun = begin_with_isolation(&conn, mode) => begun,
        () = ready.closed() => return,
    };
    let txn = match begun {
        Ok(txn) => txn,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let root_id = uuid::Uuid::new_v4().to_string();
    let mut stack = vec![(root_id.clone(), txn)];
    // Publish the route before answering, then hold no sender of its own:
    // the route is the only one, so retiring it still ends the worker.
    SESSION
        .lock()
        .await
        .routes
        .insert(root_id.clone(), route_tx);
    if ready.send(Ok(root_id.clone())).is_err() {
        // The opener stopped waiting: nobody holds the id, so retire the
        // route and end the transaction now.
        SESSION.lock().await.routes.remove(&root_id);
        let _ = rollback_stack(&mut stack).await;
        return;
    }
    // A snapshot view lives no longer than `VIEW_MAX_LIFETIME`: an open read
    // transaction pins a connection, and on SQLite it also keeps WAL
    // checkpoints from reaching past its snapshot.
    // The same end as a request deadline, so the engine stops a statement
    // still running at expiry (dropping the future alone does not stop
    // SQLite work on a blocking thread, nor a PostgreSQL statement on the
    // server).
    let view_end_unix_ms = expires.map(|at| {
        let left = at.saturating_duration_since(started);
        started_unix_ms.saturating_add(u64::try_from(left.as_millis()).unwrap_or(u64::MAX))
    });
    let expired = || expires.is_some_and(|at| tokio::time::Instant::now() >= at);
    // The lifetime bounds the operations as well as the waits between them:
    // a capture runs without a request deadline, and a query still running
    // at expiry is dropped and its transaction abandoned.
    loop {
        let Some(next) = until(expires, ops.recv()).await else {
            break;
        };
        let Some(op) = next else {
            // Every sender is gone: the route was retired.
            let _ = rollback_stack(&mut stack).await;
            return;
        };
        // An operation queued before expiry but received after it never
        // starts.
        if expired() {
            break;
        }
        // Ending the transaction is never cut short: expiry would roll it
        // back anyway, and dropping a rollback midway would pop the
        // transaction off the stack and free the lane before the connection
        // is idle.
        let ends_txn = matches!(
            op,
            TxnOp::Commit { .. } | TxnOp::Rollback { .. } | TxnOp::CommitHandle { .. }
        );
        let deadline = if ends_txn { None } else { expires };
        match until(deadline, run_txn_op(&mut stack, op, view_end_unix_ms)).await {
            Some(Flow::Continue) => {}
            Some(Flow::Finished) => return,
            None => break,
        }
    }
    // Expired: retire the route so later calls find no worker, then end the
    // transaction within a bounded wait. The id is remembered as expired in
    // the same step, so no call can see it gone without seeing why.
    {
        let mut session = SESSION.lock().await;
        session.routes.remove(&root_id);
        let now = tokio::time::Instant::now();
        session
            .expired
            .retain(|_, at| now.saturating_duration_since(*at) < EXPIRED_TXN_TOMBSTONE);
        session.expired.insert(root_id, now);
    }
    abandon_stack(&mut stack).await;
}

/// Begins a transaction on `conn` and applies `isolation` to it.
///
/// # Errors
///
/// The engine's error when the transaction cannot begin or take the
/// isolation.
async fn begin_with_isolation(
    conn: &DatabaseConnection,
    mode: TxnMode,
) -> Result<DatabaseTransaction> {
    let txn = conn.begin().await.map_err(|err| err.to_string())?;
    let applied = match mode {
        TxnMode::Req(isolation) => bookclerk_db_exec::apply_begin_isolation(&txn, isolation).await,
        TxnMode::Serializable => bookclerk_db_exec::apply_serializable(&txn).await,
    };
    if let Err(err) = applied {
        let _ = txn.rollback().await;
        return Err(err.to_string());
    }
    if bookclerk_db_exec::is_txn_broken() {
        let fault =
            bookclerk_db_exec::take_txn_fault().unwrap_or_else(|| "database begin failed".into());
        let _ = txn.rollback().await;
        return Err(fault);
    }
    Ok(txn)
}

/// On a PostgreSQL view, tells the server to cancel any statement still
/// running at the view's end, so an expired view's connection frees up
/// instead of finishing the read for nobody.
///
/// # Errors
///
/// The engine's error when the setting is refused.
async fn bound_view_statements(
    txn: &DatabaseTransaction,
    view_end_unix_ms: Option<u64>,
) -> std::result::Result<(), sea_orm::DbErr> {
    let backend = ConnectionTrait::get_database_backend(txn);
    let Some(end) = view_end_unix_ms.filter(|_| backend == DbBackend::Postgres) else {
        return Ok(());
    };
    let ms = end.saturating_sub(now_unix_ms()).max(1);
    txn.execute_raw(sea_orm::Statement::from_string(
        backend,
        format!("SET LOCAL statement_timeout = '{ms}ms'"),
    ))
    .await
    .map(|_| ())
}

/// Whether a transaction worker keeps serving after an operation.
enum Flow {
    /// The root transaction is still open.
    Continue,
    /// The root transaction committed or rolled back.
    Finished,
}

/// Awaits `work`, or gives up at `expires` when one is set.
///
/// # Returns
///
/// `None` when `expires` passed first (`work` is dropped).
async fn until<T>(
    expires: Option<tokio::time::Instant>,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    match expires {
        Some(at) => tokio::time::timeout_at(at, work).await.ok(),
        None => Some(work.await),
    }
}

/// How long an expired view's rollback may take before its transaction is
/// dropped instead (the driver then rolls back or closes the connection).
const ABANDON_ROLLBACK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Rolls back an expired view's stack.
///
/// On PostgreSQL the rollback is awaited in full, so the view's lane frees
/// only once its connection is usable again: the rollback queues behind any
/// statement still running, and every statement of a view runs under a
/// `statement_timeout` set before each operation from the view's end (see
/// [`bound_view_statements`]), so the server ends it. Elsewhere the rollback
/// gets [`ABANDON_ROLLBACK_WAIT`], then the stack is dropped.
async fn abandon_stack(stack: &mut Vec<(String, DatabaseTransaction)>) {
    let on_postgres = stack
        .first()
        .is_some_and(|(_, txn)| ConnectionTrait::get_database_backend(txn) == DbBackend::Postgres);
    if on_postgres {
        let _ = rollback_stack(stack).await;
        return;
    }
    if tokio::time::timeout(ABANDON_ROLLBACK_WAIT, rollback_stack(stack))
        .await
        .is_err()
    {
        stack.clear();
    }
}

/// Runs one operation of a transaction worker on its stack.
///
/// `view_end_unix_ms` caps the deadline of each atomic batch (a view's end).
async fn run_txn_op(
    stack: &mut Vec<(String, DatabaseTransaction)>,
    op: TxnOp,
    view_end_unix_ms: Option<u64>,
) -> Flow {
    // Every operation on a PostgreSQL view, an identity export as much as a
    // batch, runs under a server-side timeout that ends at the view's end.
    // A failure here leaves the transaction broken, so the operation itself
    // reports it.
    // A commit or rollback is never bounded: it ends the transaction
    // anyway, and cutting it short would turn a sent commit into a guess.
    let ends_txn = matches!(
        op,
        TxnOp::Commit { .. } | TxnOp::Rollback { .. } | TxnOp::CommitHandle { .. }
    );
    if let (Some((_, top)), false) = (stack.last(), ends_txn) {
        let _ = bound_view_statements(top, view_end_unix_ms).await;
    }
    match op {
        TxnOp::Query { txn_id, dto, reply } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => query_on(txn, dto).await,
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::QueryPage {
            txn_id,
            dto,
            cursor,
            limit,
            reply,
        } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => {
                    query_page_on(txn, dto, &cursor, limit, PostgresPageIsolation::Pinned).await
                }
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::Execute { txn_id, dto, reply } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => execute_on(txn, dto).await,
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::BeginNested {
            parent_txn_id,
            reply,
        } => {
            let result = begin_nested(stack, &parent_txn_id).await;
            let _ = reply.send(result);
        }
        TxnOp::Commit { txn_id, reply } => {
            let result = pop_finish(stack, &txn_id, true).await;
            let empty = stack.is_empty();
            let _ = reply.send(result);
            if empty {
                return Flow::Finished;
            }
        }
        TxnOp::Rollback { txn_id, reply } => {
            let result = pop_finish(stack, &txn_id, false).await;
            let empty = stack.is_empty();
            let _ = reply.send(result);
            if empty {
                return Flow::Finished;
            }
        }
        TxnOp::ExecuteAtomic {
            txn_id,
            envelope,
            reply,
        } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => {
                    let caps = match ConnectionTrait::get_database_backend(txn) {
                        DbBackend::Postgres => DbCapabilities::advertised_postgres(),
                        DbBackend::Sqlite => DbCapabilities::advertised_sqlite(),
                        other => {
                            panic!("BookclerkSQL does not support SeaORM backend {other:?}")
                        }
                    };
                    let timing_source = match ConnectionTrait::get_database_backend(txn) {
                        DbBackend::Postgres => "postgres_txn",
                        DbBackend::Sqlite => "sqlite_txn",
                        other => {
                            panic!("BookclerkSQL does not support SeaORM backend {other:?}")
                        }
                    };
                    let deadline = earliest_deadline(
                        (envelope.request.deadline_unix_ms > 0)
                            .then_some(envelope.request.deadline_unix_ms),
                        view_end_unix_ms,
                    );
                    bookclerk_db_exec::execute_typed_on_txn_envelope(
                        bookclerk_db_exec::PhysicalEngine::from_adapter_backend(
                            ConnectionTrait::get_database_backend(txn),
                        ),
                        txn,
                        &envelope,
                        timing_source,
                        bookclerk_db_exec::ExecCaps::from_capabilities(&caps),
                        if view_end_unix_ms.is_some() {
                            library_typed_session(deadline).bounding_each_statement()
                        } else {
                            library_typed_session(deadline)
                        },
                    )
                    .await
                    .map_err(|e| plugin_error_from_db_err(&e))
                }
                Err(err) => Err(bookclerk_plugin_abi::PluginError::internal(err)),
            };
            let _ = reply.send(result);
        }
        TxnOp::ExportIdentity { txn_id, reply } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => bookclerk_db_exec::export_identity(txn)
                    .await
                    .map_err(|e| e.to_string()),
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::ImportIdentity {
            txn_id,
            rows,
            reply,
        } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => bookclerk_db_exec::import_identity(txn, &rows)
                    .await
                    .map_err(|e| e.to_string()),
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::ListUserRelations { txn_id, reply } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => bookclerk_db_exec::list_user_relations(txn)
                    .await
                    .map_err(|e| e.to_string()),
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::PrepareUnitRestore { txn_id, reply } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => bookclerk_db_exec::prepare_unit_restore(txn)
                    .await
                    .map_err(|e| e.to_string()),
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::DropUserRelations {
            txn_id,
            names,
            reply,
        } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => bookclerk_db_exec::drop_user_relations(txn, &names)
                    .await
                    .map_err(|e| e.to_string()),
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::AssertRestoreConstraints { txn_id, reply } => {
            let result = match stack_txn(stack, &txn_id) {
                Ok(txn) => bookclerk_db_exec::assert_restore_constraints(txn)
                    .await
                    .map_err(|e| e.to_string()),
                Err(err) => Err(err),
            };
            let _ = reply.send(result);
        }
        TxnOp::CommitHandle {
            txn_id,
            sent,
            reply,
        } => {
            let result = commit_handle_root(stack, &txn_id, &sent).await;
            let empty = stack.is_empty();
            let _ = reply.send(result);
            if empty {
                return Flow::Finished;
            }
        }
    }
    Flow::Continue
}

/// Commits the root transaction of a v2 transaction handle and classifies
/// the outcome.
///
/// # Errors
///
/// - `transaction_aborted` for a confirmed, retryable rollback
///   (serialization failure or deadlock reported at commit, a busy SQLite
///   writer whose commit never took effect);
/// - `conflict` for a constraint checked at commit (a confirmed rollback);
/// - `internal` for a transaction already broken before commit (a confirmed
///   rollback, the commit is never sent);
/// - `outcome_unknown` for any other failure once the commit was sent.
async fn commit_handle_root(
    stack: &mut Vec<(String, DatabaseTransaction)>,
    txn_id: &str,
    sent: &std::sync::atomic::AtomicBool,
) -> std::result::Result<(), PluginError> {
    match stack.as_slice() {
        [(id, _)] if id == txn_id => {}
        _ => {
            return Err(PluginError::invalid_params(format!(
                "transaction {txn_id} is not this worker's only open transaction"
            )))
        }
    }
    let Some((_, txn)) = stack.pop() else {
        return Err(PluginError::internal("transaction stack emptied"));
    };
    if bookclerk_db_exec::is_txn_broken() {
        let fault = bookclerk_db_exec::take_txn_fault()
            .unwrap_or_else(|| "database transaction is broken".into());
        let _ = txn.rollback().await;
        return Err(PluginError::internal(fault));
    }
    if take_commit_unknown_injection() {
        // Test hook: the commit really happens, then its reply is "lost".
        sent.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = txn.commit().await;
        return Err(PluginError::outcome_unknown(
            "injected lost commit reply (the transaction committed)",
        ));
    }
    sent.store(true, std::sync::atomic::Ordering::SeqCst);
    match txn.commit().await {
        Ok(()) => match bookclerk_db_exec::take_txn_fault() {
            None => Ok(()),
            // A busy SQLite commit the proxy then rolled back: confirmed,
            // and a fresh attempt can clear it.
            Some(fault)
                if bookclerk_db_exec::commit_rolled_back_code(&fault)
                    .is_some_and(bookclerk_db_exec::is_retryable_abort_code) =>
            {
                Err(PluginError::transaction_aborted(format!(
                    "the database rolled the transaction back at commit: {fault}"
                )))
            }
            // Any other fault the SQLite proxy recorded during the commit
            // itself: the engine's answer is unclear, so the outcome is too.
            Some(fault) => Err(PluginError::outcome_unknown(format!(
                "the commit reported a fault ({fault}); the transaction may or may not have \
                 committed"
            ))),
        },
        Err(err) => Err(classify_commit_error(&err)),
    }
}

/// Maps a failed `COMMIT` onto the handle outcome (see
/// [`commit_handle_root`]): only an engine answer that proves the commit did
/// not take effect is an abort; everything else is unknown.
fn classify_commit_error(err: &sea_orm::DbErr) -> PluginError {
    let typed = plugin_error_from_db_err(err);
    match crate::unit_handles::engine_code(&typed).as_deref() {
        Some(code) if bookclerk_db_exec::is_retryable_abort_code(code) => {
            PluginError::transaction_aborted(format!(
                "the database rolled the transaction back at commit: {err}"
            ))
        }
        Some(code) if code.starts_with("23") || code.starts_with("SQLITE_CONSTRAINT") => {
            let mut out = PluginError::conflict(format!(
                "a constraint failed at commit and the transaction rolled back: {err}"
            ));
            out.details = typed.details;
            out
        }
        _ => PluginError::outcome_unknown(format!(
            "commit was sent and failed without confirming a rollback ({err}); the \
             transaction may or may not have committed"
        )),
    }
}

/// Lost-commit-reply injections armed by tests (see
/// [`inject_commit_outcome_unknown`]).
static COMMIT_UNKNOWN_INJECTIONS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// Arms the next `count` transaction-handle commits to commit for real and
/// then answer `outcome_unknown`, as if the reply were lost. Test support
/// for receipt reconciliation; never armed in production.
pub fn inject_commit_outcome_unknown(count: u32) {
    COMMIT_UNKNOWN_INJECTIONS.fetch_add(count, std::sync::atomic::Ordering::SeqCst);
}

/// Takes one armed lost-commit-reply injection.
fn take_commit_unknown_injection() -> bool {
    // `try_update` is 1.95+ and does not compile on the 1.94 MSRV;
    // `fetch_update` is deprecated, so the allow keeps `-D warnings` green.
    // Switch to `try_update` when MSRV reaches 1.95.
    #[allow(deprecated)]
    let taken = COMMIT_UNKNOWN_INJECTIONS.fetch_update(
        std::sync::atomic::Ordering::SeqCst,
        std::sync::atomic::Ordering::SeqCst,
        |n| n.checked_sub(1),
    );
    taken.is_ok()
}

/// Begins a v2 snapshot or transaction handle's worker.
///
/// The `lifetime` starts now: the waits for a budget slot (done by the
/// caller), a connection permit and the engine's `BEGIN` all count against
/// it, and the worker ends the transaction itself when it passes.
///
/// # Arguments
///
/// * `conn` - The binding's connection, or `None` for the shared library.
/// * `lanes` - The binding's lanes (`None` for the library or a binding
///   without lanes).
/// * `mode` - [`TxnMode::Serializable`] for a transaction,
///   `Req(ConsistentSnapshot)` for a snapshot.
/// * `deadline` - When the handle's lifetime ends.
/// * `budget` - The budget slots the worker holds for the handle's life.
///
/// # Errors
///
/// `deadline_exceeded` when no permit or `BEGIN` completes before the
/// lifetime ends, `unavailable` when a snapshot finds no read connection,
/// and the engine's error when the begin fails.
pub(crate) async fn guest_begin_handle(
    conn: Option<DatabaseConnection>,
    lanes: Option<&ConnectionLanes>,
    mode: TxnMode,
    deadline: tokio::time::Instant,
    budget: HandleBudget,
) -> std::result::Result<String, PluginError> {
    if bookclerk_db_exec::consume_begin_injection() {
        return Err(PluginError::internal(
            "database begin failed: injected begin failure",
        ));
    }
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    let end_unix_ms = now_unix_ms().saturating_add(u64::try_from(left.as_millis()).unwrap_or(0));
    let snapshot = mode == TxnMode::Req(IsolationReq::ConsistentSnapshot);
    let (conn, permit) = match conn {
        None => {
            let permit = if snapshot {
                library_view_permit(left).await?
            } else {
                library_permit(Some(end_unix_ms)).await?
            };
            (
                connection().await.map_err(PluginError::internal)?,
                TxnPermit::Library(permit),
            )
        }
        Some(conn) => {
            let permit = match lanes {
                Some(lanes) => TxnPermit::Lane(lanes.enter(end_unix_ms).await?),
                None => TxnPermit::Own,
            };
            (conn, permit)
        }
    };
    let begin = spawn_txn_worker_with(
        conn,
        WorkerHold {
            permit,
            budget: Some(budget),
        },
        mode,
        Some(deadline),
    );
    match tokio::time::timeout_at(deadline, begin).await {
        Ok(begun) => {
            begun.map_err(bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine)
        }
        Err(_) => Err(queued_past_deadline()),
    }
}

/// Commits a v2 transaction handle's root transaction.
///
/// # Errors
///
/// What [`commit_handle_root`] answers, plus `deadline_exceeded` when the
/// handle's lifetime passed before the commit reached the worker (the worker
/// rolled back without sending it), and `outcome_unknown` when the worker
/// ended after sending the commit without replying.
pub(crate) async fn guest_commit_handle(txn_id: &str) -> std::result::Result<(), PluginError> {
    let expired = || {
        PluginError::deadline_exceeded(
            "the transaction's lifetime passed before commit was sent; it did not commit and is \
             being rolled back",
        )
    };
    let Ok(tx) = route(txn_id).await else {
        return Err(expired());
    };
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (reply, rx) = oneshot::channel();
    let op = TxnOp::CommitHandle {
        txn_id: txn_id.to_string(),
        sent: Arc::clone(&sent),
        reply,
    };
    if tx.send(op).await.is_err() {
        return Err(expired());
    }
    let outcome = match rx.await {
        Ok(outcome) => outcome,
        Err(_) if sent.load(std::sync::atomic::Ordering::SeqCst) => {
            Err(PluginError::outcome_unknown(
                "the transaction worker ended after sending commit without a reply",
            ))
        }
        Err(_) => Err(expired()),
    };
    SESSION.lock().await.routes.remove(txn_id);
    outcome
}

/// Whether the transaction worker behind `txn_id` is still running.
pub(crate) async fn txn_is_live(txn_id: &str) -> bool {
    SESSION.lock().await.routes.contains_key(txn_id)
}

/// Whether `txn_id`'s worker ended because its lifetime passed (within the
/// last [`EXPIRED_TXN_TOMBSTONE`]), as opposed to being lost.
pub(crate) async fn txn_expired(txn_id: &str) -> bool {
    SESSION.lock().await.expired.contains_key(txn_id)
}

/// Whether `err` says a call found no live worker for its transaction: the
/// worker stopped while the call was queued or running, or its route was
/// already retired when the call looked it up.
pub(crate) fn is_txn_gone(err: &PluginError) -> bool {
    is_worker_closed(err) || err.message.starts_with("unknown txn ")
}

/// Returns the savepoint matching `txn_id`, or errors if it is unknown.
fn stack_txn<'a>(
    stack: &'a [(String, DatabaseTransaction)],
    txn_id: &str,
) -> Result<&'a DatabaseTransaction> {
    stack
        .iter()
        .find(|(id, _)| id == txn_id)
        .map(|(_, txn)| txn)
        .ok_or_else(|| format!("unknown txn {txn_id}"))
}

/// Begins a nested savepoint only when `parent_txn_id` is the innermost txn.
async fn begin_nested(
    stack: &mut Vec<(String, DatabaseTransaction)>,
    parent_txn_id: &str,
) -> Result<String> {
    let (pid, parent) = stack
        .pop()
        .ok_or_else(|| format!("unknown parent txn {parent_txn_id}"))?;
    if pid != parent_txn_id {
        let err = format!("parent txn {parent_txn_id} is not innermost (innermost is {pid})");
        stack.push((pid, parent));
        return Err(err);
    }
    let nested = match parent.begin().await {
        Ok(nested) => nested,
        Err(err) => {
            stack.push((pid, parent));
            return Err(err.to_string());
        }
    };
    if bookclerk_db_exec::is_txn_broken() {
        let fault =
            bookclerk_db_exec::take_txn_fault().unwrap_or_else(|| "database begin failed".into());
        let _ = nested.rollback().await;
        stack.push((pid, parent));
        return Err(fault);
    }
    let id = uuid::Uuid::new_v4().to_string();
    stack.push((pid, parent));
    stack.push((id.clone(), nested));
    Ok(id)
}

/// Commits or rolls back the innermost txn; rejects out-of-order ids.
async fn pop_finish(
    stack: &mut Vec<(String, DatabaseTransaction)>,
    txn_id: &str,
    commit: bool,
) -> Result<()> {
    match stack.last() {
        Some((id, _)) if id == txn_id => {}
        Some((id, _)) => {
            return Err(format!("txn {txn_id} is not innermost (innermost is {id})"));
        }
        None => return Err(format!("unknown txn {txn_id}")),
    }
    let Some((_, txn)) = stack.pop() else {
        return Err(format!("unknown txn {txn_id}"));
    };
    if commit {
        if bookclerk_db_exec::is_txn_broken() {
            let fault = bookclerk_db_exec::take_txn_fault()
                .unwrap_or_else(|| "database transaction is broken".into());
            let _ = txn.rollback().await;
            return Err(fault);
        }
        txn.commit()
            .await
            .map_err(|e| format!("database commit failed: {e}"))?;
        if let Some(fault) = bookclerk_db_exec::take_txn_fault() {
            return Err(fault);
        }
        Ok(())
    } else {
        #[cfg(test)]
        pause_rollback_for_test(txn_id).await;
        txn.rollback().await.map_err(|e| e.to_string())?;
        // A proxy whose `ROLLBACK` failed cannot fail the call itself, so it
        // records the failure for this task: the rollback did not happen.
        match bookclerk_db_exec::take_rollback_failure() {
            Some(fault) => Err(fault),
            None => Ok(()),
        }
    }
}

/// A test's hold on one transaction's rollback: the rollback reports that
/// it has reached the hold, then waits until the test lets it go.
#[cfg(test)]
struct RollbackHold {
    /// Fired once the rollback reaches the hold.
    entered: tokio::sync::oneshot::Sender<()>,
    /// Resolves (or is dropped) when the test lets the rollback go on.
    release: tokio::sync::oneshot::Receiver<()>,
}

/// Transactions whose rollback a test holds back, so a rollback can be made
/// to cross a view's expiry.
#[cfg(test)]
static PAUSED_ROLLBACKS: LazyLock<std::sync::Mutex<HashMap<String, RollbackHold>>> =
    LazyLock::new(Default::default);

/// Waits at the hold a test set for `txn_id`'s rollback, if any.
#[cfg(test)]
async fn pause_rollback_for_test(txn_id: &str) {
    let hold = PAUSED_ROLLBACKS
        .lock()
        .ok()
        .and_then(|mut paused| paused.remove(txn_id));
    if let Some(hold) = hold {
        let _ = hold.entered.send(());
        let _ = hold.release.await;
    }
}

/// Rolls back every remaining savepoint when the worker channel closes.
async fn rollback_stack(stack: &mut Vec<(String, DatabaseTransaction)>) -> Result<()> {
    while let Some((_, txn)) = stack.pop() {
        txn.rollback().await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Rebuilds a SeaORM statement after adapter-side canonical SQL lowering.
fn statement_lowered(stmt: GuestStatement, backend: DbBackend) -> sea_orm::Statement {
    guest_statement_to_seaorm(stmt, backend)
}

/// Executes a read-only statement and projects rows into [`GuestQueryResult`].
async fn query_on<C: ConnectionTrait>(conn: &C, dto: GuestStatement) -> Result<GuestQueryResult> {
    let backend = conn.get_database_backend();
    let stmt = statement_lowered(dto, backend);
    let rows = conn.query_all_raw(stmt).await.map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(row_to_guest_row(&row));
    }
    Ok(GuestQueryResult { rows: out })
}

/// Page size for a guest query; `limit == 0` means [`MAX_LIST_PAGE`].
fn query_page_size(limit: u32) -> usize {
    if limit == 0 {
        MAX_LIST_PAGE as usize
    } else {
        (limit as usize).min(MAX_LIST_PAGE as usize).max(1)
    }
}

/// Wraps a `SELECT`/`WITH` statement so the engine returns at most `fetch` rows.
fn wrap_select_for_page(sql: &str, fetch: usize, offset: usize) -> Result<String> {
    let sql = sql.trim().trim_end_matches(';').trim();
    if sql.is_empty() {
        return Err("empty query".into());
    }
    let is_select = sql
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("select"));
    let is_with = sql
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("with"));
    if !is_select && !is_with {
        return Err("paged queries require a SELECT or WITH statement".into());
    }
    require_read_only_page_sql(sql)?;
    Ok(format!(
        "SELECT * FROM ({sql}) AS _bookclerk_page LIMIT {fetch} OFFSET {offset}"
    ))
}

/// Rejects data-modifying CTEs and locking clauses so a paged query cannot mutate.
///
/// Literals, quoted identifiers, and comments are stripped first so
/// `SELECT 'DELETE'` is not treated as DML. Postgres cannot `SET TRANSACTION
/// READ ONLY` around `CREATE TEMP TABLE`, so this scan is the statement-shape
/// guard; side-effecting `SELECT` functions are not blocked by PostgreSQL.
fn require_read_only_page_sql(sql: &str) -> Result<()> {
    let upper = sql_code_without_literals_and_comments(sql).to_ascii_uppercase();
    for kw in ["INSERT", "UPDATE", "DELETE", "MERGE", "TRUNCATE"] {
        if sql_contains_keyword(&upper, kw) {
            return Err(format!("paged queries must be read-only; found {kw}"));
        }
    }
    if sql_contains_keyword(&upper, "FOR UPDATE") || sql_contains_keyword(&upper, "FOR SHARE") {
        return Err("paged queries must be read-only; found FOR UPDATE/SHARE".into());
    }
    Ok(())
}

/// SQL with string/identifier literals and comments replaced by spaces.
fn sql_code_without_literals_and_comments(sql: &str) -> String {
    let bytes = sql.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(b' ');
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = i.saturating_add(2).min(bytes.len());
            out.push(b' ');
            continue;
        }
        if bytes[i] == b'$' {
            if let Some((body_at, tag)) = parse_dollar_quote_tag(bytes, i) {
                i = body_at;
                while i + tag.len() <= bytes.len() && &bytes[i..i + tag.len()] != tag.as_slice() {
                    i += 1;
                }
                i = i.saturating_add(tag.len()).min(bytes.len());
                out.push(b' ');
                continue;
            }
        }
        if bytes[i] == b'\'' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(b' ');
            continue;
        }
        if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(b' ');
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

/// `$tag$` opener at `start`, returning the index after the opener and the tag bytes.
fn parse_dollar_quote_tag(bytes: &[u8], start: usize) -> Option<(usize, Vec<u8>)> {
    let mut i = start + 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'$' {
        Some((i + 1, bytes[start..=i].to_vec()))
    } else {
        None
    }
}

/// True when `needle` appears in `haystack` as a SQL keyword (not `updated_at`).
fn sql_contains_keyword(haystack: &str, needle: &str) -> bool {
    let hay = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || hay.len() < needle.len() {
        return false;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i..].starts_with(needle) {
            let before_ok = i == 0 || !sql_ident_byte(hay[i - 1]);
            let after = i + needle.len();
            let after_ok = after == hay.len() || !sql_ident_byte(hay[after]);
            if before_ok && after_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Bytes that continue a SQL identifier (`updated_at` must not match `UPDATE`).
fn sql_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Maximum numeric query cursor accepted by [`guest_query_page`].
///
/// Keeps `OFFSET` in a domain that cannot overflow `usize` when adding a page.
const MAX_QUERY_CURSOR: u64 = 1_000_000_000;

/// Parses an opaque numeric cursor, rejecting empty-invalid and overflowing values.
fn parse_query_cursor(cursor: &str) -> Result<usize> {
    let trimmed = cursor.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let parsed = trimmed
        .parse::<u64>()
        .map_err(|_| format!("invalid query cursor `{cursor}`"))?;
    if parsed > MAX_QUERY_CURSOR {
        return Err(format!("invalid query cursor `{cursor}`"));
    }
    usize::try_from(parsed).map_err(|_| format!("invalid query cursor `{cursor}`"))
}

/// Accumulates one JSON-encoded row into a page, stopping at [`MAX_SCALAR_BYTES`].
fn push_bounded_row(rows: &mut Vec<GuestRow>, encoded: &mut usize, row: GuestRow) -> Result<()> {
    let piece = serde_json::to_string(&row).map_err(|e| e.to_string())?;
    let extra = piece.len() + usize::from(!rows.is_empty());
    if encoded.saturating_add(extra).saturating_add(1) > MAX_SCALAR_BYTES as usize {
        return Err(format!("JSON result would exceed {MAX_SCALAR_BYTES}"));
    }
    *encoded = encoded.saturating_add(extra);
    rows.push(row);
    Ok(())
}

/// Temp table + ordinal column sharing one UUID suffix (caller-safe names).
struct PostgresTempPage {
    /// `CREATE TEMP TABLE` name (`_bookclerk_page_{uuid}`).
    table: String,
    /// Adapter-private order column (`_bookclerk_page_ord_{uuid}`).
    ord_col: String,
}

/// Unique Postgres temp table that materializes one wrapped page (user SQL once).
fn postgres_temp_page() -> PostgresTempPage {
    let id = uuid::Uuid::new_v4().simple();
    PostgresTempPage {
        table: format!("_bookclerk_page_{id}"),
        ord_col: format!("_bookclerk_page_ord_{id}"),
    }
}

/// `CREATE TEMP TABLE … ON COMMIT DROP AS` so the caller's statement runs once.
fn postgres_create_temp_page_sql(table: &str, ord_col: &str, wrapped_page_sql: &str) -> String {
    format!(
        "CREATE TEMP TABLE {table} ON COMMIT DROP AS SELECT *, ROW_NUMBER() OVER () AS {ord_col} FROM ({wrapped_page_sql}) AS _bookclerk_src"
    )
}

/// Size probe over an already-materialized temp table (integers, not payloads).
fn postgres_temp_size_sql(table: &str) -> String {
    format!("SELECT COALESCE(MAX(pg_column_size({table}.*)), 0) FROM {table}")
}

/// Ordered data fetch from the materialized temp table.
fn postgres_temp_select_sql(table: &str, ord_col: &str) -> String {
    format!("SELECT * FROM {table} ORDER BY {ord_col}")
}

/// Drops the page temp table after size check + stream (or on error).
fn postgres_drop_temp_sql(table: &str) -> String {
    format!("DROP TABLE IF EXISTS {table}")
}

/// How Postgres page materialization pins a physical session.
enum PostgresPageIsolation {
    /// Autocommit: `BEGIN` (pinned connection) + temp table + `COMMIT`.
    BeginPinned,
    /// Guest txn worker already holds a `DatabaseTransaction` (same connection).
    Pinned,
}

/// Reads the integer from [`postgres_temp_size_sql`] (int or bigint).
fn postgres_probe_max_bytes(row: &sea_orm::QueryResult) -> Result<u64> {
    if let Ok(v) = row.try_get_by_index::<i64>(0) {
        return Ok(u64::try_from(v).unwrap_or(0));
    }
    if let Ok(v) = row.try_get_by_index::<i32>(0) {
        return Ok(u64::try_from(v).unwrap_or(0));
    }
    Err("postgres size probe did not return an integer".into())
}

/// Materializes the wrapped page once on a pinned Postgres session.
///
/// Autocommit pages open a pinned transaction so CREATE/probe/stream/drop
/// cannot hop between pool connections. Huge *server-side* expressions can
/// still stress the engine during `CREATE TEMP TABLE AS`; the client bound is
/// the protocol/decode cap.
async fn postgres_query_page_once<C>(
    conn: &C,
    dto: GuestStatement,
    fetch: usize,
    isolation: PostgresPageIsolation,
) -> Result<Vec<GuestRow>>
where
    C: ConnectionTrait + StreamTrait + TransactionTrait,
    <C as TransactionTrait>::Transaction: ConnectionTrait + StreamTrait + TransactionSession,
{
    match isolation {
        PostgresPageIsolation::BeginPinned => {
            let txn = conn.begin().await.map_err(|e| e.to_string())?;
            let fetched = postgres_run_temp_page(&txn, dto, fetch).await;
            match fetched {
                Ok(rows) => {
                    txn.commit().await.map_err(|e| e.to_string())?;
                    Ok(rows)
                }
                Err(err) => {
                    let _ = txn.rollback().await;
                    Err(err)
                }
            }
        }
        PostgresPageIsolation::Pinned => postgres_run_temp_page(conn, dto, fetch).await,
    }
}

/// CREATE TEMP → size probe → ordered stream → DROP on one connection.
async fn postgres_run_temp_page<C>(
    conn: &C,
    dto: GuestStatement,
    fetch: usize,
) -> Result<Vec<GuestRow>>
where
    C: ConnectionTrait + StreamTrait,
{
    let names = postgres_temp_page();
    let txn_id = dto.txn_id.clone();
    let mut create = dto;
    create.sql = postgres_create_temp_page_sql(&names.table, &names.ord_col, &create.sql);
    conn.execute_raw(statement_lowered(create, DbBackend::Postgres))
        .await
        .map_err(|e| e.to_string())?;

    let fetched = async {
        let probe = GuestStatement {
            sql: postgres_temp_size_sql(&names.table),
            values: Vec::new(),
            txn_id: txn_id.clone(),
        };
        if let Some(row) = conn
            .query_one_raw(statement_lowered(probe, DbBackend::Postgres))
            .await
            .map_err(|e| e.to_string())?
        {
            let max = postgres_probe_max_bytes(&row)?;
            if max > u64::from(MAX_SCALAR_BYTES) {
                return Err(format!(
                    "postgres row is {max} bytes; exceeds {MAX_SCALAR_BYTES}"
                ));
            }
        }
        let select = GuestStatement {
            sql: postgres_temp_select_sql(&names.table, &names.ord_col),
            values: Vec::new(),
            txn_id: txn_id.clone(),
        };
        let mut rows =
            stream_rows_bounded(conn, statement_lowered(select, DbBackend::Postgres), fetch)
                .await?;
        for row in &mut rows {
            row.values.remove(&names.ord_col);
        }
        Ok(rows)
    }
    .await;

    let drop = GuestStatement {
        sql: postgres_drop_temp_sql(&names.table),
        values: Vec::new(),
        txn_id,
    };
    let _ = conn
        .execute_raw(statement_lowered(drop, DbBackend::Postgres))
        .await;
    fetched
}

/// Streams at most `fetch` rows from a statement that already includes `LIMIT`.
async fn stream_rows_bounded<C: ConnectionTrait + StreamTrait>(
    conn: &C,
    stmt: sea_orm::Statement,
    fetch: usize,
) -> Result<Vec<GuestRow>> {
    let stream = conn.stream_raw(stmt).await.map_err(|e| e.to_string())?;
    futures::pin_mut!(stream);
    let mut rows = Vec::new();
    let mut encoded = 1usize;
    while let Some(row) = stream.try_next().await.map_err(|e| e.to_string())? {
        if rows.len() >= fetch {
            return Err(format!("database adapter fetched more than {fetch} rows"));
        }
        push_bounded_row(&mut rows, &mut encoded, row_to_guest_row(&row))?;
    }
    Ok(rows)
}

/// Fetches at most `fetch` rows from a statement that already includes `LIMIT`.
///
/// Proxy engines (SQLite/D1) materialize the wrapped page in one round-trip;
/// per-cell caps in those adapters reject oversized scalars while decoding.
async fn fetch_page_all_raw<C: ConnectionTrait>(
    conn: &C,
    stmt: sea_orm::Statement,
    fetch: usize,
) -> Result<Vec<GuestRow>> {
    let fetched = conn.query_all_raw(stmt).await.map_err(|e| e.to_string())?;
    if fetched.len() > fetch {
        return Err(format!(
            "database adapter fetched {} rows; budget is {fetch}",
            fetched.len()
        ));
    }
    let mut rows = Vec::new();
    let mut encoded = 1usize;
    for row in fetched {
        push_bounded_row(&mut rows, &mut encoded, row_to_guest_row(&row))?;
    }
    Ok(rows)
}

/// Fetches one bounded page, failing if the adapter materializes more than `limit + 1` rows.
async fn query_page_on<C>(
    conn: &C,
    dto: GuestStatement,
    cursor: &str,
    limit: u32,
    postgres_isolation: PostgresPageIsolation,
) -> Result<QueryPage>
where
    C: ConnectionTrait + StreamTrait + TransactionTrait,
    <C as TransactionTrait>::Transaction: ConnectionTrait + StreamTrait + TransactionSession,
{
    let offset = parse_query_cursor(cursor)?;
    let page = query_page_size(limit);
    let fetch = page.saturating_add(1);
    let backend = ConnectionTrait::get_database_backend(conn);
    let mut paged = dto;
    paged.sql = wrap_select_for_page(&paged.sql, fetch, offset)?;
    let rows = match backend {
        DbBackend::Postgres => {
            postgres_query_page_once(conn, paged, fetch, postgres_isolation).await?
        }
        DbBackend::Sqlite => {
            let stmt = statement_lowered(paged, backend);
            fetch_page_all_raw(conn, stmt, fetch).await?
        }
        other => {
            return Err(format!(
                "BookclerkSQL does not support SeaORM backend {other:?}"
            ));
        }
    };
    if rows.len() > fetch {
        return Err(format!(
            "database adapter fetched {} rows; budget is {fetch}",
            rows.len()
        ));
    }
    let has_more = rows.len() > page;
    let page_rows = if has_more {
        &rows[..page]
    } else {
        rows.as_slice()
    };
    let rows_json = serde_json::to_string(page_rows).map_err(|e| e.to_string())?;
    if rows_json.len() > MAX_SCALAR_BYTES as usize {
        return Err(format!(
            "JSON result {} bytes exceeds {MAX_SCALAR_BYTES}",
            rows_json.len()
        ));
    }
    let next_cursor = if has_more {
        Some(
            offset
                .checked_add(page)
                .ok_or_else(|| format!("invalid query cursor `{cursor}`"))?
                .to_string(),
        )
    } else {
        None
    };
    Ok(QueryPage {
        rows_json,
        next_cursor,
    })
}

/// Executes a mutating statement and returns last-insert id plus rows-affected.
async fn execute_on<C: ConnectionTrait>(conn: &C, dto: GuestStatement) -> Result<GuestExecResult> {
    let backend = conn.get_database_backend();
    let stmt = statement_lowered(dto, backend);
    let result = conn.execute_raw(stmt).await.map_err(|e| e.to_string())?;
    Ok(GuestExecResult {
        last_insert_id: result.last_insert_id(),
        rows_affected: result.rows_affected(),
    })
}

/// Projects one SeaORM query row into a `GuestRow` (integration tests).
#[must_use]
pub fn row_to_dto(row: &sea_orm::QueryResult) -> GuestRow {
    row_to_guest_row(row)
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::GuestStatement;
    use super::*;
    use bookclerk_plugin_abi::ExecuteRequest;
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use std::sync::LazyLock;
    use tokio::sync::Mutex;

    /// Serializes tests that mutate the process-wide SeaORM session.
    static SESSION_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    fn stamp_req(
        req: ExecuteRequest,
    ) -> std::result::Result<AdapterExecuteRequest, bookclerk_plugin_abi::PluginError> {
        stamp_req_env(
            req,
            &bookclerk_library_schema::migrations::host_sql_type_env(),
        )
    }

    fn stamp_req_env(
        req: ExecuteRequest,
        env: &bookclerk_plugin_abi::SqlTypeEnv,
    ) -> std::result::Result<AdapterExecuteRequest, bookclerk_plugin_abi::PluginError> {
        bookclerk_db_exec::stamp_adapter_execute(req, env)
            .map_err(|err| bookclerk_plugin_abi::PluginError::invalid_params(err.to_string()))
    }

    async fn execute_stamped(
        req: ExecuteRequest,
    ) -> std::result::Result<ExecuteReply, bookclerk_plugin_abi::PluginError> {
        guest_execute_request(stamp_req(req)?).await
    }

    fn stamp_txn_req(req: ExecuteRequest, extra_ddl: &str) -> AdapterExecuteRequest {
        let mut env = bookclerk_library_schema::migrations::host_sql_type_env();
        env.merge(&bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(
            extra_ddl,
        ));
        stamp_req_env(req, &env)
            .expect("stamp host proofs")
            .with_isolation(IsolationReq::NestedSavepoint)
    }

    fn stmt(sql: &str) -> GuestStatement {
        GuestStatement {
            sql: sql.into(),
            values: Vec::new(),
            txn_id: None,
        }
    }

    /// Binding CREATE must go through typed execute so catalog companions land.
    /// Untyped `guest_execute` creates a physical table the guest typechecker
    /// will not adopt (`unknown table`).
    async fn typed_create_table(sql: &str) {
        use bookclerk_plugin_abi::{
            DbPlanStatementKind, DbResultSelection, ExecuteRequest, TypedDbStatement,
        };
        execute_stamped(ExecuteRequest {
            operation_id: "create".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::Discard,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        })
        .await
        .unwrap_or_else(|err| panic!("typed CREATE TABLE failed: {err}\n{sql}"));
    }

    fn typed_exec(op: &str, sqls: &[&str]) -> ExecuteRequest {
        use bookclerk_plugin_abi::{DbPlanStatementKind, DbResultSelection, TypedDbStatement};
        ExecuteRequest {
            operation_id: op.into(),
            request_hash: String::new(),
            statements: sqls
                .iter()
                .map(|sql| TypedDbStatement {
                    sql: (*sql).into(),
                    parameters: vec![],
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: Vec::new(),
                })
                .collect(),
            deadline_unix_ms: 0,
        }
    }

    #[test]
    fn wrap_select_for_page_limits_and_offsets() {
        let sql = wrap_select_for_page("SELECT id FROM t", 11, 10).unwrap();
        assert!(sql.contains("LIMIT 11"));
        assert!(sql.contains("OFFSET 10"));
        assert!(sql.contains("SELECT id FROM t"));
        assert!(wrap_select_for_page("INSERT INTO t VALUES (1)", 2, 0).is_err());
        assert!(
            sql.matches("LIMIT ").count() == 1 && sql.matches("OFFSET ").count() == 1,
            "page wrap must be a single LIMIT+1 statement, got {sql}"
        );
        assert!(sql.contains("AS _bookclerk_page"));
        assert!(wrap_select_for_page(
            "WITH x AS (DELETE FROM t RETURNING id) SELECT * FROM x",
            2,
            0
        )
        .is_err());
        assert!(wrap_select_for_page("SELECT id FROM t FOR UPDATE", 2, 0).is_err());
        assert!(wrap_select_for_page("SELECT updated_at FROM t", 2, 0).is_ok());
        assert!(wrap_select_for_page("SELECT random() AS r", 2, 0).is_ok());
        assert!(wrap_select_for_page("SELECT 'DELETE' AS x", 2, 0).is_ok());
        assert!(wrap_select_for_page("SELECT /* DELETE */ 1 AS x", 2, 0).is_ok());
        assert!(wrap_select_for_page("SELECT 1 AS x -- DELETE\n", 2, 0).is_ok());
        assert!(wrap_select_for_page(r#"SELECT "delete" FROM t"#, 2, 0).is_ok());
        assert!(wrap_select_for_page("SELECT $$DELETE$$ AS x", 2, 0).is_ok());
    }

    #[test]
    fn postgres_temp_page_sql_runs_user_statement_once() {
        let wrapped = wrap_select_for_page("SELECT random() AS r, v FROM t", 11, 0).unwrap();
        let table = "_bookclerk_page_abc";
        let ord = "_bookclerk_page_ord_abc";
        let create = postgres_create_temp_page_sql(table, ord, &wrapped);
        let probe = postgres_temp_size_sql(table);
        let select = postgres_temp_select_sql(table, ord);
        assert!(create.starts_with(
            "CREATE TEMP TABLE _bookclerk_page_abc ON COMMIT DROP AS SELECT *, ROW_NUMBER() OVER () AS _bookclerk_page_ord_abc FROM ("
        ));
        assert!(
            !create.contains("AS _bookclerk_page_ord FROM"),
            "ordinal must not be the fixed caller-colliding name: {create}"
        );
        assert!(create.contains(&wrapped), "{create}");
        assert!(
            !probe.contains("SELECT random()"),
            "size probe must not replay caller SQL: {probe}"
        );
        assert!(
            !select.contains("SELECT random()"),
            "data fetch must not replay caller SQL: {select}"
        );
        assert_eq!(
            probe,
            "SELECT COALESCE(MAX(pg_column_size(_bookclerk_page_abc.*)), 0) FROM _bookclerk_page_abc"
        );
        assert_eq!(
            select,
            "SELECT * FROM _bookclerk_page_abc ORDER BY _bookclerk_page_ord_abc"
        );
        assert_eq!(
            postgres_drop_temp_sql(table),
            "DROP TABLE IF EXISTS _bookclerk_page_abc"
        );
    }

    #[test]
    fn postgres_temp_page_ordinal_reuses_table_uuid() {
        let page = postgres_temp_page();
        let suffix = page
            .table
            .strip_prefix("_bookclerk_page_")
            .expect("table name prefix");
        assert_eq!(page.ord_col, format!("_bookclerk_page_ord_{suffix}"));
        assert_ne!(page.ord_col, "_bookclerk_page_ord");
        let other = postgres_temp_page();
        assert_ne!(page.table, other.table);
        assert_ne!(page.ord_col, other.ord_col);
    }

    #[tokio::test]
    async fn query_page_fetches_at_most_limit_plus_one() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        guest_execute(stmt(
            "CREATE TABLE query_page_budget (id INTEGER PRIMARY KEY, v TEXT)",
        ))
        .await
        .unwrap();
        for i in 0..40 {
            guest_execute(stmt(&format!(
                "INSERT INTO query_page_budget (id, v) VALUES ({i}, 'x')"
            )))
            .await
            .unwrap();
        }
        let page = guest_query_page(stmt("SELECT id FROM query_page_budget ORDER BY id"), "", 5)
            .await
            .unwrap();
        let ids: Vec<serde_json::Value> = serde_json::from_str(&page.rows_json).unwrap();
        assert_eq!(ids.len(), 5);
        assert_eq!(page.next_cursor.as_deref(), Some("5"));

        let unpaged = guest_query(stmt("SELECT id FROM query_page_budget ORDER BY id"))
            .await
            .unwrap();
        assert_eq!(unpaged.rows.len(), 40);

        let wrapped =
            wrap_select_for_page("SELECT id FROM query_page_budget ORDER BY id", 6, 0).unwrap();
        let limited = guest_query(stmt(&wrapped)).await.unwrap();
        assert!(
            limited.rows.len() <= 6,
            "adapter fetched {} rows under LIMIT 6",
            limited.rows.len()
        );
    }

    #[tokio::test]
    async fn query_page_rejects_row_larger_than_scalar_cap() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        guest_execute(stmt(
            "CREATE TABLE query_page_huge (id INTEGER PRIMARY KEY, v TEXT)",
        ))
        .await
        .unwrap();
        let big = "x".repeat(MAX_SCALAR_BYTES as usize + 32);
        guest_execute(stmt(&format!(
            "INSERT INTO query_page_huge (id, v) VALUES (1, '{big}')"
        )))
        .await
        .unwrap();
        let err = guest_query_page(stmt("SELECT id, v FROM query_page_huge"), "", 5)
            .await
            .unwrap_err();
        // The cell cap sits below the scalar cap, so either refusal is right.
        assert!(
            err.contains(&MAX_SCALAR_BYTES.to_string())
                || err.contains("exceeds")
                || err.contains("maxCellBytes"),
            "expected a cell- or scalar-cap error while reading the oversized row, got {err}"
        );
    }

    #[tokio::test]
    async fn query_page_rejects_overflowing_cursors() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        guest_execute(stmt(
            "CREATE TABLE query_page_cursor (id INTEGER PRIMARY KEY)",
        ))
        .await
        .unwrap();
        for cursor in [
            usize::MAX.to_string(),
            (usize::MAX - 1).to_string(),
            u64::MAX.to_string(),
            "nope".to_string(),
        ] {
            let err = guest_query_page(stmt("SELECT id FROM query_page_cursor"), &cursor, 5)
                .await
                .unwrap_err();
            assert!(
                err.contains("invalid query cursor"),
                "cursor {cursor} should be invalid, got {err}"
            );
        }
        let page = guest_query_page(
            stmt("SELECT id FROM query_page_cursor"),
            &MAX_QUERY_CURSOR.to_string(),
            5,
        )
        .await
        .unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&page.rows_json).unwrap();
        assert!(rows.is_empty());
        assert!(page.next_cursor.is_none());
    }

    #[tokio::test]
    async fn query_page_rejects_data_modifying_cte_without_mutating() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        guest_execute(stmt("CREATE TABLE query_page_dml (id INTEGER PRIMARY KEY)"))
            .await
            .unwrap();
        guest_execute(stmt("INSERT INTO query_page_dml (id) VALUES (1)"))
            .await
            .unwrap();
        let err = guest_query_page(
            stmt("WITH gone AS (DELETE FROM query_page_dml RETURNING id) SELECT * FROM gone"),
            "",
            5,
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("read-only") || err.contains("DELETE"),
            "expected read-only rejection, got {err}"
        );
        let left = guest_query(stmt("SELECT id FROM query_page_dml"))
            .await
            .unwrap();
        assert_eq!(left.rows.len(), 1, "DELETE CTE must not run");
    }

    #[tokio::test]
    async fn query_page_allows_volatile_read_only_expression() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        let page = guest_query_page(stmt("SELECT random() AS r"), "", 1)
            .await
            .unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&page.rows_json).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(page.next_cursor.is_none());
    }

    #[tokio::test]
    async fn query_page_allows_delete_keyword_inside_literal() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        let page = guest_query_page(stmt("SELECT 'DELETE' AS x"), "", 1)
            .await
            .unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&page.rows_json).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["values"]["x"], "DELETE");
    }

    #[test]
    fn postgres_lanes_use_every_pooled_connection() {
        assert_eq!(lanes_for_pool(10), 10);
        assert_eq!(lanes_for_pool(5), 5);
        assert_eq!(lanes_for_pool(1), 1);
        assert_eq!(lanes_for_pool(0), 1);
    }

    fn unix_ms_from_now(offset_ms: i64) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis();
        let now = i64::try_from(now).expect("ms");
        u64::try_from(now + offset_ms).expect("positive")
    }

    #[tokio::test]
    async fn a_library_read_view_opens_and_closes_on_the_shared_connection() {
        let scope = crate::SessionScope::new();
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        let view = crate::guest_open_read_view(&scope, None)
            .await
            .expect("library read view");
        let reply = crate::guest_execute_on_handle(
            &scope,
            &view.id,
            stamp_req(typed_select("library-view", "SELECT 1 AS n")).expect("stamp"),
        )
        .await
        .expect("read on the library view");
        assert_eq!(reply.statements.len(), 1);
        crate::guest_close_handle(&scope, &view.id)
            .await
            .expect("close view");
        execute_stamped(typed_exec(
            "after-library-view",
            &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('view', 1)"],
        ))
        .await
        .expect("the writer gate is free once the view closes");
    }

    /// A WAL library file with the host schema, in a fresh temporary folder.
    async fn wal_library() -> (std::path::PathBuf, DatabaseConnection) {
        let dir = std::env::temp_dir().join(format!("bc-view-{}", uuid::Uuid::new_v4().simple()));
        let db = bookclerk_plugin_database_sqlite::open(&dir.join("library.db"))
            .await
            .expect("open library file");
        bookclerk_library_schema::apply_host_schema(&db)
            .await
            .expect("host schema");
        (dir, db)
    }

    #[tokio::test]
    async fn a_sqlite_view_reads_its_opening_snapshot_beside_the_writer() {
        let scope = crate::SessionScope::new();
        let _lock = SESSION_LOCK.lock().await;
        let (dir, db) = wal_library().await;
        set_connection(db).await;
        execute_stamped(typed_exec(
            "before-view",
            &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('before', 1)"],
        ))
        .await
        .expect("write before the view");
        let view = crate::guest_open_read_view(&scope, None)
            .await
            .expect("library read view");
        // The view holds a read connection, not the writer gate: a write
        // commits while it is open, and the view, whose snapshot was taken
        // when it opened, does not see it.
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            execute_stamped(typed_exec(
                "beside-view",
                &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('beside', 1)"],
            )),
        )
        .await
        .expect("a write must not wait for an open read view")
        .expect("write beside the view");
        let seen = crate::guest_execute_on_handle(
            &scope,
            &view.id,
            stamp_req(typed_select(
                "view-read",
                "SELECT slot_key FROM bookclerk_slots ORDER BY slot_key",
            ))
            .expect("stamp"),
        )
        .await
        .expect("read on the view");
        assert_eq!(seen.statements[0].rows.len(), 1, "{seen:?}");
        crate::guest_close_handle(&scope, &view.id)
            .await
            .expect("close view");
        let after = execute_stamped(typed_select(
            "after-view",
            "SELECT slot_key FROM bookclerk_slots ORDER BY slot_key",
        ))
        .await
        .expect("read after the view");
        assert_eq!(after.statements[0].rows.len(), 2, "{after:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_expired_view_frees_its_lane_and_refuses_further_work() {
        let lanes = Arc::new(Semaphore::new(1));
        let lane = LanePermit {
            _lane: Some(Arc::clone(&lanes).acquire_owned().await.expect("lane")),
        };
        let conn = bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .expect("sqlite");
        let txn_id = spawn_txn_worker(
            conn,
            TxnPermit::Lane(lane),
            IsolationReq::ConsistentSnapshot,
            Some(std::time::Duration::from_millis(50)),
        )
        .await
        .expect("view");
        assert_eq!(lanes.available_permits(), 0, "the open view holds its lane");
        // Nobody closes the view: its expiry alone frees the lane.
        let _freed = tokio::time::timeout(std::time::Duration::from_secs(10), lanes.acquire())
            .await
            .expect("an expired view must free its lane")
            .expect("lane");
        let err = guest_export_identity_on_txn(txn_id.clone())
            .await
            .expect_err("an expired view runs nothing");
        assert!(err.contains("closed") || err.contains("unknown"), "{err}");
        assert!(
            !SESSION.lock().await.routes.contains_key(&txn_id),
            "an expired view retires its route"
        );
        guest_release_view(txn_id)
            .await
            .expect("closing an expired view succeeds");
        guest_release_view("never-opened".into())
            .await
            .expect("a view with no route is already released");
        assert!(
            !guest_rollback_txn("never-opened".into())
                .await
                .expect("no route"),
            "a rollback that found no worker is not a confirmed rollback"
        );
    }

    /// A worker its lifetime ended is remembered as expired; one closed on
    /// purpose is not, and a call that finds no worker is recognised either
    /// way.
    #[tokio::test]
    async fn an_expired_worker_is_told_apart_from_a_lost_one() {
        let conn = bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .expect("sqlite");
        let expired = spawn_txn_worker(
            conn.clone(),
            TxnPermit::Own,
            IsolationReq::ConsistentSnapshot,
            Some(std::time::Duration::from_millis(30)),
        )
        .await
        .expect("view");
        let released = spawn_txn_worker(
            conn,
            TxnPermit::Own,
            IsolationReq::ConsistentSnapshot,
            Some(std::time::Duration::from_secs(30)),
        )
        .await
        .expect("view");
        guest_release_view(released.clone()).await.expect("release");
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while txn_is_live(&expired).await {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the view expires");
        assert!(txn_expired(&expired).await, "its lifetime ended it");
        assert!(!txn_expired(&released).await, "it was closed, not expired");
        // A rollback sent after expiry retired the route is not the one that
        // ended the transaction: it reports nothing confirmed, which the
        // handle layer answers as the expiry rather than an abort.
        assert!(
            !guest_rollback_txn(expired.clone())
                .await
                .expect("an expired worker's rollback is not an error"),
            "a rollback after expiry confirms nothing"
        );
        assert!(txn_expired(&expired).await, "still told apart as expired");
        assert!(is_txn_gone(&PluginError::internal(unknown_txn("x"))));
        assert!(is_txn_gone(&PluginError::internal(WORKER_CLOSED)));
        assert!(!is_txn_gone(&PluginError::internal("syntax error")));
    }

    /// A worker the scheduler starts after its caller's deadline still ends
    /// at that deadline: the commit that follows is refused, not sent.
    #[tokio::test]
    async fn a_late_started_worker_keeps_its_callers_deadline() {
        let conn = bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .expect("sqlite");
        // The deadline passed before the worker ever ran, as if scheduling
        // had held it back that long.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(20);
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        let begun = spawn_txn_worker_with(
            conn,
            WorkerHold {
                permit: TxnPermit::Own,
                budget: None,
            },
            TxnMode::Serializable,
            Some(deadline),
        )
        .await
        .expect("BEGIN itself is not bounded by the lifetime");
        let err = guest_commit_handle(&begun)
            .await
            .expect_err("a commit after the deadline is refused");
        assert_eq!(
            err.code,
            bookclerk_plugin_abi::PluginErrorCode::DeadlineExceeded,
            "{err:?}"
        );
    }

    #[test]
    fn a_view_end_caps_the_request_deadline() {
        assert_eq!(earliest_deadline(Some(5), Some(9)), Some(5));
        assert_eq!(earliest_deadline(Some(9), Some(5)), Some(5));
        assert_eq!(earliest_deadline(None, Some(5)), Some(5));
        assert_eq!(earliest_deadline(Some(5), None), Some(5));
        assert_eq!(earliest_deadline(None, None), None);
    }

    #[tokio::test]
    async fn a_view_end_stops_a_deadline_free_batch_in_the_engine() {
        let (dir, conn) = wal_library().await;
        let txn_id = spawn_txn_worker(
            conn,
            TxnPermit::Own,
            IsolationReq::ConsistentSnapshot,
            Some(std::time::Duration::from_millis(300)),
        )
        .await
        .expect("view");
        // Never ends on its own: only the engine budget, set from the view's
        // end, can stop it.
        let mut request = stamp_req(typed_select(
            "endless",
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
             SELECT count(*) AS c FROM n",
        ))
        .expect("stamp");
        request.isolation = IsolationReq::NestedSavepoint;
        let started = std::time::Instant::now();
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            guest_execute_atomic_on_txn_envelope(txn_id, request),
        )
        .await
        .expect("the view's end must stop the statement");
        let err = outcome.expect_err("stopped");
        // Either the engine interrupts the statement once the budget runs
        // out, or the worker's own timer answers first and ends the view.
        assert!(
            matches!(
                err.code,
                bookclerk_plugin_abi::PluginErrorCode::Cancelled
                    | bookclerk_plugin_abi::PluginErrorCode::DeadlineExceeded
            ) || err.message.contains(WORKER_CLOSED),
            "{err:?}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(15));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_view_lifetime_cuts_off_work_still_running() {
        let at = tokio::time::Instant::now() + std::time::Duration::from_millis(20);
        assert_eq!(until(Some(at), std::future::pending::<()>()).await, None);
        assert_eq!(until(None, async { 7 }).await, Some(7));
    }

    #[tokio::test]
    async fn a_sqlite_write_queued_past_its_deadline_never_runs() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        // Another write holds the writer gate for the whole wait.
        let held = txn_gate().lock_owned().await;
        let mut late = typed_exec(
            "late-write",
            &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('late', 1)"],
        );
        late.deadline_unix_ms = unix_ms_from_now(100);
        let err = execute_stamped(late.clone())
            .await
            .expect_err("the deadline passes while the write queues");
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
        late.deadline_unix_ms = unix_ms_from_now(-1_000);
        let err = execute_stamped(late)
            .await
            .expect_err("an already expired write does not queue at all");
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
        // A caller that gives up (its future dropped) leaves the queue too.
        let abandoned = typed_exec(
            "abandoned-write",
            &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('late', 2)"],
        );
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            execute_stamped(abandoned),
        )
        .await
        .expect_err("the write is still queued behind the held writer");
        drop(held);
        let after = execute_stamped(typed_select(
            "late-after",
            "SELECT bump FROM bookclerk_slots WHERE slot_key = 'late'",
        ))
        .await
        .expect("read once the writer is free");
        assert!(
            after.statements[0].rows.is_empty(),
            "neither the expired nor the abandoned write ran once the writer freed up: {after:?}"
        );
    }

    #[tokio::test]
    async fn binding_lanes_bound_batches_and_skip_engines_without_lanes() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let sqlite = bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .unwrap();
        let none = ConnectionLanes::for_connection(&sqlite);
        assert!(none.lanes.is_none(), "only PostgreSQL bindings get lanes");
        none.enter(unix_ms_from_now(-1_000))
            .await
            .expect("no lanes, no wait, even past the deadline");

        let one = ConnectionLanes {
            lanes: Some(Arc::new(Semaphore::new(1))),
        };
        let shared = one.clone();
        let held = one.enter(0).await.expect("the free lane");
        let err = shared
            .enter(unix_ms_from_now(50))
            .await
            .expect_err("a clone shares the lane, which stays taken");
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
        let err = lane_within(
            shared.lanes.as_ref().expect("lanes"),
            std::time::Duration::from_millis(50),
        )
        .await
        .expect_err("a view's wait for a taken lane is bounded");
        assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
        none.enter_for_view()
            .await
            .expect("no lanes, nothing to take");
        drop(held);
        shared
            .enter_for_view()
            .await
            .expect("the lane is free again");
    }

    #[tokio::test]
    async fn a_lane_wait_gives_up_at_the_request_deadline() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let lanes = Arc::new(Semaphore::new(1));
        let held = wait_for_lane(Arc::clone(&lanes), None)
            .await
            .expect("a free lane");
        // Already past: refused without waiting, even before a lane frees.
        let err = wait_for_lane(Arc::clone(&lanes), Some(unix_ms_from_now(-1)))
            .await
            .expect_err("expired");
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
        // Still ahead, but no lane frees in time.
        let err = wait_for_lane(Arc::clone(&lanes), Some(unix_ms_from_now(50)))
            .await
            .expect_err("no lane in time");
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
        drop(held);
        // A deadline ahead and a free lane: taken at once.
        let _lane = wait_for_lane(Arc::clone(&lanes), Some(unix_ms_from_now(60_000)))
            .await
            .expect("a free lane before the deadline");
        lanes.close();
        let err = wait_for_lane(lanes, None).await.expect_err("closed");
        assert_eq!(err.code, PluginErrorCode::Internal, "{err}");
    }

    fn typed_select(op: &str, sql: &str) -> ExecuteRequest {
        use bookclerk_plugin_abi::{DbPlanStatementKind, DbResultSelection, TypedDbStatement};
        ExecuteRequest {
            operation_id: op.into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 10,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        }
    }

    #[tokio::test]
    async fn guest_execute_streamed_frames_the_same_reply_as_inline() {
        use bookclerk_plugin_abi::{DbCapabilities, ExecuteStreamLimits};
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        execute_stamped(typed_exec(
            "seed-stream",
            &[
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('stream-a', 1)",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('stream-b', 2)",
            ],
        ))
        .await
        .unwrap();
        let select = || {
            typed_select(
                "read-stream",
                "SELECT slot_key, bump FROM bookclerk_slots \
                 WHERE slot_key IN ('stream-a', 'stream-b') ORDER BY slot_key",
            )
        };
        let inline = execute_stamped(select()).await.unwrap();
        let limits = ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite());
        let streamed = guest_execute_streamed_request(stamp_req(select()).unwrap())
            .await
            .unwrap()
            .collect(limits)
            .await
            .unwrap();
        assert_eq!(streamed.operation_id, "read-stream");
        assert_eq!(streamed.statements, inline.statements);
        assert_eq!(streamed.statements[0].rows.len(), 2);

        let unproven = AdapterExecuteRequest::new(
            select(),
            bookclerk_plugin_abi::GuestReceiptPersist::default(),
        );
        let err = guest_execute_streamed_request(unproven).await.unwrap_err();
        assert_eq!(
            err.code,
            bookclerk_plugin_abi::PluginErrorCode::Internal,
            "{err}"
        );
    }

    #[tokio::test]
    async fn guest_execute_streamed_on_an_explicit_connection_reads_rows() {
        use bookclerk_plugin_abi::{DbCapabilities, ExecuteStreamLimits};
        let db = bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .unwrap();
        guest_execute_request_on(
            &db,
            stamp_req(typed_exec(
                "seed-on",
                &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('on-a', 7)"],
            ))
            .unwrap(),
        )
        .await
        .unwrap();
        let limits = ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite());
        let reply = guest_execute_streamed_request_on(
            &db,
            stamp_req(typed_select(
                "read-on",
                "SELECT bump FROM bookclerk_slots WHERE slot_key = 'on-a'",
            ))
            .unwrap(),
        )
        .await
        .unwrap()
        .collect(limits)
        .await
        .unwrap();
        assert_eq!(reply.statements.len(), 1);
        assert_eq!(reply.statements[0].rows.len(), 1);
        assert_eq!(
            reply.statements[0].rows[0].values[0],
            bookclerk_plugin_abi::DbValue::Int64(7)
        );
    }

    #[tokio::test]
    async fn guest_execute_unique_is_conflict_and_commit_is_unavailable() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        let unique_err = execute_stamped(typed_exec(
            "dup-op",
            &[
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('dup-g', 0)",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('dup-g', 1)",
            ],
        ))
        .await
        .unwrap_err();
        assert_eq!(unique_err.code, PluginErrorCode::Conflict, "{unique_err}");
        assert!(
            unique_err
                .details
                .as_ref()
                .and_then(|d| d.get("engineCode"))
                .and_then(|v| v.as_str())
                .is_some_and(|c| c.starts_with("SQLITE_CONSTRAINT")),
            "sqlite unique must preserve SQLITE_* engineCode: {unique_err:?}"
        );

        bookclerk_db_exec::inject_commit_failures(1);
        let commit_err = execute_stamped(typed_exec(
            "commit-op",
            &["INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('c-g', 0)"],
        ))
        .await
        .unwrap_err();
        assert_eq!(
            commit_err.code,
            PluginErrorCode::Unavailable,
            "{commit_err}"
        );

        let syn_err = execute_stamped(typed_exec("syn-op", &["FROMM nowhere"]))
            .await
            .unwrap_err();
        assert!(
            matches!(
                syn_err.code,
                PluginErrorCode::InvalidParams | PluginErrorCode::Internal
            ),
            "{syn_err}"
        );
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
    async fn postgres_guest_execute_unique_preserves_sqlstate_23505() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let _lock = SESSION_LOCK.lock().await;
        let db = postgres_test_pool().await;
        bookclerk_library_schema::apply_host_schema(&db)
            .await
            .expect("host postgres schema");
        set_connection(db).await;
        let err = execute_stamped(typed_exec(
            "pg-dup",
            &[
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('pg-dup', 0)",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('pg-dup', 1)",
            ],
        ))
        .await
        .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Conflict, "{err}");
        assert_eq!(
            err.details
                .as_ref()
                .and_then(|d| d.get("engineCode"))
                .and_then(|v| v.as_str()),
            Some("23505"),
            "postgres unique must keep SQLSTATE 23505: {err:?}"
        );
    }

    fn postgres_test_url() -> String {
        let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap_or_else(|_| {
            panic!(
                "BOOKCLERK_TEST_POSTGRES_URL is required to run postgres page tests \
                 (CI sets BOOKCLERK_REQUIRE_POSTGRES_TESTS=1)"
            )
        });
        assert!(
            !url.trim().is_empty(),
            "BOOKCLERK_TEST_POSTGRES_URL must not be empty"
        );
        url
    }

    fn postgres_url_with_db(url: &str, db_name: &str) -> String {
        let trimmed = url.trim();
        let (base, query) = match trimmed.split_once('?') {
            Some((b, q)) => (b, Some(q)),
            None => (trimmed, None),
        };
        let slash = base
            .rfind('/')
            .expect("BOOKCLERK_TEST_POSTGRES_URL must include a database path");
        let head = &base[..slash];
        match query {
            Some(q) => format!("{head}/{db_name}?{q}"),
            None => format!("{head}/{db_name}"),
        }
    }

    async fn postgres_test_pool() -> sea_orm::DatabaseConnection {
        let url = postgres_test_url();
        let db_name = format!("page_{}", uuid::Uuid::new_v4().simple());
        let admin = sea_orm::Database::connect(url.as_str())
            .await
            .expect("connect to BOOKCLERK_TEST_POSTGRES_URL");
        let backend = admin.get_database_backend();
        admin
            .execute_raw(sea_orm::Statement::from_string(
                backend,
                format!("CREATE DATABASE {db_name}"),
            ))
            .await
            .expect("create disposable postgres database");
        let mut opt = sea_orm::ConnectOptions::new(postgres_url_with_db(&url, &db_name));
        opt.max_connections(8);
        opt.min_connections(4);
        sea_orm::Database::connect(opt)
            .await
            .expect("connect to disposable postgres database")
    }

    async fn postgres_exec(db: &sea_orm::DatabaseConnection, sql: &str) {
        db.execute_raw(Statement::from_string(DbBackend::Postgres, sql.to_string()))
            .await
            .unwrap_or_else(|err| panic!("postgres setup `{sql}` failed: {err}"));
    }

    /// A streamed Postgres read of wide rows fails on the byte budget while
    /// the rows are still arriving, not after the whole result is retained:
    /// 600 rows of 128 KiB pass the streamed row budget and would take
    /// 75 MiB against the 64 MiB streamed byte budget.
    /// A batch whose statements each fit `maxResultBytes` still fails with
    /// `maxAtomicResultBytes` as soon as the admitted results exceed the
    /// whole-batch budget, before the remaining statements run.
    #[tokio::test]
    async fn a_batch_of_admissible_statements_stops_at_the_whole_batch_budget() {
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        let ddl = "CREATE TABLE wide_batch (id INTEGER PRIMARY KEY, v TEXT NOT NULL)";
        typed_create_table(ddl).await;
        let row_bytes = 50 * 1024;
        guest_execute(stmt(&format!(
            "INSERT INTO wide_batch (id, v) VALUES (1, '{}')",
            "x".repeat(row_bytes)
        )))
        .await
        .unwrap();
        let mut req = typed_select("wide-batch", "SELECT v FROM wide_batch WHERE id = 1");
        let one = req.statements[0].clone();
        req.statements = vec![one; 12];
        let mut env = bookclerk_library_schema::migrations::host_sql_type_env();
        env.merge(&bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(ddl));
        let stamped = stamp_req_env(req, &env).expect("stamp proofs");
        let conn = connection().await.unwrap();
        let caps = bookclerk_db_exec::ExecCaps {
            max_result_rows: 10,
            max_result_bytes: 128 * 1024,
            max_cell_bytes: 0,
            max_atomic_result_bytes: 192 * 1024,
        };
        let err = guest_execute_typed(&conn, stamped, library_typed_session(None), caps)
            .await
            .expect_err("twelve 50 KiB results exceed the 192 KiB whole-batch budget");
        let limit = err
            .limit()
            .unwrap_or_else(|| panic!("a typed result limit: {err}"));
        assert_eq!(limit.limit, "maxAtomicResultBytes", "{err}");
        assert_eq!(limit.cap, 192 * 1024);
        assert!(
            limit.used > limit.cap && limit.used < 2 * limit.cap,
            "an early statement tripped the budget, not the encoded twelve-result reply: {err}"
        );
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
    async fn postgres_wide_streamed_read_stops_at_the_byte_budget() {
        let _lock = SESSION_LOCK.lock().await;
        let db = postgres_test_pool().await;
        let ddl = "CREATE TABLE wide_rows (id INTEGER PRIMARY KEY, v TEXT NOT NULL)";
        postgres_exec(&db, ddl).await;
        postgres_exec(
            &db,
            "INSERT INTO wide_rows (id, v) \
             SELECT g, repeat('x', 131072) FROM generate_series(1, 600) AS g",
        )
        .await;
        let mut req = typed_select("pg-wide", "SELECT v FROM wide_rows");
        req.statements[0].max_rows = 600;
        let mut env = bookclerk_library_schema::migrations::host_sql_type_env();
        env.merge(&bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(ddl));
        let stamped = stamp_req_env(req, &env).expect("stamp proofs");
        // The read streams, so the budget fails it in the frames.
        let limits =
            bookclerk_plugin_abi::ExecuteStreamLimits::from_capabilities(&capabilities_for(&db));
        let err = guest_execute_streamed_request_on(&db, stamped)
            .await
            .unwrap_or_else(|err| panic!("the read opens: {err}"))
            .collect(limits)
            .await
            .expect_err("75 MiB of rows exceed the 64 MiB streamed budget");
        let limit = err
            .limit()
            .unwrap_or_else(|| panic!("a typed result limit: {err}"));
        assert!(
            matches!(
                limit.limit.as_str(),
                "maxResultBytes" | "maxStreamedResultBytes"
            ),
            "{err}"
        );
        let seen = bookclerk_db_exec::query_rows_seen();
        assert!(
            seen < 600,
            "the stream stopped at the budget after {seen} rows, not at the end"
        );
    }

    /// A streamed Postgres read of rows whose cells carry no wire bytes
    /// (NULLs) still fails on the byte budget while the rows arrive: the
    /// encoded row and cell framing is charged per row, so 250 000 rows of
    /// 400 NULL cells (over 1.5 GiB encoded) stop well under the streamed
    /// row budget instead of being retained whole.
    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
    async fn postgres_null_cells_still_count_toward_the_streamed_byte_budget() {
        let _lock = SESSION_LOCK.lock().await;
        let db = postgres_test_pool().await;
        let columns: Vec<String> = (0..400).map(|i| format!("c{i}")).collect();
        let ddl = format!(
            "CREATE TABLE null_cells (id INTEGER PRIMARY KEY, {})",
            columns
                .iter()
                .map(|c| format!("{c} TEXT"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        postgres_exec(&db, &ddl).await;
        postgres_exec(
            &db,
            "INSERT INTO null_cells (id) SELECT g FROM generate_series(1, 250000) AS g",
        )
        .await;
        let mut req = typed_select(
            "pg-nulls",
            &format!("SELECT {} FROM null_cells", columns.join(", ")),
        );
        req.statements[0].max_rows = 250_000;
        let mut env = bookclerk_library_schema::migrations::host_sql_type_env();
        env.merge(&bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(&ddl));
        let stamped = stamp_req_env(req, &env).expect("stamp proofs");
        // The read streams, so the budget fails it in the frames.
        let limits =
            bookclerk_plugin_abi::ExecuteStreamLimits::from_capabilities(&capabilities_for(&db));
        let err = guest_execute_streamed_request_on(&db, stamped)
            .await
            .unwrap_or_else(|err| panic!("the read opens: {err}"))
            .collect(limits)
            .await
            .expect_err("100 million NULL cells exceed the 64 MiB streamed budget");
        let limit = err
            .limit()
            .unwrap_or_else(|| panic!("a typed result limit: {err}"));
        assert!(
            matches!(
                limit.limit.as_str(),
                "maxResultBytes" | "maxStreamedResultBytes"
            ),
            "{err}"
        );
        let seen = bookclerk_db_exec::query_rows_seen();
        assert!(
            seen < 20_000,
            "the stream stopped at the budget after {seen} rows, not at the end"
        );
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
    async fn postgres_page_pins_one_session_with_busy_pool() {
        let _lock = SESSION_LOCK.lock().await;
        let db = postgres_test_pool().await;
        postgres_exec(
            &db,
            "CREATE TABLE query_page_pool (id INTEGER PRIMARY KEY, v TEXT)",
        )
        .await;
        for i in 0..8 {
            postgres_exec(
                &db,
                &format!("INSERT INTO query_page_pool (id, v) VALUES ({i}, 'x')"),
            )
            .await;
        }
        set_connection(db.clone()).await;
        let mut sleeps = Vec::new();
        for _ in 0..3 {
            let db = db.clone();
            sleeps.push(tokio::spawn(async move {
                db.execute_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT pg_sleep(1.5)",
                ))
                .await
            }));
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let page = guest_query_page(stmt("SELECT id FROM query_page_pool ORDER BY id"), "", 3)
            .await
            .unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&page.rows_json).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(page.next_cursor.as_deref(), Some("3"));
        for row in &rows {
            let keys: Vec<&str> = row["values"]
                .as_object()
                .expect("values object")
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(keys, vec!["id"], "adapter ordinal must not leak: {row}");
        }
        for handle in sleeps {
            handle.await.unwrap().expect("pg_sleep hold query");
        }
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
    async fn postgres_page_literals_and_write_function_once() {
        let _lock = SESSION_LOCK.lock().await;
        let db = postgres_test_pool().await;
        postgres_exec(&db, "CREATE TABLE query_page_ro (id INTEGER PRIMARY KEY)").await;
        postgres_exec(
            &db,
            "CREATE FUNCTION query_page_ro_touch() RETURNS INTEGER LANGUAGE plpgsql AS $$ BEGIN INSERT INTO query_page_ro VALUES (1); RETURN 1; END; $$",
        )
        .await;
        set_connection(db).await;
        let literal = guest_query_page(stmt("SELECT 'DELETE' AS x"), "", 1)
            .await
            .unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&literal.rows_json).unwrap();
        assert_eq!(rows[0]["values"]["x"], "DELETE");
        let commented = guest_query_page(stmt("SELECT /* DELETE */ 1 AS n"), "", 1)
            .await
            .unwrap();
        let commented_rows: Vec<serde_json::Value> =
            serde_json::from_str(&commented.rows_json).unwrap();
        assert_eq!(commented_rows.len(), 1);
        let dml_err = guest_query_page(
            stmt("WITH gone AS (DELETE FROM query_page_ro RETURNING id) SELECT * FROM gone"),
            "",
            5,
        )
        .await
        .unwrap_err();
        assert!(
            dml_err.contains("read-only") || dml_err.contains("DELETE"),
            "expected DML CTE rejection, got {dml_err}"
        );
        guest_query_page(stmt("SELECT query_page_ro_touch() AS n"), "", 1)
            .await
            .unwrap();
        let left = guest_query(stmt("SELECT id FROM query_page_ro"))
            .await
            .unwrap();
        assert_eq!(
            left.rows.len(),
            1,
            "write function must run exactly once during temp-table materialize, got {:?}",
            left.rows
        );
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
    async fn postgres_page_preserves_caller_ordinal_column() {
        let _lock = SESSION_LOCK.lock().await;
        let db = postgres_test_pool().await;
        postgres_exec(
            &db,
            "CREATE TABLE query_page_ord_col (id INTEGER PRIMARY KEY, label TEXT NOT NULL)",
        )
        .await;
        for (id, label) in [(1, "a"), (2, "b"), (3, "c")] {
            postgres_exec(
                &db,
                &format!("INSERT INTO query_page_ord_col (id, label) VALUES ({id}, '{label}')"),
            )
            .await;
        }
        set_connection(db).await;
        let page = guest_query_page(
            stmt("SELECT id AS _bookclerk_page_ord, label FROM query_page_ord_col ORDER BY id"),
            "",
            2,
        )
        .await
        .unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&page.rows_json).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(page.next_cursor.as_deref(), Some("2"));
        assert_eq!(rows[0]["values"]["_bookclerk_page_ord"], 1);
        assert_eq!(rows[0]["values"]["label"], "a");
        assert_eq!(rows[1]["values"]["_bookclerk_page_ord"], 2);
        assert_eq!(rows[1]["values"]["label"], "b");
        for row in &rows {
            let keys: Vec<&str> = row["values"]
                .as_object()
                .expect("values object")
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                keys,
                vec!["_bookclerk_page_ord", "label"],
                "caller ordinal must be preserved and adapter ordinal stripped: {row}"
            );
        }
    }

    #[tokio::test]
    async fn execute_atomic_on_open_txn_does_not_begin_again() {
        use bookclerk_plugin_abi::{
            DbPlanStatementKind, DbResultSelection, DbValue, ExecuteRequest, TypedDbStatement,
        };
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        typed_create_table(
            "CREATE TABLE IF NOT EXISTS nested_typed (id INTEGER PRIMARY KEY, v TEXT)",
        )
        .await;
        let txn_id = guest_begin(None).await.unwrap();
        let reply = guest_execute_atomic_on_txn(
            txn_id.clone(),
            stamp_txn_req(
                ExecuteRequest {
                    operation_id: "nested".into(),
                    request_hash: String::new(),
                    statements: vec![TypedDbStatement {
                        sql: "INSERT INTO nested_typed (id, v) VALUES (?, ?)".into(),
                        parameters: vec![DbValue::Int64(1), DbValue::Text("a".into())],
                        kind: DbPlanStatementKind::Execute,
                        max_rows: 0,
                        result_selection: DbResultSelection::AffectedRows,
                        parameter_sets: Vec::new(),
                    }],
                    deadline_unix_ms: 0,
                },
                "CREATE TABLE nested_typed (id INTEGER PRIMARY KEY, v TEXT)",
            ),
        )
        .await
        .expect("typed on open txn");
        assert_eq!(reply.statements[0].rows_affected, 1);
        guest_commit(txn_id).await.unwrap();
        let rows = guest_query(stmt("SELECT v FROM nested_typed WHERE id = 1"))
            .await
            .unwrap();
        assert_eq!(rows.rows.len(), 1);
    }

    #[tokio::test]
    async fn nested_execute_envelope_persists_guest_receipt() {
        use bookclerk_plugin_abi::{
            sql_type_env_from_canonical_ddl, DbCapabilities, DbPlanStatementKind,
            DbResultSelection, DbValue, ExecuteRequest, GuestSqlPolicy, TypedDbStatement,
        };
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        typed_create_table(
            "CREATE TABLE IF NOT EXISTS nested_receipt (id INTEGER PRIMARY KEY, v TEXT)",
        )
        .await;
        let txn_id = guest_begin(None).await.unwrap();
        let caps = DbCapabilities::advertised_sqlite();
        let env = sql_type_env_from_canonical_ddl(
            "CREATE TABLE nested_receipt (id INTEGER PRIMARY KEY, v TEXT)",
        );
        let policy = GuestSqlPolicy::allow_tables(["nested_receipt"]).with_sql_types(env);
        let reply = bookclerk_library_schema::execute_guest_atomic_with(
            ExecuteRequest {
                operation_id: "nested-receipt-op".into(),
                request_hash: String::new(),
                statements: vec![TypedDbStatement {
                    sql: "INSERT INTO nested_receipt (id, v) VALUES (?, ?)".into(),
                    parameters: vec![DbValue::Int64(1), DbValue::Text("a".into())],
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: Vec::new(),
                }],
                deadline_unix_ms: 0,
            },
            &caps,
            &policy,
            |envelope| {
                let txn_id = txn_id.clone();
                async move { guest_execute_atomic_on_txn_envelope(txn_id, envelope).await }
            },
        )
        .await
        .expect("nested wrap envelope");
        assert_eq!(reply.statements.len(), 1);
        assert_eq!(reply.statements[0].rows_affected, 1);
        guest_commit(txn_id).await.unwrap();
        let rows = guest_query(stmt(
            "SELECT payload, status FROM bookclerk_receipts WHERE operation_id = 'nested-receipt-op'",
        ))
        .await
        .unwrap();
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(
            rows.rows[0].values.get("status").and_then(|v| v.as_str()),
            Some("ok")
        );
        let payload = rows.rows[0]
            .values
            .get("payload")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert!(
            !payload.is_empty(),
            "nested host execute must persist replay payload before outer commit, got {payload:?}"
        );
    }

    #[tokio::test]
    async fn execute_atomic_on_open_txn_savepoint_rolls_back_partial_batch() {
        use bookclerk_plugin_abi::{
            DbPlanStatementKind, DbResultSelection, DbValue, ExecuteRequest, TypedDbStatement,
        };
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        typed_create_table(
            "CREATE TABLE IF NOT EXISTS nested_savepoint (id INTEGER PRIMARY KEY, v TEXT)",
        )
        .await;
        let txn_id = guest_begin(None).await.unwrap();
        let err = guest_execute_atomic_on_txn(
            txn_id.clone(),
            stamp_txn_req(
                ExecuteRequest {
                    operation_id: "nested-partial".into(),
                    request_hash: String::new(),
                    statements: vec![
                        TypedDbStatement {
                            sql: "INSERT INTO nested_savepoint (id, v) VALUES (?, ?)".into(),
                            parameters: vec![DbValue::Int64(1), DbValue::Text("keep".into())],
                            kind: DbPlanStatementKind::Execute,
                            max_rows: 0,
                            result_selection: DbResultSelection::AffectedRows,
                            parameter_sets: Vec::new(),
                        },
                        TypedDbStatement {
                            sql: "INSERT INTO nested_savepoint (id, v) VALUES (?, ?)".into(),
                            parameters: vec![DbValue::Int64(1), DbValue::Text("dup".into())],
                            kind: DbPlanStatementKind::Execute,
                            max_rows: 0,
                            result_selection: DbResultSelection::AffectedRows,
                            parameter_sets: Vec::new(),
                        },
                    ],
                    deadline_unix_ms: 0,
                },
                "CREATE TABLE nested_savepoint (id INTEGER PRIMARY KEY, v TEXT)",
            ),
        )
        .await
        .expect_err("second insert conflicts");
        assert!(
            err.to_string().to_lowercase().contains("unique")
                || err.to_string().to_lowercase().contains("constraint")
                || err.to_string().contains("conflict"),
            "{err}"
        );
        guest_commit(txn_id).await.unwrap();
        let rows = guest_query(stmt("SELECT v FROM nested_savepoint"))
            .await
            .unwrap();
        assert!(
            rows.rows.is_empty(),
            "partial nested batch must not survive outer commit: {rows:?}"
        );
    }

    #[tokio::test]
    async fn execute_atomic_on_open_txn_savepoint_release_failure_poisons_outer_commit() {
        use bookclerk_plugin_abi::{
            DbPlanStatementKind, DbResultSelection, DbValue, ExecuteRequest, TypedDbStatement,
        };
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        typed_create_table(
            "CREATE TABLE IF NOT EXISTS nested_release (id INTEGER PRIMARY KEY, v TEXT)",
        )
        .await;
        let txn_id = guest_begin(None).await.unwrap();
        bookclerk_db_exec::inject_savepoint_release_failures(1);
        let err = guest_execute_atomic_on_txn(
            txn_id.clone(),
            stamp_txn_req(
                ExecuteRequest {
                    operation_id: "nested-release".into(),
                    request_hash: String::new(),
                    statements: vec![TypedDbStatement {
                        sql: "INSERT INTO nested_release (id, v) VALUES (?, ?)".into(),
                        parameters: vec![DbValue::Int64(1), DbValue::Text("x".into())],
                        kind: DbPlanStatementKind::Execute,
                        max_rows: 0,
                        result_selection: DbResultSelection::AffectedRows,
                        parameter_sets: Vec::new(),
                    }],
                    deadline_unix_ms: 0,
                },
                "CREATE TABLE nested_release (id INTEGER PRIMARY KEY, v TEXT)",
            ),
        )
        .await
        .expect_err("injected RELEASE must fail");
        assert!(
            err.to_string().to_lowercase().contains("release")
                || err.to_string().to_lowercase().contains("savepoint")
                || err.to_string().to_lowercase().contains("broken"),
            "{err}"
        );
        guest_commit(txn_id)
            .await
            .expect_err("poisoned txn must not commit");
        let rows = guest_query(stmt("SELECT v FROM nested_release"))
            .await
            .unwrap();
        assert!(
            rows.rows.is_empty(),
            "nested work must not persist after RELEASE poison: {rows:?}"
        );
    }

    #[tokio::test]
    async fn execute_atomic_on_open_txn_savepoint_rollback_failure_poisons_outer_commit() {
        use bookclerk_plugin_abi::{
            DbPlanStatementKind, DbResultSelection, DbValue, ExecuteRequest, TypedDbStatement,
        };
        let _lock = SESSION_LOCK.lock().await;
        set_connection(
            bookclerk_plugin_database_sqlite::open_memory_unchecked()
                .await
                .unwrap(),
        )
        .await;
        typed_create_table(
            "CREATE TABLE IF NOT EXISTS nested_rollback (id INTEGER PRIMARY KEY, v TEXT)",
        )
        .await;
        let txn_id = guest_begin(None).await.unwrap();
        bookclerk_db_exec::inject_savepoint_rollback_failures(1);
        let err = guest_execute_atomic_on_txn(
            txn_id.clone(),
            stamp_txn_req(
                ExecuteRequest {
                    operation_id: "nested-rollback".into(),
                    request_hash: String::new(),
                    statements: vec![
                        TypedDbStatement {
                            sql: "INSERT INTO nested_rollback (id, v) VALUES (?, ?)".into(),
                            parameters: vec![DbValue::Int64(1), DbValue::Text("keep".into())],
                            kind: DbPlanStatementKind::Execute,
                            max_rows: 0,
                            result_selection: DbResultSelection::AffectedRows,
                            parameter_sets: Vec::new(),
                        },
                        TypedDbStatement {
                            sql: "INSERT INTO nested_rollback (id, v) VALUES (?, ?)".into(),
                            parameters: vec![DbValue::Int64(1), DbValue::Text("dup".into())],
                            kind: DbPlanStatementKind::Execute,
                            max_rows: 0,
                            result_selection: DbResultSelection::AffectedRows,
                            parameter_sets: Vec::new(),
                        },
                    ],
                    deadline_unix_ms: 0,
                },
                "CREATE TABLE nested_rollback (id INTEGER PRIMARY KEY, v TEXT)",
            ),
        )
        .await
        .expect_err("injected ROLLBACK must fail after inner unique error");
        assert!(
            err.to_string().to_lowercase().contains("rollback")
                || err.to_string().to_lowercase().contains("savepoint")
                || err.to_string().to_lowercase().contains("broken")
                || err.to_string().to_lowercase().contains("unique"),
            "{err}"
        );
        guest_commit(txn_id)
            .await
            .expect_err("poisoned txn must not commit");
        let rows = guest_query(stmt("SELECT v FROM nested_rollback"))
            .await
            .unwrap();
        assert!(
            rows.rows.is_empty(),
            "partial nested work must not persist after ROLLBACK poison: {rows:?}"
        );
    }

    fn ledger_create_request() -> ExecuteRequest {
        use bookclerk_plugin_abi::{DbPlanStatementKind, DbResultSelection, TypedDbStatement};
        ExecuteRequest {
            operation_id: "ledger-create".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: bookclerk_library_schema::SCHEMA_MIGRATIONS_DDL.into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        }
    }

    async fn guest_ledger_create(
        db: &sea_orm::DatabaseConnection,
    ) -> std::result::Result<(), String> {
        guest_execute_request_on(db, stamp_req(ledger_create_request()).expect("stamp"))
            .await
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    async fn ledger_catalog_count(db: &sea_orm::DatabaseConnection) -> i64 {
        use sea_orm::ConnectionTrait;
        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS n FROM bookclerk_sql_catalog \
                 WHERE table_name = 'bookclerk_schema_migrations'",
            ))
            .await
            .expect("count catalog")
            .expect("count row");
        row.try_get("", "n").expect("n")
    }

    async fn assert_repeated_guest_ledger_init(db: &sea_orm::DatabaseConnection) {
        guest_ledger_create(db)
            .await
            .expect("first guest ledger create");
        let first = ledger_catalog_count(db).await;
        assert!(
            first >= 6,
            "catalog should record ledger columns, got {first}"
        );
        guest_ledger_create(db)
            .await
            .expect("repeat guest ledger create");
        assert_eq!(
            ledger_catalog_count(db).await,
            first,
            "repeat CREATE IF NOT EXISTS must not insert catalog rows again"
        );
    }

    #[tokio::test]
    async fn repeated_guest_ledger_create_is_idempotent_on_sqlite() {
        let db = bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .expect("memory");
        assert_repeated_guest_ledger_init(&db).await;
        db.execute_unprepared(
            "UPDATE bookclerk_sql_schema SET fingerprint = 'not-the-ledger' \
             WHERE table_name = 'bookclerk_schema_migrations'",
        )
        .await
        .expect("corrupt fingerprint");
        let err = guest_ledger_create(&db)
            .await
            .expect_err("mismatched catalog must fail");
        assert!(err.contains("does not match the catalog schema"), "{err}");
    }

    #[tokio::test]
    async fn guest_ledger_create_rejects_a_different_physical_table_on_sqlite() {
        let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
            .await
            .expect("memory");
        db.execute_unprepared("CREATE TABLE bookclerk_schema_migrations (only_one INTEGER)")
            .await
            .expect("wrong physical ledger");
        let err = guest_ledger_create(&db)
            .await
            .expect_err("physical mismatch must fail");
        assert!(err.contains("does not match the physical table"), "{err}");
    }

    /// The physical check reads only the table the CREATE names: it still
    /// finds that table under another letter case, and other tables, however
    /// they are shaped, do not affect it.
    #[tokio::test]
    async fn guest_ledger_create_checks_only_its_own_physical_table_on_sqlite() {
        let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
            .await
            .expect("memory");
        db.execute_unprepared("CREATE TABLE unrelated_table (only_one INTEGER)")
            .await
            .expect("unrelated table");
        guest_ledger_create(&db)
            .await
            .expect("an unrelated table does not block the ledger");

        let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
            .await
            .expect("memory");
        db.execute_unprepared("CREATE TABLE Bookclerk_Schema_Migrations (only_one INTEGER)")
            .await
            .expect("wrong physical ledger in another case");
        let err = guest_ledger_create(&db)
            .await
            .expect_err("physical mismatch in another case must fail");
        assert!(err.contains("does not match the physical table"), "{err}");
    }

    #[tokio::test]
    #[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
    async fn postgres_repeated_guest_ledger_create_is_idempotent() {
        let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").expect("postgres url");
        let admin = sea_orm::Database::connect(&url).await.expect("admin");
        let name = format!("ledger_{}", uuid::Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!("CREATE DATABASE {name}"))
            .await
            .expect("create database");
        let (base, query) = url
            .split_once('?')
            .map(|(b, q)| (b, Some(q)))
            .unwrap_or((url.as_str(), None));
        let trimmed = base.trim_end_matches('/');
        let slash = trimmed.rfind('/').expect("db path");
        let head = &trimmed[..slash];
        let target = match query {
            Some(q) => format!("{head}/{name}?{q}"),
            None => format!("{head}/{name}"),
        };
        let db = sea_orm::Database::connect(&target).await.expect("db");
        assert_repeated_guest_ledger_init(&db).await;
        db.execute_unprepared(
            "UPDATE bookclerk_sql_schema SET fingerprint = 'not-the-ledger' \
             WHERE table_name = 'bookclerk_schema_migrations'",
        )
        .await
        .expect("corrupt fingerprint");
        let err = guest_ledger_create(&db)
            .await
            .expect_err("mismatched catalog must fail");
        assert!(err.contains("does not match the catalog schema"), "{err}");
        db.execute_unprepared("DROP TABLE bookclerk_schema_migrations")
            .await
            .ok();
        db.execute_unprepared("DROP TABLE IF EXISTS bookclerk_sql_catalog")
            .await
            .ok();
        db.execute_unprepared("CREATE TABLE bookclerk_schema_migrations (only_one INTEGER)")
            .await
            .expect("wrong physical ledger");
        let err = guest_ledger_create(&db)
            .await
            .expect_err("physical mismatch must fail");
        assert!(err.contains("does not match the physical table"), "{err}");
    }

    mod catalog_memo_postgres_tests;
    mod view_expiry_postgres_tests;
}
