//! The `passage_lookup` job: reads works' plot summaries from the metadata
//! providers' `MetadataProvider.passages` and embeds them into the works'
//! narrative vectors, a batch at a time (see `docs/adr/storefront-feeds.md`,
//! *Plot summaries*).
//!
//! The summaries are embedded with the model this node serves for text
//! embeddings, so the job is pinned to the node that admitted it, and only
//! a node with such a model admits one. A scheduler sweep admits it while
//! any work is due; after a job that changed a narrative vector, the
//! node's `discover_embed` folds the summaries into the works' vectors.

use std::time::Duration;

use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger};
use chrono::Utc;

use crate::api::AppState;
use crate::embedding::{enqueue_discover_embed, this_node, ModelEmbedder};
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// How often due works are looked for. A new work is read within this
/// long; the providers pace their own requests.
#[doc(hidden)]
pub const PASSAGE_SWEEP: Duration = Duration::from_secs(30 * 60);

/// Most batches one job runs; the rest wait for the next sweep, so a large
/// library is read over several sweeps and never holds a worker for long.
const MAX_BATCHES: usize = 15;

/// The pause between batches, on top of the providers' own pacing, so a
/// library's first reading stays polite to the sources.
const BATCH_PAUSE: Duration = Duration::from_secs(2);

/// Admits this node's passage lookup; a lookup already waiting here takes
/// this one's place.
///
/// # Errors
///
/// Returns the node identity or admission error.
pub(crate) async fn enqueue_passage_lookup(
    state: &AppState,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let node_id = this_node(state).await?;
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::PassageLookup,
            payload: JobPayload {
                trigger,
                node_id: Some(node_id),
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

/// Admits a passage lookup on this node when a metadata provider is
/// deployed, this node serves a text embedding model and a work is due.
///
/// # Returns
///
/// Whether a lookup was admitted (or one was already waiting).
///
/// # Errors
///
/// Returns the library or admission error.
#[doc(hidden)]
pub async fn sweep_passage_lookups(state: &AppState) -> anyhow::Result<bool> {
    let deployed = {
        let registry = state.integrations.read().await;
        !bookclerk_enrich::MetadataProviders::provider_keys(&*registry).is_empty()
    };
    if !deployed {
        return Ok(false);
    }
    let router = std::sync::Arc::clone(&state.deployment_runtime().ai);
    let Some(model) = ModelEmbedder::current(&router).await else {
        return Ok(false);
    };
    let library = state.library_snapshot().await;
    let due = library
        .works_due_for_passages(model.vector_space(), Utc::now(), 1)
        .await?;
    if due.is_empty() {
        return Ok(false);
    }
    match enqueue_passage_lookup(state, JobTrigger::Scheduler).await? {
        AdmitJob::Created(_) | AdmitJob::Duplicate(_) => Ok(true),
        AdmitJob::QueueFull => Ok(false),
    }
}

/// Runs a `passage_lookup` job: looks up due works a batch at a time, up
/// to [`MAX_BATCHES`] batches, until none is due, then admits this node's
/// `discover_embed` when a summary was embedded or dropped.
///
/// # Errors
///
/// Returns the library or embedder error, or a cancellation. Works whose
/// providers failed are marked failed and asked again after their backoff;
/// they do not fail the job. A provider asking to slow down ends the job
/// early, leaving the rest due.
#[doc(hidden)]
pub async fn run_passage_lookup(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let router = std::sync::Arc::clone(&state.deployment_runtime().ai);
    let Some(mut model) = ModelEmbedder::current(&router).await else {
        return Ok("no text embedding model on this node; nothing looked up".into());
    };
    let library = state.library_snapshot().await;
    library.prune_orphan_work_passages().await?;
    // The registry is cloned so its lock is not held across provider calls.
    let providers = state.integrations.read().await.clone();
    let mut total = bookclerk_discover::PassageBatch::default();
    let mut batches = 0usize;
    while batches < MAX_BATCHES {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("passage lookup cancelled after {batches} batch(es)");
        }
        let Some(batch) =
            bookclerk_discover::look_up_due_passages(&library, &providers, &mut model, Utc::now())
                .await?
        else {
            break;
        };
        batches += 1;
        total.asked += batch.asked;
        total.found += batch.found;
        total.none += batch.none;
        total.failed += batch.failed;
        // A provider that asked to slow down is left alone: the registry
        // keeps its pause and the next sweep asks again. A batch that only
        // failed is the providers being unavailable: the rest waits for
        // their backoff.
        if let Some(wait) = batch.paused {
            tracing::info!(
                pause_secs = wait.as_secs(),
                "passage lookups paused: a provider asked to be called less often"
            );
            break;
        }
        if batch.failed == batch.asked {
            break;
        }
        tokio::time::sleep(BATCH_PAUSE).await;
    }
    if total.found + total.none > 0 {
        if let Err(err) = enqueue_discover_embed(state, JobTrigger::Scheduler).await {
            tracing::warn!(error = %err, "could not admit the embedding after passage lookups");
        }
    }
    Ok(format!(
        "looked up {} work(s) in {batches} batch(es): {} summaries embedded, {} without one, {} failed",
        total.asked, total.found, total.none, total.failed
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_a_provider_or_model_nothing_is_swept_or_looked_up() {
        let files = tempfile::tempdir().expect("dir");
        let (state, _library) = crate::node_api::tests::test_state(&files).await;
        assert!(!sweep_passage_lookups(&state).await.expect("sweep"));
        let summary = run_passage_lookup(&state, None).await.expect("run");
        assert_eq!(
            summary,
            "no text embedding model on this node; nothing looked up"
        );
    }

    #[tokio::test]
    async fn a_second_lookup_folds_into_the_one_waiting_on_this_node() {
        let files = tempfile::tempdir().expect("dir");
        let (state, _library) = crate::node_api::tests::test_state(&files).await;
        let first = enqueue_passage_lookup(&state, JobTrigger::Scheduler)
            .await
            .expect("first");
        let AdmitJob::Created(id) = first else {
            panic!("the first lookup is created, got {first:?}");
        };
        let second = enqueue_passage_lookup(&state, JobTrigger::Scheduler)
            .await
            .expect("second");
        assert!(
            matches!(second, AdmitJob::Duplicate(ref other) if *other == id),
            "got {second:?}"
        );
    }

    #[test]
    fn the_job_kind_folds_per_node() {
        let payload = JobPayload {
            node_id: Some("n1".into()),
            ..JobPayload::default()
        };
        assert_eq!(
            JobKind::PassageLookup.dedup_key(&payload),
            "passage_lookup:node=n1"
        );
        assert_eq!(
            JobKind::parse(JobKind::PassageLookup.as_str()),
            Some(JobKind::PassageLookup)
        );
    }
}
