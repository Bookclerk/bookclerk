//! Adapter-held handles (`AdapterDatabaseSession` handle methods) for the
//! first-party SeaORM guests: backup read views, staged restore units, and
//! the BookclerkSQL v2 snapshot and read-write transaction handles.
//!
//! The host never holds a transaction across calls: it holds an opaque handle
//! id, and this guest keeps the state behind it.
//!
//! - A **read view** is a `ConsistentSnapshot` transaction owned by a guest
//!   transaction worker (SQLite read transaction, PostgreSQL
//!   `REPEATABLE READ READ ONLY`) for backup capture. Only `SELECT`
//!   statements run on it. It lives at most
//!   [`VIEW_MAX_LIFETIME`](crate::VIEW_MAX_LIFETIME).
//! - A **snapshot** is the same kind of transaction with a caller-chosen
//!   lifetime (`openSnapshot`, default 30 s, at most 5 minutes).
//! - A **transaction** is a serializable read-write transaction
//!   (`beginTransaction`) pinned to one connection, ended by
//!   `commitTransaction`, `rollbackTransaction`, `closeHandle` or its
//!   lifetime (default 2 s, at most 10 s).
//! - A **staged unit** is a fresh, empty database the adapter created beside
//!   the live one ([`StagedUnit`]). Each batch on it commits on its own; the
//!   live unit changes only when the adapter's [`StagedUnit::commit`] swaps
//!   it in atomically.
//!
//! # Security and budgets
//!
//! Every handle belongs to the [`SessionScope`] of the session that opened
//! it. A call naming another session's handle, a closed or expired one, or
//! an id this process never issued (adapter restarts issue new random ids)
//! finds nothing: `not_found`, with the same message in every case. Handle
//! ids are random UUIDs (122 random bits), never reused.
//!
//! Snapshots and transactions take one slot of their session's budget
//! ([`FIRST_PARTY_MAX_SESSION_HANDLES`]) and one of the process's
//! ([`FIRST_PARTY_MAX_ADAPTER_HANDLES`]); the slots are held by the
//! handle's transaction worker, so they free when the handle ends, whether
//! it is committed, rolled back, closed or expires. When a session's
//! capability is released (the host closed it, or the host went away), its
//! scope is dropped and every handle it still holds is rolled back.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use bookclerk_plugin_abi::{
    granted_lifetime, AdapterExecuteRequest, DbIdentityHighWater, DbPlanStatementKind,
    DbResultSelection, DbUnitHandle, ExecuteReply, IsolationReq, PluginError, SnapshotOptions,
    StagedUnitCommit, TransactionOptions, DEFAULT_SNAPSHOT_MILLIS, DEFAULT_TRANSACTION_MILLIS,
    FIRST_PARTY_MAX_ADAPTER_HANDLES, FIRST_PARTY_MAX_SESSION_HANDLES, HOST_MAX_SNAPSHOT_MILLIS,
    HOST_MAX_TRANSACTION_MILLIS,
};
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine;
use sea_orm::DatabaseConnection;
use tokio::sync::{Mutex, Semaphore};

use crate::session::{
    guest_begin_handle, guest_begin_library_read_view, guest_begin_on_isolated,
    guest_commit_handle, guest_execute_atomic_on_txn_envelope, guest_export_identity_on,
    guest_export_identity_on_txn, guest_import_identity_on, txn_is_live, ConnectionLanes,
    HandleBudget, TxnMode,
};

/// Result of a unit-handle call, with a typed plugin error.
type Result<T> = std::result::Result<T, PluginError>;

/// A fresh database an adapter created for a restore, beside the live unit.
#[async_trait::async_trait]
pub trait StagedUnit: Send + Sync {
    /// Connection to the staged database. Batches on it commit on their own.
    fn connection(&self) -> &DatabaseConnection;

    /// True when this is the host library unit (statements type against the
    /// host bookkeeping schema), false for a plugin database binding.
    fn is_library(&self) -> bool;

    /// Fails unless every constraint of the staged database holds.
    ///
    /// # Errors
    ///
    /// `conflict` naming a violated constraint, or the engine's error.
    async fn assert_constraints(&self) -> Result<()>;

    /// Atomically makes the staged database the live unit, then releases the
    /// staged resources. Afterwards either the whole staged database is live
    /// or the old unit still is.
    ///
    /// # Errors
    ///
    /// Fails when the swap cannot be made; the live unit is then unchanged.
    async fn commit(self: Box<Self>) -> Result<StagedUnitCommit>;

    /// Drops the staged database without touching the live unit.
    ///
    /// # Errors
    ///
    /// Fails when the staged resources cannot be released.
    async fn discard(self: Box<Self>) -> Result<()>;
}

/// The handles of one `AdapterDatabaseSession`: its identity and its share
/// of the handle budget.
///
/// Create one per session the adapter hands out and pass it to every handle
/// call of that session. Dropping it (the session's capability was released)
/// rolls back and closes every handle the session still holds.
#[derive(Debug)]
pub struct SessionScope {
    /// Random key naming the session in the handle table.
    key: Arc<str>,
    /// The session's handle slots ([`FIRST_PARTY_MAX_SESSION_HANDLES`]).
    slots: Arc<Semaphore>,
}

impl Default for SessionScope {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionScope {
    /// A new, empty scope with a fresh random key.
    #[must_use]
    pub fn new() -> Self {
        Self {
            key: Arc::from(uuid::Uuid::new_v4().to_string()),
            slots: Arc::new(Semaphore::new(budget_size(FIRST_PARTY_MAX_SESSION_HANDLES))),
        }
    }

    /// Takes one session slot and one adapter slot for a snapshot or
    /// transaction, waiting until `deadline` at most.
    ///
    /// # Errors
    ///
    /// `unavailable` when a budget stays full until `deadline`.
    async fn take_budget(&self, deadline: tokio::time::Instant) -> Result<HandleBudget> {
        if self.is_closed() {
            return Err(session_closed());
        }
        let full = |which: &str| {
            PluginError::unavailable(format!(
                "the {which} handle budget stayed full; close a snapshot or transaction and try \
                 again"
            ))
        };
        let session = tokio::time::timeout_at(deadline, Arc::clone(&self.slots).acquire_owned())
            .await
            .map_err(|_| full("session"))?
            .map_err(|_| full("session"))?;
        let adapter = tokio::time::timeout_at(deadline, Arc::clone(&ADAPTER_SLOTS).acquire_owned())
            .await
            .map_err(|_| full("adapter"))?
            .map_err(|_| full("adapter"))?;
        Ok(HandleBudget {
            _session: session,
            _adapter: adapter,
        })
    }
}

impl SessionScope {
    /// Closes the session explicitly (`AdapterDatabaseSession.close`): no
    /// new snapshot or transaction opens, calls on its handles answer
    /// `not_found`, and every handle it still holds is rolled back or
    /// discarded now rather than when the capability is released.
    /// Closing twice is a no-op.
    pub async fn close(&self) {
        self.slots.close();
        // The release runs in a task of its own: the handles leave the table
        // before they are released, so a caller that dropped this future
        // midway would otherwise leave staged units undiscarded with nothing
        // left to find them.
        let key = Arc::clone(&self.key);
        if let Err(err) = tokio::spawn(async move { close_scope_handles(&key).await }).await {
            tracing::warn!(error = %err, "releasing a closed session's handles did not finish");
        }
    }

    /// Whether [`Self::close`] ran.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.slots.is_closed()
    }

    /// Refuses a call on a session that [`Self::close`] released, as the
    /// ABI's `close` requires ("further calls fail").
    ///
    /// # Errors
    ///
    /// `invalid_params` once the session is closed.
    pub fn ensure_open(&self) -> Result<()> {
        if self.is_closed() {
            Err(session_closed())
        } else {
            Ok(())
        }
    }
}

/// The refusal of a new handle on a closed session.
fn session_closed() -> PluginError {
    PluginError::invalid_params("the database session is closed")
}

impl Drop for SessionScope {
    fn drop(&mut self) {
        let key = Arc::clone(&self.key);
        // Without a runtime (process teardown) the transaction workers end
        // with it, rolling back as their connections drop.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { close_scope_handles(&key).await });
        }
    }
}

/// A budget's semaphore size.
fn budget_size(slots: u32) -> usize {
    usize::try_from(slots).unwrap_or(usize::MAX)
}

/// The adapter process's handle slots ([`FIRST_PARTY_MAX_ADAPTER_HANDLES`]).
static ADAPTER_SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(budget_size(FIRST_PARTY_MAX_ADAPTER_HANDLES))));

/// What one open handle id stands for.
enum HandleKind {
    /// A backup read view owned by a guest transaction worker. The worker
    /// holds the view's lane or library permit, so both free when the view
    /// ends, closed or expired.
    ReadView {
        /// Guest transaction id of the snapshot.
        txn_id: String,
    },
    /// An `openSnapshot` handle (see [`HandleKind::ReadView`]).
    Snapshot {
        /// Guest transaction id of the snapshot.
        txn_id: String,
        /// When the granted lifetime ends.
        expires: tokio::time::Instant,
    },
    /// A `beginTransaction` handle.
    Transaction {
        /// Guest transaction id of the read-write transaction.
        txn_id: String,
        /// When the granted lifetime ends (no later than the worker's own
        /// expiry, which starts a moment after).
        expires: tokio::time::Instant,
    },
    /// A staged restore unit and its adapter-owned swap.
    Staged(Box<dyn StagedUnit>),
}

/// One open handle: the session that owns it and what it is.
struct HandleEntry {
    /// Key of the owning [`SessionScope`].
    owner: Arc<str>,
    /// The handle's state.
    kind: HandleKind,
}

/// Open handles of this guest process by id.
static HANDLES: LazyLock<Mutex<HashMap<String, HandleEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// What a call on a handle needs, copied out so no lock is held across
/// engine work.
enum HandleTarget {
    /// Read view or snapshot: its snapshot transaction id, and whether it
    /// is a snapshot handle (a lifetime the caller chose) rather than a
    /// backup read view.
    Snapshot(String, bool),
    /// Read-write transaction: its transaction id.
    Transaction(String),
    /// Staged unit: its connection and whether it is the library unit.
    Staged(DatabaseConnection, bool),
}

/// The one answer for a handle this session cannot use: unknown, closed,
/// expired, or another session's (the message never says which).
fn unknown_handle(id: &str) -> PluginError {
    PluginError::not_found(format!("unknown database handle `{id}`"))
}

/// Looks up `id` for `scope`.
///
/// # Errors
///
/// `not_found` when the handle is unknown, closed, or not this session's.
async fn target(scope: &SessionScope, id: &str) -> Result<HandleTarget> {
    if scope.is_closed() {
        return Err(unknown_handle(id));
    }
    let handles = HANDLES.lock().await;
    match handles.get(id) {
        Some(entry) if entry.owner == scope.key => Ok(match &entry.kind {
            HandleKind::ReadView { txn_id } => HandleTarget::Snapshot(txn_id.clone(), false),
            HandleKind::Snapshot { txn_id, .. } => HandleTarget::Snapshot(txn_id.clone(), true),
            HandleKind::Transaction { txn_id, .. } => HandleTarget::Transaction(txn_id.clone()),
            HandleKind::Staged(unit) => {
                HandleTarget::Staged(unit.connection().clone(), unit.is_library())
            }
        }),
        _ => Err(unknown_handle(id)),
    }
}

/// Why a transaction handle's worker is gone: `deadline_exceeded` when its
/// lifetime ended it, `internal` otherwise.
///
/// An expired worker never commits, so that answer says the transaction did
/// not commit (its rollback may still be finishing, so it does not claim
/// that is done). Without that record the worker may have ended because a
/// concurrent `commitTransaction` or `rollbackTransaction` finished it, so
/// the `internal` answer says nothing about the outcome: the call that ended
/// the transaction holds it.
async fn txn_gone(txn_id: &str) -> PluginError {
    if crate::session::txn_expired(txn_id).await {
        PluginError::deadline_exceeded(
            "the transaction's lifetime passed; it did not commit and is being rolled back",
        )
    } else {
        PluginError::internal(
            "the transaction's worker is gone; the call that ended it holds its outcome",
        )
    }
}

/// Removes `id` when `scope` owns it.
async fn take(scope: &SessionScope, id: &str) -> Option<HandleKind> {
    let mut handles = HANDLES.lock().await;
    match handles.get(id) {
        Some(entry) if entry.owner == scope.key => handles.remove(id).map(|entry| entry.kind),
        _ => None,
    }
}

/// Registers a handle that just opened, unless its session closed while it
/// was opening: then the new view, worker or staged unit is released at
/// once rather than left holding its connection, budget slot or files
/// unowned.
///
/// # Arguments
///
/// * `scope` - The session that opened the handle.
/// * `kind` - What the handle holds.
/// * `replaces_in_place` - Whether committing it swaps the live unit in
///   place (staged units only).
///
/// # Errors
///
/// `invalid_params` when the session closed meanwhile, after the release.
async fn register_open(
    scope: &SessionScope,
    kind: HandleKind,
    replaces_in_place: bool,
) -> Result<DbUnitHandle> {
    {
        // Checked under the table lock that `close` sweeps with, so a
        // handle is either swept by `close` or refused here.
        let mut handles = HANDLES.lock().await;
        if !scope.is_closed() {
            let id = uuid::Uuid::new_v4().to_string();
            sweep_expired(&mut handles, tokio::time::Instant::now());
            handles.insert(
                id.clone(),
                HandleEntry {
                    owner: Arc::clone(&scope.key),
                    kind,
                },
            );
            return Ok(DbUnitHandle {
                id,
                replaces_in_place,
            });
        }
    }
    if let Err(err) = release(kind).await {
        tracing::warn!(error = %err, "could not release a handle opened on a closed session");
    }
    Err(session_closed())
}

/// How long an expired snapshot or transaction handle stays listed after
/// its lifetime, so a late call still hears `deadline_exceeded` rather than
/// `not_found`. Past it the entry is dropped: its worker already ended the
/// transaction and freed the budget, and a session that keeps opening
/// short handles and leaving them to expire cannot grow the table.
const EXPIRED_HANDLE_TOMBSTONE: Duration = Duration::from_secs(60);

/// Drops snapshot and transaction entries whose lifetime ended more than
/// [`EXPIRED_HANDLE_TOMBSTONE`] before `now`.
fn sweep_expired(handles: &mut HashMap<String, HandleEntry>, now: tokio::time::Instant) {
    handles.retain(|_, entry| match &entry.kind {
        HandleKind::Snapshot { expires, .. } | HandleKind::Transaction { expires, .. } => {
            now < *expires + EXPIRED_HANDLE_TOMBSTONE
        }
        HandleKind::ReadView { .. } | HandleKind::Staged(_) => true,
    });
}

/// Rolls back and closes every handle `key` still holds.
async fn close_scope_handles(key: &str) {
    let owned: Vec<HandleKind> = {
        let mut handles = HANDLES.lock().await;
        let ids: Vec<String> = handles
            .iter()
            .filter(|(_, entry)| &*entry.owner == key)
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter()
            .filter_map(|id| handles.remove(id).map(|entry| entry.kind))
            .collect()
    };
    for kind in owned {
        if let Err(err) = release(kind).await {
            tracing::warn!(error = %err, "could not release a handle of a closed session");
        }
    }
}

/// Ends a handle's resources: a view, snapshot or transaction rolls back, a
/// staged unit is discarded.
async fn release(kind: HandleKind) -> Result<()> {
    match kind {
        HandleKind::ReadView { txn_id }
        | HandleKind::Snapshot { txn_id, .. }
        | HandleKind::Transaction { txn_id, .. } => crate::session::guest_release_view(txn_id)
            .await
            .map_err(plugin_error_from_engine),
        HandleKind::Staged(unit) => unit.discard().await,
    }
}

/// Opens a consistent, read-only backup view: the shared library connection
/// when `conn` is `None`, otherwise the given binding connection.
///
/// # Errors
///
/// `unavailable` when the library runs in lanes (PostgreSQL) and none frees
/// up within [`VIEW_LANE_WAIT`](crate::VIEW_LANE_WAIT), and the engine's
/// error when the snapshot transaction cannot begin.
pub async fn guest_open_read_view(
    scope: &SessionScope,
    conn: Option<DatabaseConnection>,
) -> Result<DbUnitHandle> {
    let txn_id = match conn {
        None => guest_begin_library_read_view().await?,
        Some(conn) => guest_begin_on_isolated(conn, IsolationReq::ConsistentSnapshot)
            .await
            .map_err(plugin_error_from_engine)?,
    };
    register_open(scope, HandleKind::ReadView { txn_id }, false).await
}

/// [`guest_open_read_view`] on a binding's dedicated connection, holding
/// one of `lanes` while the view is open so the binding's batches and its
/// views never need more connections than its pool has.
///
/// # Errors
///
/// `unavailable` when no lane frees up within
/// [`VIEW_LANE_WAIT`](crate::VIEW_LANE_WAIT), and what
/// [`guest_open_read_view`] returns otherwise.
pub async fn guest_open_read_view_in_lanes(
    scope: &SessionScope,
    conn: DatabaseConnection,
    lanes: &ConnectionLanes,
) -> Result<DbUnitHandle> {
    let lane = lanes.enter_for_view().await?;
    let txn_id = crate::session::guest_begin_snapshot_in_lane(conn, lane)
        .await
        .map_err(plugin_error_from_engine)?;
    register_open(scope, HandleKind::ReadView { txn_id }, false).await
}

/// Where a snapshot or transaction handle runs.
#[derive(Clone, Copy)]
pub enum HandleConnection<'a> {
    /// The shared library connection.
    Library,
    /// A binding's dedicated connection and its lanes.
    Binding(&'a DatabaseConnection, &'a ConnectionLanes),
}

/// Opens an `openSnapshot` handle: one point in time fixed before this
/// returns, `SELECT` only, ended by the adapter when its lifetime passes.
///
/// # Arguments
///
/// * `scope` - The session's handles.
/// * `on` - The library or a binding.
/// * `options` - The requested lifetime (`0` = 30 s, at most 5 minutes).
///
/// # Errors
///
/// `unavailable` when the handle budget or the connections stay busy for
/// the whole lifetime, and the engine's error when the snapshot cannot
/// begin.
pub async fn guest_open_snapshot(
    scope: &SessionScope,
    on: HandleConnection<'_>,
    options: SnapshotOptions,
) -> Result<DbUnitHandle> {
    let lifetime = granted_lifetime(
        options.lifetime_ms,
        DEFAULT_SNAPSHOT_MILLIS,
        HOST_MAX_SNAPSHOT_MILLIS,
    );
    let (txn_id, expires) = begin_handle(
        scope,
        on,
        TxnMode::Req(IsolationReq::ConsistentSnapshot),
        lifetime,
    )
    .await?;
    register_open(scope, HandleKind::Snapshot { txn_id, expires }, false).await
}

/// Opens a `beginTransaction` handle: a serializable read-write transaction
/// on one connection, rolled back by the adapter when its lifetime passes
/// before commit is sent.
///
/// # Arguments
///
/// * `scope` - The session's handles.
/// * `on` - The library or a binding.
/// * `options` - The requested lifetime (`0` = 2 s, at most 10 s); the
///   label goes to the adapter's logs only.
///
/// # Errors
///
/// `unavailable` when the handle budget stays full, `deadline_exceeded`
/// when no connection or writer frees up within the lifetime, and the
/// engine's error when the transaction cannot begin.
pub async fn guest_begin_transaction(
    scope: &SessionScope,
    on: HandleConnection<'_>,
    options: TransactionOptions,
) -> Result<DbUnitHandle> {
    let lifetime = granted_lifetime(
        options.lifetime_ms,
        DEFAULT_TRANSACTION_MILLIS,
        HOST_MAX_TRANSACTION_MILLIS,
    );
    let (txn_id, expires) = begin_handle(scope, on, TxnMode::Serializable, lifetime).await?;
    tracing::debug!(
        label = %options.label.chars().take(64).collect::<String>(),
        lifetime_ms = u64::try_from(lifetime.as_millis()).unwrap_or(u64::MAX),
        "database transaction handle opened"
    );
    register_open(scope, HandleKind::Transaction { txn_id, expires }, false).await
}

/// Takes the budget and begins a snapshot or transaction worker within
/// `lifetime`.
///
/// # Returns
///
/// The worker's transaction id and when the granted lifetime ends.
async fn begin_handle(
    scope: &SessionScope,
    on: HandleConnection<'_>,
    mode: TxnMode,
    lifetime: Duration,
) -> Result<(String, tokio::time::Instant)> {
    let deadline = tokio::time::Instant::now() + lifetime;
    let budget = scope.take_budget(deadline).await?;
    let txn_id = match on {
        HandleConnection::Library => guest_begin_handle(None, None, mode, deadline, budget).await,
        HandleConnection::Binding(conn, lanes) => {
            guest_begin_handle(Some(conn.clone()), Some(lanes), mode, deadline, budget).await
        }
    }?;
    Ok((txn_id, deadline))
}

/// The `engineCode` a typed engine error carries, if any.
pub(crate) fn engine_code(err: &PluginError) -> Option<String> {
    err.details
        .as_ref()
        .and_then(|details| details.get("engineCode"))
        .and_then(|code| code.as_str())
        .map(str::to_string)
}

/// True when a statement error inside a read-write transaction is one a
/// fresh attempt can clear: a serialization failure or deadlock
/// (PostgreSQL), a busy or locked database (SQLite).
fn is_retryable_abort(err: &PluginError) -> bool {
    engine_code(err).is_some_and(|code| bookclerk_db_exec::is_retryable_abort_code(&code))
}

/// What rolling a transaction back after a retryable batch failure found.
#[derive(Debug)]
enum Rollback {
    /// This call's rollback ran and the engine confirmed it.
    Confirmed,
    /// The worker had already ended the transaction (its lifetime passed,
    /// or it was lost) without confirming a rollback to this call; carries
    /// the answer for that end (`deadline_exceeded` or `internal`).
    Gone(PluginError),
    /// The rollback ran and failed.
    Failed(PluginError),
}

/// The answer to a batch that failed with the retryable `err` and closed its
/// transaction handle, given what rolling the transaction back found.
///
/// `transaction_aborted` invites a retry, so it is answered only when this
/// call's rollback is confirmed. When the worker had already ended the
/// transaction the answer is that end's own (`deadline_exceeded` for an
/// expired one). When the rollback failed the transaction still cannot
/// commit (its handle is gone, so nothing sends `COMMIT`), but the
/// connection may still hold it open: the answer is `internal`, which is not
/// retried.
///
/// # Arguments
///
/// * `err` - the batch's retryable engine error.
/// * `rollback` - what the rollback after it found.
///
/// # Returns
///
/// The error the batch answers with.
fn abort_answer(err: PluginError, rollback: Rollback) -> PluginError {
    match rollback {
        Rollback::Gone(gone) => gone,
        Rollback::Confirmed => {
            let mut aborted = PluginError::transaction_aborted(format!(
                "the database rolled the transaction back: {}",
                err.message
            ));
            aborted.details = err.details;
            aborted
        }
        Rollback::Failed(rollback_err) => {
            tracing::error!(
                error = %rollback_err.message,
                "rollback after a retryable abort failed"
            );
            PluginError::internal(format!(
                "the transaction did not commit, but rolling it back after a retryable \
                 failure ({}) failed: {}",
                err.message, rollback_err.message
            ))
        }
    }
}

/// Runs one atomic batch on a handle.
///
/// On a transaction the batch runs inside it without a commit of its own;
/// a batch that fails for a retryable reason (serialization failure,
/// deadlock, busy writer) rolls the whole transaction back and closes the
/// handle before `transaction_aborted` is answered; when that rollback
/// fails the answer is `internal` instead.
///
/// # Errors
///
/// `not_found` for a handle this session cannot use, `invalid_params` for a
/// statement that is not a `SELECT` on a view or snapshot, or for locks or
/// claims on one,
/// `deadline_exceeded` on a transaction whose lifetime passed,
/// `transaction_aborted` or `internal` as above, and the engine's error
/// otherwise.
pub async fn guest_execute_on_handle(
    scope: &SessionScope,
    id: &str,
    mut request: AdapterExecuteRequest,
) -> Result<ExecuteReply> {
    match target(scope, id).await? {
        HandleTarget::Snapshot(txn_id, is_snapshot) => {
            // A read never writes, so it has nothing to exclude; a lock
            // taken on a view would also only pin a reader.
            if !request.locks.is_empty() || !request.skip_locked_statements.is_empty() {
                return Err(PluginError::invalid_params(
                    "a read view or snapshot takes no transaction locks or claims",
                ));
            }
            if let Some(stmt) = request
                .request
                .statements
                .iter()
                .find(|stmt| stmt.kind != DbPlanStatementKind::Select)
            {
                return Err(PluginError::invalid_params(format!(
                    "a read view or snapshot runs SELECT statements only (got {:?})",
                    stmt.kind
                )));
            }
            // A selection other than `rows` runs as an execute, which only a
            // writer takes (SQLite's reader refuses it, PostgreSQL would
            // not): refuse it here so every engine answers the same.
            if let Some(stmt) =
                request
                    .request
                    .statements
                    .iter()
                    .find(|stmt| match stmt.result_selection {
                        DbResultSelection::Rows => false,
                        DbResultSelection::Discard | DbResultSelection::AffectedRows => true,
                    })
            {
                return Err(PluginError::invalid_params(format!(
                    "a read view or snapshot returns rows: a SELECT on it selects rows (got {:?})",
                    stmt.result_selection
                )));
            }
            request.isolation = IsolationReq::NestedSavepoint;
            match guest_execute_atomic_on_txn_envelope(txn_id.clone(), request).await {
                // A snapshot's worker went away: an expired one answers
                // `deadline_exceeded` from its tombstone, a lost one
                // `internal`. A backup read view keeps the engine's answer
                // even past its `VIEW_MAX_LIFETIME` cap.
                Err(err) if is_snapshot && crate::session::is_txn_gone(&err) => {
                    take(scope, id).await;
                    Err(txn_gone(&txn_id).await)
                }
                other => other,
            }
        }
        HandleTarget::Transaction(txn_id) => {
            if !txn_is_live(&txn_id).await {
                take(scope, id).await;
                return Err(txn_gone(&txn_id).await);
            }
            request.isolation = IsolationReq::NestedSavepoint;
            match guest_execute_atomic_on_txn_envelope(txn_id.clone(), request).await {
                Err(err) if is_retryable_abort(&err) => {
                    // Only the call that removes the handle settles the
                    // transaction. When a concurrent commit, rollback or
                    // close removed it first, that call decides the outcome,
                    // so this batch cannot report a rollback.
                    if take(scope, id).await.is_none() {
                        return Err(PluginError::not_found(format!(
                            "transaction handle {id} was ended by another call while this \
                             batch ran; that call's answer is the transaction's outcome"
                        )));
                    }
                    // With the handle removed nothing can commit this
                    // transaction any more, whatever the rollback answers.
                    let rollback = match crate::session::guest_rollback_txn(txn_id.clone())
                        .await
                        .map_err(plugin_error_from_engine)
                    {
                        Ok(true) => Rollback::Confirmed,
                        // The worker ended first (its lifetime passed while
                        // the batch failed, or it was lost): its own
                        // rollback was not confirmed to this call.
                        Ok(false) => Rollback::Gone(txn_gone(&txn_id).await),
                        Err(rollback_err) => Rollback::Failed(rollback_err),
                    };
                    Err(abort_answer(err, rollback))
                }
                // The worker went away while the batch was queued or ran,
                // or between the liveness check and the dispatch: the
                // worker itself recorded whether its lifetime ended it.
                Err(err) if crate::session::is_txn_gone(&err) => {
                    take(scope, id).await;
                    Err(txn_gone(&txn_id).await)
                }
                other => other,
            }
        }
        HandleTarget::Staged(conn, is_library) => {
            request.isolation = IsolationReq::AtomicBatch;
            if is_library {
                crate::session::guest_execute_atomic_on_library(&conn, request).await
            } else {
                crate::session::guest_execute_atomic_on(&conn, request).await
            }
        }
    }
}

/// Commits a transaction handle and closes it.
///
/// # Errors
///
/// `not_found` for a handle this session cannot use, `invalid_params` for a
/// handle that is not a transaction, `deadline_exceeded` when its lifetime
/// passed before commit was sent (rolled back), and the commit outcome
/// otherwise: `outcome_unknown`, `transaction_aborted`, `conflict`.
pub async fn guest_commit_transaction(scope: &SessionScope, id: &str) -> Result<()> {
    // Only the call that removes the handle may send COMMIT: a concurrent
    // close or rollback that removed it first owns its terminal operation.
    // The handle is gone whatever the outcome: committed, rolled back, or
    // unknown (resolved through the receipt, never on this handle).
    let txn_id = match take_transaction(scope, id, "commitTransaction").await? {
        Some(txn_id) => txn_id,
        None => return Err(unknown_handle(id)),
    };
    guest_commit_handle(&txn_id).await
}

/// Rolls a transaction handle back and closes it. Unknown, expired or
/// already-closed handles are success.
///
/// # Errors
///
/// `invalid_params` for a handle that is not a transaction, and the
/// engine's error when the rollback fails.
pub async fn guest_rollback_transaction(scope: &SessionScope, id: &str) -> Result<()> {
    match take_transaction(scope, id, "rollbackTransaction").await? {
        Some(txn_id) => crate::session::guest_release_view(txn_id)
            .await
            .map_err(plugin_error_from_engine),
        None => Ok(()),
    }
}

/// Removes the transaction handle `id` when `scope` owns it, checking
/// owner and kind under one lock of the table.
///
/// # Returns
///
/// The transaction id when this call removed the handle; `None` when the
/// handle is unknown, already closed or another session's.
///
/// # Errors
///
/// `invalid_params` (naming `method`) when the handle is this session's but
/// not a transaction; it stays open.
async fn take_transaction(scope: &SessionScope, id: &str, method: &str) -> Result<Option<String>> {
    let mut handles = HANDLES.lock().await;
    // Checked under the lock `close` sweeps with: a claim that wins the lock
    // before the session closed finishes, a later one does not start.
    if scope.is_closed() {
        return Ok(None);
    }
    match handles.get(id) {
        Some(entry) if entry.owner == scope.key => match &entry.kind {
            HandleKind::Transaction { .. } => match handles.remove(id) {
                Some(HandleEntry {
                    kind: HandleKind::Transaction { txn_id, .. },
                    ..
                }) => Ok(Some(txn_id)),
                _ => Ok(None),
            },
            HandleKind::ReadView { .. } | HandleKind::Snapshot { .. } | HandleKind::Staged(_) => {
                Err(PluginError::invalid_params(format!(
                    "only a transaction handle can be ended with {method}"
                )))
            }
        },
        _ => Ok(None),
    }
}

/// Identity high-water marks as the handle sees them.
///
/// # Errors
///
/// `not_found` for a handle this session cannot use, `invalid_params` for a
/// transaction, or the engine's error.
pub async fn guest_export_handle_identity(
    scope: &SessionScope,
    id: &str,
) -> Result<Vec<DbIdentityHighWater>> {
    match target(scope, id).await? {
        HandleTarget::Snapshot(txn_id, _) => guest_export_identity_on_txn(txn_id)
            .await
            .map_err(plugin_error_from_engine),
        HandleTarget::Staged(conn, _) => guest_export_identity_on(&conn)
            .await
            .map_err(plugin_error_from_engine),
        HandleTarget::Transaction(..) => Err(PluginError::invalid_params(
            "identity is exported from a read view, snapshot or staged unit",
        )),
    }
}

/// Applies identity high-water marks to a staged unit.
///
/// # Errors
///
/// `not_found` for a handle this session cannot use, `invalid_params` for a
/// view, snapshot or transaction, or the engine's error.
pub async fn guest_import_handle_identity(
    scope: &SessionScope,
    id: &str,
    rows: &[DbIdentityHighWater],
) -> Result<()> {
    match target(scope, id).await? {
        HandleTarget::Staged(conn, _) => guest_import_identity_on(&conn, rows)
            .await
            .map_err(plugin_error_from_engine),
        HandleTarget::Snapshot(..) | HandleTarget::Transaction(..) => Err(
            PluginError::invalid_params("identity is imported into a staged unit only"),
        ),
    }
}

/// Fails unless every constraint of the staged unit holds.
///
/// # Errors
///
/// `not_found` for a handle this session cannot use, `invalid_params` for
/// another kind, or the adapter's constraint failure.
pub async fn guest_assert_handle_constraints(scope: &SessionScope, id: &str) -> Result<()> {
    let handles = HANDLES.lock().await;
    match handles.get(id) {
        Some(entry) if entry.owner == scope.key => match &entry.kind {
            HandleKind::Staged(unit) => unit.assert_constraints().await,
            HandleKind::ReadView { .. }
            | HandleKind::Snapshot { .. }
            | HandleKind::Transaction { .. } => Err(PluginError::invalid_params(
                "constraints are asserted on a staged unit only",
            )),
        },
        _ => Err(unknown_handle(id)),
    }
}

/// Swaps a staged unit in and closes its handle.
///
/// # Errors
///
/// `not_found` for a handle this session cannot use, `invalid_params` for
/// another kind (which stays open), or the adapter's swap failure.
pub async fn guest_commit_staged_unit(scope: &SessionScope, id: &str) -> Result<StagedUnitCommit> {
    let unit = {
        let mut handles = HANDLES.lock().await;
        // Checked under the lock `close` sweeps with: a claim after the
        // session closed must not start.
        if scope.is_closed() {
            return Err(unknown_handle(id));
        }
        match handles.remove(id) {
            Some(HandleEntry {
                owner,
                kind: HandleKind::Staged(unit),
            }) if owner == scope.key => unit,
            Some(other) => {
                let refusal = if other.owner == scope.key {
                    PluginError::invalid_params("only a staged unit can be committed")
                } else {
                    unknown_handle(id)
                };
                handles.insert(id.to_string(), other);
                return Err(refusal);
            }
            None => return Err(unknown_handle(id)),
        }
    };
    unit.commit().await
}

/// Releases a read view or snapshot, rolls a transaction back, or discards
/// an uncommitted staged unit. Unknown, expired, already-closed and other
/// sessions' ids are success (and leave another session's handle alone).
///
/// # Errors
///
/// Fails when the transaction cannot be rolled back or the staged unit
/// cannot be dropped.
pub async fn guest_close_handle(scope: &SessionScope, id: &str) -> Result<()> {
    match take(scope, id).await {
        None => Ok(()),
        Some(kind) => release(kind).await,
    }
}

/// Registers a staged unit the adapter just created.
///
/// # Errors
///
/// `invalid_params` when the session closed while the unit was being
/// created; the unit is discarded first.
pub async fn guest_register_staged_unit(
    scope: &SessionScope,
    unit: Box<dyn StagedUnit>,
    replaces_in_place: bool,
) -> Result<DbUnitHandle> {
    register_open(scope, HandleKind::Staged(unit), replaces_in_place).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::{
        DbResultSelection, ExecuteRequest, PluginErrorCode, TypedDbStatement,
    };
    use std::sync::{Arc, Mutex as StdMutex};

    /// A retryable failure whose rollback is confirmed invites a retry and
    /// keeps the engine's details.
    #[test]
    fn a_confirmed_rollback_answers_transaction_aborted() {
        let mut err = PluginError::internal("could not serialize access");
        let mut details = serde_json::Map::new();
        details.insert("sqlstate".into(), "40001".into());
        err.details = Some(details.clone());
        let answer = abort_answer(err, Rollback::Confirmed);
        assert_eq!(
            answer.code,
            PluginErrorCode::TransactionAborted,
            "{answer:?}"
        );
        assert_eq!(answer.details, Some(details));
    }

    /// A retryable failure whose rollback failed is not answered as an
    /// abort: the rollback was never confirmed, so nothing invites a retry.
    #[test]
    fn a_failed_rollback_answers_internal_not_an_abort() {
        let err = PluginError::internal("database is locked");
        let answer = abort_answer(
            err,
            Rollback::Failed(PluginError::internal("disk I/O error")),
        );
        assert_eq!(answer.code, PluginErrorCode::Internal, "{answer:?}");
        assert!(answer.message.contains("did not commit"), "{answer:?}");
        assert!(answer.message.contains("disk I/O error"), "{answer:?}");
    }

    /// A worker that its lifetime ended before this call's rollback ran
    /// confirmed nothing to it: the answer is the expiry, not an abort.
    #[test]
    fn a_rollback_that_found_the_worker_gone_answers_its_end() {
        let err = PluginError::internal("could not serialize access");
        let answer = abort_answer(
            err,
            Rollback::Gone(PluginError::deadline_exceeded("lifetime passed")),
        );
        assert_eq!(answer.code, PluginErrorCode::DeadlineExceeded, "{answer:?}");
    }

    /// Staged unit over an in-memory database that records the swap calls.
    struct MemoryUnit {
        /// The staged database.
        conn: DatabaseConnection,
        /// Whether statements type against the host library schema.
        library: bool,
        /// Calls made on the unit, in order.
        log: Arc<StdMutex<Vec<&'static str>>>,
    }

    #[async_trait::async_trait]
    impl StagedUnit for MemoryUnit {
        fn connection(&self) -> &DatabaseConnection {
            &self.conn
        }

        fn is_library(&self) -> bool {
            self.library
        }

        async fn assert_constraints(&self) -> Result<()> {
            self.log.lock().expect("log").push("assert");
            Ok(())
        }

        async fn commit(self: Box<Self>) -> Result<StagedUnitCommit> {
            self.log.lock().expect("log").push("commit");
            Ok(StagedUnitCommit::default())
        }

        async fn discard(self: Box<Self>) -> Result<()> {
            self.log.lock().expect("log").push("discard");
            Ok(())
        }
    }

    /// A stamped one-statement request against the host schema.
    fn request(op: &str, sql: &str, kind: DbPlanStatementKind) -> AdapterExecuteRequest {
        let req = ExecuteRequest {
            operation_id: op.into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: vec![],
                kind,
                max_rows: 8,
                result_selection: if kind == DbPlanStatementKind::Select {
                    DbResultSelection::Rows
                } else {
                    DbResultSelection::AffectedRows
                },
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        bookclerk_db_exec::stamp_adapter_execute(
            req,
            &bookclerk_library_schema::migrations::host_sql_type_env(),
        )
        .expect("stamp host proofs")
    }

    /// An in-memory database with the host schema.
    async fn memory() -> DatabaseConnection {
        bookclerk_plugin_database_sqlite::open_memory_unchecked()
            .await
            .expect("memory database")
    }

    #[tokio::test]
    async fn a_transaction_gone_without_expiring_was_lost() {
        let err = txn_gone("never-begun").await;
        assert_eq!(err.code, PluginErrorCode::Internal, "{err:?}");
    }

    #[tokio::test]
    async fn a_handle_that_opens_after_its_session_closed_is_refused() {
        let scope = SessionScope::new();
        scope.close().await;
        assert!(scope.is_closed());
        let err = register_open(
            &scope,
            HandleKind::Snapshot {
                txn_id: "never-routed".into(),
                expires: tokio::time::Instant::now(),
            },
            false,
        )
        .await
        .expect_err("closed session");
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
        assert!(!HANDLES
            .lock()
            .await
            .values()
            .any(|entry| entry.owner == scope.key));
        let budget = scope
            .take_budget(tokio::time::Instant::now() + std::time::Duration::from_millis(50))
            .await
            .expect_err("no new handle on a closed session");
        assert_eq!(budget.code, PluginErrorCode::InvalidParams);
    }

    #[test]
    fn expired_handles_leave_the_table_after_their_tombstone() {
        let now = tokio::time::Instant::now();
        let owner: Arc<str> = Arc::from("s");
        let entry = |kind| HandleEntry {
            owner: Arc::clone(&owner),
            kind,
        };
        let mut handles = HashMap::new();
        handles.insert(
            "old-txn".to_string(),
            entry(HandleKind::Transaction {
                txn_id: "t1".into(),
                expires: now,
            }),
        );
        handles.insert(
            "old-snap".to_string(),
            entry(HandleKind::Snapshot {
                txn_id: "t2".into(),
                expires: now,
            }),
        );
        handles.insert(
            "recent".to_string(),
            entry(HandleKind::Transaction {
                txn_id: "t3".into(),
                expires: now + EXPIRED_HANDLE_TOMBSTONE,
            }),
        );
        handles.insert(
            "view".to_string(),
            entry(HandleKind::ReadView {
                txn_id: "t4".into(),
            }),
        );
        sweep_expired(&mut handles, now + EXPIRED_HANDLE_TOMBSTONE);
        let mut left: Vec<&str> = handles.keys().map(String::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, ["recent", "view"]);
    }

    #[tokio::test]
    async fn a_session_holds_at_most_its_budget_of_handles() {
        let scope = SessionScope::new();
        let soon = || tokio::time::Instant::now() + std::time::Duration::from_millis(100);
        let mut held = Vec::new();
        for _ in 0..FIRST_PARTY_MAX_SESSION_HANDLES {
            held.push(scope.take_budget(soon()).await.expect("within budget"));
        }
        let ninth = scope.take_budget(soon()).await.expect_err("over budget");
        assert_eq!(ninth.code, PluginErrorCode::Unavailable);
        let other = SessionScope::new();
        drop(
            other
                .take_budget(soon())
                .await
                .expect("another session has its own budget"),
        );
        held.pop();
        held.push(
            scope
                .take_budget(soon())
                .await
                .expect("a released slot is free again"),
        );
    }

    #[tokio::test]
    async fn unknown_handles_are_not_found_and_close_is_idempotent() {
        let scope = SessionScope::new();
        let id = "no-such-handle";
        let codes = [
            guest_execute_on_handle(
                &scope,
                id,
                request("unknown", "SELECT 1 AS n", DbPlanStatementKind::Select),
            )
            .await
            .map(|_| ())
            .expect_err("execute"),
            guest_export_handle_identity(&scope, id)
                .await
                .map(|_| ())
                .expect_err("export"),
            guest_import_handle_identity(&scope, id, &[])
                .await
                .expect_err("import"),
            guest_assert_handle_constraints(&scope, id)
                .await
                .expect_err("assert"),
            guest_commit_staged_unit(&scope, id)
                .await
                .map(|_| ())
                .expect_err("commit"),
        ]
        .map(|err| err.code);
        assert!(codes.iter().all(|code| *code == PluginErrorCode::NotFound));
        guest_close_handle(&scope, id)
            .await
            .expect("unknown ids close");
    }

    #[tokio::test]
    async fn a_read_view_reads_and_refuses_every_write() {
        let scope = SessionScope::new();
        let view = guest_open_read_view(&scope, Some(memory().await))
            .await
            .expect("open view");
        assert!(!view.replaces_in_place);
        let reply = guest_execute_on_handle(
            &scope,
            &view.id,
            request("view-read", "SELECT 7 AS n", DbPlanStatementKind::Select),
        )
        .await
        .expect("select on a view");
        assert_eq!(reply.statements.len(), 1);
        let write = guest_execute_on_handle(
            &scope,
            &view.id,
            request(
                "view-write",
                "DELETE FROM bookclerk_slots",
                DbPlanStatementKind::Execute,
            ),
        )
        .await
        .expect_err("writes are refused");
        assert_eq!(write.code, PluginErrorCode::InvalidParams);
        guest_export_handle_identity(&scope, &view.id)
            .await
            .expect("identity through the view");
        for err in [
            guest_import_handle_identity(&scope, &view.id, &[])
                .await
                .expect_err("import"),
            guest_assert_handle_constraints(&scope, &view.id)
                .await
                .expect_err("assert"),
            guest_commit_staged_unit(&scope, &view.id)
                .await
                .map(|_| ())
                .expect_err("commit"),
        ] {
            assert_eq!(err.code, PluginErrorCode::InvalidParams);
        }
        guest_close_handle(&scope, &view.id)
            .await
            .expect("close view");
        assert_eq!(
            guest_export_handle_identity(&scope, &view.id)
                .await
                .expect_err("closed")
                .code,
            PluginErrorCode::NotFound
        );
    }

    #[tokio::test]
    async fn a_binding_view_in_lanes_and_its_host_session_run_on_the_binding() {
        let scope = SessionScope::new();
        use bookclerk_plugin_abi::HostAdapterDatabaseSession;
        let conn = memory().await;
        let lanes = ConnectionLanes::for_connection(&conn);
        let view = guest_open_read_view_in_lanes(&scope, conn.clone(), &lanes)
            .await
            .expect("open view in lanes");
        let reply = guest_execute_on_handle(
            &scope,
            &view.id,
            request("lanes-read", "SELECT 3 AS n", DbPlanStatementKind::Select),
        )
        .await
        .expect("select on the view");
        assert_eq!(reply.statements.len(), 1);
        guest_close_handle(&scope, &view.id)
            .await
            .expect("close view");

        let host = crate::host_session_on(conn);
        let reply = host
            .execute(request(
                "lanes-host-write",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('lanes', 1)",
                DbPlanStatementKind::Execute,
            ))
            .await
            .expect("envelope batch on the binding");
        assert_eq!(reply.statements.len(), 1);
    }

    #[tokio::test]
    async fn a_library_staged_unit_runs_batches_then_commits_or_discards() {
        let scope = SessionScope::new();
        let log = Arc::new(StdMutex::new(Vec::new()));
        let unit = MemoryUnit {
            conn: memory().await,
            library: true,
            log: Arc::clone(&log),
        };
        let handle = guest_register_staged_unit(&scope, Box::new(unit), true)
            .await
            .expect("register");
        assert!(handle.replaces_in_place);
        guest_execute_on_handle(
            &scope,
            &handle.id,
            request(
                "staged-write",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('staged', 1)",
                DbPlanStatementKind::Execute,
            ),
        )
        .await
        .expect("write on the staged unit");
        let marks = guest_export_handle_identity(&scope, &handle.id)
            .await
            .expect("export");
        guest_import_handle_identity(&scope, &handle.id, &marks)
            .await
            .expect("import");
        guest_assert_handle_constraints(&scope, &handle.id)
            .await
            .expect("assert");
        let commit = guest_commit_staged_unit(&scope, &handle.id)
            .await
            .expect("commit");
        assert!(commit.unit_ref.is_empty());
        assert_eq!(*log.lock().expect("log"), ["assert", "commit"]);

        let discarded = guest_register_staged_unit(
            &scope,
            Box::new(MemoryUnit {
                conn: memory().await,
                library: false,
                log: Arc::clone(&log),
            }),
            true,
        )
        .await
        .expect("register");
        guest_close_handle(&scope, &discarded.id)
            .await
            .expect("discard");
        assert_eq!(*log.lock().expect("log"), ["assert", "commit", "discard"]);

        // A unit created after its session closed is discarded, never
        // registered, so it can never be committed.
        scope.close().await;
        let refused = guest_register_staged_unit(
            &scope,
            Box::new(MemoryUnit {
                conn: memory().await,
                library: true,
                log: Arc::clone(&log),
            }),
            true,
        )
        .await
        .expect_err("closed session");
        assert_eq!(refused.code, PluginErrorCode::InvalidParams);
        assert_eq!(
            *log.lock().expect("log"),
            ["assert", "commit", "discard", "discard"]
        );
    }
}
