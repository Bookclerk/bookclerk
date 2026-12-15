//! The `edition_lookup` job: places the ISBNs of store feed entries under
//! their works through the metadata providers, a batch at a time (see
//! `docs/adr/storefront-feeds.md`).
//!
//! Discover queues an entry's ISBN when it reads a feed; a scheduler sweep
//! admits this job while any is due. One job serves the library.

use std::time::Duration;

use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger};
use chrono::Utc;

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// How often due lookups are looked for. Discover queues ISBNs as it reads
/// feeds, so a new list is placed within this long.
#[doc(hidden)]
pub const LOOKUP_SWEEP: Duration = Duration::from_secs(10 * 60);

/// Most batches one job runs; the rest wait for the next sweep, so a large
/// backlog never holds a worker for long.
const MAX_BATCHES: usize = 20;

/// The pause between batches, on top of the providers' own pacing, so a
/// backlog drains politely.
const BATCH_PAUSE: Duration = Duration::from_secs(2);

/// Admits the library's edition lookup; a lookup already waiting takes
/// this one's place.
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_edition_lookup(
    state: &AppState,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::EditionLookup,
            payload: JobPayload {
                trigger,
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Admits an edition lookup when a metadata provider is deployed and an
/// ISBN is due.
///
/// # Returns
///
/// Whether a lookup was admitted (or one was already waiting).
///
/// # Errors
///
/// Returns the library or admission error.
#[doc(hidden)]
pub async fn sweep_edition_lookups(state: &AppState) -> anyhow::Result<bool> {
    let deployed = {
        let registry = state.integrations.read().await;
        !bookclerk_enrich::MetadataProviders::provider_keys(&*registry).is_empty()
    };
    if !deployed {
        return Ok(false);
    }
    let library = state.library_snapshot().await;
    if !library.edition_lookups_are_due(Utc::now()).await? {
        return Ok(false);
    }
    match enqueue_edition_lookup(state, JobTrigger::Scheduler).await? {
        AdmitJob::Created(_) | AdmitJob::Duplicate(_) => Ok(true),
        AdmitJob::QueueFull => Ok(false),
    }
}

/// Runs an `edition_lookup` job: looks up due ISBNs a batch at a time, up
/// to [`MAX_BATCHES`] batches, until none is due.
///
/// # Errors
///
/// Returns the library error of reading or recording the queue, or a
/// cancellation. ISBNs whose providers failed are marked failed and asked
/// again after their backoff; they do not fail the job.
#[doc(hidden)]
pub async fn run_edition_lookup(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    // The registry is cloned so its lock is not held across provider calls.
    let providers = state.integrations.read().await.clone();
    let mut total = bookclerk_discover::LookupBatch::default();
    let mut batches = 0usize;
    while batches < MAX_BATCHES {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("edition lookup cancelled after {batches} batch(es)");
        }
        let Some(batch) =
            bookclerk_discover::look_up_due_editions(&library, &providers, Utc::now()).await?
        else {
            break;
        };
        batches += 1;
        total.asked += batch.asked;
        total.placed += batch.placed;
        total.missed += batch.missed;
        total.failed += batch.failed;
        // A batch that placed nothing and only failed is the providers
        // being unavailable: the rest waits for their backoff.
        if batch.failed == batch.asked {
            break;
        }
        tokio::time::sleep(BATCH_PAUSE).await;
    }
    Ok(format!(
        "looked up {} ISBN(s) in {batches} batch(es): {} placed, {} not found, {} failed",
        total.asked, total.placed, total.missed, total.failed
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_a_provider_nothing_is_swept_or_looked_up() {
        let files = tempfile::tempdir().expect("dir");
        let (state, _library) = crate::node_api::tests::test_state(&files).await;
        assert!(!sweep_edition_lookups(&state).await.expect("sweep"));
        let summary = run_edition_lookup(&state, None).await.expect("run");
        assert_eq!(
            summary,
            "looked up 0 ISBN(s) in 0 batch(es): 0 placed, 0 not found, 0 failed"
        );
    }

    #[tokio::test]
    async fn a_second_lookup_folds_into_the_waiting_one() {
        let files = tempfile::tempdir().expect("dir");
        let (state, _library) = crate::node_api::tests::test_state(&files).await;
        let first = enqueue_edition_lookup(&state, JobTrigger::Scheduler)
            .await
            .expect("first");
        let AdmitJob::Created(id) = first else {
            panic!("the first lookup is created, got {first:?}");
        };
        let second = enqueue_edition_lookup(&state, JobTrigger::Scheduler)
            .await
            .expect("second");
        assert!(
            matches!(second, AdmitJob::Duplicate(ref other) if *other == id),
            "got {second:?}"
        );
    }

    #[test]
    fn the_job_kind_folds_into_one_waiting_lookup() {
        let payload = JobPayload::default();
        assert_eq!(JobKind::EditionLookup.dedup_key(&payload), "edition_lookup");
        assert_eq!(
            JobKind::parse(JobKind::EditionLookup.as_str()),
            Some(JobKind::EditionLookup)
        );
    }
}
