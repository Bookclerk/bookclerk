//! Local SQLite engine for the database plugin (rusqlite SeaORM proxy).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use bookclerk_db_exec::{
    consume_begin_injection, consume_commit_injection, current_batch_scope, current_exec_budget,
    current_read_snapshot, is_txn_broken, note_begin_failed, note_commit_failed,
    note_commit_rolled_back, note_rollback_failed, set_positional_result_columns, txn_broken_err,
    ExecBudget,
};
#[cfg(feature = "host-helpers")]
use bookclerk_library_schema::apply_host_schema;
use bookclerk_plugin_abi::{DbCapabilities, LimitExceeded};
use bookclerk_plugin_sdk::{DbColumn, DbType};
use rusqlite::Connection;
use sea_orm::{
    Database, DatabaseConnection, DbBackend, DbErr, ProxyDatabaseTrait, ProxyExecResult, ProxyRow,
    Statement, Value,
};
use tokio::sync::oneshot;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::OwnedMutexGuard;
use tokio::task::{try_id, Id as TaskId};

/// Warn when a proxied statement takes longer than this many milliseconds.
const SLOW_SQL_WARN_MS: u128 = 250;

/// How long one `BEGIN IMMEDIATE` waits inside SQLite before returning busy.
///
/// The wait runs on a blocking thread. A multi-second timeout occupies that
/// thread while the lock holder still needs the blocking pool to finish and
/// commit, which under `cargo test --workspace` turns into `SQLITE_BUSY`.
const BEGIN_BUSY_SLICE: std::time::Duration = std::time::Duration::from_millis(50);

/// How long [`SqliteProxy::begin`], `COMMIT`, and autocommit statements keep
/// retrying file-lock contention.
///
/// Attempts sleep on the async runtime so the peer transaction can be
/// scheduled. This is the bounded busy contract for two connections on one file.
/// An armed request deadline stops the loop first.
const BEGIN_CONTENTION_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// Pause between `BEGIN IMMEDIATE` attempts after SQLite reports the file is locked.
const BEGIN_CONTENTION_PAUSE: std::time::Duration = std::time::Duration::from_millis(20);

#[derive(Debug)]
/// Shared rusqlite connection plus nested-transaction depth.
struct SqliteState {
    /// Process-wide rusqlite handle used by the SeaORM proxy.
    conn: Connection,
    /// Open transaction nesting (`0` = autocommit; savepoints when `> 1`).
    txn_depth: u32,
    /// Set by the shutdown checkpoint once it has rolled back what was open.
    ///
    /// A statement still queued behind the writer mutex must not run after
    /// that rollback: alone, in autocommit, it would keep half of a batch
    /// whose caller never got its reply. Every later statement, `BEGIN` and
    /// `COMMIT` fails instead.
    closed: bool,
    /// The rollback that failed and still has to be made good, if any.
    fault: Option<TxnFault>,
}

/// What a failed rollback left behind on the writer connection.
///
/// Uncommitted work nobody asked to keep may still be in the open
/// transaction, so no statement may run in it and nothing may commit it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TxnFault {
    /// `ROLLBACK TO SAVEPOINT` failed, so the outer transaction still holds
    /// the savepoint's writes, or a nested level never got its savepoint.
    /// Either way it can only be rolled back as a whole.
    SavepointKept,
    /// The outer `ROLLBACK` failed: the transaction is still open and
    /// belongs to no caller. The next use of the writer rolls it back first.
    RollbackFailed,
}

/// The error for a statement or `COMMIT` in a transaction whose savepoint
/// could not be rolled back.
fn savepoint_kept() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT_ROLLBACK),
        Some("a savepoint could not be rolled back; the whole transaction must roll back".into()),
    )
}

/// The error a writer statement gets after the shutdown checkpoint.
fn closed_for_shutdown() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISUSE),
        Some("the sqlite database is closed for shutdown".into()),
    )
}

impl SqliteState {
    /// Makes sure the writer may be used: it is not closed for shutdown, and
    /// no transaction a failed rollback left open would take the statement in.
    ///
    /// A leftover transaction ([`TxnFault::RollbackFailed`]) is rolled back
    /// here, so the first caller after the failure recovers the writer. While
    /// the engine keeps refusing, every caller gets that error at once.
    ///
    /// # Errors
    ///
    /// Returns a rusqlite error when the writer is closed, the leftover
    /// transaction still cannot be rolled back, or the open transaction is
    /// only good for a rollback.
    fn ready(&mut self) -> rusqlite::Result<()> {
        if self.closed {
            return Err(closed_for_shutdown());
        }
        match self.fault {
            None => Ok(()),
            Some(TxnFault::SavepointKept) => Err(savepoint_kept()),
            Some(TxnFault::RollbackFailed) => {
                self.rollback_root()?;
                tracing::warn!("sqlite rolled back the transaction an earlier rollback left open");
                Ok(())
            }
        }
    }

    /// Ends the engine's open transaction with `ROLLBACK`, recording a
    /// [`TxnFault::RollbackFailed`] when it stays open.
    ///
    /// # Errors
    ///
    /// Returns a rusqlite error when the engine rejects `ROLLBACK` and the
    /// transaction is still open.
    fn rollback_root(&mut self) -> rusqlite::Result<()> {
        // SQLite may already have rolled the transaction back on its own
        // (after a disk-full or I/O error), so `ROLLBACK` finds none: back in
        // autocommit mode, the rollback is done.
        match self.conn.execute_batch("ROLLBACK") {
            Err(err) if !self.conn.is_autocommit() => {
                self.fault = Some(TxnFault::RollbackFailed);
                Err(err)
            }
            _ => {
                self.fault = None;
                Ok(())
            }
        }
    }

    /// Starts `BEGIN IMMEDIATE` or a numbered savepoint; increments `txn_depth`.
    ///
    /// A savepoint level opens even when this fails, because the caller holds
    /// a nested transaction either way and will end it: that end must not be
    /// taken for the outer transaction's. The whole transaction is then only
    /// good for a rollback ([`TxnFault::SavepointKept`]).
    ///
    /// # Errors
    ///
    /// Returns a rusqlite error when the writer is not [`Self::ready`] or the
    /// engine rejects `BEGIN` or `SAVEPOINT`.
    fn begin(&mut self) -> rusqlite::Result<()> {
        if self.txn_depth > 0 && !self.closed {
            let opened = self.ready().and_then(|()| {
                self.conn
                    .execute_batch(&format!("SAVEPOINT sp_{}", self.txn_depth))
            });
            if opened.is_err() {
                self.fail_nested();
            } else {
                self.txn_depth += 1;
            }
            return opened;
        }
        self.ready()?;
        // Depth can be 0 while SQLite still has a transaction open when a
        // previous attempt ended without COMMIT/ROLLBACK (a dropped BEGIN
        // whose cleanup flag was already clear). The next BEGIN would fail
        // immediately with "cannot start a transaction within a transaction",
        // which redeem maps to HTTP 400. That work was not committed; roll
        // it back and start clean.
        if !self.conn.is_autocommit() {
            self.rollback_root()?;
        }
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        self.txn_depth += 1;
        Ok(())
    }

    /// Opens a nested level that has no savepoint, which leaves the whole
    /// transaction only good for a rollback.
    fn fail_nested(&mut self) {
        self.txn_depth += 1;
        self.fault.get_or_insert(TxnFault::SavepointKept);
    }

    /// Commits the outer transaction or releases the innermost savepoint; no-op at depth 0.
    ///
    /// # Errors
    ///
    /// Returns a rusqlite error when the engine rejects `COMMIT` or
    /// `RELEASE`, or a savepoint of this transaction could not be rolled back.
    fn commit(&mut self) -> rusqlite::Result<()> {
        if self.closed {
            return Err(closed_for_shutdown());
        }
        if self.txn_depth == 0 {
            return Ok(());
        }
        self.ready()?;
        if self.txn_depth == 1 {
            self.conn.execute_batch("COMMIT")?;
        } else {
            self.conn
                .execute_batch(&format!("RELEASE SAVEPOINT sp_{}", self.txn_depth - 1))?;
        }
        self.txn_depth -= 1;
        Ok(())
    }

    /// Rolls back the outer transaction or the innermost savepoint; no-op at depth 0.
    ///
    /// The level always ends, failed or not, so the caller's lease on the
    /// writer is released when its transaction is over. A failure is kept as
    /// a [`TxnFault`]: nothing runs in, or commits, what is left open.
    ///
    /// # Errors
    ///
    /// Returns a rusqlite error when the engine rejects `ROLLBACK` or savepoint cleanup.
    fn rollback(&mut self) -> rusqlite::Result<()> {
        if self.txn_depth == 0 {
            return Ok(());
        }
        self.txn_depth -= 1;
        if self.txn_depth == 0 {
            return self.rollback_root();
        }
        if self.fault.is_some() {
            // The outer rollback undoes this level too.
            return Ok(());
        }
        let name = format!("sp_{}", self.txn_depth);
        let undone = self.conn.execute_batch(&format!(
            "ROLLBACK TO SAVEPOINT {name}; RELEASE SAVEPOINT {name}"
        ));
        if undone.is_err() {
            self.fault = Some(TxnFault::SavepointKept);
        }
        undone
    }
}

/// The fault an injected `begin()` failure records (tests).
const INJECTED_BEGIN: &str = "injected begin failure";

/// Exclusive connection lease for an open SeaORM transaction.
struct TxnLease {
    /// Held until the outer transaction ends so other tasks cannot interleave statements.
    _guard: OwnedMutexGuard<()>,
    /// Who opened the transaction; only it may run statements in it.
    owner: LeaseOwner,
}

/// The caller that holds the writer's transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaseOwner {
    /// An atomic batch ([`bookclerk_db_exec::current_batch_scope`]): only
    /// that batch, not other futures on its task, joins the transaction.
    Batch(u64),
    /// Code outside a batch scope: the Tokio task (`None` under
    /// `#[tokio::test]` `block_on`).
    Task(Option<TaskId>),
}

impl LeaseOwner {
    /// The caller running now.
    fn current() -> Self {
        match current_batch_scope() {
            Some(id) => Self::Batch(id),
            None => Self::Task(try_id()),
        }
    }
}

/// A root `begin()` that opened no transaction, whose end is still to come.
///
/// SeaORM hands the caller a transaction whatever `begin()` did, and calls
/// the proxy's rollback when a `begin()` is cancelled, so an end arrives for
/// a transaction that never opened. It is matched to this entry and so never
/// reaches the writer, where another caller's transaction may be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UnopenedTxn {
    /// Who called `begin()`.
    owner: LeaseOwner,
    /// The `begin()` was dropped before it answered: its end follows at
    /// once, ahead of the end of any transaction `owner` has open.
    cancelled: bool,
}

/// One root `begin()` on its way to the writer.
///
/// Dropping it without [`Self::opened`] or [`Self::failed`] means the
/// `begin()` was cancelled.
struct RootBegin<'a> {
    /// The proxy the transaction opens on.
    proxy: &'a SqliteProxy,
    /// The `begin()` has answered, so nothing is left to record on drop.
    answered: bool,
}

impl<'a> RootBegin<'a> {
    /// Starts a root `begin()`.
    fn new(proxy: &'a SqliteProxy) -> Self {
        Self {
            proxy,
            answered: false,
        }
    }

    /// The writer's transaction is open and `gate` is held for the caller
    /// running now until it ends.
    fn opened(mut self, gate: OwnedMutexGuard<()>) {
        *self.proxy.lock_lease() = Some(TxnLease {
            _guard: gate,
            owner: LeaseOwner::current(),
        });
        self.answered = true;
    }

    /// The `begin()` answers without a transaction, for the reason `err`.
    fn failed(mut self, err: impl std::fmt::Display) {
        note_begin_failed(err);
        self.record(false);
        self.answered = true;
    }

    /// Leaves an entry for the end that is still to come.
    fn record(&self, cancelled: bool) {
        self.proxy.lock_unopened().push(UnopenedTxn {
            owner: LeaseOwner::current(),
            cancelled,
        });
    }
}

impl Drop for RootBegin<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.record(true);
        }
    }
}

/// Held for the duration of one statement so it cannot run inside another
/// task's open transaction on this shared connection.
enum StatementPermit {
    /// This task already holds the exclusive transaction lease.
    OwnedByTxn,
    /// Short-lived gate lock for a statement outside an open transaction.
    Transient(#[allow(dead_code)] OwnedMutexGuard<()>),
}

/// SeaORM proxy over a shared rusqlite connection.
pub struct SqliteProxy {
    /// Shared rusqlite state (connection + transaction depth).
    conn: Arc<Mutex<SqliteState>>,
    /// Serializes top-level transactions and statements from other tasks.
    txn_gate: Arc<AsyncMutex<()>>,
    /// Current exclusive transaction lease, if a task has begun one.
    txn_lease: Arc<Mutex<Option<TxnLease>>>,
    /// Root `begin()` calls that opened nothing and have not been ended.
    unopened: Mutex<Vec<UnopenedTxn>>,
    /// Budget installed when this connection's exclusive lease is acquired.
    budget: Arc<Mutex<Arc<ExecBudget>>>,
    /// Read connections for autocommit queries (WAL library files only).
    readers: Option<Arc<ReaderPool>>,
    /// Read transactions open on a pooled reader, by read-only batch id
    /// ([`current_read_snapshot`]). Not by Tokio task: concurrent batches can
    /// share one task.
    snapshots: Mutex<HashMap<u64, ReadSnapshot>>,
}

/// A read-only batch's transaction, open on one pooled reader.
struct ReadSnapshot {
    /// The reader, shared with a query running on the blocking pool.
    conn: Arc<Mutex<SnapshotConn>>,
    /// `begin` calls not yet matched by `commit` or `rollback`.
    depth: u32,
}

/// A reader checked out of the pool for one read transaction.
///
/// Dropping it rolls back whatever the reader still has open and returns it,
/// and then its permit, to the pool, so a batch that never ends cleanly
/// (a cancelled caller, a query still on the blocking pool) loses nothing.
struct SnapshotConn {
    /// The reader; `None` only while it goes back to the pool.
    reader: Option<ReaderConn>,
    /// Pool the reader returns to.
    pool: Arc<ReaderPool>,
    /// Slot of the reader in the pool, released after the reader is back.
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl SnapshotConn {
    /// Runs `sql` (`BEGIN`, `COMMIT` or `ROLLBACK`) on the reader.
    ///
    /// # Errors
    ///
    /// Returns the engine error.
    fn batch(&self, sql: &str) -> rusqlite::Result<()> {
        match self.reader.as_ref() {
            Some(reader) => reader.conn.execute_batch(sql),
            None => Ok(()),
        }
    }
}

impl Drop for SnapshotConn {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            if !reader.conn.is_autocommit() {
                let _ = reader.conn.execute_batch("ROLLBACK");
            }
            *reader.budget.lock().unwrap_or_else(|e| e.into_inner()) = ExecBudget::unlimited();
            self.pool
                .idle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(reader);
        }
    }
}

impl SqliteProxy {
    /// Wraps an already-opened rusqlite connection for SeaORM proxy queries.
    ///
    /// Call after the host applies schema (see [`open`] / [`open_memory`]).
    ///
    /// # Errors
    ///
    /// Returns when this connection refuses the query-deadline progress
    /// handler. rusqlite 0.38+ returns that error when the handle is not owned
    /// by this [`Connection`], which would leave statements without a deadline.
    pub fn new(mut conn: Connection) -> rusqlite::Result<Self> {
        // TRUNCATE journal serializes writers. Each attempt waits only
        // [`BEGIN_BUSY_SLICE`]; [`SqliteProxy::begin`] and autocommit
        // statements retry on the async runtime up to
        // [`BEGIN_CONTENTION_BUDGET`] so a peer can commit.
        let _ = conn.busy_timeout(BEGIN_BUSY_SLICE);
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
        let budget = Arc::new(Mutex::new(ExecBudget::unlimited()));
        let handler_budget = Arc::clone(&budget);
        conn.progress_handler(
            250,
            Some(move || {
                handler_budget
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .interrupted()
            }),
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(SqliteState {
                conn,
                txn_depth: 0,
                closed: false,
                fault: None,
            })),
            txn_gate: Arc::new(AsyncMutex::new(())),
            txn_lease: Arc::new(Mutex::new(None)),
            unopened: Mutex::new(Vec::new()),
            budget,
            readers: None,
            snapshots: Mutex::new(HashMap::new()),
        })
    }

    /// Adds a read pool so autocommit queries stop queueing behind the writer.
    ///
    /// Only for a WAL database: under a rollback journal a reader would block
    /// the writer's `COMMIT` instead.
    fn with_readers(mut self, readers: ReaderPool) -> Self {
        self.readers = Some(Arc::new(readers));
        self
    }

    /// Locks the open read transactions, recovering from a poisoned mutex.
    fn lock_snapshots(&self) -> std::sync::MutexGuard<'_, HashMap<u64, ReadSnapshot>> {
        self.snapshots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The read-only batch this call belongs to, when this file serves them.
    ///
    /// `None` without a read pool: the hint is then ignored and the batch
    /// runs on the writer like any other.
    fn read_batch(&self) -> Option<u64> {
        self.readers.as_ref().and(current_read_snapshot())
    }

    /// The reader holding batch `id`'s open read transaction, if any.
    fn snapshot_conn(&self, id: u64) -> Option<Arc<Mutex<SnapshotConn>>> {
        self.lock_snapshots()
            .get(&id)
            .map(|snap| Arc::clone(&snap.conn))
    }

    /// Counts a nested `begin` inside batch `id`'s read transaction.
    ///
    /// # Returns
    ///
    /// `false` when the batch has no read transaction open.
    fn nest_snapshot(&self, id: u64) -> bool {
        match self.lock_snapshots().get_mut(&id) {
            Some(snap) => {
                snap.depth = snap.depth.saturating_add(1);
                true
            }
            None => false,
        }
    }

    /// Opens batch `id`'s read transaction on a pooled reader.
    ///
    /// Waits for a free reader, never for the writer: a deferred `BEGIN`
    /// takes no lock, and the first read fixes the batch's WAL snapshot.
    /// A failure is noted on the task like a failed writer `BEGIN`.
    async fn begin_snapshot(&self, id: u64, pool: &Arc<ReaderPool>) {
        let budget = current_exec_budget().unwrap_or_else(ExecBudget::unlimited);
        let conn = match pool.checkout(&budget).await {
            Ok(conn) => conn,
            Err(err) => {
                note_begin_failed(err.to_string());
                return;
            }
        };
        if let Err(err) = conn.batch("BEGIN") {
            note_begin_failed(format_rusqlite_error(&err));
            tracing::error!(error = %err, "sqlite read begin failed");
            return;
        }
        self.lock_snapshots().insert(
            id,
            ReadSnapshot {
                conn: Arc::new(Mutex::new(conn)),
                depth: 1,
            },
        );
    }

    /// Ends one level of the current read-only batch's read transaction.
    ///
    /// The outermost end commits (or, when `commit` is false or the batch
    /// failed, rolls back) and returns the reader to the pool.
    ///
    /// A rollback does not wait for a statement still running on the
    /// reader: that statement holds its own handle, and the reader rolls
    /// back and goes back to the pool when the last handle drops.
    ///
    /// # Returns
    ///
    /// `false` outside a read-only batch, so the call is the writer's. A
    /// read-only batch whose `BEGIN` failed has no read transaction and
    /// still answers `true`: it never touches the writer, which another
    /// batch may be using.
    fn end_snapshot(&self, commit: bool) -> bool {
        let Some(key) = self.read_batch() else {
            return false;
        };
        let ended = {
            let mut snapshots = self.lock_snapshots();
            let Some(snap) = snapshots.get_mut(&key) else {
                return true;
            };
            snap.depth = snap.depth.saturating_sub(1);
            if snap.depth > 0 {
                return true;
            }
            snapshots.remove(&key)
        };
        if let Some(snap) = ended {
            if commit && !is_txn_broken() {
                let conn = snap.conn.lock().unwrap_or_else(|e| e.into_inner());
                if let Err(err) = conn.batch("COMMIT") {
                    note_commit_failed(format_rusqlite_error(&err));
                    tracing::error!(error = %err, "sqlite read commit failed");
                }
            }
            // Dropping the last handle rolls back what is left and returns
            // the reader to the pool.
        }
        true
    }

    /// Runs `statement` inside a read-only batch's read transaction.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the statement would write (a read-only batch
    /// must not), the engine rejects it, or a result cap is hit.
    async fn query_in_snapshot(
        conn: Arc<Mutex<SnapshotConn>>,
        statement: Statement,
    ) -> std::result::Result<Vec<ProxyRow>, DbErr> {
        let budget = current_exec_budget().unwrap_or_else(ExecBudget::unlimited);
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let Some(reader) = conn.reader.as_ref() else {
                return Err(DbErr::Custom(
                    "sqlite read transaction already ended".into(),
                ));
            };
            *reader.budget.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&budget);
            budget.reset_rows_seen();
            run_query(&reader.conn, &statement, &budget, ReadRoute::Reader)?
                .ok_or_else(snapshot_write_err)
        })
        .await
        .map_err(|err| DbErr::Custom(format!("sqlite read task failed: {err}")))?
    }

    /// True when this task holds the writer's open transaction.
    fn task_owns_lease(&self) -> bool {
        self.lock_lease()
            .as_ref()
            .is_some_and(|lease| Self::same_task(lease.owner))
    }

    /// Copies the current request budget onto this connection.
    ///
    /// Called on `BEGIN` and on autocommit statements so catalog snapshots
    /// taken before `BEGIN IMMEDIATE` use this attempt's cap (and
    /// `suspend_execute_row_cap`), not a leftover from a prior atomic on the
    /// same proxy.
    fn install_request_budget(&self) {
        let next = current_exec_budget().unwrap_or_else(ExecBudget::unlimited);
        *self.budget.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    /// Budget installed on this connection (cloned for `spawn_blocking`).
    fn connection_budget(&self) -> Arc<ExecBudget> {
        self.budget
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// True when the caller running now owns a lease held by `owner`.
    ///
    /// A batch's lease belongs to that batch alone. A lease taken outside a
    /// batch belongs to its task, which also covers a batch that task runs
    /// inside its own open transaction.
    fn same_task(owner: LeaseOwner) -> bool {
        match owner {
            LeaseOwner::Batch(id) => current_batch_scope() == Some(id),
            LeaseOwner::Task(task) => Self::same_tokio_task(task),
        }
    }

    /// True when `owner` is this Tokio task, or both sides lack a task id (sync tests).
    fn same_tokio_task(owner: Option<TaskId>) -> bool {
        match (owner, try_id()) {
            (Some(a), Some(b)) => a == b,
            // `#[tokio::test]` drives the body with `block_on`, which has no
            // task id. Sequential statements in that context own the lease.
            (None, None) => true,
            _ => false,
        }
    }

    /// Locks the rusqlite state, recovering from a poisoned mutex.
    fn lock_state(&self) -> std::sync::MutexGuard<'_, SqliteState> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Locks the transaction lease, recovering from a poisoned mutex.
    fn lock_lease(&self) -> std::sync::MutexGuard<'_, Option<TxnLease>> {
        self.txn_lease.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Locks the unopened transactions, recovering from a poisoned mutex.
    fn lock_unopened(&self) -> std::sync::MutexGuard<'_, Vec<UnopenedTxn>> {
        self.unopened.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the `commit` or `rollback` running now ends the writer's
    /// transaction, rather than one whose `begin()` opened nothing.
    ///
    /// The caller is matched to its own transactions first, innermost first.
    /// One that has none ends a transaction that began on another task, and
    /// SeaORM does not say which. It is taken for an unopened one while any is
    /// left, which fails closed: an open transaction's `COMMIT` is reported
    /// failed and its end waits until the last unopened one ends. The
    /// opposite guess would run another caller's statements in autocommit.
    fn ends_open_txn(&self) -> bool {
        let lease = self.lock_lease().as_ref().map(|lease| lease.owner);
        let holds_lease = lease.is_some_and(Self::same_task);
        let mut unopened = self.lock_unopened();
        let ended = unopened
            .iter()
            .rposition(|txn| Self::same_task(txn.owner) && (txn.cancelled || !holds_lease))
            .or_else(|| (!holds_lease && !unopened.is_empty()).then_some(0));
        match ended {
            Some(at) => {
                unopened.remove(at);
                false
            }
            None => lease.is_some(),
        }
    }

    /// Drops the exclusive lease once transaction depth returns to zero.
    fn release_lease_if_idle(&self, depth: u32) {
        if depth == 0 {
            *self.lock_lease() = None;
        }
    }

    /// True when the armed request deadline has elapsed.
    fn begin_deadline_expired(&self) -> bool {
        self.connection_budget().deadline_expired()
    }

    /// True when another busy attempt may still finish inside the budget and deadline.
    fn begin_may_retry(&self, started: Instant) -> bool {
        started.elapsed() < BEGIN_CONTENTION_BUDGET && !self.begin_deadline_expired()
    }

    /// Pause before the next busy attempt, never longer than the armed deadline.
    fn begin_retry_pause(&self) -> std::time::Duration {
        let Some(left_ms) = self.connection_budget().remaining_ms() else {
            return BEGIN_CONTENTION_PAUSE;
        };
        BEGIN_CONTENTION_PAUSE.min(std::time::Duration::from_millis(left_ms))
    }

    /// Wait until this task may use the shared connection.
    ///
    /// SeaORM sends every statement through the same proxy, so a `BEGIN` from
    /// one task would otherwise include other tasks' queries in that SQLite
    /// transaction. Nested `begin` from the owning task uses savepoints.
    async fn acquire_for_statement(&self) -> StatementPermit {
        {
            let lease = self.lock_lease();
            if let Some(l) = lease.as_ref() {
                if Self::same_task(l.owner) {
                    return StatementPermit::OwnedByTxn;
                }
            }
        }
        StatementPermit::Transient(self.txn_gate.clone().lock_owned().await)
    }

    /// Decides whether a failed autocommit statement may run again.
    ///
    /// Only file-lock contention outside this task's transaction qualifies.
    /// SQLite rolls the implicit transaction back on `SQLITE_BUSY`, so nothing
    /// took effect. A statement inside an open transaction is never repeated.
    /// A raised session cancel flag or an elapsed request deadline stops the
    /// retries with the same errors the atomic session reports, so callers
    /// see a cancel or deadline rather than a raw busy error.
    ///
    /// # Errors
    ///
    /// Returns the error to hand back when the statement must not run again:
    /// `err` itself, or a cancelled / deadline-exceeded error.
    fn autocommit_retry(
        &self,
        permit: &StatementPermit,
        err: DbErr,
        started: Instant,
    ) -> std::result::Result<(), DbErr> {
        if !matches!(permit, StatementPermit::Transient(_)) || !is_lock_contention_db_err(&err) {
            return Err(err);
        }
        if let Some(stop) = self.autocommit_interrupt() {
            tracing::debug!(error = %err, stop = %stop, "sqlite autocommit retry stopped");
            return Err(stop);
        }
        if started.elapsed() >= BEGIN_CONTENTION_BUDGET {
            return Err(err);
        }
        tracing::debug!(error = %err, "sqlite autocommit statement waiting for the file lock");
        Ok(())
    }

    /// The error that stops an autocommit retry now, if the session was
    /// cancelled or its request deadline has passed.
    ///
    /// Checked after a failed attempt and again after the pause before the
    /// next one, so a cancel or deadline that arrives while waiting never lets
    /// the statement run.
    fn autocommit_interrupt(&self) -> Option<DbErr> {
        budget_interrupt(&self.connection_budget())
    }

    /// Runs one query attempt on the writer connection, on the blocking pool.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the engine rejects the statement or a result cap is hit.
    async fn query_attempt(
        &self,
        statement: Statement,
    ) -> std::result::Result<Vec<ProxyRow>, DbErr> {
        let conn = self.conn.clone();
        let budget = self.connection_budget();
        budget.reset_rows_seen();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|e| DbErr::Custom(format!("sqlite mutex poisoned: {e}")))?;
            conn.ready().map_err(rusqlite_db_err)?;
            run_query(&conn.conn, &statement, &budget, ReadRoute::Writer)?
                .ok_or_else(|| DbErr::Custom("sqlite writer declined a query".into()))
        })
        .await
        .map_err(|err| DbErr::Custom(format!("sqlite query task failed: {err}")))?
    }

    /// Serves an autocommit query from the read pool when it can.
    ///
    /// Only a statement outside this task's open transaction qualifies, and
    /// only when SQLite reports it read-only. Each read starts its own WAL
    /// snapshot, so it sees every transaction committed before it began and
    /// never waits for the writer. A statement that writes is handed back
    /// (`Ok(None)`) for the writer connection.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the engine rejects the statement, a result cap
    /// is hit, or a cancel or deadline stops a contended retry.
    async fn query_on_reader(
        &self,
        statement: &Statement,
    ) -> std::result::Result<Option<Vec<ProxyRow>>, DbErr> {
        let Some(pool) = self.readers.as_ref() else {
            return Ok(None);
        };
        // A read-only batch never joins the writer's transaction, even one
        // that looks like its own (concurrent batches can share a task).
        if self.read_batch().is_none() && self.task_owns_lease() {
            return Ok(None);
        }
        // The task's own budget, not the writer's slot: reads run beside other
        // tasks' statements, so nothing shared may carry this request's caps.
        let budget = current_exec_budget().unwrap_or_else(ExecBudget::unlimited);
        let started = Instant::now();
        loop {
            match pool.query(statement.clone(), Arc::clone(&budget)).await {
                Err(err) if is_lock_contention_db_err(&err) => {
                    if let Some(stop) = budget_interrupt(&budget) {
                        return Err(stop);
                    }
                    if started.elapsed() >= BEGIN_CONTENTION_BUDGET {
                        return Err(err);
                    }
                    tokio::time::sleep(BEGIN_CONTENTION_PAUSE).await;
                }
                other => return other,
            }
        }
    }

    /// Runs one execute attempt on the blocking pool.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the engine rejects the statement.
    async fn execute_attempt(
        &self,
        statement: Statement,
    ) -> std::result::Result<ProxyExecResult, DbErr> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let sql_summary = summarize_sql(&statement.sql);
            let bind_count = statement.values.as_ref().map_or(0usize, |v| v.0.len());
            let started = Instant::now();
            let mut conn = conn
                .lock()
                .map_err(|e| DbErr::Custom(format!("sqlite mutex poisoned: {e}")))?;
            conn.ready().map_err(rusqlite_db_err)?;
            let binds = statement_binds(&statement);
            // The connection's statement cache keeps the prepared form, so
            // an execute-many statement run once per set, or a full
            // multi-row chunk sent again, is compiled once.
            conn.conn
                .prepare_cached(&statement.sql)
                .and_then(|mut prepared| prepared.execute(rusqlite::params_from_iter(binds.iter())))
                .map_err(rusqlite_db_err)?;
            let elapsed_ms = started.elapsed().as_millis();
            let rows_affected = conn.conn.changes();
            if elapsed_ms >= SLOW_SQL_WARN_MS {
                tracing::warn!(
                    op = "execute",
                    elapsed_ms,
                    rows_affected,
                    bind_count,
                    sql = %sql_summary,
                    "slow sqlite execute"
                );
            } else {
                tracing::debug!(
                    op = "execute",
                    elapsed_ms,
                    rows_affected,
                    bind_count,
                    sql = %sql_summary,
                    "sqlite execute"
                );
            }
            Ok(ProxyExecResult {
                last_insert_id: conn.conn.last_insert_rowid() as u64,
                rows_affected,
            })
        })
        .await
        .map_err(|err| DbErr::Custom(format!("sqlite execute task failed: {err}")))?
    }
}

/// Which connection runs a query, and so whether it may decline one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadRoute {
    /// The writer connection runs every statement it is given.
    Writer,
    /// A pooled reader runs only statements SQLite reports read-only.
    Reader,
}

/// Rows a streamed read sends in one page, at most.
const STREAMED_PAGE_ROWS: usize = 64;

/// Row bytes ([`bookclerk_db_exec::proxy_row_payload_len`]) after which a
/// streamed read sends its page.
const STREAMED_PAGE_BYTES: usize = 64 * 1024;

/// The error a streamed read stops with once its reader has gone away.
fn streamed_reader_gone() -> DbErr {
    DbErr::Custom("cancelled: the streamed read's reader went away".into())
}

/// Prepares and runs one query on `conn`, materializing rows under the
/// negotiated cell, byte and row caps.
///
/// # Returns
///
/// The rows, or `None` when `route` is [`ReadRoute::Reader`] and the statement
/// would write (it is then not run at all).
///
/// # Errors
///
/// Returns [`DbErr`] when the engine rejects the statement or a result cap is hit.
fn run_query(
    conn: &Connection,
    statement: &Statement,
    budget: &ExecBudget,
    route: ReadRoute,
) -> std::result::Result<Option<Vec<ProxyRow>>, DbErr> {
    let sql_summary = summarize_sql(&statement.sql);
    let bind_count = statement.values.as_ref().map_or(0usize, |v| v.0.len());
    let started = Instant::now();
    let mut stmt = conn.prepare(&statement.sql).map_err(rusqlite_db_err)?;
    if route == ReadRoute::Reader && !stmt.readonly() {
        return Ok(None);
    }
    let binds = statement_binds(statement);
    let names: Vec<String> = (0..stmt.column_count())
        .map(|i| stmt.column_name(i).unwrap_or("").to_string())
        .collect();
    let mut seen_names = HashSet::new();
    for name in &names {
        if !name.is_empty() && !seen_names.insert(name.as_str()) {
            return Err(DbErr::Custom(format!("duplicate column name `{name}`")));
        }
    }
    let decltypes: Vec<Option<String>> = stmt
        .columns()
        .map(|c| c.decl_type().map(str::to_ascii_uppercase))
        .collect();
    let positional: Vec<DbColumn> = names
        .iter()
        .zip(decltypes.iter())
        .map(|(name, decl)| DbColumn {
            name: name.clone(),
            db_type: db_type_from_decl(decl.as_deref()),
        })
        .collect();
    budget.set_positional_columns(positional.clone());
    set_positional_result_columns(positional);
    let mut rows = stmt
        .query(rusqlite::params_from_iter(binds.iter()))
        .map_err(rusqlite_db_err)?;
    let caps = DbCapabilities::advertised_sqlite();
    let cell_cap = usize::try_from(caps.max_cell_bytes).unwrap_or(usize::MAX);
    // The attempt's negotiated result byte cap: `maxResultBytes` for an
    // inline execute, `maxStreamedResultBytes` for a streamed one. An
    // in-process query that no typed budget scopes (host-authored
    // store reads in tests, migrations, restore checks) is held to
    // the streamed budget, so an unbounded result cannot exhaust the
    // adapter.
    let byte_cap = match budget.raw_query_byte_cap() {
        0 => caps.max_streamed_result_bytes,
        cap => cap,
    };
    // A streamed read takes the request's page sink and sends its rows a
    // page at a time, blocking while the reader is behind, so this thread
    // never holds more than a page of a large result.
    let pages = budget.take_row_pages();
    let mut out = Vec::new();
    let mut page_bytes = 0usize;
    let mut row_count = 0usize;
    let mut result_bytes = 0usize;
    while let Some(row) = rows.next().map_err(|err| {
        // The progress handler stops the statement once the reader is gone.
        if budget.streamed_reader_gone() {
            streamed_reader_gone()
        } else {
            rusqlite_db_err(err)
        }
    })? {
        let mut values = BTreeMap::new();
        for (i, name) in names.iter().enumerate() {
            let v: rusqlite::types::Value = row.get(i).map_err(rusqlite_db_err)?;
            let decl = decltypes.get(i).and_then(Option::as_deref);
            values.insert(name.clone(), rusqlite_to_sea(v, decl, name));
        }
        if caps.max_cell_bytes > 0 {
            for (name, value) in &values {
                let n = bookclerk_db_exec::sea_cell_utf8_len(value);
                if n > cell_cap {
                    return Err(DbErr::Custom(format!(
                        "{} (column `{name}`)",
                        LimitExceeded::new(
                            "maxCellBytes",
                            u64::from(caps.max_cell_bytes),
                            u64::try_from(n).unwrap_or(u64::MAX),
                        )
                        .to_message()
                    )));
                }
            }
        }
        let nbytes = bookclerk_db_exec::proxy_row_payload_len(values.values());
        bookclerk_db_exec::note_encoded_result_bytes(&mut result_bytes, nbytes, byte_cap)?;
        out.push(ProxyRow { values });
        row_count = row_count.saturating_add(1);
        if budget.note_row() {
            return Err(DbErr::Custom(
                LimitExceeded::new(
                    "maxResultRows",
                    u64::try_from(budget.raw_query_row_cap()).unwrap_or(u64::MAX),
                    u64::try_from(row_count).unwrap_or(u64::MAX),
                )
                .to_message(),
            ));
        }
        if let Some(pages) = pages.as_ref() {
            page_bytes = page_bytes.saturating_add(nbytes);
            if out.len() >= STREAMED_PAGE_ROWS || page_bytes >= STREAMED_PAGE_BYTES {
                page_bytes = 0;
                pages
                    .blocking_send(std::mem::take(&mut out))
                    .map_err(|_| streamed_reader_gone())?;
            }
        }
    }
    if let Some(pages) = pages {
        if !out.is_empty() {
            pages
                .blocking_send(std::mem::take(&mut out))
                .map_err(|_| streamed_reader_gone())?;
        }
    }
    let elapsed_ms = started.elapsed().as_millis();
    if elapsed_ms >= SLOW_SQL_WARN_MS {
        tracing::warn!(
            op = "query",
            elapsed_ms,
            rows = row_count,
            bind_count,
            sql = %sql_summary,
            "slow sqlite query"
        );
    } else {
        tracing::debug!(
            op = "query",
            elapsed_ms,
            rows = row_count,
            bind_count,
            sql = %sql_summary,
            "sqlite query"
        );
    }
    Ok(Some(out))
}

/// True when `sql` is one savepoint statement (`SAVEPOINT name`,
/// `RELEASE [SAVEPOINT] name` or `ROLLBACK [TRANSACTION] TO [SAVEPOINT]
/// name`) and nothing else.
fn is_savepoint_control(sql: &str) -> bool {
    let words: Vec<String> = sql
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .map(str::to_ascii_uppercase)
        .collect();
    let name_ok = |rest: &[String]| matches!(rest, [name] if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    match words.as_slice() {
        [first, rest @ ..] if first == "SAVEPOINT" => name_ok(rest),
        [first, rest @ ..] if first == "RELEASE" => match rest {
            [kw, tail @ ..] if kw == "SAVEPOINT" => name_ok(tail),
            _ => name_ok(rest),
        },
        [first, rest @ ..] if first == "ROLLBACK" => {
            let rest = match rest {
                [kw, tail @ ..] if kw == "TRANSACTION" => tail,
                _ => rest,
            };
            match rest {
                [to, tail @ ..] if to == "TO" => match tail {
                    [kw, name @ ..] if kw == "SAVEPOINT" => name_ok(name),
                    _ => name_ok(tail),
                },
                _ => false,
            }
        }
        _ => false,
    }
}

/// The error for a write inside a read-only batch's read transaction.
fn snapshot_write_err() -> DbErr {
    DbErr::Custom(
        "a read-only batch cannot run a statement that writes; send it as a write batch".into(),
    )
}

/// The error that stops a contended retry now: the session was cancelled or
/// `budget`'s request deadline has passed.
fn budget_interrupt(budget: &ExecBudget) -> Option<DbErr> {
    if budget.cancelled() {
        return Some(DbErr::Custom("cancelled: atomic session cancelled".into()));
    }
    if budget.deadline_expired() {
        return Some(DbErr::Custom(
            "deadline_exceeded: atomic deadline elapsed".into(),
        ));
    }
    None
}

/// How many read connections a library file gets beside its writer.
///
/// WAL lets each of them read its own snapshot while the writer commits.
/// Each holds its own page cache, so the pool stays small.
const READER_CONNECTIONS: usize = 3;

/// One pooled read connection and the request budget its progress handler checks.
struct ReaderConn {
    /// Connection opened with `query_only` on; it cannot write.
    conn: Connection,
    /// Budget of the request this connection is serving now.
    budget: Arc<Mutex<Arc<ExecBudget>>>,
}

/// Read connections that serve autocommit queries beside the writer.
///
/// A checked-out connection lives on the blocking thread that runs the query
/// and goes back to `idle` from there, together with its permit, so a
/// cancelled waiter never loses a connection or a slot.
struct ReaderPool {
    /// Connections not serving a query.
    idle: Mutex<Vec<ReaderConn>>,
    /// One permit per connection in the pool.
    permits: Arc<tokio::sync::Semaphore>,
}

impl ReaderPool {
    /// Opens `count` read connections to the WAL database at `path`.
    ///
    /// # Errors
    ///
    /// Returns the engine error when a connection cannot be opened or
    /// configured.
    fn open(path: &Path, count: usize) -> rusqlite::Result<Self> {
        let mut idle = Vec::with_capacity(count);
        for _ in 0..count {
            let mut conn = open_file_connection(path)?;
            let _ = conn.busy_timeout(BEGIN_BUSY_SLICE);
            // Any connection may be the last to close; each keeps the sidecars.
            crate::vfs::persist_wal(&conn)?;
            conn.execute_batch(&format!(
                "PRAGMA query_only = ON; PRAGMA journal_size_limit = {WAL_SIZE_LIMIT_BYTES};"
            ))?;
            let budget = Arc::new(Mutex::new(ExecBudget::unlimited()));
            let handler_budget = Arc::clone(&budget);
            conn.progress_handler(
                250,
                Some(move || {
                    handler_budget
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .interrupted()
                }),
            )?;
            idle.push(ReaderConn { conn, budget });
        }
        Ok(Self {
            idle: Mutex::new(idle),
            permits: Arc::new(tokio::sync::Semaphore::new(count)),
        })
    }

    /// Waits for a free read connection, within `budget`.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the pool is closed, or when the request is
    /// cancelled or its deadline passes before a connection frees up.
    async fn permit(
        &self,
        budget: &ExecBudget,
    ) -> std::result::Result<tokio::sync::OwnedSemaphorePermit, DbErr> {
        // One acquisition future, polled across every pause, keeps this
        // waiter's place in the semaphore's FIFO queue.
        let wait = Arc::clone(&self.permits).acquire_owned();
        tokio::pin!(wait);
        loop {
            match tokio::time::timeout(BEGIN_CONTENTION_PAUSE, &mut wait).await {
                Ok(permit) => {
                    return permit.map_err(|_| DbErr::Custom("sqlite read pool closed".into()))
                }
                Err(_) => {
                    if let Some(stop) = budget_interrupt(budget) {
                        return Err(stop);
                    }
                }
            }
        }
    }

    /// Takes an idle read connection for a read transaction, waiting for one
    /// within `budget` if all are busy.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the pool is closed, or the wait outlasts the
    /// request's deadline or cancellation.
    async fn checkout(
        self: &Arc<Self>,
        budget: &ExecBudget,
    ) -> std::result::Result<SnapshotConn, DbErr> {
        let permit = self.permit(budget).await?;
        let reader = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
        match reader {
            Some(reader) => Ok(SnapshotConn {
                reader: Some(reader),
                pool: Arc::clone(self),
                _permit: permit,
            }),
            None => Err(DbErr::Custom(
                "sqlite read pool has no idle connection".into(),
            )),
        }
    }

    /// Runs `statement` on an idle read connection, waiting for one if all are busy.
    ///
    /// # Returns
    ///
    /// The rows, or `None` when the statement would write.
    ///
    /// # Errors
    ///
    /// Returns [`DbErr`] when the engine rejects the statement or a result cap is hit.
    async fn query(
        self: &Arc<Self>,
        statement: Statement,
        budget: Arc<ExecBudget>,
    ) -> std::result::Result<Option<Vec<ProxyRow>>, DbErr> {
        let permit = self.permit(&budget).await?;
        let pool = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let Some(reader) = pool.idle.lock().unwrap_or_else(|e| e.into_inner()).pop() else {
                return Err(DbErr::Custom(
                    "sqlite read pool has no idle connection".into(),
                ));
            };
            *reader.budget.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&budget);
            budget.reset_rows_seen();
            let result = run_query(&reader.conn, &statement, &budget, ReadRoute::Reader);
            *reader.budget.lock().unwrap_or_else(|e| e.into_inner()) = ExecBudget::unlimited();
            pool.idle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(reader);
            result
        })
        .await
        .map_err(|err| DbErr::Custom(format!("sqlite read task failed: {err}")))?
    }
}

impl std::fmt::Debug for SqliteProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteProxy").finish_non_exhaustive()
    }
}

/// Rejects empty/NUL configured database paths; returns `path` otherwise.
///
/// The path is a trusted configured location (may lexically contain `..` from
/// `files_dir`). Do not reject `..` substrings or convert through UTF-8 lossy.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when the path is empty or contains an interior NUL.
fn validated_db_path(path: &Path) -> std::result::Result<PathBuf, DbErr> {
    if path.as_os_str().is_empty() {
        return Err(DbErr::Custom("refusing empty database path".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if path.as_os_str().as_bytes().contains(&0) {
            return Err(DbErr::Custom(format!(
                "refusing database path with interior NUL: {}",
                path.display()
            )));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        if path.as_os_str().encode_wide().any(|c| c == 0) {
            return Err(DbErr::Custom(format!(
                "refusing database path with interior NUL: {}",
                path.display()
            )));
        }
    }
    Ok(path.to_path_buf())
}

/// Largest `-wal` file kept after a checkpoint, in bytes.
///
/// SQLite reuses the WAL from the start after each checkpoint rather than
/// shrinking it. A long reader can let it grow well past the usual ~4 MiB
/// (1,000 pages); this limit truncates it back once the checkpoint catches up.
const WAL_SIZE_LIMIT_BYTES: u64 = 8 * 1024 * 1024;

/// Opens `path` through the truncating VFS (see [`crate::vfs`]) with the
/// usual read-write-create flags.
///
/// # Errors
///
/// Returns the engine error when the VFS is unavailable or the file cannot
/// be opened.
fn open_file_connection(path: &Path) -> rusqlite::Result<Connection> {
    open_file_connection_with(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

/// Opens `path` through the truncating VFS with `flags`.
///
/// There is no fallback to the default VFS: inside the jail it would fail
/// the first time SQLite deletes a journal file.
///
/// # Errors
///
/// Returns the engine error when the VFS is unavailable or the file cannot
/// be opened.
fn open_file_connection_with(
    path: &Path,
    flags: rusqlite::OpenFlags,
) -> rusqlite::Result<Connection> {
    crate::vfs::ensure_registered().map_err(|msg| {
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some(format!("truncating VFS unavailable: {msg}")),
        )
    })?;
    Connection::open_with_flags_and_vfs(path, flags, crate::vfs::NAME)
}

/// True when the file at `path` exists and its header says WAL mode
/// (header bytes 18 and 19 are both `2`).
fn header_says_wal(path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0_u8; 20];
    std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut header))
        .is_ok_and(|read| read == header.len() && header[18] == 2 && header[19] == 2)
}

/// Opens a rollback-journal file connection and recovers a hot journal
/// without unlinking it.
///
/// `PRAGMA journal_mode` reads the schema before it switches modes. After a
/// crash mid-write that read rolls back the hot journal while the
/// connection is still in the default DELETE mode, and DELETE mode removes
/// the journal once the rollback finishes (issue #1349). In EXCLUSIVE
/// locking mode SQLite zeroes the journal header instead, so the rollback
/// runs under EXCLUSIVE and the connection returns to NORMAL locking
/// afterwards. `PRAGMA schema_version` touches the file once more so the
/// pager drops the exclusive lock now rather than on the next query. (The
/// truncating VFS would also turn that removal into a truncation; the
/// EXCLUSIVE discipline keeps the recovery from depending on it.)
///
/// # Errors
///
/// Returns the engine error when the file cannot be opened or recovered.
fn open_rollback_connection(path: &Path) -> std::result::Result<Connection, DbErr> {
    let conn = open_file_connection(path).map_err(rusqlite_db_err)?;
    // The recovery read below takes file locks; wait out a peer's commit the
    // same way later statements do instead of failing the open at once.
    conn.busy_timeout(BEGIN_BUSY_SLICE)
        .map_err(rusqlite_db_err)?;
    conn.execute_batch(
        "PRAGMA locking_mode = EXCLUSIVE;
         PRAGMA journal_mode = TRUNCATE;
         PRAGMA locking_mode = NORMAL;
         PRAGMA schema_version;",
    )
    .map_err(rusqlite_db_err)?;
    Ok(conn)
}

/// Opens a SQLite library file in WAL mode and returns a SeaORM proxy (no
/// schema application).
///
/// One writer connection runs transactions and writes; a small pool of
/// `query_only` reader connections serves autocommit reads from their own
/// WAL snapshots, so reads do not queue behind an open write transaction.
/// A file still in rollback mode first has any hot journal rolled back
/// under EXCLUSIVE locking, then switches to WAL. Every connection
/// goes through the truncating VFS, so the switch and the final checkpoint
/// at close never unlink a sidecar the jail cannot delete.
///
/// When the file system cannot hold a WAL (SQLite keeps the old mode), the
/// library stays on its rollback journal with the writer alone, and a
/// warning says so.
///
/// The host applies DDL after `openSession` + capability negotiation.
///
/// # Errors
///
/// Returns [`DbErr`] when the parent directory cannot be created, the file
/// cannot be opened or recovered, the read pool cannot be opened, the
/// query-deadline handler cannot be installed, or the SeaORM proxy cannot
/// connect.
pub async fn open(path: &Path) -> std::result::Result<DatabaseConnection, DbErr> {
    let proxy = open_proxy(path).await?;
    let db = Database::connect_proxy(DbBackend::Sqlite, Arc::new(Box::new(proxy))).await?;
    db.ping().await?;
    Ok(db)
}

/// Opens the engine proxy [`open`] connects SeaORM to.
///
/// # Errors
///
/// See [`open`].
async fn open_proxy(path: &Path) -> std::result::Result<SqliteProxy, DbErr> {
    let path = validated_db_path(path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| DbErr::Custom(e.to_string()))?;
    }
    // Another process (a CLI beside the daemon) may hold the file lock while
    // this one sets up: retry within the same budget as `BEGIN`, on a fresh
    // connection each time, instead of failing the open after one slice.
    let started = Instant::now();
    let (conn, wal, readers) = loop {
        match open_writer(&path) {
            Err(err)
                if is_lock_contention_db_err(&err)
                    && started.elapsed() < BEGIN_CONTENTION_BUDGET =>
            {
                tracing::debug!(error = %err, "sqlite open waiting for the file lock");
                tokio::time::sleep(BEGIN_CONTENTION_PAUSE).await;
            }
            other => break other?,
        }
    };
    let proxy = if let Some(readers) = readers {
        let proxy = SqliteProxy::new(conn).map_err(rusqlite_db_err)?;
        register_wal_writer(&proxy.conn);
        proxy.with_readers(readers)
    } else {
        SqliteProxy::new(conn).map_err(rusqlite_db_err)?
    };
    tracing::debug!(path = %path.display(), plugin = "sqlite", wal, "opened library database");
    Ok(proxy)
}

/// Opens the library file at `path` for a test: applies the host schema,
/// then type-checks every plain statement as [`open_memory`] does.
///
/// # Errors
///
/// Returns [`bookclerk_library_schema::LibraryError`] when the file cannot
/// be opened ([`open`]) or the host schema fails.
#[cfg(feature = "host-helpers")]
pub async fn open_migrated(path: &Path) -> bookclerk_library_schema::Result<DatabaseConnection> {
    let proxy = open_proxy(path)
        .await
        .map_err(bookclerk_library_schema::LibraryError::Orm)?;
    migrated_and_checked(proxy).await
}

/// Connects SeaORM to `proxy`, applies the host schema and from then on
/// holds plain statements to the SQL contract.
///
/// # Errors
///
/// Returns [`bookclerk_library_schema::LibraryError`] when the connection or
/// the host schema fails.
#[cfg(feature = "host-helpers")]
async fn migrated_and_checked(
    proxy: SqliteProxy,
) -> bookclerk_library_schema::Result<DatabaseConnection> {
    let (gate, handle) = bookclerk_db_exec::begin_gate::BeginGate::new(proxy);
    let db = Database::connect_proxy(DbBackend::Sqlite, Arc::new(Box::new(gate)))
        .await
        .map_err(bookclerk_library_schema::LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    handle.check_statements(Some(
        bookclerk_library_schema::test_support::check_host_statement,
    ));
    Ok(db)
}

/// One attempt at setting up a library file's writer (and, under WAL, its
/// readers).
///
/// A WAL file needs no hot-journal recovery, and switching it to TRUNCATE
/// first would fail while another connection (a CLI, a second guest) has it
/// open; any other file is recovered first, then switched to WAL.
///
/// # Returns
///
/// The writer, whether the file is in WAL, and the read pool when it is.
///
/// # Errors
///
/// Returns [`DbErr`] when a connection cannot be opened, recovered or
/// configured; `SQLITE_BUSY` / `SQLITE_LOCKED` when another process holds
/// the file lock, which the caller retries.
fn open_writer(path: &Path) -> std::result::Result<(Connection, bool, Option<ReaderPool>), DbErr> {
    let conn = if header_says_wal(path) {
        let conn = open_file_connection(path).map_err(rusqlite_db_err)?;
        conn.busy_timeout(BEGIN_BUSY_SLICE)
            .map_err(rusqlite_db_err)?;
        conn
    } else {
        open_rollback_connection(path)?
    };
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(rusqlite_db_err)?;
    if !mode.eq_ignore_ascii_case("wal") {
        tracing::warn!(
            path = %path.display(),
            mode,
            "sqlite could not switch the library to WAL; reads will queue behind writes"
        );
        return Ok((conn, false, None));
    }
    conn.execute_batch(&format!(
        "PRAGMA journal_size_limit = {WAL_SIZE_LIMIT_BYTES};"
    ))
    .map_err(rusqlite_db_err)?;
    crate::vfs::persist_wal(&conn).map_err(rusqlite_db_err)?;
    let readers = ReaderPool::open(path, READER_CONNECTIONS).map_err(rusqlite_db_err)?;
    Ok((conn, true, Some(readers)))
}

/// Writer connections of open WAL libraries, for [`checkpoint_open_databases`].
static WAL_WRITERS: Mutex<Vec<std::sync::Weak<Mutex<SqliteState>>>> = Mutex::new(Vec::new());

/// Remembers a WAL writer so a shutdown can checkpoint it.
fn register_wal_writer(conn: &Arc<Mutex<SqliteState>>) {
    let mut writers = WAL_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    writers.retain(|weak| weak.strong_count() > 0);
    writers.push(Arc::downgrade(conn));
}

/// Rolls back any open transaction on each open WAL library and copies its
/// WAL into the database file (`wal_checkpoint(TRUNCATE)`).
///
/// The guest calls this when it is told to stop (SIGTERM), before exiting,
/// so committed pages do not stay only in `-wal`. A transaction still open
/// at that point was never committed; rolling it back is what the process
/// exit would do. Waits for a statement already running on a writer to
/// finish. A checkpoint that cannot complete (a reader still holds a
/// snapshot) is logged and left for the next open, which replays the WAL.
///
/// # Returns
///
/// How many databases were fully checkpointed.
pub fn checkpoint_open_databases() -> usize {
    let writers: Vec<_> = {
        let writers = WAL_WRITERS.lock().unwrap_or_else(|e| e.into_inner());
        writers
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect()
    };
    writers
        .iter()
        .filter(|writer| checkpoint_for_shutdown(writer))
        .count()
}

/// Rolls back whatever `writer` has open, closes it to later statements,
/// and copies its WAL into the database file.
///
/// # Returns
///
/// `true` when the WAL was copied in full and truncated; `false` when a
/// reader held it (the next open replays it) or the checkpoint failed.
fn checkpoint_for_shutdown(writer: &Mutex<SqliteState>) -> bool {
    let mut state = writer.lock().unwrap_or_else(|e| e.into_inner());
    while state.txn_depth > 0 {
        if let Err(err) = state.rollback() {
            tracing::warn!(error = %err, "sqlite rollback before the shutdown checkpoint");
        }
    }
    if !state.conn.is_autocommit() {
        let _ = state.conn.execute_batch("ROLLBACK");
    }
    state.closed = true;
    let result = state
        .conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        });
    match result {
        Ok((0, log, copied)) if log == copied => true,
        Ok((busy, log, copied)) => {
            tracing::warn!(
                busy,
                log,
                copied,
                "sqlite shutdown checkpoint did not finish; the next open replays the WAL"
            );
            false
        }
        Err(err) => {
            tracing::warn!(error = %err, "sqlite shutdown checkpoint failed");
            false
        }
    }
}

/// Refuses a migration-preview source that a read-only open would have to
/// change: a WAL-mode file (header bytes 18 and 19 are `2`) with no `-wal`
/// or `-shm` sidecar. SQLite would create the shared-memory file beside it,
/// or fail with `SQLITE_READONLY_DIRECTORY` where it cannot.
///
/// # Errors
///
/// Returns operator guidance when the source is in that state or its header
/// cannot be read.
pub(crate) fn preview_source_is_readable(path: &Path) -> std::result::Result<(), String> {
    use std::io::Read;

    let mut header = [0_u8; 20];
    let read = std::fs::File::open(path)
        .and_then(|mut file| file.read(&mut header))
        .map_err(|err| format!("cannot read the source header: {err}"))?;
    let wal_mode = read == header.len() && header[18] == 2 && header[19] == 2;
    if !wal_mode {
        return Ok(());
    }
    let sidecar = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        std::path::PathBuf::from(name).is_file()
    };
    if sidecar("-wal") && sidecar("-shm") {
        return Ok(());
    }
    Err(
        "the source is in WAL mode without its -wal and -shm files; a read-only \
         preview cannot open it without creating them"
            .into(),
    )
}

/// Opens the existing migration source without creating a file, a parent
/// directory, or changing the source's journal mode. SQLite refuses to open
/// a path removed after the host planned the guest.
///
/// # Errors
///
/// Returns an error when the path fails validation, when SQLite cannot open
/// it read-only (including a source removed after planning), or when
/// [`proxy_connection`] fails.
pub(crate) async fn open_preview(path: &Path) -> std::result::Result<DatabaseConnection, DbErr> {
    let path = validated_db_path(path)?;
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(rusqlite_db_err)?;
    proxy_connection(conn).await
}

/// Puts an opened SQLite connection behind the library's SeaORM proxy.
///
/// # Errors
///
/// Returns an error when the proxy cannot be set up on the connection or the
/// first ping through it fails.
async fn proxy_connection(conn: Connection) -> std::result::Result<DatabaseConnection, DbErr> {
    let db = Database::connect_proxy(
        DbBackend::Sqlite,
        Arc::new(Box::new(SqliteProxy::new(conn).map_err(rusqlite_db_err)?)),
    )
    .await?;
    db.ping().await?;
    Ok(db)
}

/// Where a staged restore copy of a unit lives: a fresh file in the guest's
/// own scratch directory (`TMPDIR`), never beside the live unit. The jailed
/// guest has file-level grants for `library.db`, not its parent directory,
/// so it cannot create or rename files there.
#[must_use]
pub fn staged_unit_path() -> PathBuf {
    std::env::temp_dir().join(format!("bookclerk-restore-{}.db", uuid::Uuid::new_v4()))
}

/// Opens a fresh staging database at `path` for a restore, creating its
/// folder: Windows points `TEMP` in an AppContainer at a folder below the
/// profile that nobody has made yet.
///
/// Foreign keys are not enforced while rows load (tables arrive in dependency
/// order, but rows inside one table may reference each other);
/// [`assert_staged_constraints`] checks them all before the swap.
///
/// # Errors
///
/// Returns when `path` already exists, its folder cannot be created or the
/// database cannot be opened.
pub async fn open_staged_unit(path: &Path) -> std::result::Result<DatabaseConnection, DbErr> {
    use sea_orm::ConnectionTrait;
    if path.exists() {
        return Err(DbErr::Custom(format!(
            "staged restore database {} already exists",
            path.display()
        )));
    }
    let path = validated_db_path(path)?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|err| {
            DbErr::Custom(format!(
                "could not create the scratch folder {}: {err}",
                folder.display()
            ))
        })?;
    }
    // A scratch file one task fills: no read pool, and no WAL whose
    // sidecars a later read-only backup source would need.
    let conn = open_rollback_connection(&path)?;
    let db = proxy_connection(conn).await?;
    db.execute_unprepared("PRAGMA foreign_keys = OFF").await?;
    Ok(db)
}

/// Fails when the staged database has a foreign-key violation or does not
/// pass SQLite's integrity check.
///
/// # Errors
///
/// Returns a message naming the first violating table, or the engine error.
pub async fn assert_staged_constraints(
    conn: &DatabaseConnection,
) -> std::result::Result<(), DbErr> {
    use sea_orm::ConnectionTrait;
    let violations = conn
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA foreign_key_check",
        ))
        .await?;
    if let Some(row) = violations.first() {
        let table = row.try_get::<String>("", "table").unwrap_or_default();
        return Err(DbErr::Custom(format!(
            "restore left foreign-key violations (e.g. table `{table}`)"
        )));
    }
    let check = conn
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA integrity_check",
        ))
        .await?;
    let verdict = check
        .first()
        .and_then(|row| row.try_get::<String>("", "integrity_check").ok())
        .unwrap_or_default();
    if verdict != "ok" {
        return Err(DbErr::Custom(format!(
            "staged restore database failed its integrity check: {verdict}"
        )));
    }
    Ok(())
}

/// Replaces the contents of the live database at `live` with the staged
/// database at `staged` in one destination transaction.
///
/// SQLite's online backup copies every page in a single step while it holds
/// the live database's write lock, journaled like any other write: a crash
/// part-way rolls the live file back to its old contents, so readers see
/// either the old unit or the whole restored one. The live file is rewritten
/// in place (no rename), which is all the jailed guest's file-level grants
/// allow. Other connections to `live` see the new contents on their next
/// statement.
///
/// # Errors
///
/// Returns when either file cannot be opened, the live database stays locked
/// past the busy timeout, or the copy fails; the live file is then unchanged.
pub fn replace_with_staged(staged: &Path, live: &Path) -> std::result::Result<(), DbErr> {
    use rusqlite::backup::{Backup, StepResult};
    use rusqlite::OpenFlags;

    let source = Connection::open_with_flags(staged, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(rusqlite_db_err)?;
    let mut target = open_file_connection_with(
        live,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(rusqlite_db_err)?;
    target
        .busy_timeout(std::time::Duration::from_secs(30))
        .map_err(rusqlite_db_err)?;
    // A WAL unit stays in WAL (the mode is persistent and other connections
    // hold it). Otherwise use the library connection's discipline: truncate
    // rather than unlink `*-journal`, which the jail could not delete.
    let mode: String = target
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .map_err(rusqlite_db_err)?;
    if !mode.eq_ignore_ascii_case("wal") {
        target
            .execute_batch("PRAGMA journal_mode = TRUNCATE;")
            .map_err(rusqlite_db_err)?;
    }
    let backup = Backup::new(&source, &mut target).map_err(rusqlite_db_err)?;
    match backup.step(-1).map_err(rusqlite_db_err)? {
        StepResult::Done => Ok(()),
        StepResult::More | StepResult::Busy | StepResult::Locked => Err(DbErr::Custom(
            "the live database stayed locked; the restore was not applied".into(),
        )),
        other => Err(DbErr::Custom(format!(
            "unexpected backup step result {other:?}; the restore was not applied"
        ))),
    }
}

/// Removes a staged restore database and its sidecars. Missing files are
/// success.
///
/// # Errors
///
/// Returns when a file exists but cannot be removed.
pub fn remove_staged_unit(path: &Path) -> std::result::Result<(), DbErr> {
    drop_unit_files(&path.to_string_lossy())
}

/// Deletes a SQLite binding unit and journal sidecars. Missing files are success.
///
/// Called from the sqlite adapter's `Database.dropUnit` implementation so the
/// host does not link this crate to unlink plugin-database files.
///
/// # Errors
///
/// Returns when a sidecar exists but cannot be removed.
pub fn drop_unit_files(unit_ref: &str) -> std::result::Result<(), DbErr> {
    if unit_ref.trim().is_empty() {
        return Err(DbErr::Custom(
            "sqlite dropUnit requires a non-empty unitRef path".into(),
        ));
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = format!("{unit_ref}{suffix}");
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(DbErr::Custom(format!("could not delete {path}: {err}")));
            }
        }
    }
    Ok(())
}

/// Opens an in-memory SQLite database, applies host schema, and returns a SeaORM proxy.
///
/// Intended for unit tests (no durable file). Version selection lives in
/// [`bookclerk_library_schema::apply_host_schema`].
///
/// Once the schema is in place, every plain statement is type-checked
/// against it the way the plugin host's proxy does
/// ([`bookclerk_library_schema::test_support::check_host_statement`]): SQL that SQLite
/// runs and the SQL contract leaves out is refused here too. A test's own
/// engine-specific SQL goes through
/// [`with_uncapped_reads`](bookclerk_db_exec::begin_gate::with_uncapped_reads);
/// a test of the adapter itself opens [`open_memory_unchecked`].
///
/// # Errors
///
/// Returns [`bookclerk_library_schema::LibraryError`] when the SeaORM proxy or host schema fails.
#[cfg(feature = "host-helpers")]
pub async fn open_memory() -> bookclerk_library_schema::Result<DatabaseConnection> {
    let proxy = rusqlite::Connection::open_in_memory()
        .and_then(SqliteProxy::new)
        .map_err(rusqlite_db_err)
        .map_err(bookclerk_library_schema::LibraryError::Orm)?;
    migrated_and_checked(proxy).await
}

/// [`open_memory`] without the statement check, for tests of the adapter
/// side, which runs SQL already lowered for SQLite.
///
/// # Errors
///
/// Returns [`bookclerk_library_schema::LibraryError`] when the SeaORM proxy or host schema fails.
#[cfg(feature = "host-helpers")]
pub async fn open_memory_unchecked() -> bookclerk_library_schema::Result<DatabaseConnection> {
    let db = open_memory_unmigrated()
        .await
        .map_err(bookclerk_library_schema::LibraryError::Orm)?;
    apply_host_schema(&db).await?;
    Ok(db)
}

/// Opens in-memory SQLite without applying schema (guest-shaped connect).
///
/// # Errors
///
/// Returns [`DbErr`] when the in-memory database cannot be opened, the
/// query-deadline handler cannot be installed, or the SeaORM proxy fails.
pub async fn open_memory_unmigrated() -> std::result::Result<DatabaseConnection, DbErr> {
    let conn = rusqlite::Connection::open_in_memory().map_err(rusqlite_db_err)?;
    let db = Database::connect_proxy(
        DbBackend::Sqlite,
        Arc::new(Box::new(SqliteProxy::new(conn).map_err(rusqlite_db_err)?)),
    )
    .await?;
    db.ping().await?;
    Ok(db)
}

#[async_trait]
impl ProxyDatabaseTrait for SqliteProxy {
    async fn query(&self, statement: Statement) -> std::result::Result<Vec<ProxyRow>, DbErr> {
        if is_txn_broken() {
            return Err(txn_broken_err());
        }
        if let Some(id) = self.read_batch() {
            if let Some(conn) = self.snapshot_conn(id) {
                return Self::query_in_snapshot(conn, statement).await;
            }
            return self
                .query_on_reader(&statement)
                .await?
                .ok_or_else(snapshot_write_err);
        }
        if let Some(rows) = self.query_on_reader(&statement).await? {
            return Ok(rows);
        }
        let permit = self.acquire_for_statement().await;
        self.install_request_budget();
        let started = Instant::now();
        loop {
            match self.query_attempt(statement.clone()).await {
                Err(err) => {
                    self.autocommit_retry(&permit, err, started)?;
                    tokio::time::sleep(self.begin_retry_pause()).await;
                    if let Some(stop) = self.autocommit_interrupt() {
                        return Err(stop);
                    }
                }
                result => return result,
            }
        }
    }

    async fn execute(&self, statement: Statement) -> std::result::Result<ProxyExecResult, DbErr> {
        if is_txn_broken() {
            return Err(txn_broken_err());
        }
        if self.read_batch().is_some() {
            // A savepoint inside a read transaction marks nothing to undo:
            // the reader cannot write, so `SAVEPOINT`, `RELEASE` and
            // `ROLLBACK TO` change nothing and are answered here (a read
            // view's statements run inside a nested savepoint).
            if statement.values.is_none() && is_savepoint_control(&statement.sql) {
                return Ok(ProxyExecResult {
                    last_insert_id: 0,
                    rows_affected: 0,
                });
            }
            return Err(snapshot_write_err());
        }
        let permit = self.acquire_for_statement().await;
        self.install_request_budget();
        let started = Instant::now();
        loop {
            match self.execute_attempt(statement.clone()).await {
                Err(err) => {
                    self.autocommit_retry(&permit, err, started)?;
                    tokio::time::sleep(self.begin_retry_pause()).await;
                    if let Some(stop) = self.autocommit_interrupt() {
                        return Err(stop);
                    }
                }
                result => return result,
            }
        }
    }

    async fn ping(&self) -> std::result::Result<(), DbErr> {
        let _permit = self.acquire_for_statement().await;
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let mut conn = conn
                .lock()
                .map_err(|e| DbErr::Custom(format!("sqlite mutex poisoned: {e}")))?;
            conn.ready().map_err(rusqlite_db_err)?;
            conn.conn.prepare("SELECT 1").map_err(rusqlite_db_err)?;
            tracing::debug!(
                elapsed_ms = started.elapsed().as_millis() as u64,
                "sqlite ping"
            );
            Ok(())
        })
        .await
        .map_err(|err| DbErr::Custom(format!("sqlite ping task failed: {err}")))?
    }

    async fn begin(&self) {
        let injected = consume_begin_injection();
        // A read-only batch goes to its own reader before anything looks at
        // the writer's lease: a lease taken on the same task by a concurrent
        // batch is not this batch's transaction.
        if let (Some(id), Some(pool)) = (self.read_batch(), self.readers.as_ref()) {
            if injected {
                note_begin_failed(INJECTED_BEGIN);
                return;
            }
            if !self.nest_snapshot(id) {
                self.begin_snapshot(id, pool).await;
            }
            return;
        }
        {
            let lease = self.lock_lease();
            if let Some(l) = lease.as_ref() {
                if Self::same_task(l.owner) {
                    drop(lease);
                    let mut state = self.lock_state();
                    if injected {
                        state.fail_nested();
                        note_begin_failed(INJECTED_BEGIN);
                        return;
                    }
                    if let Err(err) = state.begin() {
                        note_begin_failed(format_rusqlite_error(&err));
                        tracing::error!(error = %err, "sqlite nested begin failed");
                    }
                    return;
                }
            }
        }
        let root = RootBegin::new(self);
        if injected {
            root.failed(INJECTED_BEGIN);
            return;
        }
        let mut gate = self.txn_gate.clone().lock_owned().await;
        self.install_request_budget();
        let started = Instant::now();
        loop {
            if self.begin_deadline_expired() {
                root.failed("deadline_exceeded: atomic deadline elapsed");
                tracing::error!("sqlite begin stopped at the request deadline");
                return;
            }
            // The blocking attempt owns `gate` from the moment it is queued.
            // Dropping this future only drops the oneshot receiver, so a Tokio
            // worker never waits for the blocking pool. The attempt rolls a
            // successful `BEGIN` back before it releases the gate.
            let (tx, rx) = oneshot::channel();
            let conn = Arc::clone(&self.conn);
            let budget = self.connection_budget();
            let attempt_gate = gate;
            tokio::task::spawn_blocking(move || blocking_begin(conn, attempt_gate, budget, tx));
            match rx.await {
                Ok(BeginHandoff::Opened(held)) => {
                    if self.begin_deadline_expired() {
                        root.failed("deadline_exceeded: atomic deadline elapsed");
                        tracing::error!("sqlite begin stopped at the request deadline");
                        return;
                    }
                    root.opened(held.adopt());
                    return;
                }
                Ok(BeginHandoff::Busy(err, returned)) if self.begin_may_retry(started) => {
                    tracing::debug!(error = %err, "sqlite begin waiting for the file lock");
                    gate = returned;
                    tokio::time::sleep(self.begin_retry_pause()).await;
                }
                Ok(BeginHandoff::Busy(err, returned) | BeginHandoff::Failed(err, returned)) => {
                    drop(returned);
                    if self.begin_deadline_expired() {
                        root.failed("deadline_exceeded: atomic deadline elapsed");
                        tracing::error!(error = %err, "sqlite begin stopped at the request deadline");
                    } else {
                        root.failed(format_rusqlite_error(&err));
                        tracing::error!(error = %err, "sqlite begin failed");
                    }
                    return;
                }
                Ok(BeginHandoff::Deadline) => {
                    root.failed("deadline_exceeded: atomic deadline elapsed");
                    tracing::error!("sqlite begin stopped at the request deadline");
                    return;
                }
                Err(_closed) => {
                    root.failed("sqlite begin task failed");
                    tracing::error!("sqlite begin task ended without a result");
                    return;
                }
            }
        }
    }

    async fn commit(&self) {
        if self.end_snapshot(true) {
            return;
        }
        if !self.ends_open_txn() {
            if !is_txn_broken() {
                note_commit_failed("no open transaction to commit");
            }
            return;
        }
        if is_txn_broken() {
            let depth = {
                let mut state = self.lock_state();
                if let Err(err) = state.rollback() {
                    tracing::error!(error = %err, "sqlite rollback of poisoned transaction");
                }
                state.txn_depth
            };
            self.release_lease_if_idle(depth);
            return;
        }
        if consume_commit_injection() {
            note_commit_failed("injected commit failure");
            let depth = {
                let mut state = self.lock_state();
                if let Err(err) = state.rollback() {
                    tracing::error!(error = %err, "sqlite rollback after injected commit failure");
                }
                state.txn_depth
            };
            self.release_lease_if_idle(depth);
            return;
        }
        // The rollback journal makes `COMMIT` wait for every reader on the
        // file to finish. A busy `COMMIT` leaves the transaction open, so it
        // is retried on the async runtime within the same budget as `BEGIN`.
        // The lease still holds the gate, so no other task's statement can
        // run on this connection in between.
        let started = Instant::now();
        let depth = loop {
            let busy = {
                let mut state = self.lock_state();
                match state.commit() {
                    Ok(()) => break state.txn_depth,
                    Err(err)
                        if is_sqlite_lock_contention(&err)
                            && !state.conn.is_autocommit()
                            && self.begin_may_retry(started) =>
                    {
                        err
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "sqlite commit failed");
                        let contended = is_sqlite_lock_contention(&err);
                        match state.rollback() {
                            // A busy or locked `COMMIT` leaves the
                            // transaction open; once the rollback succeeds
                            // it is a confirmed, retryable abort.
                            Ok(()) if contended => {
                                note_commit_rolled_back(format_rusqlite_error(&err));
                            }
                            Ok(()) => note_commit_failed(format_rusqlite_error(&err)),
                            Err(rb) => {
                                note_commit_failed(format_rusqlite_error(&err));
                                tracing::error!(
                                    error = %rb,
                                    "sqlite rollback after commit failure"
                                );
                            }
                        }
                        break state.txn_depth;
                    }
                }
            };
            tracing::debug!(error = %busy, "sqlite commit waiting for readers");
            tokio::time::sleep(self.begin_retry_pause()).await;
        };
        self.release_lease_if_idle(depth);
    }

    async fn rollback(&self) {
        if self.end_snapshot(false) || !self.ends_open_txn() {
            return;
        }
        let depth = {
            let mut state = self.lock_state();
            if let Err(err) = state.rollback() {
                // The caller learns the rollback did not happen. The lease
                // still goes back: whoever uses the writer next first rolls
                // back what this left open (`SqliteState::ready`).
                tracing::error!(error = %err, "sqlite rollback failed");
                note_rollback_failed(format_rusqlite_error(&err));
            }
            state.txn_depth
        };
        self.release_lease_if_idle(depth);
    }

    fn start_rollback(&self) {
        if self.end_snapshot(false) || !self.ends_open_txn() {
            return;
        }
        let depth = {
            let mut state = self.lock_state();
            let _ = state.rollback();
            state.txn_depth
        };
        self.release_lease_if_idle(depth);
    }
}

/// Result of one off-thread `BEGIN IMMEDIATE`, sent only if the waiter is still there.
enum BeginHandoff {
    /// Transaction is open. Drop rolls it back unless [`BeginHold::adopt`] runs.
    Opened(BeginHold),
    /// File lock is held by another connection. The gate comes back for a retry.
    Busy(rusqlite::Error, OwnedMutexGuard<()>),
    /// Engine rejected `BEGIN`. The gate comes back so the caller can drop it.
    Failed(rusqlite::Error, OwnedMutexGuard<()>),
    /// The armed request deadline elapsed before the transaction was adopted.
    Deadline,
}

/// Gate plus rollback duty for one `BEGIN`.
///
/// Lives on the blocking thread until it is sent to the waiter. Drop rolls
/// back an open transaction before releasing the gate, on whichever thread
/// drops it. That drop does not wait for other blocking work.
struct BeginHold {
    /// Shared rusqlite state.
    conn: Arc<Mutex<SqliteState>>,
    /// Exclusive connection gate.
    gate: Option<OwnedMutexGuard<()>>,
    /// `BEGIN` succeeded and has not been adopted or rolled back yet.
    open: bool,
    /// The caller stored the gate in a transaction lease.
    adopted: bool,
}

impl BeginHold {
    /// Keeps the open transaction and returns its gate.
    ///
    /// # Panics
    ///
    /// Panics if the gate was already taken.
    fn adopt(mut self) -> OwnedMutexGuard<()> {
        self.adopted = true;
        self.open = false;
        self.gate.take().expect("begin gate still held")
    }
}

impl Drop for BeginHold {
    fn drop(&mut self) {
        if self.open && !self.adopted {
            let mut state = self.conn.lock().unwrap_or_else(|err| err.into_inner());
            if let Err(err) = state.rollback() {
                tracing::error!(error = %err, "sqlite rollback of abandoned begin");
            }
        }
        drop(self.gate.take());
    }
}

/// `BEGIN IMMEDIATE` on the blocking pool.
///
/// The oneshot receiver is the cancellation signal. A closed receiver means
/// the async waiter is gone: do not `BEGIN`, or roll back a `BEGIN` that
/// already landed, then drop the gate. This function never waits for the waiter.
fn blocking_begin(
    conn: Arc<Mutex<SqliteState>>,
    gate: OwnedMutexGuard<()>,
    budget: Arc<ExecBudget>,
    tx: oneshot::Sender<BeginHandoff>,
) {
    let mut hold = BeginHold {
        conn,
        gate: Some(gate),
        open: false,
        adopted: false,
    };
    pause_begin_for_test(&hold.conn, BeginPausePoint::BeforeBegin);
    if tx.is_closed() {
        return;
    }
    if budget.deadline_expired() {
        let _ = tx.send(BeginHandoff::Deadline);
        return;
    }
    let began = {
        let mut state = hold.conn.lock().unwrap_or_else(|err| err.into_inner());
        state.begin()
    };
    match began {
        Err(err) if is_sqlite_lock_contention(&err) => {
            if let Some(gate) = hold.gate.take() {
                let _ = tx.send(BeginHandoff::Busy(err, gate));
            }
        }
        Err(err) => {
            if let Some(gate) = hold.gate.take() {
                let _ = tx.send(BeginHandoff::Failed(err, gate));
            }
        }
        Ok(()) => {
            hold.open = true;
            pause_begin_for_test(&hold.conn, BeginPausePoint::AfterBegin);
            if tx.is_closed() {
                return;
            }
            if budget.deadline_expired() {
                let _ = tx.send(BeginHandoff::Deadline);
                return;
            }
            let conn = Arc::clone(&hold.conn);
            let Some(gate) = hold.gate.take() else {
                return;
            };
            hold.open = false;
            let handed = BeginHold {
                conn,
                gate: Some(gate),
                open: true,
                adopted: false,
            };
            let _ = tx.send(BeginHandoff::Opened(handed));
        }
    }
}

/// Where a test may pause an in-flight `BEGIN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BeginPausePoint {
    /// Before the engine `BEGIN`, including while the attempt is still queued.
    BeforeBegin,
    /// After `BEGIN` succeeded and before the caller adopts it.
    AfterBegin,
}

#[cfg(test)]
struct BeginPause {
    /// Database file whose connections this pause applies to (canonical).
    ///
    /// Tests in this binary run in parallel threads and share the static
    /// list; scoping each pause to one file keeps another test's `BEGIN`
    /// from consuming it, and another test's arm or disarm from replacing
    /// it (issue #1656).
    path: PathBuf,
    /// Which point in `BEGIN` this pause occupies.
    point: BeginPausePoint,
    /// Signaled once the blocking attempt is inside the pause.
    entered: std::sync::mpsc::Sender<()>,
    /// Released by the test after it has cancelled the waiter. Not a cancel flag.
    release: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
static BEGIN_PAUSE: Mutex<Vec<BeginPause>> = Mutex::new(Vec::new());

#[cfg(test)]
fn arm_begin_pause(
    path: &Path,
    point: BeginPausePoint,
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
) {
    let path = std::fs::canonicalize(path).expect("paused database exists");
    let mut pauses = BEGIN_PAUSE.lock().unwrap_or_else(|err| err.into_inner());
    pauses.retain(|pause| pause.path != path);
    pauses.push(BeginPause {
        path,
        point,
        entered,
        release,
    });
}

/// Removes any pause still armed for the database file at `path`, leaving
/// other files' pauses in place.
#[cfg(test)]
fn disarm_begin_pause(path: &Path) {
    let Ok(path) = std::fs::canonicalize(path) else {
        return;
    };
    BEGIN_PAUSE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .retain(|pause| pause.path != path);
}

/// Blocks the blocking thread at `point` until the test releases it.
///
/// The pause does not cancel the attempt. Cancellation is the dropped oneshot
/// receiver, observed after this function returns.
#[cfg(test)]
fn pause_begin_for_test(conn: &Mutex<SqliteState>, point: BeginPausePoint) {
    let file = {
        let state = conn.lock().unwrap_or_else(|err| err.into_inner());
        state
            .conn
            .path()
            .filter(|path| !path.is_empty())
            .and_then(|path| std::fs::canonicalize(path).ok())
    };
    let pause = {
        let mut pauses = BEGIN_PAUSE.lock().unwrap_or_else(|err| err.into_inner());
        pauses
            .iter()
            .position(|pause| pause.point == point && file.as_ref() == Some(&pause.path))
            .map(|at| pauses.remove(at))
    };
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = pause.release.recv();
    }
}

/// Production builds never pause `BEGIN`.
#[cfg(not(test))]
fn pause_begin_for_test(_conn: &Mutex<SqliteState>, _point: BeginPausePoint) {}

/// True when `err` is a file lock another connection still holds.
fn is_sqlite_lock_contention(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(ffi, _)
            if matches!(
                ffi.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

/// Formats a rusqlite failure so guests can classify by `SQLITE_*` code.
fn format_rusqlite_error(err: &rusqlite::Error) -> String {
    match err {
        rusqlite::Error::SqliteFailure(ffi, msg) => {
            let name = match ffi.code {
                rusqlite::ErrorCode::ConstraintViolation => "SQLITE_CONSTRAINT",
                rusqlite::ErrorCode::DatabaseBusy => "SQLITE_BUSY",
                rusqlite::ErrorCode::DatabaseLocked => "SQLITE_LOCKED",
                rusqlite::ErrorCode::OperationInterrupted => "SQLITE_INTERRUPT",
                rusqlite::ErrorCode::SystemIoFailure => "SQLITE_IOERR",
                rusqlite::ErrorCode::CannotOpen => "SQLITE_CANTOPEN",
                _ => "SQLITE_ERROR",
            };
            match msg {
                Some(detail) => format!("{name} ({}): {detail}", ffi.extended_code),
                None => format!("{name} ({})", ffi.extended_code),
            }
        }
        other => other.to_string(),
    }
}

/// True when `err` is [`rusqlite_db_err`] output for a file lock another connection holds.
fn is_lock_contention_db_err(err: &DbErr) -> bool {
    matches!(
        err,
        DbErr::Custom(msg) if msg.starts_with("SQLITE_BUSY (") || msg.starts_with("SQLITE_LOCKED (")
    )
}

/// Wraps a rusqlite error as [`DbErr::Custom`] with a stable `SQLITE_*` prefix.
fn rusqlite_db_err(err: rusqlite::Error) -> DbErr {
    DbErr::Custom(format_rusqlite_error(&err))
}

/// Collapses whitespace and truncates SQL to 180 UTF-8 bytes for slow-query logs.
fn summarize_sql(raw: &str) -> String {
    let compact = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX_LEN: usize = 180;
    if compact.len() <= MAX_LEN {
        compact
    } else {
        let end = compact.floor_char_boundary(MAX_LEN);
        format!("{}...", &compact[..end])
    }
}

/// Converts SeaORM bind values into rusqlite parameters (empty when unbound).
fn statement_binds(statement: &Statement) -> Vec<rusqlite::types::Value> {
    match &statement.values {
        Some(values) => values.0.iter().map(sea_to_rusqlite).collect(),
        None => Vec::new(),
    }
}

/// Maps a SeaORM [`Value`] to rusqlite; unhandled / NULL variants become SQL NULL.
fn sea_to_rusqlite(v: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as R;
    match v {
        Value::Bool(Some(b)) => R::Integer(i64::from(*b)),
        Value::TinyInt(Some(n)) => R::Integer(i64::from(*n)),
        Value::SmallInt(Some(n)) => R::Integer(i64::from(*n)),
        Value::Int(Some(n)) => R::Integer(i64::from(*n)),
        Value::BigInt(Some(n)) => R::Integer(*n),
        Value::TinyUnsigned(Some(n)) => R::Integer(i64::from(*n)),
        Value::SmallUnsigned(Some(n)) => R::Integer(i64::from(*n)),
        Value::Unsigned(Some(n)) => R::Integer(i64::from(*n)),
        Value::BigUnsigned(Some(n)) => {
            i64::try_from(*n).map_or_else(|_| R::Real(*n as f64), R::Integer)
        }
        Value::Float(Some(n)) => R::Real(f64::from(*n)),
        Value::Double(Some(n)) => R::Real(*n),
        Value::String(Some(s)) => R::Text(s.to_string()),
        Value::Char(Some(c)) => R::Text(c.to_string()),
        Value::Bytes(Some(b)) => R::Blob(b.to_vec()),
        Value::ChronoDateTimeUtc(Some(dt)) => R::Text(dt.to_rfc3339()),
        Value::ChronoDateTime(Some(dt)) => R::Text(dt.and_utc().to_rfc3339()),
        _ => R::Null,
    }
}

/// Maps a SQLite `decl_type` onto the universal [`DbType`] (empty → Unspecified).
fn db_type_from_decl(decl: Option<&str>) -> DbType {
    decl.map_or(
        DbType::Unspecified,
        bookclerk_plugin_abi::db_type_from_declared,
    )
}

/// Maps a rusqlite cell back to SeaORM, using `decl_type` for typed NULLs.
fn rusqlite_to_sea(v: rusqlite::types::Value, decl_type: Option<&str>, column: &str) -> Value {
    match v {
        rusqlite::types::Value::Null => {
            bookclerk_plugin_sdk::database_adapter::typed_null(decl_type, column)
        }
        rusqlite::types::Value::Integer(n) => Value::BigInt(Some(n)),
        rusqlite::types::Value::Real(n) => Value::Double(Some(n)),
        rusqlite::types::Value::Text(s) => Value::String(Some(s)),
        rusqlite::types::Value::Blob(b) => Value::Bytes(Some(b)),
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::summarize_sql;

    #[test]
    fn savepoint_control_is_recognised_and_nothing_else() {
        for sql in [
            "SAVEPOINT bookclerk_nested_atomic",
            "release savepoint sp_1;",
            "RELEASE sp",
            "ROLLBACK TO SAVEPOINT sp",
            "ROLLBACK TRANSACTION TO sp",
        ] {
            assert!(super::is_savepoint_control(sql), "{sql}");
        }
        for sql in [
            "ROLLBACK",
            "SAVEPOINT",
            "SAVEPOINT a; DELETE FROM t",
            "SAVEPOINT a b",
            "RELEASE SAVEPOINT",
            "ROLLBACK TO",
            "INSERT INTO t VALUES (1)",
            "SAVEPOINT \"quoted\"",
        ] {
            assert!(!super::is_savepoint_control(sql), "{sql}");
        }
    }

    #[tokio::test]
    async fn preview_refuses_writes_and_cannot_recreate_a_vanished_source() {
        use sea_orm::ConnectionTrait;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("source.db");
        let conn = rusqlite::Connection::open(&path).expect("create source");
        conn.execute_batch("CREATE TABLE t (id INTEGER)")
            .expect("seed source");
        drop(conn);
        let bytes = std::fs::read(&path).expect("read source");
        let db = super::open_preview(&path).await.expect("open read-only");
        let err = db
            .execute_unprepared("INSERT INTO t VALUES (1)")
            .await
            .expect_err("preview must refuse writes");
        assert!(err.to_string().contains("readonly"), "{err}");
        drop(db);
        assert_eq!(std::fs::read(&path).expect("read source"), bytes);

        // Host planning saw this file. If it disappears before openSession,
        // the guest's SQLite flags must refuse to recreate it.
        std::fs::remove_file(&path).expect("remove source after planning");
        assert!(super::open_preview(&path).await.is_err());
        assert!(!path.exists());
        let absent = dir.path().join("absent");
        assert!(super::open_preview(&absent.join("source.db"))
            .await
            .is_err());
        assert!(!absent.exists());
    }

    /// A cleanly closed WAL source without sidecars is refused before
    /// SQLite opens it, and neither the file nor its directory changes; the
    /// same file in TRUNCATE mode still opens.
    #[tokio::test]
    async fn preview_refuses_a_wal_source_without_sidecars_untouched() {
        use sea_orm::ConnectionTrait;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("source.db");
        let conn = rusqlite::Connection::open(&path).expect("create source");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1);",
        )
        .expect("seed source");
        drop(conn);
        let listing = |dir: &std::path::Path| {
            let mut names: Vec<_> = std::fs::read_dir(dir)
                .expect("list")
                .map(|entry| entry.expect("entry").file_name())
                .collect();
            names.sort();
            names
        };
        assert_eq!(
            listing(dir.path()),
            vec![std::ffi::OsString::from("source.db")]
        );
        let bytes = std::fs::read(&path).expect("read source");

        let err = super::preview_source_is_readable(&path).expect_err("WAL without sidecars");
        assert!(err.contains("WAL"), "{err}");
        assert_eq!(std::fs::read(&path).expect("read source"), bytes);
        assert_eq!(
            listing(dir.path()),
            vec![std::ffi::OsString::from("source.db")]
        );

        let conn = rusqlite::Connection::open(&path).expect("reopen");
        conn.execute_batch("PRAGMA journal_mode = TRUNCATE;")
            .expect("leave WAL");
        drop(conn);
        super::preview_source_is_readable(&path).expect("rollback-journal source");
        let db = super::open_preview(&path).await.expect("open read-only");
        let rows = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT id FROM t",
            ))
            .await
            .expect("count");
        assert_eq!(rows.len(), 1);
    }

    #[tokio::test]
    async fn a_staged_unit_replaces_the_live_database_in_one_step() {
        use sea_orm::ConnectionTrait;

        let dir = tempfile::tempdir().expect("tempdir");
        let live = dir.path().join("library.db");
        let staged = dir.path().join("staged.db");
        let old = rusqlite::Connection::open(&live).expect("create live");
        old.execute_batch("CREATE TABLE old_only (id INTEGER); INSERT INTO old_only VALUES (7);")
            .expect("seed live");

        let unit = super::open_staged_unit(&staged).await.expect("open staged");
        assert!(
            super::open_staged_unit(&staged).await.is_err(),
            "an existing staged path is refused"
        );
        for sql in [
            "CREATE TABLE parent (id INTEGER PRIMARY KEY)",
            "CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parent(id))",
            "INSERT INTO child VALUES (1, 1)",
            "INSERT INTO parent VALUES (1)",
        ] {
            unit.execute_unprepared(sql)
                .await
                .expect("rows load in any order while checks are off");
        }
        super::assert_staged_constraints(&unit)
            .await
            .expect("constraints hold");
        drop(unit);

        super::replace_with_staged(&staged, &live).expect("swap in");
        // A connection opened before the swap sees the new contents.
        let parents: i64 = old
            .query_row("SELECT count(*) FROM parent", [], |row| row.get(0))
            .expect("restored table");
        assert_eq!(parents, 1);
        assert!(old
            .query_row("SELECT count(*) FROM old_only", [], |row| row
                .get::<_, i64>(0))
            .is_err());
        super::remove_staged_unit(&staged).expect("remove staged");
        assert!(!staged.exists());
    }

    #[tokio::test]
    async fn a_staged_foreign_key_violation_is_refused_before_the_swap() {
        use sea_orm::ConnectionTrait;

        let dir = tempfile::tempdir().expect("tempdir");
        let staged = dir.path().join("staged.db");
        let unit = super::open_staged_unit(&staged).await.expect("open staged");
        for sql in [
            "CREATE TABLE parent (id INTEGER PRIMARY KEY)",
            "CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parent(id))",
            "INSERT INTO child VALUES (1, 99)",
        ] {
            unit.execute_unprepared(sql).await.expect("load");
        }
        let err = super::assert_staged_constraints(&unit)
            .await
            .expect_err("dangling reference");
        assert!(err.to_string().contains("child"), "{err}");
    }

    #[test]
    fn summarize_sql_truncates_ascii() {
        let sql = "SELECT ".to_string() + &"x".repeat(200);
        let summary = summarize_sql(&sql);
        assert!(summary.ends_with("..."));
        assert_eq!(summary.len(), 183);
    }

    #[test]
    fn begin_rolls_back_an_orphan_transaction_before_starting_another() {
        let conn = rusqlite::Connection::open_in_memory().expect("memory");
        conn.execute_batch(
            "CREATE TABLE t (id INTEGER PRIMARY KEY); BEGIN IMMEDIATE; INSERT INTO t (id) VALUES (1);",
        )
        .expect("orphan begin");
        let mut state = super::SqliteState {
            conn,
            txn_depth: 0,
            closed: false,
            fault: None,
        };
        assert!(
            !state.conn.is_autocommit(),
            "the raw BEGIN must still be open"
        );
        state.begin().expect("begin after orphan");
        let n: i64 = state
            .conn
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .expect("count");
        assert_eq!(n, 0, "the uncommitted orphan insert must not survive");
        state
            .conn
            .execute("INSERT INTO t (id) VALUES (2)", [])
            .expect("insert");
        state.commit().expect("commit");
        assert!(state.conn.is_autocommit());
        let n: i64 = state
            .conn
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .expect("count after commit");
        assert_eq!(n, 1);
        state.begin().expect("second begin");
        state.rollback().expect("rollback");
        assert!(state.conn.is_autocommit());
    }

    /// Which rollback the engine refuses in [`refuse_rollbacks`].
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Refuse {
        /// Nothing.
        None,
        /// The outer `ROLLBACK`.
        Root,
        /// `ROLLBACK TO SAVEPOINT`.
        Savepoint,
    }

    /// Makes `conn` refuse the rollback the returned switch names.
    fn refuse_rollbacks(
        conn: &mut rusqlite::Connection,
    ) -> std::sync::Arc<std::sync::Mutex<Refuse>> {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let refuse = std::sync::Arc::new(std::sync::Mutex::new(Refuse::None));
        let switch = std::sync::Arc::clone(&refuse);
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            let refused = match ctx.action {
                AuthAction::Transaction {
                    operation: TransactionOperation::Rollback,
                } => Refuse::Root,
                AuthAction::Savepoint {
                    operation: TransactionOperation::Rollback,
                    ..
                } => Refuse::Savepoint,
                _ => return Authorization::Allow,
            };
            if *switch.lock().expect("switch") == refused {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .expect("authorizer");
        refuse
    }

    /// A proxied in-memory database with table `t`, its shared state, and
    /// its rollback switch.
    async fn refusing_database() -> (
        sea_orm::DatabaseConnection,
        std::sync::Arc<std::sync::Mutex<super::SqliteState>>,
        std::sync::Arc<std::sync::Mutex<Refuse>>,
    ) {
        let mut conn = rusqlite::Connection::open_in_memory().expect("memory");
        conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY)")
            .expect("table");
        let refuse = refuse_rollbacks(&mut conn);
        let proxy = super::SqliteProxy::new(conn).expect("proxy");
        let state = std::sync::Arc::clone(&proxy.conn);
        let db = sea_orm::Database::connect_proxy(
            sea_orm::DbBackend::Sqlite,
            std::sync::Arc::new(Box::new(proxy)),
        )
        .await
        .expect("connect");
        (db, state, refuse)
    }

    /// Rows in `t`, read on the raw connection.
    fn rows_in_t(state: &std::sync::Mutex<super::SqliteState>) -> i64 {
        let state = state.lock().expect("state");
        assert!(state.conn.is_autocommit(), "no transaction is left open");
        state
            .conn
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .expect("count")
    }

    /// A failed `ROLLBACK` neither wedges the writer nor lets the next
    /// caller's statements join the leftover transaction: they are refused
    /// until the engine rolls back, and the writer then recovers by itself.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_rollback_does_not_wedge_or_leak_into_the_next_writer() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let (db, state, refuse) = refusing_database().await;
        let writer = db.clone();
        let switch = std::sync::Arc::clone(&refuse);
        let fault = tokio::spawn(async move {
            let txn = writer.begin().await.expect("begin");
            txn.execute_unprepared("INSERT INTO t (id) VALUES (1)")
                .await
                .expect("insert");
            *switch.lock().expect("switch") = Refuse::Root;
            txn.rollback()
                .await
                .expect("the proxy cannot fail the call");
            bookclerk_db_exec::take_rollback_failure()
        })
        .await
        .expect("writer task");
        assert!(fault.is_some(), "the caller learns the rollback failed");

        let next = db.clone();
        let refused = tokio::spawn(async move {
            let write = next
                .execute_unprepared("INSERT INTO t (id) VALUES (2)")
                .await;
            let read = next.query_all_raw(count_of_t()).await;
            let ping = next.ping().await;
            let begin = next.begin().await;
            if let Ok(txn) = begin {
                let run = txn
                    .execute_unprepared("INSERT INTO t (id) VALUES (3)")
                    .await;
                assert!(run.is_err(), "a transaction opened over the leftover one");
                let _ = txn.rollback().await;
            }
            let _ = bookclerk_db_exec::take_txn_fault();
            (write.is_err(), read.is_err(), ping.is_err())
        });
        let refused = tokio::time::timeout(std::time::Duration::from_secs(5), refused)
            .await
            .expect("the writer is wedged behind the failed rollback")
            .expect("next task");
        assert_eq!(refused, (true, true, true));

        *refuse.lock().expect("switch") = Refuse::None;
        let next = db.clone();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::spawn(async move {
                next.execute_unprepared("INSERT INTO t (id) VALUES (4)")
                    .await
                    .expect("the writer recovered");
            }),
        )
        .await
        .expect("still wedged")
        .expect("recovery task");
        assert_eq!(rows_in_t(&state), 1, "only the recovered write survives");
    }

    /// `SELECT COUNT(*)` over the test table.
    fn count_of_t() -> sea_orm::Statement {
        sea_orm::Statement::from_string(sea_orm::DbBackend::Sqlite, "SELECT COUNT(*) AS n FROM t")
    }

    /// A savepoint that cannot be rolled back dooms its whole transaction:
    /// nothing more runs in it, its `COMMIT` fails, and the writer is free.
    #[tokio::test]
    async fn a_failed_savepoint_rollback_dooms_the_transaction() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let (db, state, refuse) = refusing_database().await;
        let outer = db.begin().await.expect("begin");
        let inner = outer.begin().await.expect("savepoint");
        inner
            .execute_unprepared("INSERT INTO t (id) VALUES (1)")
            .await
            .expect("insert");
        *refuse.lock().expect("switch") = Refuse::Savepoint;
        inner
            .rollback()
            .await
            .expect("the proxy cannot fail the call");
        assert!(bookclerk_db_exec::take_rollback_failure().is_some());
        assert!(outer
            .execute_unprepared("INSERT INTO t (id) VALUES (2)")
            .await
            .is_err());
        // A nested transaction opened now fails, and ending it must not end
        // the outer one: what runs next would be durable at once.
        let nested = outer.begin().await.expect("the proxy cannot fail the call");
        assert!(bookclerk_db_exec::take_txn_fault().is_some());
        nested
            .rollback()
            .await
            .expect("the proxy cannot fail the call");
        assert!(!state.lock().expect("state").conn.is_autocommit());
        assert!(outer
            .execute_unprepared("INSERT INTO t (id) VALUES (2)")
            .await
            .is_err());
        let _ = outer.commit().await;
        let fault = bookclerk_db_exec::take_txn_fault().expect("the commit is reported failed");
        assert!(fault.contains("commit failed"), "{fault}");
        assert_eq!(rows_in_t(&state), 0, "the kept savepoint is not committed");
        db.execute_unprepared("INSERT INTO t (id) VALUES (3)")
            .await
            .expect("the writer is free");
        assert_eq!(rows_in_t(&state), 1);
    }

    /// Dropping a `BEGIN` whose cleanup rollback fails leaves the next
    /// writer to clean up, not to run inside the abandoned transaction.
    #[tokio::test]
    async fn an_abandoned_begin_that_cannot_roll_back_is_cleaned_up_later() {
        let (db, state, refuse) = refusing_database().await;
        let gate = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        state.lock().expect("state").begin().expect("begin");
        *refuse.lock().expect("switch") = Refuse::Root;
        drop(super::BeginHold {
            conn: std::sync::Arc::clone(&state),
            gate: Some(std::sync::Arc::clone(&gate).lock_owned().await),
            open: true,
            adopted: false,
        });
        assert!(gate.try_lock().is_ok(), "the gate is released");
        use sea_orm::ConnectionTrait;
        let insert = "INSERT INTO t (id) VALUES (1)";
        assert!(db.execute_unprepared(insert).await.is_err());
        *refuse.lock().expect("switch") = Refuse::None;
        db.execute_unprepared(insert).await.expect("recovered");
        assert_eq!(rows_in_t(&state), 1);
    }

    /// The shutdown checkpoint ends even when the engine will not roll back.
    #[tokio::test]
    async fn the_shutdown_checkpoint_ends_when_rollback_fails() {
        let (_db, state, refuse) = refusing_database().await;
        {
            let mut state = state.lock().expect("state");
            state.begin().expect("begin");
            state.begin().expect("savepoint");
        }
        *refuse.lock().expect("switch") = Refuse::Root;
        super::checkpoint_for_shutdown(&state);
        let mut state = state.lock().expect("state");
        assert_eq!(state.txn_depth, 0);
        assert!(state.ready().is_err(), "closed to later statements");
    }

    /// A streamed read that matches no row sends no page, so nothing fails
    /// to send when its reader leaves: the statement itself is interrupted
    /// and its read connection comes back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_streamed_scan_stops_when_its_reader_leaves() {
        use bookclerk_db_exec::ExecBudget;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scan.db");
        let _writer = super::open(&path).await.expect("open");
        let pool = std::sync::Arc::new(super::ReaderPool::open(&path, 1).expect("pool"));
        let budget = ExecBudget::unlimited();
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        budget.set_row_pages(tx);
        let scan = tokio::spawn({
            let (pool, budget) = (std::sync::Arc::clone(&pool), std::sync::Arc::clone(&budget));
            async move {
                // Would run for hours, and never yields a row.
                let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n \
                           WHERE i < 1000000000000) SELECT i FROM n WHERE i < 0";
                let statement = sea_orm::Statement::from_string(sea_orm::DbBackend::Sqlite, sql);
                pool.query(statement, budget).await
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!scan.is_finished(), "the scan runs while it has a reader");
        drop(rx);
        let err = tokio::time::timeout(std::time::Duration::from_secs(10), scan)
            .await
            .expect("the scan ran on without a reader")
            .expect("scan task")
            .expect_err("interrupted");
        assert!(err.to_string().contains("reader went away"), "{err}");
        assert!(
            !budget.streamed_reader_gone(),
            "the sink died with the scan"
        );
        let rows = pool
            .query(
                sea_orm::Statement::from_string(sea_orm::DbBackend::Sqlite, "SELECT 1 AS one"),
                budget,
            )
            .await
            .expect("the read connection is usable again")
            .expect("read-only");
        assert_eq!(rows.len(), 1);
    }

    /// A writer transaction on its own task, with one row inserted: a second
    /// insert and the rollback wait for `resume`.
    async fn other_task_writing(
        db: &sea_orm::DatabaseConnection,
    ) -> (
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<Result<(), sea_orm::DbErr>>,
    ) {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let (resume, resumed) = tokio::sync::oneshot::channel();
        let (ready, opened) = tokio::sync::oneshot::channel();
        let db = db.clone();
        let task = tokio::spawn(async move {
            let txn = db.begin().await?;
            txn.execute_unprepared("INSERT INTO t VALUES (1)").await?;
            let _ = ready.send(());
            let _ = resumed.await;
            txn.execute_unprepared("INSERT INTO t VALUES (2)").await?;
            // Undone as a whole, unless something ended it early.
            txn.rollback().await
        });
        opened.await.expect("the other transaction opened");
        (resume, task)
    }

    /// A database with an empty table `t`.
    async fn database_with_t() -> sea_orm::DatabaseConnection {
        use sea_orm::ConnectionTrait;
        let db = super::open_memory_unmigrated().await.expect("open");
        db.execute_unprepared("CREATE TABLE t (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        db
    }

    /// How many rows `t` holds.
    async fn rows_left(db: &sea_orm::DatabaseConnection) -> i64 {
        use sea_orm::ConnectionTrait;
        db.query_one_raw(count_of_t())
            .await
            .expect("count")
            .expect("row")
            .try_get("", "n")
            .expect("n")
    }

    /// How a caller ends the transaction it was handed.
    #[derive(Clone, Copy, Debug)]
    enum End {
        /// `rollback()`.
        Rollback,
        /// `commit()`.
        Commit,
        /// Dropping it.
        Drop,
    }

    /// Ending a transaction whose `BEGIN` failed leaves the transaction that
    /// another task opened in between alone.
    #[tokio::test]
    async fn ending_a_failed_begin_leaves_another_tasks_transaction_open() {
        use sea_orm::TransactionTrait;
        for end in [End::Rollback, End::Commit, End::Drop] {
            for elsewhere in [false, true] {
                let db = database_with_t().await;
                let failed = {
                    let db = db.clone();
                    tokio::spawn(async move {
                        let expired = bookclerk_db_exec::ExecBudget::new(Some(1), 0);
                        let txn = bookclerk_db_exec::with_exec_budget(expired, || db.begin())
                            .await
                            .expect("the proxy cannot fail the call");
                        let fault = bookclerk_db_exec::take_txn_fault().expect("begin failed");
                        assert!(fault.contains("deadline"), "{fault}");
                        let (go, gone) = tokio::sync::oneshot::channel::<()>();
                        let finish = async move {
                            let _ = gone.await;
                            match end {
                                End::Rollback => txn.rollback().await.expect("rollback"),
                                End::Commit => {
                                    txn.commit().await.expect("the proxy cannot fail the call");
                                    let fault = bookclerk_db_exec::take_txn_fault();
                                    assert!(fault.is_some(), "nothing was committed");
                                }
                                End::Drop => drop(txn),
                            }
                        };
                        (go, finish, db)
                    })
                };
                // `elsewhere` ends it on another task than the one that opened it.
                let (go, finish, db) = failed.await.expect("begin task");
                let (resume, other) = other_task_writing(&db).await;
                go.send(()).expect("still waiting");
                if elsewhere {
                    tokio::spawn(finish).await.expect("end task");
                } else {
                    finish.await;
                }
                resume.send(()).expect("still waiting");
                other.await.expect("task").expect("statements");
                assert_eq!(rows_left(&db).await, 0, "{end:?}, elsewhere: {elsewhere}");
            }
        }
    }

    /// A caller that gives up while it waits for the writer ends nothing.
    #[tokio::test]
    async fn cancelling_a_waiting_begin_leaves_the_open_transaction_alone() {
        use sea_orm::TransactionTrait;
        let db = database_with_t().await;
        let (resume, other) = other_task_writing(&db).await;
        let waited = tokio::time::timeout(std::time::Duration::from_millis(50), db.begin()).await;
        assert!(waited.is_err(), "the writer is taken");
        resume.send(()).expect("still waiting");
        other.await.expect("task").expect("statements");
        assert_eq!(
            rows_left(&db).await,
            0,
            "the other transaction stayed whole"
        );
    }

    /// The same when both callers share one task: the one that gave up is not
    /// taken for the one that got the writer.
    #[tokio::test]
    async fn cancelling_a_waiting_begin_leaves_its_own_tasks_transaction_alone() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let db = database_with_t().await;
        let (resume, other) = other_task_writing(&db).await;
        let mut first = Box::pin(db.begin());
        let mut second = Box::pin(db.begin());
        let wait = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(wait, &mut first).await.is_err());
        assert!(tokio::time::timeout(wait, &mut second).await.is_err());
        resume.send(()).expect("still waiting");
        other.await.expect("task").expect("statements");
        let txn = first.await.expect("begin");
        txn.execute_unprepared("INSERT INTO t VALUES (1)")
            .await
            .expect("insert");
        drop(second);
        txn.execute_unprepared("INSERT INTO t VALUES (2)")
            .await
            .expect("insert");
        txn.rollback().await.expect("rollback");
        assert_eq!(rows_left(&db).await, 0);
    }

    /// A nested `begin()` that fails belongs to the open transaction: ending
    /// it does not end the outer one, which can then only be rolled back.
    #[tokio::test]
    async fn a_failed_nested_begin_dooms_only_its_own_transaction() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let db = database_with_t().await;
        let outer = db.begin().await.expect("begin");
        outer
            .execute_unprepared("INSERT INTO t VALUES (1)")
            .await
            .expect("insert");
        bookclerk_db_exec::inject_begin_failures(1);
        let nested = outer.begin().await.expect("the proxy cannot fail the call");
        assert!(bookclerk_db_exec::take_txn_fault().is_some());
        nested.rollback().await.expect("rollback");
        outer
            .execute_unprepared("INSERT INTO t VALUES (2)")
            .await
            .expect_err("no statement runs, least of all in autocommit");
        outer
            .commit()
            .await
            .expect("the proxy cannot fail the call");
        let _ = bookclerk_db_exec::take_txn_fault().expect("the commit is reported failed");
        assert_eq!(rows_left(&db).await, 0);
    }

    /// A transaction that opened still ends when its last hook runs on
    /// another task, and the writer is free again.
    #[tokio::test]
    async fn an_open_transaction_can_end_on_another_task() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let db = database_with_t().await;
        for (commit, rows) in [(false, 0), (true, 1)] {
            let txn = db.begin().await.expect("begin");
            txn.execute_unprepared("INSERT INTO t VALUES (1)")
                .await
                .expect("insert");
            tokio::spawn(async move {
                if commit {
                    txn.commit().await
                } else {
                    txn.rollback().await
                }
            })
            .await
            .expect("task")
            .expect("end");
            assert_eq!(rows_left(&db).await, rows);
        }
    }

    #[test]
    fn summarize_sql_truncates_on_utf8_char_boundary() {
        // Thai vowel U+0E35 is 3 UTF-8 bytes; a 180-byte slice lands inside it.
        let sql = format!("SELECT {}", "สวัสดี".repeat(40));
        let summary = summarize_sql(&sql);
        assert!(summary.ends_with("..."));
        let body = &summary[..summary.len() - 3];
        assert!(body.len() <= 180);
        assert!(summary.is_char_boundary(body.len()));
        assert!(!body.is_empty());
    }

    async fn open_pair() -> (
        sea_orm::DatabaseConnection,
        sea_orm::DatabaseConnection,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("begin.db");
        let first = super::open(&path).await.expect("first");
        let second = super::open(&path).await.expect("second");
        (first, second, dir)
    }

    async fn commit_marker(db: &sea_orm::DatabaseConnection, table: &str) {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let txn = db.begin().await.expect("begin");
        txn.execute_unprepared(&format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"))
            .await
            .unwrap_or_else(|err| panic!("create {table}: {err}"));
        txn.commit().await.expect("commit");
    }

    /// Aborts the in-flight begin and unblocks its pause if the test unwinds.
    struct InflightBegin {
        /// Unblocks the blocking thread. Does not itself mean cancel.
        release: Option<std::sync::mpsc::Sender<()>>,
        /// Waiter whose future is dropped on unwind.
        task: Option<tokio::task::JoinHandle<()>>,
    }

    impl Drop for InflightBegin {
        fn drop(&mut self) {
            if let Some(task) = self.task.take() {
                task.abort();
            }
            if let Some(tx) = self.release.take() {
                let _ = tx.send(());
            }
        }
    }

    fn release_paused_begin(release: std::sync::mpsc::Sender<()>) {
        let _ = release.send(());
    }

    async fn cancel_begin_at(point: super::BeginPausePoint, label: &str) {
        use sea_orm::ConnectionTrait;
        use std::sync::mpsc;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (db, peer, dir) = open_pair().await;
        super::arm_begin_pause(&dir.path().join("begin.db"), point, entered_tx, release_rx);
        let same = db.clone();
        let task = tokio::spawn(async move {
            use sea_orm::TransactionTrait;
            let _ = db.begin().await;
        });
        let mut inflight = InflightBegin {
            release: Some(release_tx),
            task: Some(task),
        };
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_else(|_| panic!("{label}: blocking begin did not reach {point:?}"));
        let (started_tx, started_rx) = mpsc::channel();
        let same_table = format!("{label}_same");
        let blocked = tokio::spawn(async move {
            let _ = started_tx.send(());
            commit_marker(&same, &same_table).await;
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_else(|_| panic!("{label}: same-connection request did not start"));
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !blocked.is_finished(),
            "{label}: another request finished while BEGIN was still in flight"
        );
        let task = inflight.task.take().expect("begin task");
        let release = inflight.release.take().expect("pause release");
        task.abort();
        let joined = tokio::time::timeout(std::time::Duration::from_millis(500), task)
            .await
            .unwrap_or_else(|_| panic!("{label}: cancelling BEGIN waited on the blocking thread"));
        assert!(
            joined
                .expect_err("BEGIN finished instead of cancelling")
                .is_cancelled(),
            "{label}: BEGIN task was not cancelled"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(
            !blocked.is_finished(),
            "{label}: gate released before the blocking attempt cleaned up"
        );
        release_paused_begin(release);
        tokio::time::timeout(std::time::Duration::from_secs(3), blocked)
            .await
            .unwrap_or_else(|_| panic!("{label}: same connection still holds the write lock"))
            .unwrap_or_else(|err| panic!("{label}: same-connection task failed: {err}"));
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            commit_marker(&peer, &format!("{label}_peer")),
        )
        .await
        .unwrap_or_else(|_| panic!("{label}: peer connection still blocked"));
        peer.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            format!("SELECT COUNT(*) AS n FROM {label}_same"),
        ))
        .await
        .unwrap_or_else(|err| panic!("{label}: committed work is not visible: {err}"))
        .unwrap_or_else(|| panic!("{label}: committed table missing"));
        super::disarm_begin_pause(&dir.path().join("begin.db"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn cancelled_begin_does_not_leak_a_write_lock_or_share_a_transaction() {
        cancel_begin_at(super::BeginPausePoint::BeforeBegin, "before").await;
        cancel_begin_at(super::BeginPausePoint::AfterBegin, "after").await;
        let _ = bookclerk_db_exec::take_txn_fault();
        deadline_stops_a_contended_begin().await;
        commit_waits_for_a_reader_on_another_connection().await;
        queued_begin_cancel_on_a_saturated_pool_keeps_the_runtime_alive().await;
    }

    /// External watchdog around a current-thread runtime whose blocking pool has one thread.
    async fn queued_begin_cancel_on_a_saturated_pool_keeps_the_runtime_alive() {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                saturated_pool_begin_scenario,
            ));
            let _ = done_tx.send(result);
        });
        match done_rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(Ok(())) => {
                let _ = worker.join();
            }
            Ok(Err(payload)) => {
                let _ = worker.join();
                std::panic::resume_unwind(payload);
            }
            Err(_) => {
                eprintln!("watchdog: cancelling a queued BEGIN blocked the runtime");
                std::process::exit(1);
            }
        }
    }

    /// One blocking thread waits on an async signal. `BEGIN` queues behind it.
    ///
    /// Cancelling the waiter must let an async heartbeat keep advancing, then
    /// both connections must be able to commit once the pool drains.
    fn saturated_pool_begin_scenario() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .expect("current-thread runtime");
        rt.block_on(async {
            use sea_orm::ConnectionTrait;
            use std::sync::atomic::{AtomicU64, Ordering};
            let beats = std::sync::Arc::new(AtomicU64::new(0));
            let beats_task = std::sync::Arc::clone(&beats);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                    beats_task.fetch_add(1, Ordering::SeqCst);
                }
            });

            let (db, peer, _dir) = open_pair().await;
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
            let blocker = tokio::task::spawn_blocking(move || {
                let _ = entered_tx.send(());
                let _ = go_rx.blocking_recv();
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("blocking pool was not occupied");

            let same = db.clone();
            let begin_task = tokio::spawn(async move {
                use sea_orm::TransactionTrait;
                let _ = db.begin().await;
            });
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            assert!(
                !begin_task.is_finished(),
                "BEGIN ran while the only blocking thread was occupied"
            );
            let before = beats.load(Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(
                beats.load(Ordering::SeqCst) > before,
                "heartbeat stalled while BEGIN was queued"
            );

            begin_task.abort();
            let joined = tokio::time::timeout(std::time::Duration::from_millis(500), begin_task)
                .await
                .expect("cancelling a queued BEGIN blocked the runtime");
            assert!(
                joined
                    .expect_err("queued BEGIN finished instead of cancelling")
                    .is_cancelled(),
                "queued BEGIN task was not cancelled"
            );
            let before = beats.load(Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(
                beats.load(Ordering::SeqCst) > before,
                "heartbeat stalled after cancelling queued BEGIN"
            );

            let _ = go_tx.send(());
            tokio::time::timeout(std::time::Duration::from_secs(2), blocker)
                .await
                .expect("pool occupant did not finish")
                .expect("pool occupant panicked");
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                commit_marker(&same, "queued_same"),
            )
            .await
            .expect("same connection still holds a transaction");
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                commit_marker(&peer, "queued_peer"),
            )
            .await
            .expect("peer connection still blocked");
            peer.query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "SELECT COUNT(*) AS n FROM queued_same",
            ))
            .await
            .expect("committed work is not visible")
            .expect("committed table missing");
        });
    }

    async fn deadline_stops_a_contended_begin() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        use std::time::{SystemTime, UNIX_EPOCH};
        let (holder, waiter, _dir) = open_pair().await;
        let held = holder.begin().await.expect("holder begin");
        held.execute_unprepared("CREATE TABLE held (id INTEGER PRIMARY KEY)")
            .await
            .expect("hold lock");
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_millis() as u64;
        let budget = bookclerk_db_exec::ExecBudget::new(Some(now_ms.saturating_add(200)), 0);
        let started = std::time::Instant::now();
        let err = bookclerk_db_exec::with_exec_budget(budget, || async {
            let _txn = waiter.begin().await;
            waiter
                .execute_unprepared("CREATE TABLE should_not_run (id INTEGER PRIMARY KEY)")
                .await
        })
        .await
        .expect_err("deadline must fail the begin");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "deadline retry waited {:?}",
            started.elapsed()
        );
        assert!(err.to_string().contains("deadline"), "{err}");
        let _ = bookclerk_db_exec::take_txn_fault();
        held.commit().await.expect("release holder");
        commit_marker(&waiter, "after_deadline").await;
    }

    /// A rollback journal makes `COMMIT` wait for every reader on the file.
    /// A reader that outlasts one busy slice must delay the commit, not fail it.
    /// Runs inside the single `BEGIN` test so no armed pause can catch it.
    async fn commit_waits_for_a_reader_on_another_connection() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("commit.db");
        let db = super::open(&path).await.expect("open");
        commit_marker(&db, "seen").await;
        let reader = rusqlite::Connection::open(&path).expect("reader");
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM seen;")
            .expect("reader holds a shared lock");
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            reader.execute_batch("COMMIT").expect("reader ends");
        });
        let txn = db.begin().await.expect("begin");
        txn.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
            .await
            .expect("insert");
        txn.commit().await.expect("commit waits for the reader");
        release.join().expect("reader thread");
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS n FROM seen",
            ))
            .await
            .expect("count")
            .expect("row");
        assert_eq!(row.try_get::<i64>("", "n").expect("n"), 1);
    }

    /// Autocommit statements outside a transaction get the same busy budget as
    /// `BEGIN`. A peer that holds the write lock for longer than one busy
    /// slice must delay a write on another connection, not fail it. Under WAL
    /// a read does not wait at all: it sees the last committed snapshot.
    #[tokio::test]
    async fn autocommit_statements_wait_for_a_writer_on_another_connection() {
        use sea_orm::ConnectionTrait;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("autocommit.db");
        let db = super::open(&path).await.expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        let writer = rusqlite::Connection::open(&path).expect("writer");
        let hold = std::time::Duration::from_millis(300);
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (next_tx, next_rx) = std::sync::mpsc::channel::<()>();
        let peer = std::thread::spawn(move || {
            // EXCLUSIVE blocks readers; RESERVED (IMMEDIATE) blocks writers.
            for begin in ["BEGIN EXCLUSIVE", "BEGIN IMMEDIATE"] {
                writer.execute_batch(begin).expect("peer takes the lock");
                locked_tx.send(()).expect("locked");
                std::thread::sleep(hold);
                writer.execute_batch("COMMIT").expect("peer releases");
                let _ = next_rx.recv();
            }
        });
        locked_rx.recv().expect("exclusive held");
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS n FROM seen",
            ))
            .await
            .expect("read waits for the peer")
            .expect("row");
        assert_eq!(row.try_get::<i64>("", "n").expect("n"), 0);
        next_tx.send(()).expect("next phase");
        locked_rx.recv().expect("reserved held");
        db.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
            .await
            .expect("write waits for the peer");
        next_tx.send(()).expect("done");
        peer.join().expect("peer thread");
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS n FROM seen",
            ))
            .await
            .expect("count")
            .expect("row");
        assert_eq!(row.try_get::<i64>("", "n").expect("n"), 1);
    }

    /// A contended autocommit statement stops retrying once its session is
    /// cancelled or its request deadline passes, and reports that rather than
    /// the raw busy error.
    #[tokio::test]
    async fn autocommit_retries_stop_at_cancel_and_deadline() {
        use sea_orm::ConnectionTrait;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("autocommit_stop.db");
        let db = super::open(&path).await.expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        let writer = rusqlite::Connection::open(&path).expect("writer");
        writer
            .execute_batch("BEGIN IMMEDIATE")
            .expect("peer takes the lock");

        let cancel = Arc::new(AtomicBool::new(false));
        let budget = bookclerk_db_exec::ExecBudget::with_cancel(None, 0, Some(Arc::clone(&cancel)));
        let raise = Arc::clone(&cancel);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            raise.store(true, Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        let err = bookclerk_db_exec::with_exec_budget(budget, || async {
            db.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
                .await
        })
        .await
        .expect_err("cancel must stop the retries");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancel waited {:?}",
            started.elapsed()
        );
        assert!(err.to_string().contains("cancelled"), "{err}");

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_millis() as u64;
        let budget = bookclerk_db_exec::ExecBudget::new(Some(now_ms.saturating_add(150)), 0);
        let started = std::time::Instant::now();
        let err = bookclerk_db_exec::with_exec_budget(budget, || async {
            db.execute_unprepared("INSERT INTO seen (id) VALUES (2)")
                .await
        })
        .await
        .expect_err("deadline must stop the retries");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "deadline waited {:?}",
            started.elapsed()
        );
        assert!(err.to_string().contains("deadline_exceeded"), "{err}");

        writer.execute_batch("COMMIT").expect("peer releases");
        db.execute_unprepared("INSERT INTO seen (id) VALUES (3)")
            .await
            .expect("write after release");
    }

    /// Leaves `crashed.db` and `crashed.db-journal` in `dir` exactly as a
    /// process killed in the middle of a write would: the database file holds
    /// some uncommitted pages and the journal holds the originals.
    ///
    /// # Returns
    ///
    /// The path of the crashed database and the committed rows it must roll
    /// back to.
    fn plant_hot_journal(dir: &std::path::Path) -> (std::path::PathBuf, Vec<(i64, String)>) {
        let live = dir.join("live.db");
        let conn = rusqlite::Connection::open(&live).expect("live db");
        conn.execute_batch(
            "PRAGMA journal_mode = TRUNCATE;
             CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL);",
        )
        .expect("schema");
        let committed: Vec<(i64, String)> = (0..200)
            .map(|id| (id, format!("committed-{id}-{}", "x".repeat(400))))
            .collect();
        for (id, v) in &committed {
            conn.execute("INSERT INTO t (id, v) VALUES (?1, ?2)", (id, v))
                .expect("committed row");
        }
        // A tiny page cache makes SQLite spill dirty pages into the database
        // file before COMMIT, which is what makes the journal hot.
        conn.execute_batch(
            "PRAGMA cache_size = 2;
             BEGIN IMMEDIATE;
             UPDATE t SET v = 'torn-' || id || '-' || substr(v, 1, 300);
             DELETE FROM t WHERE id % 3 = 0;",
        )
        .expect("uncommitted write");
        let crashed = dir.join("crashed.db");
        std::fs::copy(&live, &crashed).expect("copy db mid-write");
        std::fs::copy(dir.join("live.db-journal"), dir.join("crashed.db-journal"))
            .expect("copy journal mid-write");
        drop(conn);
        let journal = std::fs::read(dir.join("crashed.db-journal")).expect("journal bytes");
        assert!(
            journal.first().is_some_and(|byte| *byte != 0),
            "the planted journal must be hot"
        );
        (crashed, committed)
    }

    /// Reopening after a kill mid-write rolls the hot journal back without
    /// unlinking it, then moves the library to WAL. The jailed guest has no delete right in the files
    /// directory, so an unlink there fails the open with
    /// `SQLITE_IOERR_DELETE` (issue #1349).
    #[tokio::test]
    async fn open_rolls_back_a_hot_journal_without_unlinking_it() {
        use sea_orm::ConnectionTrait;
        let dir = tempfile::tempdir().expect("tempdir");
        let (crashed, committed) = plant_hot_journal(dir.path());
        let db = super::open(&crashed).await.expect("reopen after crash");
        let journal = dir.path().join("crashed.db-journal");
        assert!(
            journal.exists(),
            "opening must truncate the rolled-back journal, never unlink it"
        );
        let rows = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "SELECT id, v FROM t ORDER BY id",
            ))
            .await
            .expect("read after rollback");
        let rows: Vec<(i64, String)> = rows
            .iter()
            .map(|row| {
                (
                    row.try_get::<i64>("", "id").expect("id"),
                    row.try_get::<String>("", "v").expect("v"),
                )
            })
            .collect();
        assert_eq!(rows, committed, "rollback must restore the committed rows");
        let check = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "PRAGMA integrity_check",
            ))
            .await
            .expect("integrity check")
            .expect("integrity row");
        assert_eq!(
            check
                .try_get::<String>("", "integrity_check")
                .expect("result"),
            "ok"
        );
        // Recovery done, the library switched to WAL. The switch deletes the
        // rollback journal, which the truncating VFS turns into a truncation.
        let mode = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "PRAGMA journal_mode",
            ))
            .await
            .expect("journal mode")
            .expect("journal mode row");
        assert_eq!(
            mode.try_get::<String>("", "journal_mode").expect("mode"),
            "wal"
        );
        assert_eq!(
            std::fs::metadata(&journal).expect("journal kept").len(),
            0,
            "the WAL switch must truncate the old journal, never unlink it"
        );
        db.execute_unprepared("INSERT INTO t (id, v) VALUES (1000, 'after')")
            .await
            .expect("write after recovery");
        drop(db);
        assert!(journal.exists(), "closing must not unlink the old journal");
    }

    /// Reads `SELECT COUNT(*) AS n FROM seen` through `db`.
    async fn count_seen(db: &impl sea_orm::ConnectionTrait) -> i64 {
        db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT COUNT(*) AS n FROM seen",
        ))
        .await
        .expect("count")
        .expect("row")
        .try_get::<i64>("", "n")
        .expect("n")
    }

    /// Under WAL an autocommit read from another task runs on the read pool
    /// against the last committed snapshot instead of queueing behind an
    /// open write transaction, and sees the write once it commits.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reader_does_not_wait_for_an_open_write_transaction() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let dir = tempfile::tempdir().expect("tempdir");
        let db = super::open(&dir.path().join("pool.db"))
            .await
            .expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
        let writer = db.clone();
        let write = tokio::spawn(async move {
            let txn = writer.begin().await.expect("begin");
            txn.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
                .await
                .expect("insert");
            let _ = opened_tx.send(());
            let _ = finish_rx.await;
            txn.commit().await.expect("commit");
        });
        opened_rx.await.expect("write transaction open");
        let reader = db.clone();
        let read = tokio::spawn(async move { count_seen(&reader).await });
        let before = tokio::time::timeout(std::time::Duration::from_secs(2), read)
            .await
            .expect("the read queued behind the open write transaction")
            .expect("read task");
        assert_eq!(before, 0, "a reader must not see uncommitted rows");
        finish_tx.send(()).expect("finish");
        write.await.expect("write task");
        let reader = db.clone();
        let after = tokio::spawn(async move { count_seen(&reader).await })
            .await
            .expect("read task");
        assert_eq!(after, 1, "a read after the commit sees it");
    }

    /// A read-only batch opens its transaction on a reader: it neither waits
    /// for an open write transaction nor sees its rows, keeps one snapshot
    /// across its statements, refuses a write, and gives the reader back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_read_only_batch_runs_beside_an_open_write_transaction() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let dir = tempfile::tempdir().expect("tempdir");
        let db = super::open(&dir.path().join("snapshot.db"))
            .await
            .expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
        let writer = db.clone();
        let write = tokio::spawn(async move {
            let txn = writer.begin().await.expect("begin");
            txn.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
                .await
                .expect("insert");
            let _ = opened_tx.send(());
            let _ = finish_rx.await;
            txn.commit().await.expect("commit");
        });
        opened_rx.await.expect("write transaction open");
        let reader = db.clone();
        let (first_tx, first_rx) = tokio::sync::oneshot::channel();
        let (again_tx, again_rx) = tokio::sync::oneshot::channel::<()>();
        let read = tokio::spawn(bookclerk_db_exec::with_read_snapshot(async move {
            let txn = reader.begin().await.expect("read begin");
            let first = count_seen(&txn).await;
            let _ = first_tx.send(first);
            let _ = again_rx.await;
            let second = count_seen(&txn).await;
            let refused = txn
                .execute_unprepared("INSERT INTO seen (id) VALUES (2)")
                .await
                .expect_err("a read-only batch must not write");
            txn.commit().await.expect("read commit");
            (second, refused.to_string())
        }));
        let first = tokio::time::timeout(std::time::Duration::from_secs(2), first_rx)
            .await
            .expect("the read-only batch queued behind the open write transaction")
            .expect("first count");
        assert_eq!(first, 0, "a read-only batch must not see uncommitted rows");
        finish_tx.send(()).expect("finish");
        write.await.expect("write task");
        again_tx.send(()).expect("again");
        let (second, refused) = read.await.expect("read task");
        assert_eq!(second, 0, "one batch keeps one snapshot");
        assert!(refused.contains("read-only batch"), "{refused}");
        // Every reader went back: as many batches as readers open at once.
        let mut held = Vec::new();
        for _ in 0..super::READER_CONNECTIONS {
            let reader = db.clone();
            let (open_tx, open_rx) = tokio::sync::oneshot::channel();
            let (end_tx, end_rx) = tokio::sync::oneshot::channel::<()>();
            held.push((
                end_tx,
                tokio::spawn(bookclerk_db_exec::with_read_snapshot(async move {
                    let txn = reader.begin().await.expect("read begin");
                    let seen = count_seen(&txn).await;
                    let _ = open_tx.send(());
                    let _ = end_rx.await;
                    txn.rollback().await.expect("read rollback");
                    seen
                })),
            ));
            tokio::time::timeout(std::time::Duration::from_secs(2), open_rx)
                .await
                .expect("a reader was not returned to the pool")
                .expect("batch open");
        }
        for (end_tx, batch) in held {
            end_tx.send(()).expect("end");
            assert_eq!(batch.await.expect("batch"), 1);
        }
    }

    /// Batches that share one Tokio task (an RPC server polling every call
    /// inline) keep apart: a write batch beside an open read batch still
    /// writes, and a read batch beside an open write transaction neither
    /// joins it nor sees its rows.
    #[tokio::test]
    async fn read_and_write_batches_on_one_task_keep_apart() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let dir = tempfile::tempdir().expect("tempdir");
        let db = super::open(&dir.path().join("one-task.db"))
            .await
            .expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");

        // A read batch opens first; a write batch runs while it is open.
        let (read_open_tx, read_open_rx) = tokio::sync::oneshot::channel();
        let (wrote_tx, wrote_rx) = tokio::sync::oneshot::channel::<()>();
        let read = bookclerk_db_exec::with_read_snapshot(async {
            let txn = db.begin().await.expect("read begin");
            let first = count_seen(&txn).await;
            let _ = read_open_tx.send(());
            let _ = wrote_rx.await;
            let second = count_seen(&txn).await;
            txn.commit().await.expect("read commit");
            (first, second)
        });
        let write = async {
            read_open_rx.await.expect("read open");
            let txn = db.begin().await.expect("write begin");
            txn.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
                .await
                .expect("a write beside an open read batch must still write");
            txn.commit().await.expect("write commit");
            let _ = wrote_tx.send(());
        };
        let ((first, second), ()) = tokio::join!(read, write);
        assert_eq!((first, second), (0, 0), "the read batch keeps its snapshot");
        assert_eq!(count_seen(&db).await, 1);

        // A write transaction opens first; a read batch runs while it is open.
        let (write_open_tx, write_open_rx) = tokio::sync::oneshot::channel();
        let (read_done_tx, read_done_rx) = tokio::sync::oneshot::channel::<()>();
        let write = async {
            let txn = db.begin().await.expect("write begin");
            txn.execute_unprepared("INSERT INTO seen (id) VALUES (2)")
                .await
                .expect("insert");
            let _ = write_open_tx.send(());
            let _ = read_done_rx.await;
            txn.commit().await.expect("write commit");
        };
        let read = bookclerk_db_exec::with_read_snapshot(async {
            write_open_rx.await.expect("write open");
            let txn = db.begin().await.expect("read begin");
            let seen = count_seen(&txn).await;
            txn.commit().await.expect("read commit");
            let _ = read_done_tx.send(());
            seen
        });
        let ((), seen) = tokio::join!(write, read);
        assert_eq!(seen, 1, "a read batch must not see an open write");
        assert_eq!(count_seen(&db).await, 2);
    }

    /// Opening a file another process holds locked (a daemon mid-commit
    /// while a CLI opens) waits for the lock instead of failing at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn open_waits_for_a_peer_holding_the_file_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("held.db");
        let holder = rusqlite::Connection::open(&path).expect("holder");
        holder
            .execute_batch("CREATE TABLE seen (id INTEGER PRIMARY KEY); BEGIN EXCLUSIVE;")
            .expect("lock");
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            holder.execute_batch("COMMIT").expect("unlock");
            drop(holder);
        });
        let db = tokio::time::timeout(std::time::Duration::from_secs(10), super::open(&path))
            .await
            .expect("open gave up waiting")
            .expect("open after the peer released its lock");
        release.await.expect("release");
        assert_eq!(count_seen(&db).await, 0);
    }

    /// A statement that writes is never run on a reader: `INSERT ... RETURNING`
    /// arrives as a query and still lands through the writer.
    #[tokio::test]
    async fn a_writing_query_goes_to_the_writer() {
        use sea_orm::ConnectionTrait;
        let dir = tempfile::tempdir().expect("tempdir");
        let db = super::open(&dir.path().join("returning.db"))
            .await
            .expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        let rows = db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO seen (id) VALUES (7) RETURNING id",
            ))
            .await
            .expect("insert returning");
        assert_eq!(rows.len(), 1);
        assert_eq!(count_seen(&db).await, 1);
    }

    /// A read that cannot get a read connection gives up at its deadline or
    /// cancellation instead of waiting for one to free up.
    #[tokio::test]
    async fn a_reader_wait_ends_at_the_request_deadline() {
        let pool = std::sync::Arc::new(super::ReaderPool {
            idle: std::sync::Mutex::new(Vec::new()),
            permits: std::sync::Arc::new(tokio::sync::Semaphore::new(0)),
        });
        let expired = bookclerk_db_exec::ExecBudget::new(Some(1), 0);
        let Err(err) = pool.checkout(&expired).await else {
            panic!("no reader within the deadline");
        };
        assert!(err.to_string().contains("deadline"), "{err}");
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let cancelled = bookclerk_db_exec::ExecBudget::with_cancel(None, 0, Some(cancel));
        let Err(err) = pool.permit(&cancelled).await else {
            panic!("no reader once cancelled");
        };
        assert!(err.to_string().contains("cancelled"), "{err}");
    }

    /// Runs the shutdown checkpoint on the open writer of the file at
    /// `path` alone.
    fn checkpoint_file(path: &std::path::Path) -> bool {
        let want = std::fs::canonicalize(path).expect("database exists");
        let writers: Vec<_> = super::WAL_WRITERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect();
        let writer = writers
            .into_iter()
            .find(|writer| {
                let state = writer.lock().unwrap_or_else(|e| e.into_inner());
                state
                    .conn
                    .path()
                    .and_then(|p| std::fs::canonicalize(p).ok())
                    .is_some_and(|p| p == want)
            })
            .expect("the file has an open writer");
        super::checkpoint_for_shutdown(&writer)
    }

    /// The last connection to close checkpoints the WAL and keeps `-wal`
    /// (truncated) and `-shm` instead of deleting them, so the jail, which
    /// forbids deletes, never fails the close and a later read-only preview
    /// finds both sidecars. The shutdown
    /// checkpoint empties the WAL while the library is still open.
    #[tokio::test]
    async fn checkpoints_and_close_truncate_the_wal_instead_of_deleting_it() {
        use sea_orm::ConnectionTrait;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("close.db");
        let sidecar = |suffix: &str| dir.path().join(format!("close.db{suffix}"));
        let db = super::open(&path).await.expect("open");
        db.execute_unprepared("CREATE TABLE seen (id INTEGER PRIMARY KEY)")
            .await
            .expect("table");
        db.execute_unprepared("INSERT INTO seen (id) VALUES (1)")
            .await
            .expect("insert");
        assert!(
            std::fs::metadata(sidecar("-wal")).expect("wal").len() > 0,
            "committed pages sit in the WAL"
        );
        // Only this file's writer: the registry walk would also roll back
        // and close other tests' databases running in this process.
        assert!(checkpoint_file(&path), "the checkpoint finished");
        assert_eq!(
            std::fs::metadata(sidecar("-wal")).expect("wal kept").len(),
            0,
            "the shutdown checkpoint empties the WAL"
        );
        let err = db
            .execute_unprepared("INSERT INTO seen (id) VALUES (99)")
            .await
            .expect_err("a write after the shutdown checkpoint");
        assert!(err.to_string().contains("closed for shutdown"), "{err}");
        drop(db);
        let db = super::open(&path).await.expect("reopen");
        db.execute_unprepared("INSERT INTO seen (id) VALUES (2)")
            .await
            .expect("insert after reopening");
        drop(db);
        for suffix in ["-wal", "-shm"] {
            assert!(
                sidecar(suffix).exists(),
                "closing must keep {suffix}, never unlink it"
            );
        }
        assert_eq!(std::fs::metadata(sidecar("-wal")).expect("wal").len(), 0);
        let db = super::open(&path).await.expect("reopen");
        assert_eq!(
            count_seen(&db).await,
            2,
            "every commit is in the database file"
        );
    }

    /// An armed `BEGIN` pause applies only to connections on its own file, so
    /// a test running in parallel on another file neither stalls on it nor
    /// consumes it (issue #1656).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_begin_pause_only_catches_its_own_database() {
        use sea_orm::TransactionTrait;
        let (paused, _peer, paused_dir) = open_pair().await;
        let other_dir = tempfile::tempdir().expect("tempdir");
        let other = super::open(&other_dir.path().join("other.db"))
            .await
            .expect("other");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        super::arm_begin_pause(
            &paused_dir.path().join("begin.db"),
            super::BeginPausePoint::BeforeBegin,
            entered_tx,
            release_rx,
        );
        let txn = tokio::time::timeout(std::time::Duration::from_secs(2), other.begin())
            .await
            .expect("another database's BEGIN stalled on the pause")
            .expect("begin");
        txn.commit().await.expect("commit");
        assert!(
            entered_rx.try_recv().is_err(),
            "the pause fired for another file"
        );
        let task = tokio::spawn(async move {
            let txn = paused.begin().await.expect("paused begin");
            txn.commit().await.expect("paused commit");
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the pause still waits for its own database");
        release_tx.send(()).expect("release");
        task.await.expect("paused task");
    }

    #[tokio::test]
    async fn a_staged_unit_creates_its_missing_scratch_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("Packages/AC/Temp/restore.db");
        let db = super::open_staged_unit(&path).await.expect("staged unit");
        db.close().await.expect("close");
        assert!(path.is_file());
        super::open_staged_unit(&path)
            .await
            .expect_err("an existing file is refused");
    }

    #[test]
    fn drop_unit_files_removes_db_and_sidecars() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("binding.db");
        std::fs::write(&path, b"sqlite").expect("db file");
        let unit = path.display().to_string();
        std::fs::write(format!("{unit}-wal"), b"wal").expect("wal");
        std::fs::write(format!("{unit}-shm"), b"shm").expect("shm");
        std::fs::write(format!("{unit}-journal"), b"j").expect("journal");
        super::drop_unit_files(&unit).expect("drop sqlite unit");
        assert!(!path.exists(), "binding file must be gone");
        assert!(!std::path::Path::new(&format!("{unit}-wal")).exists());
        assert!(!std::path::Path::new(&format!("{unit}-shm")).exists());
        assert!(!std::path::Path::new(&format!("{unit}-journal")).exists());
        super::drop_unit_files(&unit).expect("missing unit is success");
    }
}
