//! The `person_lookup` job: reads the biographies and pictures of authors
//! and narrators from the metadata providers' `MetadataProvider.person`, a
//! batch at a time (see `docs/internals/discovery.md`, *Biographies and
//! pictures*).
//!
//! Opening a person's page admits it at once when they are due; a scheduler
//! sweep admits it while anyone credited on a held work is due. A job asks
//! the providers of the node it was admitted on, so it is pinned to that
//! node; who is due is kept per provider, so nodes with different providers
//! each ask their own.

use std::time::Duration;

use bookclerk_library::{EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryStore};
use chrono::Utc;

use crate::api::AppState;
use crate::embedding::this_node;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// How often due people are looked for. The people of a new book are read
/// within this long; an opened page does not wait for it.
#[doc(hidden)]
pub const PERSON_SWEEP: Duration = Duration::from_secs(30 * 60);

/// Most batches one job runs; the rest wait for the next sweep, so a large
/// library is read over several sweeps and never holds a worker for long.
const MAX_BATCHES: usize = 15;

/// The pause between batches, on top of the providers' own pacing, so a
/// library's first reading stays polite to the sources.
const BATCH_PAUSE: Duration = Duration::from_secs(2);

/// Admits this node's person lookup; a lookup already waiting here takes
/// this one's place.
///
/// # Errors
///
/// Returns the node identity or admission error.
async fn enqueue_person_lookup(state: &AppState, trigger: JobTrigger) -> anyhow::Result<AdmitJob> {
    let node_id = this_node(state).await?;
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::PersonLookup,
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

/// PluginKeys of the metadata providers deployed on this node.
async fn deployed_providers(state: &AppState) -> Vec<String> {
    let registry = state.integrations.read().await;
    bookclerk_enrich::MetadataProviders::provider_keys(&*registry)
}

/// Admits a person lookup when a metadata provider is deployed and someone
/// is due.
///
/// # Returns
///
/// Whether a lookup was admitted (or one was already waiting).
///
/// # Errors
///
/// Returns the library or admission error.
#[doc(hidden)]
pub async fn sweep_person_lookups(state: &AppState) -> anyhow::Result<bool> {
    let providers = deployed_providers(state).await;
    if providers.is_empty() {
        return Ok(false);
    }
    let library = state.library_snapshot().await;
    if library
        .people_due_for_lookup(&providers, Utc::now(), 1)
        .await?
        .is_empty()
    {
        return Ok(false);
    }
    match enqueue_person_lookup(state, JobTrigger::Scheduler).await? {
        AdmitJob::Created(_) | AdmitJob::Duplicate(_) => Ok(true),
        AdmitJob::QueueFull => Ok(false),
    }
}

/// Asks for a lookup of the person whose page was opened, when a metadata
/// provider is deployed and they are due. Best effort: a failure is logged
/// and the page answers with what is stored.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - The library the page read.
/// * `contributor_id` - The person.
///
/// # Returns
///
/// True when a lookup was queued (or one was already waiting), so the page
/// says it is still looking.
pub(crate) async fn want_page_person(
    state: &AppState,
    library: &LibraryStore,
    contributor_id: &str,
) -> bool {
    let providers = deployed_providers(state).await;
    if providers.is_empty() {
        return false;
    }
    match library
        .want_person_lookup(contributor_id, &providers, Utc::now())
        .await
    {
        Ok(true) => {}
        Ok(false) => return false,
        Err(err) => {
            tracing::warn!(error = %err, "a person's lookup could not be asked for");
            return false;
        }
    }
    match enqueue_person_lookup(state, JobTrigger::Api).await {
        Ok(AdmitJob::Created(_) | AdmitJob::Duplicate(_)) => true,
        Ok(AdmitJob::QueueFull) => false,
        Err(err) => {
            tracing::warn!(error = %err, "a page's person lookup could not be queued");
            false
        }
    }
}

/// Runs a `person_lookup` job: looks up due people a batch at a time, up to
/// [`MAX_BATCHES`] batches, until nobody is due.
///
/// # Errors
///
/// Returns the library error, or a cancellation. People a provider failed
/// on are asked about again after their backoff; they do not fail the job.
/// A provider asking to slow down ends the job early, leaving the rest due.
#[doc(hidden)]
pub async fn run_person_lookup(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    library
        .prune_person_lookups(&deployed_providers(state).await, Utc::now())
        .await?;
    // The registry is cloned so its lock is not held across provider calls.
    let providers = state.integrations.read().await.clone();
    let mut total = bookclerk_discover::PersonBatch::default();
    let mut batches = 0usize;
    while batches < MAX_BATCHES {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("person lookup cancelled after {batches} batch(es)");
        }
        let Some(batch) =
            bookclerk_discover::look_up_due_people(&library, &providers, Utc::now()).await?
        else {
            break;
        };
        batches += 1;
        total.asked += batch.asked;
        total.found += batch.found;
        total.none += batch.none;
        total.failed += batch.failed;
        // A provider that asked to slow down is left alone until the next
        // sweep; a batch that only failed is the providers being
        // unavailable, and the rest waits for their backoff.
        if let Some(wait) = batch.paused {
            tracing::info!(
                pause_secs = wait.as_secs(),
                "person lookups paused: a provider asked to be called less often"
            );
            break;
        }
        if batch.failed == batch.asked {
            break;
        }
        tokio::time::sleep(BATCH_PAUSE).await;
    }
    Ok(format!(
        "looked up {} people in {batches} batch(es): {} found, {} not known, {} failed",
        total.asked, total.found, total.none, total.failed
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use bookclerk_integrations::{Integration, IntegrationContext, IntegrationHealth};
    use bookclerk_library::NewBook;
    use bookclerk_plugin_abi::{
        DomainEvent, EventResult, MetadataPerson, MetadataPersonParams, PersonBiography,
    };

    use super::*;

    /// A metadata provider that knows a biography of everyone.
    struct KnowsEveryone;

    #[async_trait]
    impl Integration for KnowsEveryone {
        fn id(&self) -> &str {
            "wikipedia"
        }

        async fn start(&self, _ctx: IntegrationContext) -> bookclerk_integrations::Result<()> {
            Ok(())
        }

        async fn deliver_domain_event(
            &self,
            _event: DomainEvent,
        ) -> bookclerk_integrations::Result<EventResult> {
            Ok(EventResult::Ack)
        }

        async fn health(&self) -> bookclerk_integrations::Result<IntegrationHealth> {
            Ok(IntegrationHealth {
                id: "wikipedia".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }

        fn supports_metadata(&self) -> bool {
            true
        }

        async fn metadata_person(
            &self,
            params: MetadataPersonParams,
        ) -> bookclerk_integrations::Result<Option<MetadataPerson>> {
            Ok(Some(MetadataPerson {
                biographies: vec![PersonBiography {
                    language: "en".into(),
                    text: format!("About {}.", params.name),
                    source_name: "Wikipedia".into(),
                    source_url: None,
                    revision: None,
                    licence: None,
                }],
                pictures: Vec::new(),
            }))
        }
    }

    #[tokio::test]
    async fn due_people_are_swept_looked_up_on_this_node_and_then_left_alone() {
        let files = tempfile::tempdir().expect("dir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        let mut book = NewBook::minimal("B001", "acct", "us", "Dune");
        book.authors = Some("Frank Herbert".into());
        let saved = library.upsert_book(&book).await.expect("book");
        let work = library
            .work_of_holding(&saved.holding_id)
            .await
            .expect("read")
            .expect("work");
        library.refresh_library_works(&[work]).await.expect("index");
        state
            .integrations
            .write()
            .await
            .register(Arc::new(KnowsEveryone));
        let providers = deployed_providers(&state).await;
        let author = library
            .people_due_for_lookup(&providers, Utc::now(), 1)
            .await
            .expect("due")
            .remove(0)
            .contributor_id;

        assert!(want_page_person(&state, &library, &author).await);
        assert!(sweep_person_lookups(&state).await.expect("sweep"));
        let node = this_node(&state).await.expect("node");
        let AdmitJob::Duplicate(id) = enqueue_person_lookup(&state, JobTrigger::Api)
            .await
            .expect("admit")
        else {
            panic!("the page's lookup is still waiting");
        };
        let job = library.get_job(&id).await.expect("read").expect("job");
        assert_eq!(job.payload.node_id.as_deref(), Some(node.as_str()));

        assert_eq!(
            run_person_lookup(&state, None).await.expect("run"),
            "looked up 1 people in 1 batch(es): 1 found, 0 not known, 0 failed"
        );
        let known = library.person_profiles(&author).await.expect("profiles");
        assert_eq!(
            known[0].biography.as_ref().map(|b| b.text.as_str()),
            Some("About Frank Herbert.")
        );
        assert!(!want_page_person(&state, &library, &author).await);
        assert!(!sweep_person_lookups(&state).await.expect("sweep"));
    }

    #[tokio::test]
    async fn without_a_provider_nothing_is_wanted_swept_or_looked_up() {
        let files = tempfile::tempdir().expect("dir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        assert!(!sweep_person_lookups(&state).await.expect("sweep"));
        assert!(!want_page_person(&state, &library, "ctb-1").await);
        assert!(library
            .people_due_for_lookup(&[], Utc::now(), 1)
            .await
            .expect("due")
            .is_empty());
        assert_eq!(
            run_person_lookup(&state, None).await.expect("run"),
            "looked up 0 people in 0 batch(es): 0 found, 0 not known, 0 failed"
        );
    }

    #[tokio::test]
    async fn a_second_lookup_folds_into_the_waiting_one() {
        let files = tempfile::tempdir().expect("dir");
        let (state, _library) = crate::node_api::tests::test_state(&files).await;
        let first = enqueue_person_lookup(&state, JobTrigger::Scheduler)
            .await
            .expect("first");
        let AdmitJob::Created(id) = first else {
            panic!("the first lookup is created, got {first:?}");
        };
        let second = enqueue_person_lookup(&state, JobTrigger::Api)
            .await
            .expect("second");
        assert!(
            matches!(second, AdmitJob::Duplicate(ref other) if *other == id),
            "got {second:?}"
        );
    }
}
