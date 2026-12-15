//! The `discover_request_queue` job: ranks the shared request queue and
//! stores the ranking, so `GET /api/request-queue` only reads.
//!
//! The queue is not personalized, so one job serves everyone. Discover's
//! taste-event consumer queues it on `wishlist_changed`, `book_acquired` and
//! `listening_synced` (debounced, deduplicated, so a burst folds into one
//! pass), and a read queues it when the stored ranking is missing an entry
//! or older than a day. See `docs/internals/discovery.md`, *Request queue*.

use std::time::Duration;

use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryStore};
use chrono::{DateTime, Utc};
use tracing::info;

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// The payload every request-queue ranking carries: no subject, since one
/// ranking serves everyone.
fn payload(trigger: JobTrigger) -> JobPayload {
    JobPayload {
        trigger,
        ..JobPayload::default()
    }
}

/// Admits a ranking pass of the shared request queue, claimable after `delay`.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `trigger` - Who asked (a read or the event consumer, both host-initiated).
/// * `delay` - How long the job waits before a worker may claim it.
///
/// # Errors
///
/// Returns the admission error.
pub async fn enqueue_request_queue_rank(
    state: &AppState,
    trigger: JobTrigger,
    delay: Duration,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    let run_after = (!delay.is_zero())
        .then(|| chrono::Duration::from_std(delay).ok())
        .flatten()
        .map(|d| Utc::now() + d);
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::DiscoverRequestQueue,
            payload: payload(trigger),
            priority: 0,
            max_attempts,
            max_pending,
            run_after,
        },
    )
    .await
}

/// True when a ranking pass was admitted at or after `since`, so it reads
/// a change made then and needs no new job.
///
/// # Errors
///
/// Returns the library error.
pub async fn request_queue_ranked_since(
    library: &LibraryStore,
    since: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let key = JobKind::DiscoverRequestQueue.dedup_key(&JobPayload::default());
    Ok(library.job_admitted_since(&key, since).await?)
}

/// Runs a `discover_request_queue` job: ranks every open queue entry against
/// household taste and replaces the stored ranking.
///
/// # Errors
///
/// Fails on cancellation, a closed Discover gate, or a library error.
pub async fn run_discover_request_queue(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let cfg = state.config.read().await.clone();
    let library = state.library_snapshot().await;
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    // Same options the route used when it ranked per request: local-hash
    // taste only, so the pass stays cheap.
    let mut opts = crate::discover_jobs::discover_options(&cfg, None);
    opts.fetch_storefront_candidates = false;
    opts.storefront_seed_limit = 0;
    opts.storefront_max_remote_calls = 0;
    // One taste ranking at a time, as the Discover feed jobs do.
    let _gate = state
        .discover_gate
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| anyhow::anyhow!("discover gate closed"))?;
    let ranks = bookclerk_discover::rank_request_queue_taste(&library, &opts).await?;
    library.replace_request_queue_ranks(&ranks).await?;
    let owned = ranks.iter().filter(|r| r.owned).count();
    info!(
        entries = ranks.len(),
        owned, "stored the request queue ranking"
    );
    Ok(format!("entries={} owned={owned}", ranks.len()))
}
