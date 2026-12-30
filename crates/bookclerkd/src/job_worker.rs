//! Leased worker loop and startup reconciliation for the durable job queue.

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::Instrument as _;

use bookclerk_control_plane::{
    claim_routed_job, release_permits, renew_permits, Claimant, JobClaimLimits, JobClaimRequest,
    RoutedJobClaim, SemaphorePermit,
};
use bookclerk_library::{JobRecord, JobResourceClass, JobState, LibraryError, LibraryStore};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};
use uuid::Uuid;

use crate::api::AppState;
use crate::job_handler::{InProcessJobTransport, JobCommand, JobExecCtx, JobTransport};
use crate::jobs::{note_job_failure, JobFailedForGood, JOB_SUSPENDED_DETAIL_PREFIX};
use bookclerkd_core::job_alerts::{alert_failed_job, alert_lost_jobs, JobFailure};

/// How long a worker may hold the [`AppState::job_runtime`] read permit while
/// retrying a routed claim whose database call was unavailable.
const CLAIM_REPLAY_BUDGET: Duration = Duration::from_secs(2);
/// Delay between bounded claim-replay attempts.
const CLAIM_REPLAY_DELAY: Duration = Duration::from_millis(200);

/// How long an unregistered scratch directory must have been unchanged
/// before the periodic sweep deletes it.
pub(crate) const SCRATCH_GRACE: Duration = Duration::from_secs(60 * 60);

/// Reclaim leases, reconcile orphan acquire rows, sweep scratch dirs, start workers.
pub async fn start_job_runtime(state: Arc<AppState>) {
    if let Err(err) = reconcile_on_startup(&state).await {
        warn!(error = %err, "job startup reconciliation failed");
    }
    let n = state.config.read().await.jobs.concurrency.network.max(1);
    info!(network_workers = n, "starting durable job workers");
    for index in 0..n {
        spawn_network_worker(state.clone(), index);
    }
}

/// Reclaim expired leases, fail orphaned book rows, and delete unregistered scratch dirs.
pub async fn reconcile_on_startup(state: &AppState) -> anyhow::Result<()> {
    let library = state.library_snapshot().await;
    let sweep = library.sweep_job_leases().await?;
    alert_lost_jobs(state, &library, &sweep.failed).await;
    let reclaimed = sweep.reclaimed;
    let orphans = library.reconcile_orphaned_acquire_rows().await?;
    let cfg = state.config.read().await.clone();
    let cache = cfg.download_cache_dir();
    // Nothing runs yet, so every unregistered directory is an orphan.
    let swept = sweep_orphan_temp_dirs(&library, &cache, Duration::ZERO).await?;
    let stale_before = (chrono::Utc::now()
        - chrono::Duration::seconds(i64::try_from(cfg.jobs.lease_seconds).unwrap_or(60)))
    .to_rfc3339();
    let scans = library
        .storage_scan_reclaim_abandoned(&stale_before)
        .await?;
    info!(
        reclaimed,
        orphans, swept, scans, "job queue reconciled at startup"
    );
    Ok(())
}

/// Delete `{cache}/acquire*` directories that are not registered to an active job.
///
/// At startup nothing runs yet, so `min_age` is zero. The periodic
/// `cache_sweep` job passes [`SCRATCH_GRACE`] instead: a job may create its
/// directory a moment before registering it, and `bookclerk library
/// convert` works without a job at all, so a directory in which anything
/// changed within `min_age` is left alone.
///
/// # Arguments
///
/// * `library` - Holds the registered directories and their jobs.
/// * `cache_dir` - The download cache root.
/// * `min_age` - How long a directory must have been unchanged to go.
///
/// # Returns
///
/// How many directories were deleted.
///
/// # Errors
///
/// Returns the library error when the registered directories or their jobs
/// cannot be read; nothing is deleted then.
pub async fn sweep_orphan_temp_dirs(
    library: &LibraryStore,
    cache_dir: &Path,
    min_age: Duration,
) -> anyhow::Result<u32> {
    let mut active_keep = HashSet::new();
    for row in library.list_all_job_temp_paths().await? {
        // A failed lookup aborts the sweep: a directory is never deleted
        // because its owner could not be read.
        if scratch_owner_live(library, &row.job_id).await? {
            // Same representation as [`sweep_dir`]: prefer canonicalize so a
            // lexical DB path and a symlink-resolved DirEntry still match.
            let path = PathBuf::from(&row.path);
            active_keep.insert(normalize_existing_path(&path));
        }
    }
    let mut swept = 0u32;
    for name in [
        "acquire",
        "acquire-pdf",
        "convert",
        crate::chapter_align::SCRATCH_DIR,
    ] {
        swept += sweep_dir(&cache_dir.join(name), &active_keep, min_age).await;
    }
    release_dead_reservations(library).await?;
    Ok(swept)
}

/// Whether the owner of a scratch reservation still works in it: a job that
/// is pending or running, or the upload of a branch's offered copy that is
/// open (its commit ends it once the copy is taken).
///
/// # Errors
///
/// Returns the library error when the job or the upload cannot be read.
async fn scratch_owner_live(library: &LibraryStore, owner: &str) -> anyhow::Result<bool> {
    Ok(match library.get_job(owner).await? {
        Some(job) => job.state.is_active(),
        None => bookclerk_control_plane::load_upload(library, owner)
            .await?
            .is_some_and(|upload| upload.state == "open"),
    })
}

/// Drops the scratch reservations whose owner is done, so an acquire that
/// ended without cleaning up (a crash, a deleted job) does not take part of
/// `jobs.temp_quota_bytes` for good.
///
/// A reservation stays while its owner is live ([`scratch_owner_live`]) and
/// while its folder is still on this disk: such a folder is
/// swept first, and its room is given back on the next pass. A fetch's
/// resume folder is the exception, since one without a reservation counts
/// at its size on disk.
///
/// # Errors
///
/// Returns the library error when the reservations or their owners cannot
/// be read.
async fn release_dead_reservations(library: &LibraryStore) -> anyhow::Result<()> {
    for row in library.list_all_job_temp_paths().await? {
        let live = scratch_owner_live(library, &row.job_id).await?;
        let path = Path::new(&row.path);
        if live || (path.exists() && !bookclerk_acquire::is_resume_dir(path)) {
            continue;
        }
        bookclerk_acquire::release_scratch(library, &row.job_id, path).await;
        info!(owner = %row.job_id, path = %row.path, bytes = row.reserved_bytes, "released the scratch reservation of finished work");
    }
    Ok(())
}

/// Canonical path when the target exists; otherwise the input path.
fn normalize_existing_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Requires `path` to stay under canonical `root`.
///
/// Sweep only visits existing `DirEntry` paths, so canonicalize should succeed.
/// Keep-set membership uses the same canonical form via [`normalize_existing_path`].
fn require_under_sweep_root(root: &Path, path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let root_norm = std::fs::canonicalize(root).ok()?;
    let path_norm = std::fs::canonicalize(path).ok()?;
    if !path_norm.starts_with(&root_norm) {
        return None;
    }
    Some(path_norm)
}

/// Whether anything in the tree at `path` changed within `min_age`.
///
/// A directory's own time moves only when entries are added or removed, so
/// a file growing inside it (an encoder appending to its output) would not
/// show there; the whole tree is read instead. Symbolic links are not
/// followed.
///
/// # Arguments
///
/// * `path` - The directory to check.
/// * `min_age` - The window that counts as recent.
///
/// # Returns
///
/// `true` when an entry changed within `min_age` or a time could not be
/// read, which is treated as new so nothing is deleted on doubt.
fn changed_within(path: &Path, min_age: Duration) -> bool {
    let recent = |meta: &std::fs::Metadata| {
        meta.modified()
            .map(|modified| modified.elapsed().unwrap_or_default() < min_age)
            .unwrap_or(true)
    };
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if recent(&meta) => return true,
            Ok(_) => {}
            Err(_) => return true,
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return true;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return true;
            };
            let Ok(meta) = entry.metadata() else {
                return true;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if recent(&meta) {
                return true;
            }
        }
    }
    false
}

/// Deletes unregistered child directories under `root` in which nothing
/// changed for at least `min_age`.
async fn sweep_dir(root: &Path, keep: &HashSet<PathBuf>, min_age: Duration) -> u32 {
    let mut n = 0u32;
    let Ok(root_canon) = tokio::fs::canonicalize(root).await else {
        return 0;
    };
    let Ok(mut rd) = tokio::fs::read_dir(root).await else {
        return 0;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        // Tokio DirEntry::metadata does not follow symlinks; skip links explicitly
        // and never delete when the candidate resolves to the sweep root itself.
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let Some(path) = require_under_sweep_root(root, &entry.path()) else {
            continue;
        };
        if path == root_canon || keep.contains(&path) {
            continue;
        }
        if !min_age.is_zero() {
            let tree = entry.path();
            let young =
                bookclerk_config::task::spawn_blocking(move || changed_within(&tree, min_age))
                    .await
                    // A failed check is treated as new: never delete on doubt.
                    .unwrap_or(true);
            if young {
                continue;
            }
        }
        match tokio::fs::remove_dir_all(&entry.path()).await {
            Ok(()) => n += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                warn!(path = %entry.path().display(), error = %err, "failed to sweep orphan work dir")
            }
        }
    }
    n
}

/// Spawns one `network` resource-class worker (claim / run / idle).
fn spawn_network_worker(state: Arc<AppState>, index: u32) {
    bookclerk_config::task::spawn_service("job_worker", async move {
        let worker = format!("network-{index}-{}", Uuid::new_v4());
        let mut idle = crate::idle_wait::IdleWait::new(
            bookclerk_library::commit_signal::CommitTopic::Jobs,
            crate::idle_wait::WORKER_BACKSTOP,
        );
        let mut scan_reclaim_after: Option<String> = None;
        loop {
            let permit = state.job_runtime.read().await;
            let library = state.library_snapshot().await;
            let lease_expiry = match library.sweep_job_leases().await {
                Ok(sweep) => {
                    alert_lost_jobs(&state, &library, &sweep.failed).await;
                    sweep.next_expiry
                }
                Err(err) => {
                    warn!(error = %err, "lease reclaim failed");
                    None
                }
            };
            let cfg = state.config.read().await.clone();
            match library
                .storage_scan_reclaim_terminal_page(scan_reclaim_after.as_deref(), 32)
                .await
            {
                Ok((_removed, next)) => scan_reclaim_after = next,
                Err(err) => warn!(error = %err, "storage scan terminal reclaim failed"),
            }
            // Without a node identity only jobs with no requirements are claimable.
            let node_id = cfg
                .paths
                .as_ref()
                .and_then(|paths| crate::node_queue::node_id(&paths.files_dir))
                .unwrap_or_default();
            let owner = bookclerk_control_plane::local_lease_owner(&node_id, &worker);
            let claim = JobClaimRequest {
                resource_class: JobResourceClass::Network,
                node_id: &node_id,
                // This worker holds the library database: a shared node.
                claimant: Claimant::Local,
                owner: &owner,
                lease_secs: cfg.jobs.lease_seconds,
                limits: JobClaimLimits {
                    class: cfg.jobs.concurrency.network.max(1),
                    plugin_instance: cfg.jobs.concurrency.plugin_instance.max(1),
                },
                filter: None,
                node_bound: Some(crate::jobs::is_node_bound_key),
            };
            let claim_started = chrono::Utc::now();
            match claim_with_replay(&library, &claim).await {
                Ok(Some(claimed)) => {
                    // Own work comes first: the libraries this node is a
                    // branch of share what is left while it runs.
                    let _own = state.capacity.own_job();
                    let span = job_span(&claimed.job);
                    run_claimed_job(
                        state.clone(),
                        claimed.job,
                        claimed.permits,
                        cfg.jobs.lease_seconds,
                    )
                    .instrument(span)
                    .await;
                    drop(permit);
                }
                Ok(None) => {
                    drop(permit);
                    // Nothing claimable: sleep until a job is queued or
                    // released here (notify), any `jobs` write commits
                    // (signal), a delayed job comes due, a running job's
                    // lease runs out, or the backstop.
                    let due = match library
                        .next_job_due(JobResourceClass::Network, claim_started)
                        .await
                    {
                        Ok(due) => due,
                        Err(err) => {
                            warn!(error = %err, "next job due time unreadable");
                            None
                        }
                    };
                    let look = crate::idle_wait::next_look(due, lease_expiry);
                    idle.wait(look, state.job_notify.notified()).await;
                }
                Err(err) => {
                    drop(permit);
                    warn!(error = %err, "job claim failed");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    });
}

/// The root span of one job run, named by the job's id and kind. It
/// continues the trace of the code that queued the job (a request, a
/// scheduler pass, an event delivery) when the row kept one, and starts a
/// new trace otherwise.
pub(crate) fn job_span(job: &JobRecord) -> tracing::Span {
    let span = bookclerk_config::root_span!(
        "job",
        job_id = %job.id,
        job_kind = job.kind.as_str(),
        attempt = job.attempt_count,
        outcome = tracing::field::Empty,
    );
    if let Some(parent) = &job.trace_parent {
        bookclerk_config::trace_context::set_remote_parent(&span, parent);
    }
    span
}

/// Claims the next network job this node can run, under the library
/// semaphores, retrying an unavailable database.
///
/// The routed claim only claims a job this node meets the requirements of
/// and takes the job's library permits first (see
/// `control_plane::claim_routed_job`). Its claim is a single CAS on the
/// row's lease generation, so a replay after a lost response cannot claim
/// the same row twice; a row it did claim before the response was lost
/// stays unexecuted and expires for reclaim, and that attempt's permits
/// expire with it. Replay is bounded so an unreachable database cannot hold
/// the [`AppState::job_runtime`] read permit forever.
async fn claim_with_replay(
    library: &LibraryStore,
    claim: &JobClaimRequest<'_>,
) -> Result<Option<RoutedJobClaim>, LibraryError> {
    replay_until(
        || claim_routed_job(library, claim),
        Instant::now() + CLAIM_REPLAY_BUDGET,
        CLAIM_REPLAY_DELAY,
    )
    .await
}

/// Retries `claim` on [`LibraryError::Unavailable`] until `deadline`.
async fn replay_until<T, F, Fut>(
    mut claim: F,
    deadline: Instant,
    retry_delay: Duration,
) -> Result<Option<T>, LibraryError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>, LibraryError>>,
{
    loop {
        match claim().await {
            Ok(job) => return Ok(job),
            Err(LibraryError::Unavailable(msg)) => {
                if Instant::now() >= deadline {
                    return Err(LibraryError::Unavailable(format!(
                        "claim replay budget exhausted: {msg}"
                    )));
                }
                tokio::time::sleep(retry_delay).await;
            }
            Err(err) => return Err(err),
        }
    }
}

/// How the worker should treat one heartbeat RPC.
pub(crate) enum HeartbeatTick {
    /// Lease still owned; keep running.
    Renewed,
    /// Fence no longer matches; stop the handler and ignore its result.
    FenceLost,
    /// Database error; retry until the last confirmed lease expiry, then fence-loss.
    Transient(LibraryError),
}

/// Classifies a heartbeat result without treating transport errors as fence loss.
pub(crate) fn classify_heartbeat(result: Result<bool, LibraryError>) -> HeartbeatTick {
    match result {
        Ok(true) => HeartbeatTick::Renewed,
        Ok(false) => HeartbeatTick::FenceLost,
        Err(err) => HeartbeatTick::Transient(err),
    }
}

/// Whether the heartbeat loop should keep running after one tick.
pub(crate) enum HeartbeatDecision {
    /// Keep heartbeating; `confirmed_until` is the last proven lease expiry.
    Continue {
        /// Monotonic instant when the last `Ok(true)` lease would expire.
        confirmed_until: Instant,
    },
    /// Stop the handler and ignore its result (fence lost or unconfirmed past lease).
    StopFenceLost,
}

/// Applies one classified heartbeat against the last confirmed lease expiry.
pub(crate) fn apply_heartbeat_tick(
    tick: &HeartbeatTick,
    now: Instant,
    confirmed_until: Instant,
    lease: Duration,
) -> HeartbeatDecision {
    match tick {
        HeartbeatTick::Renewed => HeartbeatDecision::Continue {
            confirmed_until: now + lease,
        },
        HeartbeatTick::FenceLost => HeartbeatDecision::StopFenceLost,
        HeartbeatTick::Transient(_) if now >= confirmed_until => HeartbeatDecision::StopFenceLost,
        HeartbeatTick::Transient(_) => HeartbeatDecision::Continue { confirmed_until },
    }
}

/// How to finalize a handler that returned `Err`.
enum HandlerFailKind {
    /// Operator `cancel_requested` is set; mark the job cancelled.
    OperatorCancel,
    /// Local cancel without an operator flag (true fence loss); ignore the result.
    FenceLost,
    /// Ordinary handler failure; `fail_job` with retry/backoff.
    Handler,
}

/// Whether a handler failure goes back to the queue for another attempt:
/// every failure does except a [`JobFailedForGood`], wherever it sits in
/// the error's chain.
fn may_retry(err: &anyhow::Error) -> bool {
    err.downcast_ref::<JobFailedForGood>().is_none()
}

/// Distinguishes operator cancel from local cancel caused by fence loss.
fn classify_handler_failure(local_cancel: bool, operator_cancel: bool) -> HandlerFailKind {
    if operator_cancel {
        HandlerFailKind::OperatorCancel
    } else if local_cancel {
        HandlerFailKind::FenceLost
    } else {
        HandlerFailKind::Handler
    }
}

/// Runs a routed claim, then gives its library semaphore permits back.
///
/// The permits are released after the row is finalized (or the fence was
/// found lost), so another node never runs past the limit while this one is
/// still writing. A release that fails leaves the permits to expire.
async fn run_claimed_job(
    state: Arc<AppState>,
    job: JobRecord,
    permits: Vec<SemaphorePermit>,
    lease_secs: u64,
) {
    let job_id = job.id.clone();
    run_fenced_job(state.clone(), job, permits.clone(), lease_secs).await;
    let library = state.library_snapshot().await;
    if let Err(err) = release_permits(&library, &permits).await {
        warn!(job_id = %job_id, error = %err, "releasing job semaphore permits failed; they expire with the lease");
    }
}

/// Heartbeats the lease (and renews the job's library permits) while the
/// handler runs, then completes or fails the row.
async fn run_fenced_job(
    state: Arc<AppState>,
    job: JobRecord,
    permits: Vec<SemaphorePermit>,
    lease_secs: u64,
) {
    let Some(fence) = job.fence() else {
        warn!(job_id = %job.id, "claimed job missing lease owner; skipping");
        return;
    };
    let ctx = JobExecCtx {
        fence: fence.clone(),
        cancel: Arc::new(AtomicBool::new(false)),
        attempt_count: job.attempt_count,
        dedup_key: job.dedup_key.clone(),
        lease_expires_at: job.lease_expires_at,
        checkpoint: job.payload.checkpoint.clone(),
        invocation_sequence: job.payload.invocation_sequence.unwrap_or(1).max(1),
        host: None,
        host_bindings: None,
    };
    if job.state == JobState::Cancelled || job.cancel_requested {
        ctx.request_cancel();
    }

    let heartbeat = {
        let state = state.clone();
        let fence = fence.clone();
        let ctx = ctx.clone();
        bookclerk_config::task::spawn(async move {
            let lease = Duration::from_secs(lease_secs);
            let mut confirmed_until = Instant::now() + lease;
            let mut tick = tokio::time::interval(Duration::from_secs(lease_secs.max(10) / 3));
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let library = state.library_snapshot().await;
                match library.job_cancel_requested(&fence.job_id).await {
                    Ok(true) => ctx.request_cancel(),
                    Ok(false) => {}
                    Err(err) => {
                        warn!(
                            job_id = %fence.job_id,
                            error = %err,
                            "job_cancel_requested failed; continuing heartbeat"
                        );
                    }
                }
                // A taken-over permit is a lost fence just like a lost lease:
                // another node may now be running under that slot.
                let renewed = match library.heartbeat_job(&fence, lease_secs, None).await {
                    Ok(true) => renew_permits(&library, &permits, lease).await,
                    other => other,
                };
                let classified = classify_heartbeat(renewed);
                if let HeartbeatTick::Transient(err) = &classified {
                    warn!(
                        job_id = %fence.job_id,
                        error = %err,
                        "heartbeat_job failed; will retry until confirmed lease expires"
                    );
                }
                match apply_heartbeat_tick(&classified, Instant::now(), confirmed_until, lease) {
                    HeartbeatDecision::Continue {
                        confirmed_until: next,
                    } => {
                        confirmed_until = next;
                    }
                    HeartbeatDecision::StopFenceLost => {
                        warn!(
                            job_id = %fence.job_id,
                            "heartbeat fence lost or unconfirmed past lease; cancelling handler"
                        );
                        ctx.request_cancel();
                        break;
                    }
                }
            }
        })
    };

    let result = execute_claimed(state.clone(), &job, ctx.clone()).await;
    heartbeat.abort();
    let library = state.library_snapshot().await;
    match result {
        Ok(detail) if detail.starts_with(JOB_SUSPENDED_DETAIL_PREFIX) => {
            info!(
                job_id = %fence.job_id,
                kind = job.kind.as_str(),
                %detail,
                "job suspended until checkpoint wake"
            );
        }
        Ok(detail) => {
            info!(job_id = %fence.job_id, kind = job.kind.as_str(), %detail, "job succeeded");
            // The job span's outcome feeds invocation logs and job metrics.
            tracing::Span::current().record("outcome", "ok");
            match library.complete_job(&fence, Some(&detail)).await {
                Ok(true) => {
                    if let Err(err) = library
                        .storage_scan_reclaim_if_terminal(&fence.job_id)
                        .await
                    {
                        warn!(job_id = %fence.job_id, error = %err, "storage scan reclaim after success failed");
                    }
                }
                Ok(false) => {
                    warn!(
                        job_id = %fence.job_id,
                        "fence lost; ignoring handler success"
                    );
                }
                Err(err) => {
                    warn!(job_id = %fence.job_id, error = %err, "failed to mark job succeeded")
                }
            }
        }
        Err(err) => {
            let operator_cancel = library
                .job_cancel_requested(&fence.job_id)
                .await
                .unwrap_or(false);
            match classify_handler_failure(ctx.is_cancelled(), operator_cancel) {
                HandlerFailKind::OperatorCancel => {
                    tracing::Span::current().record("outcome", "canceled");
                    match library.fail_job(&fence, "cancelled", "cancelled").await {
                        Ok(true) => {
                            info!(job_id = %fence.job_id, "job cancelled");
                            if let Err(err) = library
                                .storage_scan_reclaim_if_terminal(&fence.job_id)
                                .await
                            {
                                warn!(job_id = %fence.job_id, error = %err, "storage scan reclaim after cancel failed");
                            }
                        }
                        Ok(false) => {
                            warn!(
                                job_id = %fence.job_id,
                                "fence lost; ignoring cancel finalization"
                            );
                        }
                        Err(mark) => {
                            warn!(job_id = %fence.job_id, error = %mark, "failed to mark job cancelled")
                        }
                    }
                }
                HandlerFailKind::FenceLost => {
                    warn!(
                        job_id = %fence.job_id,
                        "fence lost; ignoring handler result"
                    );
                }
                HandlerFailKind::Handler => {
                    tracing::Span::current().record("outcome", "exception");
                    note_job_failure(&fence.job_id, &err);
                    // A failure no retry can fix ends the job now.
                    let failed = if !may_retry(&err) {
                        library
                            .fail_job_without_retry(&fence, "handler", &err.to_string())
                            .await
                    } else {
                        library.fail_job(&fence, "handler", &err.to_string()).await
                    };
                    match failed {
                        Ok(true) => {
                            if let Err(err) = library
                                .storage_scan_reclaim_if_terminal(&fence.job_id)
                                .await
                            {
                                warn!(job_id = %fence.job_id, error = %err, "storage scan reclaim after failure failed");
                            }
                            alert_failed_job(&state, &library, &fence.job_id, JobFailure::of(&err))
                                .await;
                        }
                        Ok(false) => {
                            warn!(
                                job_id = %fence.job_id,
                                "fence lost; ignoring handler failure"
                            );
                        }
                        Err(mark) => {
                            warn!(job_id = %fence.job_id, error = %mark, "failed to mark job failed")
                        }
                    }
                }
            }
        }
    }
}

/// Whether a job of `kind` that `trigger` queued steps aside while a page
/// loads: upkeep does, but not a transcript or a show's first episodes
/// someone asked for, which give way to nothing else either.
fn gives_way(kind: bookclerk_library::JobKind, trigger: bookclerk_library::JobTrigger) -> bool {
    let asked = matches!(
        kind,
        bookclerk_library::JobKind::Transcribe | bookclerk_library::JobKind::ShowRefresh
    ) && trigger == bookclerk_library::JobTrigger::Api;
    kind.is_background() && !asked
}

/// Decodes the versioned command and runs it on the in-process transport.
async fn execute_claimed(
    state: Arc<AppState>,
    job: &JobRecord,
    ctx: JobExecCtx,
) -> anyhow::Result<String> {
    if ctx.is_cancelled() {
        anyhow::bail!("cancelled");
    }
    let cmd = JobCommand::from_record(job)?;
    let transport = InProcessJobTransport::new(state);
    // The future of a job is as large as the largest job's state. Boxed, it
    // is not carried in the stack frame of every caller up to the worker.
    let run = Box::pin(transport.execute(cmd, ctx));
    // Upkeep steps aside for page loads on a small server. The lease
    // heartbeat runs outside this, so a job that waits keeps its claim.
    if gives_way(job.kind, job.payload.trigger) {
        bookclerk_config::foreground::background(run).await
    } else {
        run.await
    }
}

pub use bookclerkd_core::job_worker::jittered_delay;

#[cfg(test)]
mod tests {
    use super::*;

    /// A job run continues the trace the job was queued under, and a job
    /// queued outside any trace starts a fresh one.
    #[test]
    fn a_job_span_continues_the_trace_it_was_queued_under() {
        use bookclerk_config::trace_context::{
            otel_layer, trace_id_layer, traceparent_of, TraceParent,
        };
        use bookclerk_library::{JobKind, JobPayload, JobResourceClass, JobState};
        use tracing_subscriber::layer::SubscriberExt as _;

        let queued = TraceParent::parse(b"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
            .expect("valid");
        let job = |trace_parent| JobRecord {
            id: "scan-1".into(),
            kind: JobKind::Scan,
            state: JobState::Running,
            priority: 0,
            resource_class: JobResourceClass::Network,
            payload: JobPayload::default(),
            progress: None,
            attempt_count: 1,
            max_attempts: 3,
            run_after: chrono::Utc::now(),
            lease_owner: None,
            lease_expires_at: None,
            lease_generation: 1,
            trace_parent,
            dedup_key: String::new(),
            error_kind: None,
            error_message: None,
            cancel_requested: false,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
        };
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer());
        tracing::subscriber::with_default(subscriber, || {
            let traced = traceparent_of(&job_span(&job(Some(queued)))).expect("traced");
            assert_eq!(traced.trace_id_hex(), queued.trace_id_hex());
            let fresh = traceparent_of(&job_span(&job(None))).expect("traced");
            assert_ne!(fresh.trace_id_hex(), queued.trace_id_hex());
        });
    }

    #[test]
    fn only_a_transcript_someone_asked_for_does_not_give_way() {
        use bookclerk_library::{JobKind, JobTrigger};

        assert!(gives_way(JobKind::Transcribe, JobTrigger::Scheduler));
        assert!(!gives_way(JobKind::Transcribe, JobTrigger::Api));
        assert!(gives_way(JobKind::ShowRefresh, JobTrigger::Scheduler));
        assert!(!gives_way(JobKind::ShowRefresh, JobTrigger::Api));
        assert!(gives_way(JobKind::DiscoverFeed, JobTrigger::Api));
        assert!(!gives_way(JobKind::Scan, JobTrigger::Scheduler));
    }

    #[test]
    fn jitter_stays_within_ten_percent() {
        let base = Duration::from_secs(100);
        for _ in 0..32 {
            let d = jittered_delay(base);
            assert!(d >= Duration::from_secs(90));
            assert!(d <= Duration::from_secs(110));
        }
    }

    #[tokio::test]
    async fn the_sweep_releases_the_reservations_of_finished_work() {
        use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload};

        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let created = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Acquire,
                payload: JobPayload::default(),
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = created else {
            panic!("expected created");
        };
        let resume = cache.join("acquire-resume").join("title-gone");
        tokio::fs::create_dir_all(&resume).await.unwrap();
        // Outside the swept roots, so the sweep leaves it on disk.
        let staged = tmp.path().join("offers").join("u-1");
        tokio::fs::create_dir_all(&staged).await.unwrap();
        // The take of an offered copy that has written nothing for a while.
        use sea_orm::ConnectionTrait as _;
        for sql in [
            "INSERT INTO nodes (node_id, library_id, created_at, incarnation, \
               heartbeat_at, software_version, schema_state, compatible) VALUES \
               ('branch-1', 'c1', '2026-01-01T00:00:00Z', 'i', \
                '2026-01-01T00:00:00Z', 'v', 's', 1)",
            "INSERT INTO node_upload_sessions (upload_id, token_hash, node_id, job_id, \
               lease_generation, receiving_node_id, holding_id, primary_key, \
               manifest_json, state, created_at, expires_at) VALUES \
               ('u-open', 't', 'branch-1', 'catalog', 0, 'here', 'h', '', '[]', \
                'open', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        ] {
            store.db().execute_unprepared(sql).await.unwrap();
        }
        let taking = cache.join("acquire").join("taking");
        tokio::fs::create_dir_all(&taking).await.unwrap();
        for (owner, path) in [
            (id.as_str(), cache.join("acquire").join("queued")),
            ("u-open", taking.clone()),
            ("gone", cache.join("acquire").join("crashed")),
            ("gone", resume.clone()),
            ("u-1", staged.clone()),
        ] {
            store
                .reserve_job_temp_path(owner, &path.to_string_lossy(), 10, u64::MAX)
                .await
                .unwrap();
        }
        sweep_orphan_temp_dirs(&store, &cache, Duration::ZERO)
            .await
            .unwrap();
        let mut left: Vec<String> = store
            .list_all_job_temp_paths()
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.job_id)
            .collect();
        left.sort();
        assert_eq!(
            left,
            [id.as_str(), "u-1", "u-open"],
            "a queued job's, one still on disk and a running take's"
        );
        assert!(taking.exists(), "a running take keeps its files");
        assert!(resume.exists(), "a download kept for a retry stays");

        tokio::fs::remove_dir_all(&staged).await.unwrap();
        sweep_orphan_temp_dirs(&store, &cache, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(store.reserved_temp_bytes().await.unwrap(), 20);
    }

    #[tokio::test]
    async fn sweep_removes_unregistered_acquire_dirs() {
        use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger};

        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let orphan = cache.join("acquire").join("orphan-title");
        let convert_orphan = cache.join("convert").join("dead-encode");
        let kept = cache.join("acquire").join("kept-title");
        tokio::fs::create_dir_all(&orphan).await.unwrap();
        tokio::fs::create_dir_all(&convert_orphan).await.unwrap();
        tokio::fs::create_dir_all(&kept).await.unwrap();
        tokio::fs::write(orphan.join("x"), b"x").await.unwrap();
        tokio::fs::write(kept.join("y"), b"y").await.unwrap();

        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let created = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Acquire,
                payload: JobPayload {
                    account: None,
                    title: Some("kept".into()),
                    trigger: JobTrigger::Api,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = created else {
            panic!("expected created");
        };
        store
            .register_job_temp_path(&id, &kept.to_string_lossy())
            .await
            .unwrap();

        // The periodic sweep leaves a directory changed within the grace
        // period alone: its job may not have registered it yet.
        let young = sweep_orphan_temp_dirs(&store, &cache, SCRATCH_GRACE)
            .await
            .unwrap();
        assert_eq!(young, 0);
        assert!(orphan.exists());
        // Once nothing in it has changed for the grace period, it goes.
        let window = Duration::from_millis(300);
        std::thread::sleep(window * 2);
        let stale = sweep_orphan_temp_dirs(&store, &cache, window)
            .await
            .unwrap();
        assert_eq!(stale, 2);
        assert!(!orphan.exists());
        assert!(!convert_orphan.exists());
        assert!(kept.exists());
        // Startup sweeps without the grace, and still keeps a live job's.
        let fresh = cache.join("acquire").join("fresh-orphan");
        tokio::fs::create_dir_all(&fresh).await.unwrap();
        let swept = sweep_orphan_temp_dirs(&store, &cache, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(swept, 1);
        assert!(!fresh.exists());
        assert!(kept.exists());
    }

    /// A file growing deep in a scratch tree keeps the tree young even
    /// though no directory time moves.
    #[test]
    fn a_growing_file_keeps_its_scratch_tree_young() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("encode");
        std::fs::create_dir_all(tree.join("work")).unwrap();
        let output = tree.join("work").join("out.mp3");
        std::fs::write(&output, b"a").unwrap();
        let window = Duration::from_millis(300);
        std::thread::sleep(window * 2);
        assert!(!changed_within(&tree, window));

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&output)
            .unwrap();
        file.write_all(b"b").unwrap();
        file.sync_all().unwrap();
        assert!(changed_within(&tree, window));
        assert!(changed_within(&dir.path().join("missing"), window));
    }

    /// Keep-set paths come from the DB as lexical strings; DirEntry walks are
    /// canonical. A symlink between the registered path and the on-disk entry
    /// must still match so we do not delete an active job's work dir.
    #[cfg(unix)]
    #[tokio::test]
    async fn sweep_keep_matches_across_symlink_path_identity() {
        use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger};
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let real_cache = tmp.path().join("real-cache");
        let cache_link = tmp.path().join("cache-link");
        let kept_real = real_cache.join("acquire").join("kept-title");
        tokio::fs::create_dir_all(&kept_real).await.unwrap();
        tokio::fs::write(kept_real.join("y"), b"y").await.unwrap();
        symlink(&real_cache, &cache_link).unwrap();

        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let created = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Acquire,
                payload: JobPayload {
                    account: None,
                    title: Some("kept".into()),
                    trigger: JobTrigger::Api,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = created else {
            panic!("expected created");
        };
        // Lexical path through the symlink (what a job may have registered).
        let lexical_kept = cache_link.join("acquire").join("kept-title");
        store
            .register_job_temp_path(&id, &lexical_kept.to_string_lossy())
            .await
            .unwrap();

        let swept = sweep_orphan_temp_dirs(&store, &cache_link, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(swept, 0);
        assert!(kept_real.exists());
        assert!(lexical_kept.exists());
    }

    #[test]
    fn heartbeat_ok_true_renews_lease() {
        assert!(matches!(
            classify_heartbeat(Ok(true)),
            HeartbeatTick::Renewed
        ));
    }

    #[test]
    fn heartbeat_ok_false_is_fence_loss() {
        assert!(matches!(
            classify_heartbeat(Ok(false)),
            HeartbeatTick::FenceLost
        ));
    }

    #[test]
    fn heartbeat_db_error_is_not_fence_loss() {
        let tick = classify_heartbeat(Err(LibraryError::missing(
            bookclerk_library::EntityKind::Job,
        )));
        assert!(matches!(tick, HeartbeatTick::Transient(_)));
    }

    #[test]
    fn handler_err_after_local_cancel_is_not_marked_cancelled() {
        assert!(matches!(
            classify_handler_failure(true, false),
            HandlerFailKind::FenceLost
        ));
    }

    #[test]
    fn operator_cancel_wins_over_local_cancel_flag() {
        assert!(matches!(
            classify_handler_failure(true, true),
            HandlerFailKind::OperatorCancel
        ));
    }

    #[test]
    fn handler_err_without_cancel_is_ordinary_failure() {
        assert!(matches!(
            classify_handler_failure(false, false),
            HandlerFailKind::Handler
        ));
    }

    /// A failure marked for good is not retried, even under added
    /// context; any other failure is.
    #[test]
    fn only_a_failure_for_good_skips_the_retry() {
        use anyhow::Context as _;
        let for_good: anyhow::Error = JobFailedForGood("slow down".into()).into();
        assert!(!may_retry(&for_good));
        let wrapped = Err::<(), _>(for_good).context("acquire").unwrap_err();
        assert!(!may_retry(&wrapped));
        assert!(may_retry(&anyhow::anyhow!("store unreachable")));
    }

    #[test]
    fn transient_heartbeat_before_lease_expiry_keeps_running() {
        let now = Instant::now();
        let lease = Duration::from_secs(60);
        let confirmed = now + lease;
        let later = now + Duration::from_secs(30);
        let tick = HeartbeatTick::Transient(LibraryError::Unavailable("down".into()));
        match apply_heartbeat_tick(&tick, later, confirmed, lease) {
            HeartbeatDecision::Continue { confirmed_until } => {
                assert_eq!(confirmed_until, confirmed);
            }
            HeartbeatDecision::StopFenceLost => {
                panic!("transient error inside the confirmed lease must not cancel")
            }
        }
    }

    #[test]
    fn repeated_heartbeat_errors_past_lease_are_fence_loss() {
        let claimed_at = Instant::now();
        let lease = Duration::from_secs(60);
        let confirmed = claimed_at + lease;
        let tick = HeartbeatTick::Transient(LibraryError::Unavailable("down".into()));
        let still_ok = apply_heartbeat_tick(
            &tick,
            confirmed - Duration::from_millis(1),
            confirmed,
            lease,
        );
        assert!(matches!(still_ok, HeartbeatDecision::Continue { .. }));
        let expired = apply_heartbeat_tick(&tick, confirmed, confirmed, lease);
        assert!(matches!(expired, HeartbeatDecision::StopFenceLost));
        let later =
            apply_heartbeat_tick(&tick, confirmed + Duration::from_secs(5), confirmed, lease);
        assert!(matches!(later, HeartbeatDecision::StopFenceLost));
    }

    #[test]
    fn renewed_heartbeat_extends_confirmed_deadline() {
        let now = Instant::now();
        let lease = Duration::from_secs(60);
        let stale = now + Duration::from_secs(10);
        match apply_heartbeat_tick(&HeartbeatTick::Renewed, now, stale, lease) {
            HeartbeatDecision::Continue { confirmed_until } => {
                assert_eq!(confirmed_until, now + lease);
            }
            HeartbeatDecision::StopFenceLost => panic!("renewed heartbeat must extend the lease"),
        }
    }

    #[tokio::test]
    async fn bounded_claim_replay_releases_job_runtime_for_writer() {
        let runtime = Arc::new(tokio::sync::RwLock::new(()));
        let reader = {
            let runtime = runtime.clone();
            bookclerk_config::task::spawn(async move {
                let _permit = runtime.read().await;
                replay_until::<JobRecord, _, _>(
                    || async { Err(LibraryError::Unavailable("plugin down".into())) },
                    Instant::now() + Duration::from_millis(80),
                    Duration::from_millis(10),
                )
                .await
            })
        };
        let write = tokio::time::timeout(Duration::from_secs(2), runtime.write())
            .await
            .expect("writer must acquire job_runtime after bounded claim replay");
        drop(write);
        let claim = reader.await.expect("reader task");
        assert!(
            matches!(claim, Err(LibraryError::Unavailable(ref msg)) if msg.contains("budget exhausted")),
            "unexpected claim result: {claim:?}"
        );
    }
}
