//! This node's full-text works search index, kept current by library events.
//!
//! `GET /api/library/works?q=` and `bookclerk library search` read the works
//! index under the node's own `search_index_works/`, so every daemon keeps
//! its own copy. Two pieces keep it current without a CLI run:
//!
//! - **Event consumer.** Each node registers its own consumer,
//!   `host:search-index:<node id>`, on the durable outbox for the library
//!   model's events ([`INDEX_EVENT_TYPES`]). Because the id names the node,
//!   every node receives every event (unlike Discover's library-wide
//!   consumer). An edition event refreshes the edition's work, and a
//!   holding event the work of its listing. A refresh deletes the work's
//!   document and adds it back while the work is held, so
//!   `holding_removed` drops a work nobody holds any more.
//! - **Rebuild job.** When the index has no finished rebuild of the current
//!   layout (a new node, a deleted directory, an older layout), the
//!   heartbeat queues a `search_index_rebuild` job pinned to this node
//!   ([`bookclerk_library::JobPayload::node_id`]), which reads the whole
//!   library in pages. Events delivered while it runs wait for it.
//!
//! See `docs/internals/jobs.md` (*Search index*).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tracing::Instrument as _;

use anyhow::Context;
use bookclerk_library::{
    DomainEventRecord, EnqueueJobSpec, EventCatalogSubscription, EventDeliveryRecord, JobKind,
    JobPayload, JobTrigger, LibraryStore,
};
use bookclerk_search::{SearchError, WorkSearchIndex};
use chrono::Utc;
use serde::Deserialize;
use tracing::{debug, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// Prefix of a node's search index consumer id. The `host:` scheme is not a
/// plugin key provenance nor a node queue consumer (`node:`), so it never
/// collides with a plugin's deliveries.
const CONSUMER_PREFIX: &str = "host:search-index:";

/// The event types that change what the index holds.
///
/// Every one is a host event type
/// ([`bookclerk_plugin_manifest::HOST_EVENT_TYPES`]), which no plugin may
/// produce, so the payloads come from the host.
pub const INDEX_EVENT_TYPES: [&str; 4] = [
    "edition_linked",
    "edition_updated",
    "holding_added",
    "holding_removed",
];

/// How long a delivery waits before it is tried again when the index is
/// busy with another writer (a rebuild, or the CLI).
const BUSY_RETRY: Duration = Duration::from_secs(10);

/// Redeliveries before a delivery is dead-lettered. A rebuild of a large
/// library can hold the index for a long time, and each wait is
/// [`BUSY_RETRY`], so 360 retries cover an hour.
const MAX_RETRIES: u32 = 360;

/// How long after a rebuild was admitted the heartbeat waits before it
/// queues another for an index that is still incomplete, so a rebuild that
/// keeps failing is retried every few minutes rather than every beat.
const REBUILD_BACKOFF: Duration = Duration::from_secs(10 * 60);

/// Claim priority of a rebuild, above the default 0: search on this node is
/// empty or stale until it runs.
const REBUILD_PRIORITY: i64 = 50;

/// One writer per index directory in this process, by directory.
///
/// A rebuild holds its directory's gate for its whole run, and a delivery
/// that finds it taken is retried after [`BUSY_RETRY`] rather than holding
/// its lease while it waits. The CLI is another process; Tantivy's own lock
/// refuses it, which surfaces as [`SearchError::Busy`].
static WRITE_GATES: LazyLock<std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// The write gate of the index in `dir`.
fn write_gate(dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let mut gates = WRITE_GATES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(gates.entry(dir.to_path_buf()).or_default())
}

/// The search index consumer id of `node_id`.
#[must_use]
pub fn consumer_id(node_id: &str) -> String {
    format!("{CONSUMER_PREFIX}{node_id}")
}

/// True when `plugin_id` is a node's search index consumer.
#[must_use]
pub fn is_search_consumer_id(plugin_id: &str) -> bool {
    plugin_id.starts_with(CONSUMER_PREFIX)
}

/// The consumer's catalog subscriptions: schema 1 of each index event.
#[must_use]
pub fn catalog_subscriptions() -> Vec<EventCatalogSubscription> {
    INDEX_EVENT_TYPES
        .iter()
        .map(|event_type| {
            let mut sub = EventCatalogSubscription::new(*event_type, vec![1]);
            sub.max_retries = Some(MAX_RETRIES);
            sub
        })
        .collect()
}

/// Heartbeats this node's row for its search index consumer.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id.
pub async fn upsert_catalog_row(library: &LibraryStore, node_id: &str) {
    if let Err(err) = library
        .upsert_event_subscriber(
            node_id,
            &consumer_id(node_id),
            &catalog_subscriptions(),
            true,
        )
        .await
    {
        warn!(error = %err, "search index consumer catalog upsert failed");
    }
}

/// What an event changed, in the terms the index refreshes by.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// An edition's metadata or listings (`edition_linked`,
    /// `edition_updated`): every listing that sells it.
    Edition(String),
    /// One listing's holders (`holding_added`, `holding_removed`).
    Listing(String),
}

/// The edition events' payload.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditionPayload {
    /// The edition.
    edition_id: String,
}

/// The holding events' payload.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldingPayload {
    /// The listing whose holders changed.
    listing_id: String,
}

/// Parses an event into the change it describes.
///
/// # Errors
///
/// Returns why the event cannot be handled: a type this consumer does not
/// subscribe to, or a body that is not the host's.
fn parse_change(event: &DomainEventRecord) -> Result<Change, String> {
    let bad = |err: serde_json::Error| format!("bad {} payload: {err}", event.event_type);
    match event.event_type.as_str() {
        "edition_linked" | "edition_updated" => {
            serde_json::from_str::<EditionPayload>(&event.payload)
                .map(|p| Change::Edition(p.edition_id))
                .map_err(bad)
        }
        "holding_added" | "holding_removed" => {
            serde_json::from_str::<HoldingPayload>(&event.payload)
                .map(|p| Change::Listing(p.listing_id))
                .map_err(bad)
        }
        other => Err(format!("not a search index event: {other}")),
    }
}

/// What one change's lookup came to, which decides how its delivery is
/// settled.
#[derive(Debug, PartialEq, Eq)]
enum Lookup {
    /// The change names a work, so the batch's refresh decides the
    /// delivery.
    Work,
    /// Nothing is left to refresh for the change (its edition is gone, or
    /// a gone listing marked the index for a rebuild): the delivery is
    /// acked whatever the refresh of other works does.
    Settled,
    /// The lookup failed with this message: the delivery is retried by
    /// itself.
    Failed(String),
}

/// Writes the changes of a batch into the index: every work they touched
/// is refreshed once.
///
/// Each change's lookup stands alone, so one that fails does not hold
/// back the works the others found.
///
/// # Returns
///
/// Per change, in order, what its lookup came to ([`Lookup`]), and the
/// outcome of refreshing the works the successful
/// lookups found: how many documents were written, or
/// [`SearchError::Busy`] when another writer holds the index, or the
/// library or index error.
async fn apply_changes(
    works: &WorkSearchIndex,
    library: &LibraryStore,
    changes: &[&Change],
) -> (Vec<Lookup>, bookclerk_search::Result<usize>) {
    let mut touched = std::collections::BTreeSet::new();
    let mut lookups = Vec::with_capacity(changes.len());
    for change in changes {
        let work = match change {
            Change::Edition(edition_id) => library
                .work_of_edition(edition_id)
                .await
                .map_err(SearchError::from),
            Change::Listing(listing_id) => match library.work_of_listing(listing_id).await {
                // The listing is gone, so the work it belonged to is
                // unknown: rebuild instead.
                Ok(None) => works.mark_incomplete().map(|()| None),
                found => found.map_err(SearchError::from),
            },
        };
        match work {
            Ok(Some(work)) => {
                touched.insert(work);
                lookups.push(Lookup::Work);
            }
            Ok(None) => lookups.push(Lookup::Settled),
            Err(err) => lookups.push(Lookup::Failed(err.to_string())),
        }
    }
    let refreshed = refresh_touched(works, library, touched.into_iter().collect()).await;
    (lookups, refreshed)
}

/// Refreshes the works `touched`, and drops the documents of the works
/// joined into any of them, which the library no longer has.
///
/// # Returns
///
/// How many documents were written.
///
/// # Errors
///
/// Returns [`SearchError::Busy`] when another writer holds the index, or
/// the library or index error.
async fn refresh_touched(
    works: &WorkSearchIndex,
    library: &LibraryStore,
    mut touched: Vec<String>,
) -> bookclerk_search::Result<usize> {
    if touched.is_empty() {
        return Ok(0);
    }
    touched.extend(library.works_joined_into(&touched).await?);
    works.refresh_works(library, &touched).await
}

/// Most deliveries a search index consumer handles together: the claimed
/// one and up to this many minus one more it claims while they are ready.
const DRAIN_BATCH: u32 = 64;

/// Lease length of the deliveries the consumer claims for a batch, as the
/// delivery workers lease theirs.
const DRAIN_LEASE_SECS: u64 = 60;

/// Handles a claimed delivery for this node's search index consumer,
/// together with the consumer's other deliveries that are ready now (up to
/// `DRAIN_BATCH`): refreshes the documents they touched, each work once,
/// then acks them; retries them shortly when the index is busy;
/// dead-letters a body this consumer cannot read.
///
/// A podcast scan publishes an event per episode and a show's document
/// reads every episode, so deliveries that queue up while one refresh runs
/// are folded into the next (#989).
///
/// # Arguments
///
/// * `state` - Daemon state (for the index directory).
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id, for claiming more deliveries.
/// * `event` - The claimed delivery's event.
/// * `delivery` - The claimed delivery.
pub async fn run_search_deliveries(
    state: &AppState,
    library: &LibraryStore,
    node_id: &str,
    event: DomainEventRecord,
    delivery: EventDeliveryRecord,
) {
    let consumer = [delivery.plugin_id.clone()];
    let mut batch = vec![(event, delivery)];
    let owner = format!("search-index-{}", uuid::Uuid::new_v4());
    while batch.len() < usize::try_from(DRAIN_BATCH).unwrap_or(usize::MAX) {
        let claimed = library
            .lease_next_event_delivery(
                &owner,
                DRAIN_LEASE_SECS,
                &uuid::Uuid::new_v4().to_string(),
                &consumer,
                DRAIN_BATCH,
                node_id,
            )
            .await;
        let delivery = match claimed {
            Ok(Some(delivery)) => {
                crate::event_worker::note_batched_delivery(&delivery);
                delivery
            }
            Ok(None) => break,
            Err(err) => {
                debug!(error = %err, "search index consumer stopped claiming more deliveries");
                break;
            }
        };
        match library.get_domain_event(&delivery.event_id).await {
            Ok(Some(event)) => batch.push((event, delivery)),
            Ok(None) => {
                let _ = library
                    .dead_letter_event_delivery(&delivery.fence(), "parent event missing")
                    .await;
            }
            Err(err) => {
                // Let the lease lapse; the delivery comes back.
                crate::event_worker::delivery_span(&delivery).in_scope(|| {
                    warn!(delivery_id = %delivery.id, error = %err, "could not read a delivery's event");
                });
                break;
            }
        }
    }
    run_search_batch(state, library, &batch).await;
}

/// Writes a batch of claimed deliveries into this node's index, then acks,
/// retries or dead-letters each delivery.
///
/// # Arguments
///
/// * `state` - Daemon state (for the index directory).
/// * `library` - Open library store.
/// * `batch` - Claimed deliveries with their events.
pub(crate) async fn run_search_batch(
    state: &AppState,
    library: &LibraryStore,
    batch: &[(DomainEventRecord, EventDeliveryRecord)],
) {
    let mut readable = Vec::with_capacity(batch.len());
    for (event, delivery) in batch {
        match parse_change(event) {
            Ok(change) => readable.push((event, delivery, change)),
            Err(reason) => {
                async {
                    warn!(event_id = %event.id, %reason, "search index consumer refused an event");
                    let _ = library
                        .dead_letter_event_delivery(&delivery.fence(), &reason)
                        .await;
                }
                .instrument(crate::event_worker::delivery_span(delivery))
                .await;
            }
        }
    }
    if readable.is_empty() {
        return;
    }
    let changes: Vec<&Change> = readable.iter().map(|(_, _, change)| change).collect();
    let dir = state.config.read().await.paths().search_index_dir.clone();
    let gate = write_gate(&dir);
    let (lookups, outcome) = match gate.try_lock() {
        Err(_) => (Vec::new(), Err(SearchError::Busy)),
        Ok(_gate) => match WorkSearchIndex::open(&dir) {
            Ok(works) => apply_changes(&works, library, &changes).await,
            Err(err) => (Vec::new(), Err(err)),
        },
    };
    for (i, (event, delivery, change)) in readable.iter().enumerate() {
        async {
        let fence = delivery.fence();
        // No lookup ran when the index could not be opened for writing:
        // the refresh outcome decides every delivery.
        let lookup = lookups.get(i).unwrap_or(&Lookup::Work);
        let result = match (lookup, &outcome) {
            (Lookup::Failed(err), _) => {
                warn!(event_id = %event.id, error = %err, "search index lookup failed");
                library.fail_event_delivery(&fence, err).await
            }
            (Lookup::Settled, _) => {
                debug!(event_id = %event.id, ?change, "search index change left nothing to refresh");
                library.ack_event_delivery(&fence).await
            }
            (Lookup::Work, Ok(written)) => {
                debug!(event_id = %event.id, ?change, written, "search index refreshed");
                library.ack_event_delivery(&fence).await
            }
            (Lookup::Work, Err(SearchError::Busy)) => {
                let run_after = chrono::Duration::from_std(BUSY_RETRY)
                    .map(|d| Utc::now() + d)
                    .unwrap_or_else(|_| Utc::now());
                library
                    .retry_event_delivery(
                        &fence,
                        run_after,
                        "search index busy with another writer",
                    )
                    .await
            }
            (Lookup::Work, Err(err)) => {
                warn!(event_id = %event.id, error = %err, "search index refresh failed");
                library.fail_event_delivery(&fence, &err.to_string()).await
            }
        };
        if let Err(err) = result {
            warn!(delivery_id = %delivery.id, error = %err, "search index delivery update failed");
        }
        }
        .instrument(crate::event_worker::delivery_span(delivery))
        .await;
    }
}

/// Admits a `search_index_rebuild` job pinned to `node_id`.
///
/// # Returns
///
/// The admission outcome; a rebuild already queued or running for the node
/// is a [`AdmitJob::Duplicate`].
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_rebuild(state: &AppState, node_id: &str) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::SearchIndexRebuild,
            payload: rebuild_payload(node_id),
            priority: REBUILD_PRIORITY,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// The payload of `node_id`'s rebuild job.
fn rebuild_payload(node_id: &str) -> JobPayload {
    JobPayload {
        trigger: JobTrigger::Scheduler,
        node_id: Some(node_id.to_owned()),
        ..JobPayload::default()
    }
}

/// Queues a rebuild for `node_id` when its index has no finished rebuild of
/// the current layout and no rebuild was admitted in the last
/// [`REBUILD_BACKOFF`]. The heartbeat calls it once its beat is recorded.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `node_id` - This node.
#[doc(hidden)]
pub async fn queue_rebuild_if_missing(state: &AppState, node_id: &str) {
    let dir = state.config.read().await.paths().search_index_dir.clone();
    if WorkSearchIndex::is_complete(&dir) {
        return;
    }
    let library = state.library_snapshot().await;
    let since = chrono::Duration::from_std(REBUILD_BACKOFF)
        .map(|d| Utc::now() - d)
        .unwrap_or_else(|_| Utc::now());
    let key = JobKind::SearchIndexRebuild.dedup_key(&rebuild_payload(node_id));
    match library.job_admitted_since(&key, since).await {
        Ok(true) => return,
        Ok(false) => {}
        Err(err) => {
            warn!(error = %err, "could not read recent search index rebuilds");
            return;
        }
    }
    match enqueue_rebuild(state, node_id).await {
        Ok(AdmitJob::Created(id)) => debug!(job_id = %id, "search index rebuild queued"),
        Ok(AdmitJob::Duplicate(_)) => {}
        Ok(AdmitJob::QueueFull) => warn!("job queue is full; search index rebuild not queued"),
        Err(err) => warn!(error = %err, "could not queue the search index rebuild"),
    }
}

/// Runs a `search_index_rebuild` job on the node it is pinned to.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `payload` - The job's payload, naming its node.
/// * `ctx` - The claim, for cancellation.
///
/// # Returns
///
/// A one-line summary for the job row.
///
/// # Errors
///
/// Fails when the job names another node (or none), when it is cancelled,
/// or when the library cannot be read or the index written (including
/// another process holding the index, which the job's retries cover).
#[doc(hidden)]
pub async fn run_search_index_rebuild(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let this_node = bookclerk_control_plane::load_or_create_node_identity(&files_dir)
        .context("node identity")?
        .node_id;
    match payload.node_id.as_deref() {
        Some(pinned) if pinned == this_node => {}
        Some(pinned) => {
            anyhow::bail!("search_index_rebuild for node {pinned} claimed on {this_node}")
        }
        None => anyhow::bail!("search_index_rebuild names no node"),
    }
    let library = state.library_snapshot().await;
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    let dir = state.config.read().await.paths().search_index_dir.clone();
    let gate = write_gate(&dir);
    let _held = gate.lock().await;
    let works = WorkSearchIndex::open(&dir)?.rebuild(&library).await?;
    Ok(format!("search index rebuilt: {works} work(s)"))
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{catalog_subscribers_for_event, JobState, NewBook};

    use super::*;

    /// An outbox record with `event_type` and `payload`, for the parser.
    fn event(event_type: &str, payload: &str) -> DomainEventRecord {
        serde_json::from_value(serde_json::json!({
            "id": "e",
            "event_type": event_type,
            "schema_version": 1,
            "occurred_at": Utc::now(),
            "account_id": "",
            "correlation_id": "",
            "causation_id": "",
            "dedup_key": "",
            "payload": payload,
            "ordering_key": "",
            "dispatch_state": "pending",
            "created_at": Utc::now(),
        }))
        .expect("record")
    }

    #[test]
    fn events_parse_into_what_they_changed() {
        assert_eq!(
            parse_change(&event(
                "edition_linked",
                r#"{"editionId":"ed","listingId":"l"}"#
            )),
            Ok(Change::Edition("ed".into()))
        );
        assert_eq!(
            parse_change(&event("edition_updated", r#"{"editionId":"ed"}"#)),
            Ok(Change::Edition("ed".into()))
        );
        for kind in ["holding_added", "holding_removed"] {
            assert_eq!(
                parse_change(&event(kind, r#"{"listingId":"l","holder":"account:a"}"#)),
                Ok(Change::Listing("l".into()))
            );
        }
        assert!(
            parse_change(&event(
                "book_acquired",
                r#"{"editionId":"t","pathKeys":[]}"#
            ))
            .is_err(),
            "an acquire changes nothing the index holds"
        );
        assert!(parse_change(&event("edition_linked", "{}")).is_err());
        assert!(parse_change(&event("wishlist_added", "{}")).is_err());
    }

    #[test]
    fn each_node_has_its_own_consumer_that_collides_with_nothing() {
        let a = consumer_id("node-a");
        assert_ne!(a, consumer_id("node-b"));
        assert!(is_search_consumer_id(&a));
        assert!(!is_search_consumer_id(
            crate::discover_events::DISCOVER_CONSUMER_ID
        ));
        assert!(!bookclerk_control_plane::is_node_consumer_id(&a));
        assert!(bookclerk_plugin_catalog::PluginKey::parse(&a).is_err());
        let subs = catalog_subscriptions();
        let types: Vec<&str> = subs.iter().map(|s| s.event_type.as_str()).collect();
        assert_eq!(types, INDEX_EVENT_TYPES);
        assert!(INDEX_EVENT_TYPES
            .iter()
            .all(|t| bookclerk_plugin_manifest::is_host_event_type(t)));
        assert!(subs
            .iter()
            .all(|s| s.max_attempts() == Some(MAX_RETRIES + 1)));
    }

    /// Delivers every pending outbox event to this node's consumer.
    async fn deliver_all(state: &AppState, library: &LibraryStore, node: &str) -> usize {
        let consumer = consumer_id(node);
        let mut delivered = 0;
        while let Some(event) = library.next_undispatched_event().await.expect("next") {
            let catalog = library
                .list_live_event_subscribers()
                .await
                .expect("catalog");
            let subscribers = catalog_subscribers_for_event(&catalog, &event)
                .into_iter()
                .filter(|s| s.plugin_id == consumer)
                .collect::<Vec<_>>();
            library
                .dispatch_event_deliveries(
                    &event.id,
                    &subscribers,
                    &uuid::Uuid::new_v4().to_string(),
                )
                .await
                .expect("dispatch");
            if subscribers.is_empty() {
                continue;
            }
            let delivery = library
                .lease_next_event_delivery(
                    "test-owner",
                    60,
                    &uuid::Uuid::new_v4().to_string(),
                    std::slice::from_ref(&consumer),
                    4,
                    node,
                )
                .await
                .expect("claim")
                .expect("a delivery");
            run_search_batch(state, library, &[(event.clone(), delivery.clone())]).await;
            let after = library
                .get_event_delivery(&delivery.id)
                .await
                .expect("read")
                .expect("row");
            assert_eq!(after.state, "acked", "{}", event.event_type);
            delivered += 1;
        }
        delivered
    }

    #[tokio::test]
    async fn a_scanned_title_reaches_the_index_through_its_events() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let node = "node-a";
        upsert_catalog_row(&library, node).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        library
            .upsert_book(&NewBook::minimal(
                "B0EVENT01",
                "acct",
                "us",
                "Evented Title",
            ))
            .await
            .expect("book");

        assert!(deliver_all(&state, &library, node).await >= 1);
        let dir = state.config.read().await.paths().search_index_dir.clone();
        let works_dir = dir.clone();
        // Events alone do not make a rebuilt index.
        assert!(!WorkSearchIndex::is_complete(&works_dir));
        let works = WorkSearchIndex::open(&works_dir).expect("open works");
        assert_eq!(works.search("evented", 10).expect("search").len(), 1);

        // A description a provider fills in later is searched too, without
        // its markup.
        let work = works.search("evented", 1).expect("search")[0]
            .work_id
            .clone();
        library
            .set_work_enrichment(
                &work,
                &bookclerk_library::WorkEnrichment {
                    description: Some("<p>A lighthouse<br>keeper&#39;s secret</p>".into()),
                    ..bookclerk_library::WorkEnrichment::default()
                },
            )
            .await
            .expect("description");
        assert_eq!(deliver_all(&state, &library, node).await, 1);
        assert_eq!(works.search("lighthouse", 10).expect("search").len(), 1);
        assert_eq!(works.search("keepers secret", 10).expect("search").len(), 1);
        assert!(works.search("br", 10).expect("search").is_empty());

        // A holding event for a listing that is gone asks for a rebuild.
        let gone = event(
            "holding_removed",
            r#"{"listingId":"gone","holder":"x","holdingId":"h"}"#,
        );
        works.rebuild(&library).await.expect("works rebuild");
        assert!(WorkSearchIndex::is_complete(&works_dir));
        let (lookups, written) =
            apply_changes(&works, &library, &[&parse_change(&gone).expect("parse")]).await;
        assert_eq!(lookups, [Lookup::Settled]);
        assert_eq!(written.expect("apply"), 0);
        assert!(!WorkSearchIndex::is_complete(&works_dir));
    }

    /// The document of a work joined into another leaves the index with the
    /// join's own event.
    #[tokio::test]
    async fn a_joined_work_leaves_the_index() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let node = "node-a";
        upsert_catalog_row(&library, node).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        let mut works = Vec::new();
        for (asin, title) in [("B0JOINED01", "Dune"), ("B0JOINED02", "Wüstenplanet")] {
            let mut book = NewBook::minimal(asin, "acct", "us", title);
            book.authors = Some("Frank Herbert".into());
            let holding = library.upsert_book(&book).await.expect("book").holding_id;
            let edition = library
                .edition_of_holding(&holding)
                .await
                .expect("read")
                .expect("edition");
            works.extend(library.work_of_edition(&edition).await.expect("work"));
        }
        deliver_all(&state, &library, node).await;
        let dir = state.config.read().await.paths().search_index_dir.clone();
        let hits = |query: &str| {
            WorkSearchIndex::open(&dir)
                .expect("index")
                .search(query, 10)
                .expect("search")
                .into_iter()
                .map(|hit| hit.work_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(hits("Wüstenplanet"), [works[1].clone()]);

        for work in &works {
            library
                .add_work_identifier(
                    work,
                    bookclerk_resolve::IdentifierScheme::OpenLibraryWork,
                    "OL893415W",
                )
                .await
                .expect("identifier");
        }
        // One event for the works, one for their two rows of the author.
        assert_eq!(deliver_all(&state, &library, node).await, 2);
        // Both titles find the one work: its document names each edition.
        assert_eq!(hits("Wüstenplanet"), [works[0].clone()]);
        assert_eq!(hits("Herbert"), [works[0].clone()]);
    }

    #[tokio::test]
    async fn a_busy_index_sends_the_delivery_back_and_a_bad_body_is_parked() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let node = "node-a";
        upsert_catalog_row(&library, node).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        library
            .upsert_book(&NewBook::minimal("B0BUSY001", "acct", "us", "Busy Title"))
            .await
            .expect("book");
        let consumer = consumer_id(node);
        let event = library
            .next_undispatched_event()
            .await
            .expect("next")
            .expect("an event");
        let catalog = library
            .list_live_event_subscribers()
            .await
            .expect("catalog");
        let subscribers = catalog_subscribers_for_event(&catalog, &event)
            .into_iter()
            .filter(|s| s.plugin_id == consumer)
            .collect::<Vec<_>>();
        library
            .dispatch_event_deliveries(&event.id, &subscribers, "op")
            .await
            .expect("dispatch");
        let delivery = library
            .lease_next_event_delivery("o", 60, "op2", std::slice::from_ref(&consumer), 4, node)
            .await
            .expect("claim")
            .expect("delivery");
        let dir = state.config.read().await.paths().search_index_dir.clone();
        {
            let gate = write_gate(&dir);
            let _held = gate.lock().await;
            run_search_batch(&state, &library, &[(event.clone(), delivery.clone())]).await;
        }
        let row = library
            .get_event_delivery(&delivery.id)
            .await
            .expect("read")
            .expect("row");
        assert_ne!(row.state, "acked");
        assert_ne!(row.state, "dead_letter");

        let delivery = publish_and_claim(&library, &event.event_type, "{}", &consumer, node).await;
        let bogus = library
            .get_domain_event(&delivery.event_id)
            .await
            .expect("read")
            .expect("row");
        run_search_batch(&state, &library, &[(bogus.clone(), delivery.clone())]).await;
        let row = library
            .get_event_delivery(&delivery.id)
            .await
            .expect("read")
            .expect("row");
        assert_eq!(row.state, "dead_letter");
    }

    /// Publishes an `event_type` event with `payload`, dispatches it to
    /// `consumer` and claims the delivery as `node`.
    async fn publish_and_claim(
        library: &LibraryStore,
        event_type: &str,
        payload: &str,
        consumer: &str,
        node: &str,
    ) -> EventDeliveryRecord {
        let outcome = library
            .publish_domain_event(bookclerk_library::PublishDomainEventSpec {
                event_type: event_type.into(),
                schema_version: 1,
                dedup_key: uuid::Uuid::new_v4().to_string(),
                payload: payload.into(),
                ..bookclerk_library::PublishDomainEventSpec::default()
            })
            .await
            .expect("publish");
        let id = match outcome {
            bookclerk_library::PublishDomainEventOutcome::Created { id } => id,
            other => panic!("unexpected outcome {other:?}"),
        };
        let stored = library
            .get_domain_event(&id)
            .await
            .expect("read")
            .expect("row");
        let catalog = library
            .list_live_event_subscribers()
            .await
            .expect("catalog");
        let subscribers = catalog_subscribers_for_event(&catalog, &stored)
            .into_iter()
            .filter(|s| s.plugin_id == consumer)
            .collect::<Vec<_>>();
        library
            .dispatch_event_deliveries(&stored.id, &subscribers, "op3")
            .await
            .expect("dispatch");
        library
            .lease_next_event_delivery("o", 60, "op4", &[consumer.to_string()], 4, node)
            .await
            .expect("claim")
            .expect("delivery")
    }

    #[tokio::test]
    async fn a_missing_index_queues_one_rebuild_that_runs_only_on_its_node() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        let files_dir = state.config.read().await.paths().files_dir.clone();
        let node = bookclerk_control_plane::load_or_create_node_identity(&files_dir)
            .expect("identity")
            .node_id;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        library
            .upsert_book(&NewBook::minimal(
                "B0REBUILD",
                "acct",
                "us",
                "Rebuilt Title",
            ))
            .await
            .expect("book");

        queue_rebuild_if_missing(&state, &node).await;
        let key = JobKind::SearchIndexRebuild.dedup_key(&rebuild_payload(&node));
        assert!(library
            .job_admitted_since(&key, Utc::now() - chrono::Duration::minutes(1))
            .await
            .expect("read"));
        let AdmitJob::Duplicate(id) = enqueue_rebuild(&state, &node).await.expect("admit") else {
            panic!("the queued rebuild absorbs another");
        };
        let job = library.get_job(&id).await.expect("read").expect("row");
        assert_eq!(job.kind, JobKind::SearchIndexRebuild);
        assert_eq!(job.state, JobState::Pending);
        assert_eq!(job.payload.node_id.as_deref(), Some(node.as_str()));

        assert!(
            run_search_index_rebuild(&state, &rebuild_payload("elsewhere"), None)
                .await
                .is_err()
        );
        assert!(
            run_search_index_rebuild(&state, &JobPayload::default(), None)
                .await
                .is_err()
        );
        let summary = run_search_index_rebuild(&state, &job.payload, None)
            .await
            .expect("rebuild");
        assert_eq!(summary, "search index rebuilt: 1 work(s)");
        let dir = state.config.read().await.paths().search_index_dir.clone();
        let works_dir = dir.clone();
        assert!(WorkSearchIndex::is_complete(&works_dir));
        let works = WorkSearchIndex::open(&works_dir).expect("open works");
        assert_eq!(works.search("rebuilt", 10).expect("search").len(), 1);

        // A complete index queues nothing, and a rebuild asked for anyway
        // runs.
        queue_rebuild_if_missing(&state, &node).await;
        let summary = run_search_index_rebuild(&state, &job.payload, None)
            .await
            .expect("rebuild again");
        assert_eq!(summary, "search index rebuilt: 1 work(s)");
    }
}
