//! Fail-closed acknowledgements for SeaORM's infallible proxy transaction hooks.
//!
//! `ProxyDatabaseTrait::{begin, commit, rollback}` return `()`. A failed
//! `BEGIN` that is only logged leaves later statements in autocommit; a failed
//! `COMMIT` still looks like success to [`sea_orm::DatabaseTransaction::commit`].
//! Proxies record a per-task fault instead and refuse subsequent statements.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::ThreadId;
use std::time::{SystemTime, UNIX_EPOCH};

use bookclerk_plugin_abi::DbColumn;
use sea_orm::DbErr;
use tokio::task::{try_id, Id as TaskId};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
/// Per-task identity used to pin sticky begin/commit faults.
enum TaskKey {
    /// Tokio task id when running inside the runtime.
    Tokio(TaskId),
    /// OS thread id when no Tokio task is available.
    Thread(ThreadId),
}

/// Current task key: Tokio id if present, otherwise the OS thread.
fn task_key() -> TaskKey {
    match try_id() {
        Some(id) => TaskKey::Tokio(id),
        None => TaskKey::Thread(std::thread::current().id()),
    }
}

/// Sticky begin/commit fault messages keyed by task (fail-closed after a hook error).
static FAULTS: LazyLock<Mutex<HashMap<TaskKey, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Remaining injected `BEGIN` failures for tests, keyed by task.
static INJECT_BEGIN: LazyLock<Mutex<HashMap<TaskKey, u32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Remaining injected `COMMIT` failures for tests, keyed by task.
static INJECT_COMMIT: LazyLock<Mutex<HashMap<TaskKey, u32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Remaining injected savepoint `RELEASE` failures for tests, keyed by task.
static INJECT_SAVEPOINT_RELEASE: LazyLock<Mutex<HashMap<TaskKey, u32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Remaining injected savepoint `ROLLBACK TO` failures for tests, keyed by task.
static INJECT_SAVEPOINT_ROLLBACK: LazyLock<Mutex<HashMap<TaskKey, u32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Process-wide savepoint `RELEASE` injections so a txn worker task can observe
/// faults armed by the test task that opened the transaction.
static GLOBAL_SAVEPOINT_RELEASE: AtomicU32 = AtomicU32::new(0);
/// Process-wide savepoint `ROLLBACK TO` injections (see [`GLOBAL_SAVEPOINT_RELEASE`]).
static GLOBAL_SAVEPOINT_ROLLBACK: AtomicU32 = AtomicU32::new(0);
/// Injected atomic session interrupt (cancel or deadline) for tests.
static INJECT_INTERRUPT: LazyLock<Mutex<HashMap<TaskKey, InjectedInterrupt>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Rows seen by the last completed atomic attempt (tests).
static LAST_QUERY_ROWS_SEEN: AtomicUsize = AtomicUsize::new(0);

tokio::task_local! {
    static TASK_EXEC_BUDGET: Arc<ExecBudget>;
    /// Id of the read-only batch running in this future, if any.
    static TASK_READ_SNAPSHOT: u64;
    /// Id of the atomic batch running in this future, if any.
    static TASK_BATCH_SCOPE: u64;
}

/// Request-scoped deadline and query row cap for one atomic attempt.
///
/// Stored on the Tokio task that owns the attempt and copied onto the engine
/// connection after it acquires the exclusive lease, so concurrent attempts
/// cannot overwrite each other.
#[derive(Debug)]
pub struct ExecBudget {
    /// Guest-visible deadline (`0` = none).
    deadline_unix_ms: AtomicU64,
    /// Advertised query row cap (`0` = unlimited).
    query_row_cap: AtomicUsize,
    /// Advertised per-statement result byte cap (`0` = unlimited), so an
    /// engine proxy stops materializing rows as soon as a result is too big.
    query_byte_cap: AtomicU32,
    /// Rows materialized by the current capped query.
    query_rows_seen: AtomicUsize,
    /// Engine column metadata for the in-flight query (crosses `spawn_blocking`).
    positional_columns: Mutex<Option<Vec<DbColumn>>>,
    /// Host cancel flag of the owning atomic session, when it has one.
    cancel: Option<Arc<AtomicBool>>,
    /// Where an engine proxy sends the in-flight query's rows a page at a
    /// time instead of returning them, for a streamed read (crosses
    /// `spawn_blocking`; taken by the first query that sees it).
    row_pages: Mutex<Option<RowPageSender>>,
    /// Watches the reader of the last page sink set here, also after a proxy
    /// has taken the sink ([`Self::streamed_reader_gone`]). Weak, so it never
    /// keeps the page channel open.
    row_page_reader: Mutex<Option<tokio::sync::mpsc::WeakSender<Vec<sea_orm::ProxyRow>>>>,
}

/// The sending half an engine proxy hands a streamed read's row pages to
/// ([`ExecBudget::take_row_pages`]). Its capacity is the backpressure: a
/// proxy blocks on a full channel while the reader is behind.
pub type RowPageSender = tokio::sync::mpsc::Sender<Vec<sea_orm::ProxyRow>>;

impl ExecBudget {
    /// Builds a budget for one atomic attempt.
    #[must_use]
    pub fn new(deadline_unix_ms: Option<u64>, query_row_cap: u32) -> Arc<Self> {
        Self::with_cancel(deadline_unix_ms, query_row_cap, None)
    }

    /// Builds a budget for one atomic attempt that also carries the session's
    /// host cancel flag, so engine retry loops can stop when it is raised.
    ///
    /// # Arguments
    ///
    /// * `deadline_unix_ms` - Guest-visible deadline (`None` = none).
    /// * `query_row_cap` - Advertised query row cap (`0` = unlimited).
    /// * `cancel` - Host cancel flag of the atomic session, if any.
    #[must_use]
    pub fn with_cancel(
        deadline_unix_ms: Option<u64>,
        query_row_cap: u32,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Arc<Self> {
        Self::with_result_caps(deadline_unix_ms, query_row_cap, 0, cancel)
    }

    /// Builds a budget for one atomic attempt with both result caps.
    ///
    /// # Arguments
    ///
    /// * `deadline_unix_ms` - Guest-visible deadline (`None` = none).
    /// * `query_row_cap` - Advertised query row cap (`0` = unlimited).
    /// * `query_byte_cap` - Advertised per-statement result byte cap (`0` =
    ///   unlimited); an inline attempt passes `maxResultBytes`, a streamed
    ///   attempt `maxStreamedResultBytes`.
    /// * `cancel` - Host cancel flag of the atomic session, if any.
    #[must_use]
    pub fn with_result_caps(
        deadline_unix_ms: Option<u64>,
        query_row_cap: u32,
        query_byte_cap: u32,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            deadline_unix_ms: AtomicU64::new(deadline_unix_ms.unwrap_or(0)),
            query_row_cap: AtomicUsize::new(usize::try_from(query_row_cap).unwrap_or(0)),
            query_byte_cap: AtomicU32::new(query_byte_cap),
            query_rows_seen: AtomicUsize::new(0),
            positional_columns: Mutex::new(None),
            cancel,
            row_pages: Mutex::new(None),
            row_page_reader: Mutex::new(None),
        })
    }

    /// No deadline and no row cap.
    #[must_use]
    pub fn unlimited() -> Arc<Self> {
        Self::new(None, 0)
    }

    /// True when an armed deadline has elapsed.
    #[must_use]
    pub fn deadline_expired(&self) -> bool {
        let dl = self.deadline_unix_ms.load(Ordering::SeqCst);
        dl > 0 && unix_now_ms() >= dl
    }

    /// True when the running statement's result has nowhere to go or no time
    /// left: the deadline has elapsed, or the streamed read it feeds was
    /// dropped. An engine's progress handler stops the statement on it.
    #[must_use]
    pub fn interrupted(&self) -> bool {
        self.deadline_expired() || self.streamed_reader_gone()
    }

    /// True while a query still holds the page sink
    /// ([`Self::set_row_pages`]) of a streamed read that was dropped.
    ///
    /// `false` again once that query has ended and let go of the sink, so a
    /// later statement of the request (its `ROLLBACK`) is not stopped.
    #[must_use]
    pub fn streamed_reader_gone(&self) -> bool {
        // A sink no query has taken stops nothing.
        if self
            .row_pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return false;
        }
        self.row_page_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(tokio::sync::mpsc::WeakSender::upgrade)
            .is_some_and(|sender| sender.is_closed())
    }

    /// True when the owning session's host cancel flag is raised.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::SeqCst))
    }

    /// Remaining milliseconds until the armed deadline (`None` if unlimited).
    #[must_use]
    pub fn remaining_ms(&self) -> Option<u64> {
        let dl = self.deadline_unix_ms.load(Ordering::SeqCst);
        if dl == 0 {
            return None;
        }
        Some(dl.saturating_sub(unix_now_ms()).max(1))
    }

    /// Advertised query row cap (`None` if unlimited).
    #[must_use]
    pub fn cap(&self) -> Option<usize> {
        let n = self.query_row_cap.load(Ordering::SeqCst);
        (n > 0).then_some(n)
    }

    /// Sets the query row cap (`0` = unlimited).
    pub fn set_query_row_cap(&self, cap: usize) {
        self.query_row_cap.store(cap, Ordering::SeqCst);
    }

    /// Raw cap including `0` for unlimited.
    #[must_use]
    pub fn raw_query_row_cap(&self) -> usize {
        self.query_row_cap.load(Ordering::SeqCst)
    }

    /// Per-statement result byte cap, `0` for unlimited.
    #[must_use]
    pub fn raw_query_byte_cap(&self) -> u32 {
        self.query_byte_cap.load(Ordering::SeqCst)
    }

    /// Sets the per-statement result byte cap (`0` = unlimited).
    pub fn set_query_byte_cap(&self, cap: u32) {
        self.query_byte_cap.store(cap, Ordering::SeqCst);
    }

    /// Clears the per-query row counter.
    pub fn reset_rows_seen(&self) {
        self.query_rows_seen.store(0, Ordering::SeqCst);
    }

    /// Records one materialized query row; `true` when the caller should stop.
    #[must_use]
    pub fn note_row(&self) -> bool {
        let seen = self.query_rows_seen.fetch_add(1, Ordering::SeqCst) + 1;
        self.cap().is_some_and(|cap| seen > cap)
    }

    /// Rows materialized by the current capped query.
    #[must_use]
    pub fn rows_seen(&self) -> usize {
        self.query_rows_seen.load(Ordering::SeqCst)
    }

    /// Records rusqlite/engine column metadata for the in-flight statement.
    pub fn set_positional_columns(&self, columns: Vec<DbColumn>) {
        *self
            .positional_columns
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(columns);
    }

    /// Takes engine column metadata recorded for this request, if any.
    #[must_use]
    pub fn take_positional_columns(&self) -> Option<Vec<DbColumn>> {
        self.positional_columns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Asks the next query of this request to send its rows to `pages`, a
    /// page at a time, and to return none itself. A proxy that cannot
    /// leaves it unset and returns its rows as usual.
    pub fn set_row_pages(&self, pages: RowPageSender) {
        *self
            .row_page_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(pages.downgrade());
        *self.row_pages.lock().unwrap_or_else(|e| e.into_inner()) = Some(pages);
    }

    /// Takes the page sink [`Self::set_row_pages`] left, if any: an engine
    /// proxy that streams rows calls this once per query.
    #[must_use]
    pub fn take_row_pages(&self) -> Option<RowPageSender> {
        self.row_pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

/// Phase at which an injected atomic interrupt fires.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AtomicInterruptPhase {
    /// Before `BEGIN` / HTTP batch.
    BeforeBegin,
    /// Between statements during the transaction.
    BetweenStatements,
    /// Around `COMMIT` / HTTP return (ambiguous).
    AroundCommit,
}

/// Kind of injected atomic interrupt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AtomicInterruptKind {
    /// Session cancel.
    Cancel,
    /// Deadline elapsed.
    Deadline,
}

/// One test-injected interrupt.
#[derive(Clone, Copy, Debug)]
struct InjectedInterrupt {
    /// Phase that should observe the interrupt.
    phase: AtomicInterruptPhase,
    /// Cancel vs deadline.
    kind: AtomicInterruptKind,
    /// Times this phase is observed before the interrupt fires.
    skip: u32,
}

/// Locks the fault map, recovering a poisoned mutex so fail-closed still works.
fn lock_faults() -> std::sync::MutexGuard<'static, HashMap<TaskKey, String>> {
    FAULTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Record that `BEGIN` failed so later statements cannot autocommit.
pub fn note_begin_failed(err: impl std::fmt::Display) {
    lock_faults().insert(task_key(), format!("database begin failed: {err}"));
}

/// Record that `COMMIT` failed so the caller cannot treat the txn as durable.
pub fn note_commit_failed(err: impl std::fmt::Display) {
    lock_faults().insert(task_key(), format!("database commit failed: {err}"));
}

/// Prefix of a fault [`note_rollback_failed`] records.
const ROLLBACK_FAILED: &str = "database rollback failed: ";

/// Record that an explicit `ROLLBACK` failed and the transaction is still
/// open: the caller must not report the rollback as done.
pub fn note_rollback_failed(err: impl std::fmt::Display) {
    lock_faults().insert(task_key(), format!("{ROLLBACK_FAILED}{err}"));
}

/// Takes this task's fault when it is one [`note_rollback_failed`]
/// recorded; any other fault stays in place.
#[must_use]
pub fn take_rollback_failure() -> Option<String> {
    let mut faults = lock_faults();
    let key = task_key();
    if faults
        .get(&key)
        .is_some_and(|fault| fault.starts_with(ROLLBACK_FAILED))
    {
        faults.remove(&key)
    } else {
        None
    }
}

/// Prefix of a fault [`note_commit_rolled_back`] records.
const COMMIT_ROLLED_BACK: &str = "database commit failed (rolled back): ";

/// Record that `COMMIT` failed with the engine error `err` and the
/// transaction was then rolled back: a confirmed abort, not an unknown
/// outcome. `err` starts with the engine code (`SQLITE_BUSY (5): ...`).
pub fn note_commit_rolled_back(err: impl std::fmt::Display) {
    lock_faults().insert(task_key(), format!("{COMMIT_ROLLED_BACK}{err}"));
}

/// The engine code of a fault [`note_commit_rolled_back`] recorded, or
/// `None` for any other fault (whose commit outcome is not established).
#[must_use]
pub fn commit_rolled_back_code(fault: &str) -> Option<&str> {
    fault
        .strip_prefix(COMMIT_ROLLED_BACK)
        .and_then(|rest| rest.split_whitespace().next())
}

/// Whether this task has a sticky begin/commit fault.
#[must_use]
pub fn is_txn_broken() -> bool {
    lock_faults().contains_key(&task_key())
}

/// `DbErr` for refusing statements after a failed begin/commit.
#[must_use]
pub fn txn_broken_err() -> DbErr {
    let msg = lock_faults()
        .get(&task_key())
        .cloned()
        .unwrap_or_else(|| "database transaction is broken".into());
    DbErr::Custom(msg)
}

/// Take and clear this task's sticky fault (after SeaORM commit/rollback).
#[must_use]
pub fn take_txn_fault() -> Option<String> {
    lock_faults().remove(&task_key())
}

/// Queue `n` injected `BEGIN` failures for this task.
pub fn inject_begin_failures(n: u32) {
    INJECT_BEGIN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_key(), n);
}

/// Queue `n` injected `COMMIT` failures for this task.
pub fn inject_commit_failures(n: u32) {
    INJECT_COMMIT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_key(), n);
}

/// Queue `n` injected nested-savepoint `RELEASE` failures for this task.
///
/// Also arms a process-wide counter so a txn worker (different Tokio task)
/// can observe the fault.
pub fn inject_savepoint_release_failures(n: u32) {
    INJECT_SAVEPOINT_RELEASE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_key(), n);
    GLOBAL_SAVEPOINT_RELEASE.store(n, Ordering::SeqCst);
}

/// Queue `n` injected nested-savepoint `ROLLBACK TO` failures for this task.
///
/// Also arms a process-wide counter so a txn worker (different Tokio task)
/// can observe the fault.
pub fn inject_savepoint_rollback_failures(n: u32) {
    INJECT_SAVEPOINT_ROLLBACK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_key(), n);
    GLOBAL_SAVEPOINT_ROLLBACK.store(n, Ordering::SeqCst);
}

/// Consume one injected begin failure if any remain for this task.
#[must_use]
pub fn consume_begin_injection() -> bool {
    consume_injection(&INJECT_BEGIN)
}

/// Consume one injected commit failure if any remain for this task.
#[must_use]
pub fn consume_commit_injection() -> bool {
    consume_injection(&INJECT_COMMIT)
}

/// Consume one injected savepoint `RELEASE` failure if any remain for this task.
#[must_use]
pub fn consume_savepoint_release_injection() -> bool {
    consume_injection_or_global(&INJECT_SAVEPOINT_RELEASE, &GLOBAL_SAVEPOINT_RELEASE)
}

/// Consume one injected savepoint `ROLLBACK TO` failure if any remain for this task.
#[must_use]
pub fn consume_savepoint_rollback_injection() -> bool {
    consume_injection_or_global(&INJECT_SAVEPOINT_ROLLBACK, &GLOBAL_SAVEPOINT_ROLLBACK)
}

/// Queue an atomic session interrupt for this task (cancel or deadline at `phase`).
pub fn inject_atomic_interrupt(phase: AtomicInterruptPhase, kind: AtomicInterruptKind) {
    inject_atomic_interrupt_after(phase, kind, 0);
}

/// Like [`inject_atomic_interrupt`], ignoring `skip` observations of `phase` first.
pub fn inject_atomic_interrupt_after(
    phase: AtomicInterruptPhase,
    kind: AtomicInterruptKind,
    skip: u32,
) {
    INJECT_INTERRUPT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_key(), InjectedInterrupt { phase, kind, skip });
}

/// Consume an injected interrupt when the executor reaches `phase`.
#[must_use]
pub fn consume_atomic_interrupt(phase: AtomicInterruptPhase) -> Option<AtomicInterruptKind> {
    let mut map = INJECT_INTERRUPT.lock().unwrap_or_else(|e| e.into_inner());
    let key = task_key();
    match map.get_mut(&key).copied() {
        Some(inj) if inj.phase == phase => {
            if inj.skip > 0 {
                if let Some(slot) = map.get_mut(&key) {
                    slot.skip -= 1;
                }
                None
            } else {
                map.remove(&key);
                Some(inj.kind)
            }
        }
        _ => None,
    }
}

/// Decrements one injected failure for this task; returns true when a fault should fire.
fn consume_injection(map: &Mutex<HashMap<TaskKey, u32>>) -> bool {
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    let key = task_key();
    match map.get_mut(&key) {
        Some(n) if *n > 0 => {
            *n -= 1;
            if *n == 0 {
                map.remove(&key);
            }
            true
        }
        _ => false,
    }
}

/// Consumes a task-local injection, then a process-wide counter.
///
/// Nested `executeAtomic` runs on a txn worker task, so tests that arm
/// savepoint faults from the caller still need the worker to observe them.
/// Both counters are decremented together so same-task unit tests do not
/// double-fire.
fn consume_injection_or_global(map: &Mutex<HashMap<TaskKey, u32>>, global: &AtomicU32) -> bool {
    let task_hit = consume_injection(map);
    let global_hit = loop {
        let n = global.load(Ordering::SeqCst);
        if n == 0 {
            break false;
        }
        match global.compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break true,
            Err(_) => continue,
        }
    };
    task_hit || global_hit
}

/// Unix time in milliseconds.
fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Runs `fut` with `budget` as the request-scoped execution budget.
pub async fn with_exec_budget<F, Fut, T>(budget: Arc<ExecBudget>, fut: F) -> T
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = T>,
{
    TASK_EXEC_BUDGET.scope(budget, fut()).await
}

/// Runs `fut` as a batch that only reads, on this task.
///
/// An engine that can serve a read transaction beside its writer (a SQLite
/// library file in WAL mode) opens the batch's `BEGIN` on a read connection
/// instead of taking the write lock, so the batch neither waits for a writer
/// nor holds one up. The batch still sees one consistent snapshot. An engine
/// that cannot ignores the hint. The caller must only use it for batches
/// whose every statement is a `SELECT`; a read connection refuses writes.
///
/// Each call gets its own id, which [`current_read_snapshot`] returns inside
/// `fut`. Engines key the batch's read transaction by that id rather than by
/// Tokio task: concurrent batches can share one task (an RPC server polling
/// every call inline, or `join_all`), and must not share a transaction.
pub async fn with_read_snapshot<Fut: Future>(fut: Fut) -> Fut::Output {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    TASK_READ_SNAPSHOT.scope(id, fut).await
}

/// Runs `fut` as one atomic batch with its own id, unless it already runs
/// inside one (a nested batch keeps the outer id).
///
/// An engine that shares one connection between callers keys the batch's
/// transaction by [`current_batch_scope`] rather than by Tokio task, so two
/// batches polled by one task (`join!`, an RPC server polling calls inline)
/// never run statements in each other's transaction.
pub async fn with_batch_scope<Fut: Future>(fut: Fut) -> Fut::Output {
    if current_batch_scope().is_some() {
        return fut.await;
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    TASK_BATCH_SCOPE.scope(id, fut).await
}

/// Id of the [`with_batch_scope`] batch this future runs in, if any.
#[must_use]
pub fn current_batch_scope() -> Option<u64> {
    TASK_BATCH_SCOPE.try_with(|id| *id).ok()
}

/// Id of the [`with_read_snapshot`] batch this future runs in, if any.
#[must_use]
pub fn current_read_snapshot() -> Option<u64> {
    TASK_READ_SNAPSHOT.try_with(|id| *id).ok()
}

/// Request-scoped budget for the current Tokio task, if an atomic attempt armed one.
#[must_use]
pub fn current_exec_budget() -> Option<Arc<ExecBudget>> {
    TASK_EXEC_BUDGET.try_with(Arc::clone).ok()
}

/// Suspends the execute-request row and result byte caps until the guard is
/// dropped.
///
/// Catalog / `sqlite_master` loads are not guest result rows; they must not
/// fail a tight `maxResultRows` or `maxResultBytes` on the surrounding
/// execute. An adapter advertising the host minimum of 4,096 result bytes
/// still has to read its own catalog, which is larger than that.
#[must_use]
pub fn suspend_execute_row_cap() -> Option<ExecuteRowCapGuard> {
    let budget = current_exec_budget()?;
    let prev_rows = budget.raw_query_row_cap();
    let prev_bytes = budget.raw_query_byte_cap();
    budget.set_query_row_cap(0);
    budget.set_query_byte_cap(0);
    Some(ExecuteRowCapGuard {
        budget,
        prev_rows,
        prev_bytes,
    })
}

/// Restores [`ExecBudget::raw_query_row_cap`] and
/// [`ExecBudget::raw_query_byte_cap`] when dropped.
pub struct ExecuteRowCapGuard {
    /// Budget whose caps are restored on drop.
    budget: Arc<ExecBudget>,
    /// Row cap to restore (`0` = unlimited).
    prev_rows: usize,
    /// Result byte cap to restore (`0` = unlimited).
    prev_bytes: u32,
}

impl Drop for ExecuteRowCapGuard {
    fn drop(&mut self) {
        self.budget.set_query_row_cap(self.prev_rows);
        self.budget.set_query_byte_cap(self.prev_bytes);
    }
}

/// Records `seen` for [`query_rows_seen`] after an atomic attempt completes.
pub fn record_query_rows_seen(seen: usize) {
    LAST_QUERY_ROWS_SEEN.store(seen, Ordering::SeqCst);
}

/// Legacy no-op. Budgets are request-scoped via [`with_exec_budget`].
pub fn arm_exec_budget(_deadline_unix_ms: Option<u64>, _query_row_cap: u32) {}

/// Legacy no-op. Budgets are request-scoped via [`with_exec_budget`].
pub fn clear_exec_budget() {}

/// True when the current task's armed deadline has elapsed.
#[must_use]
pub fn exec_deadline_expired() -> bool {
    current_exec_budget().is_some_and(|b| b.deadline_expired())
}

/// Remaining milliseconds until the current task's deadline (`None` if unlimited).
#[must_use]
pub fn exec_deadline_remaining_ms() -> Option<u64> {
    current_exec_budget().and_then(|b| b.remaining_ms())
}

/// Advertised query row cap for the current task (`None` if unlimited).
#[must_use]
pub fn query_row_cap() -> Option<usize> {
    current_exec_budget().and_then(|b| b.cap())
}

/// Records one materialized query row against the current task budget.
#[must_use]
pub fn note_query_row() -> bool {
    current_exec_budget().is_some_and(|b| b.note_row())
}

/// Rows materialized by the last completed capped query (tests).
#[must_use]
pub fn query_rows_seen() -> usize {
    LAST_QUERY_ROWS_SEEN.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::ExecBudget;

    /// The per-statement byte cap starts at the advertised value and can be
    /// lowered for an attempt that is read under a smaller budget.
    #[test]
    fn query_byte_cap_is_advertised_then_adjustable() {
        let budget = ExecBudget::with_cancel(None, 0, None);
        assert_eq!(budget.raw_query_byte_cap(), 0, "no cap until one is set");
        budget.set_query_byte_cap(64 * 1024);
        assert_eq!(budget.raw_query_byte_cap(), 64 * 1024);
        budget.set_query_byte_cap(0);
        assert_eq!(budget.raw_query_byte_cap(), 0, "0 clears the cap");
    }

    /// A rolled-back commit fault names its engine code and still reads as
    /// a failed commit; any other fault names none.
    #[tokio::test]
    async fn a_rolled_back_commit_fault_carries_its_engine_code() {
        super::note_commit_rolled_back("SQLITE_BUSY (5): database is locked");
        let fault = super::take_txn_fault().expect("recorded");
        assert!(fault.contains("database commit failed"), "{fault}");
        assert_eq!(super::commit_rolled_back_code(&fault), Some("SQLITE_BUSY"));
        super::note_commit_failed("SQLITE_BUSY (5)");
        let other = super::take_txn_fault().expect("recorded");
        assert_eq!(super::commit_rolled_back_code(&other), None);
    }

    /// Only a failed rollback's fault is taken as one; another fault stays.
    #[tokio::test]
    async fn a_failed_rollback_is_taken_apart_from_other_faults() {
        super::note_begin_failed("SQLITE_BUSY (5)");
        assert_eq!(super::take_rollback_failure(), None);
        assert!(super::is_txn_broken(), "the begin fault stays");
        super::note_rollback_failed("SQLITE_IOERR (10): disk I/O error");
        let fault = super::take_rollback_failure().expect("recorded");
        assert!(fault.contains("rollback failed"), "{fault}");
        assert!(!super::is_txn_broken());
    }
}
