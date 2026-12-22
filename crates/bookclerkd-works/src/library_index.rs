//! The library's page index (`library_work_rows`), kept current by library
//! events.
//!
//! `GET /api/library/works` pages one row per held work from this index
//! (see [`bookclerk_library::LibraryStore::library_works_page`]). Two pieces
//! keep it current:
//!
//! - **Event consumer.** The daemon registers one library-wide consumer,
//!   [`LIBRARY_INDEX_CONSUMER_ID`], on the durable outbox for the library
//!   model's events ([`INDEX_EVENT_TYPES`]). Every node registers the same
//!   id, so the catalog collapses them into one subscriber and each event
//!   is handled once in the library. An edition event refreshes the
//!   edition's work, a holding event the work of its listing, and
//!   `book_acquired` the work of its edition (or title), and
//!   the acquire events (`book_queued` and the rest) the work of its
//!   edition.
//! - **Rebuild job.** When the library has no finished build of
//!   [`bookclerk_library::LIBRARY_INDEX_LAYOUT`] (a new library, a database
//!   copied to another backend, a new layout), the heartbeat queues one
//!   `library_index_rebuild` job, which any node claims and which walks
//!   every work in pages.
//!
//! Rows are refreshed from the model as it is when the refresh reads it, so
//! a delivery that runs late, twice, or beside the rebuild still leaves the
//! right row. See `docs/internals/jobs.md` (*Library index*).

use std::time::Duration;
use tracing::Instrument as _;

use bookclerk_library::{
    DomainEventRecord, EnqueueJobSpec, EventCatalogSubscription, EventDeliveryRecord, JobKind,
    JobPayload, JobTrigger, LibraryStore, BOOK_ACQUIRED, BOOK_ACQUIRE_FAILED, BOOK_ACQUIRE_RESET,
    BOOK_DOWNLOAD_STARTED, BOOK_QUEUED, HOLDING_ACCESS_ENDED, HOLDING_ACCESS_RESTORED,
    HOLDING_ADDED, HOLDING_REMOVED,
};
use chrono::Utc;
use serde::Deserialize;
use tracing::{debug, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// Catalog id of the page index consumer. The `host:` scheme is not a
/// plugin key provenance nor a node queue consumer (`node:`), so it never
/// collides with a plugin's deliveries.
pub const LIBRARY_INDEX_CONSUMER_ID: &str = "host:library-index";

/// The event types that change a work's row.
///
/// Every one is a host event type
/// ([`bookclerk_plugin_manifest::HOST_EVENT_TYPES`]), which no plugin may
/// produce, so the payloads come from the host.
pub const INDEX_EVENT_TYPES: [&str; 11] = [
    "edition_linked",
    "edition_updated",
    BOOK_QUEUED,
    BOOK_DOWNLOAD_STARTED,
    BOOK_ACQUIRED,
    BOOK_ACQUIRE_FAILED,
    BOOK_ACQUIRE_RESET,
    HOLDING_ADDED,
    HOLDING_REMOVED,
    HOLDING_ACCESS_ENDED,
    HOLDING_ACCESS_RESTORED,
];

/// Redeliveries before a delivery is dead-lettered. A failed refresh is a
/// database error, which the rebuild would hit as well, so a few retries
/// suffice.
const MAX_RETRIES: u32 = 10;

/// How long after a rebuild was admitted the heartbeat waits before it
/// queues another while the index is still unbuilt, so a rebuild that keeps
/// failing is retried every few minutes rather than every beat.
const REBUILD_BACKOFF: Duration = Duration::from_secs(10 * 60);

/// Claim priority of a rebuild, above the default 0: the library page is
/// empty or stale until it runs.
const REBUILD_PRIORITY: i64 = 50;

/// True when `plugin_id` is the page index consumer.
#[must_use]
pub fn is_library_index_consumer_id(plugin_id: &str) -> bool {
    plugin_id == LIBRARY_INDEX_CONSUMER_ID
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

/// Heartbeats this node's row for the page index consumer.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id.
pub async fn upsert_catalog_row(library: &LibraryStore, node_id: &str) {
    if let Err(err) = library
        .upsert_event_subscriber(
            node_id,
            LIBRARY_INDEX_CONSUMER_ID,
            &catalog_subscriptions(),
            true,
        )
        .await
    {
        warn!(error = %err, "library index consumer catalog upsert failed");
    }
}

/// What an event changed, in the terms the index refreshes by.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// An edition's metadata, links or acquire state (`edition_linked`,
    /// `edition_updated`, and the acquire events but `book_acquired`).
    Edition(String),
    /// One listing's holders (`holding_added`, `holding_removed`,
    /// `holding_access_ended`, `holding_access_restored`).
    Listing(String),
    /// An acquire (`book_acquired`): its edition when the payload names
    /// one, else the holding that acquired it.
    Acquired {
        /// The acquired edition.
        edition_id: Option<String>,
        /// The acquired title's account holding (`holdings.id`).
        title_id: String,
    },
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

/// The part of `book_acquired` the consumer reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcquiredPayload {
    /// The acquired title's account holding (`holdings.id`).
    title_id: String,
    /// The acquired edition, when the title has one.
    #[serde(default)]
    edition_id: Option<String>,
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
        "edition_linked"
        | "edition_updated"
        | BOOK_QUEUED
        | BOOK_DOWNLOAD_STARTED
        | BOOK_ACQUIRE_FAILED
        | BOOK_ACQUIRE_RESET => serde_json::from_str::<EditionPayload>(&event.payload)
            .map(|p| Change::Edition(p.edition_id))
            .map_err(bad),
        HOLDING_ADDED | HOLDING_REMOVED | HOLDING_ACCESS_ENDED | HOLDING_ACCESS_RESTORED => {
            serde_json::from_str::<HoldingPayload>(&event.payload)
                .map(|p| Change::Listing(p.listing_id))
                .map_err(bad)
        }
        BOOK_ACQUIRED => serde_json::from_str::<AcquiredPayload>(&event.payload)
            .map(|p| Change::Acquired {
                edition_id: p.edition_id.filter(|id| !id.is_empty()),
                title_id: p.title_id,
            })
            .map_err(bad),
        other => Err(format!("not a library index event: {other}")),
    }
}

/// The work a change touched; `None` when the model no longer has it (an
/// edition or listing deleted since, whose work's row the next event or
/// rebuild settles).
///
/// # Errors
///
/// Returns the library error of a failed read.
async fn changed_work(
    library: &LibraryStore,
    change: &Change,
) -> bookclerk_library::Result<Option<String>> {
    match change {
        Change::Edition(edition_id) => library.work_of_edition(edition_id).await,
        Change::Listing(listing_id) => library.work_of_listing(listing_id).await,
        Change::Acquired {
            edition_id: Some(edition_id),
            ..
        } => library.work_of_edition(edition_id).await,
        Change::Acquired {
            edition_id: None,
            title_id,
        } => library.work_of_holding(title_id).await,
    }
}

/// Most deliveries the page index consumer handles together: the claimed
/// one and up to this many minus one more it claims while they are ready.
const DRAIN_BATCH: u32 = 64;

/// Lease length of the deliveries the consumer claims for a batch, as the
/// delivery workers lease theirs.
const DRAIN_LEASE_SECS: u64 = 60;

/// Handles a claimed delivery for the page index consumer, together with
/// the consumer's other deliveries that are ready now (up to
/// `DRAIN_BATCH`): refreshes every work they touched once, then acks
/// them; retries them all when the refresh fails; dead-letters a body this
/// consumer cannot read.
///
/// A scan of a podcast with N episodes publishes about N events for one
/// show, and a refresh reads every episode, so refreshing per event cost
/// O(N²) reads. Deliveries that queue up while a refresh runs are claimed
/// and folded into the next one, so the show is read about once per batch
/// (#989). Rows derive from the model as the refresh reads it, so the
/// order of the events does not matter.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id, for claiming more deliveries.
/// * `event` - The claimed delivery's event.
/// * `delivery` - The claimed delivery.
pub async fn run_library_index_deliveries(
    library: &LibraryStore,
    node_id: &str,
    event: DomainEventRecord,
    delivery: EventDeliveryRecord,
) {
    let mut batch = vec![(event, delivery)];
    let owner = format!("library-index-{}", uuid::Uuid::new_v4());
    let consumer = [LIBRARY_INDEX_CONSUMER_ID.to_string()];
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
                debug!(error = %err, "library index consumer stopped claiming more deliveries");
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
    handle_library_index_batch(library, &batch).await;
}

/// Refreshes the works a batch of claimed deliveries touched, then acks,
/// retries or dead-letters each delivery.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `batch` - Claimed deliveries with their events.
pub(crate) async fn handle_library_index_batch(
    library: &LibraryStore,
    batch: &[(DomainEventRecord, EventDeliveryRecord)],
) {
    let mut readable = Vec::with_capacity(batch.len());
    for (event, delivery) in batch {
        match parse_change(event) {
            Ok(change) => readable.push((event, delivery, change)),
            Err(reason) => {
                async {
                    warn!(event_id = %event.id, %reason, "library index consumer refused an event");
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
    // Each delivery's lookup stands alone: one that fails is retried by
    // itself and does not hold back the works the others found.
    let mut works = std::collections::BTreeSet::new();
    let mut looked_up = Vec::with_capacity(readable.len());
    for (event, delivery, change) in readable {
        let lookup = changed_work(library, &change).await;
        if let Ok(Some(work_id)) = &lookup {
            works.insert(work_id.clone());
        }
        // `Ok(true)`: the delivery found a work, so the refresh decides it.
        looked_up.push((event, delivery, change, lookup.map(|work| work.is_some())));
    }
    let works: Vec<String> = works.into_iter().collect();
    let refreshed = if works.is_empty() {
        Ok(0)
    } else {
        library.refresh_library_works(&works).await
    };
    for (event, delivery, change, lookup) in &looked_up {
        async {
        let fence = delivery.fence();
        // A delivery that found no work has nothing the refresh could
        // fail for it.
        let failure = match (lookup, &refreshed) {
            (Err(err), _) | (Ok(true), Err(err)) => Some(err),
            (Ok(true), Ok(_)) | (Ok(false), _) => None,
        };
        let result = match failure {
            None => {
                debug!(event_id = %event.id, ?change, works = works.len(), "library index refreshed");
                library.ack_event_delivery(&fence).await
            }
            Some(err) => {
                warn!(event_id = %event.id, error = %err, "library index refresh failed");
                library.fail_event_delivery(&fence, &err.to_string()).await
            }
        };
        if let Err(err) = result {
            warn!(delivery_id = %delivery.id, error = %err, "library index delivery update failed");
        }
        }
        .instrument(crate::event_worker::delivery_span(delivery))
        .await;
    }
}

/// The payload of the rebuild job.
fn rebuild_payload() -> JobPayload {
    JobPayload {
        trigger: JobTrigger::Scheduler,
        ..JobPayload::default()
    }
}

/// Admits the `library_index_rebuild` job.
///
/// # Returns
///
/// The admission outcome; a rebuild already queued or running is a
/// [`AdmitJob::Duplicate`].
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_rebuild(state: &AppState) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::LibraryIndexRebuild,
            payload: rebuild_payload(),
            priority: REBUILD_PRIORITY,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// How old a taste row mark is before the heartbeat refreshes its work:
/// the marking write's own refresh removes it within moments, so a mark
/// this old was left by a refresh that failed.
const TASTE_MARK_GRACE: chrono::Duration = chrono::Duration::minutes(1);

/// Refreshes the taste rows of works whose refresh failed after the write
/// that changed them committed (the marks `taste_row_marks` holds). The
/// heartbeat calls it once its beat is recorded; a failure is logged and
/// the marks stay for the next beat.
///
/// # Arguments
///
/// * `state` - The daemon.
#[doc(hidden)]
pub async fn refresh_marked_taste_rows(state: &AppState) {
    let library = state.library_snapshot().await;
    if let Err(err) = library
        .refresh_marked_taste_rows(Utc::now() - TASTE_MARK_GRACE)
        .await
    {
        warn!(error = %err, "could not refresh the marked taste rows");
    }
}

/// Queues the rebuild when the library has no finished build of the
/// current layout and none was admitted in the last [`REBUILD_BACKOFF`].
/// The heartbeat calls it once its beat is recorded.
///
/// # Arguments
///
/// * `state` - The daemon.
#[doc(hidden)]
pub async fn queue_rebuild_if_missing(state: &AppState) {
    let library = state.library_snapshot().await;
    match library.library_index_built().await {
        Ok(true) => return,
        Ok(false) => {}
        Err(err) => {
            warn!(error = %err, "could not read the library index build state");
            return;
        }
    }
    let since = chrono::Duration::from_std(REBUILD_BACKOFF)
        .map(|d| Utc::now() - d)
        .unwrap_or_else(|_| Utc::now());
    let key = JobKind::LibraryIndexRebuild.dedup_key(&rebuild_payload());
    match library.job_admitted_since(&key, since).await {
        Ok(true) => return,
        Ok(false) => {}
        Err(err) => {
            warn!(error = %err, "could not read recent library index rebuilds");
            return;
        }
    }
    match enqueue_rebuild(state).await {
        Ok(AdmitJob::Created(id)) => debug!(job_id = %id, "library index rebuild queued"),
        Ok(AdmitJob::Duplicate(_)) => {}
        Ok(AdmitJob::QueueFull) => warn!("job queue is full; library index rebuild not queued"),
        Err(err) => warn!(error = %err, "could not queue the library index rebuild"),
    }
}

/// Runs the `library_index_rebuild` job: refreshes every top-level work's
/// row in pages, then records the build.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `ctx` - The claim, for progress and cancellation.
///
/// # Returns
///
/// A one-line summary for the job row.
///
/// # Errors
///
/// Fails when the job is cancelled or the library cannot be read or
/// written; the job's retries start the walk again.
#[doc(hidden)]
pub async fn run_library_index_rebuild(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    // Rows derive collection membership from `core.collections`; a change
    // during the walk leaves the rows already written stale, so the build
    // is recorded only when the collections held still.
    let collections_at_start = bookclerk_control_plane::collections_revision(&library).await?;
    let mut after: Option<String> = None;
    let mut pages = 0u64;
    loop {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("cancelled");
        }
        let Some(last) = library.rebuild_library_index_page(after.as_deref()).await? else {
            break;
        };
        pages += 1;
        if let Some(ctx) = ctx {
            let _ = library
                .set_job_progress(&ctx.fence, &format!("{pages} page(s) of works indexed"))
                .await;
        }
        after = Some(last);
    }
    if bookclerk_control_plane::collections_revision(&library).await? != collections_at_start {
        return Ok(format!(
            "library index walked {pages} page(s), but the collections changed; \
             the heartbeat rebuilds it again"
        ));
    }
    library.finish_library_index_build().await?;
    Ok(format!("library index rebuilt: {pages} page(s) of works"))
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{catalog_subscribers_for_event, NewBook, WorkPageQuery};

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
        for kind in [
            "edition_linked",
            "edition_updated",
            BOOK_QUEUED,
            BOOK_DOWNLOAD_STARTED,
            BOOK_ACQUIRE_FAILED,
            BOOK_ACQUIRE_RESET,
        ] {
            assert_eq!(
                parse_change(&event(kind, r#"{"editionId":"ed"}"#)),
                Ok(Change::Edition("ed".into()))
            );
        }
        for kind in [
            HOLDING_ADDED,
            HOLDING_REMOVED,
            HOLDING_ACCESS_ENDED,
            HOLDING_ACCESS_RESTORED,
        ] {
            assert_eq!(
                parse_change(&event(kind, r#"{"listingId":"l","holder":"x"}"#)),
                Ok(Change::Listing("l".into()))
            );
        }
        assert_eq!(
            parse_change(&event(
                "book_acquired",
                r#"{"titleId":"t","editionId":"ed"}"#
            )),
            Ok(Change::Acquired {
                edition_id: Some("ed".into()),
                title_id: "t".into()
            })
        );
        assert_eq!(
            parse_change(&event("book_acquired", r#"{"titleId":"t","editionId":""}"#)),
            Ok(Change::Acquired {
                edition_id: None,
                title_id: "t".into()
            })
        );
        assert!(parse_change(&event("edition_linked", "{}")).is_err());
        assert!(parse_change(&event("wishlist_added", "{}")).is_err());
    }

    #[test]
    fn the_consumer_subscribes_to_every_index_event() {
        assert!(is_library_index_consumer_id(LIBRARY_INDEX_CONSUMER_ID));
        assert!(!is_library_index_consumer_id("host:discover"));
        let subs = catalog_subscriptions();
        let types: Vec<&str> = subs.iter().map(|s| s.event_type.as_str()).collect();
        assert_eq!(types, INDEX_EVENT_TYPES);
        assert!(types
            .iter()
            .all(|t| bookclerk_plugin_manifest::is_host_event_type(t)));
        assert!(subs
            .iter()
            .all(|s| s.max_attempts() == Some(MAX_RETRIES + 1)));
    }

    /// Delivers every pending outbox event to the page index consumer.
    async fn deliver_all(library: &LibraryStore, node: &str) -> usize {
        let consumer = LIBRARY_INDEX_CONSUMER_ID.to_string();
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
            handle_library_index_batch(library, &[(event.clone(), delivery.clone())]).await;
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

    /// Every title on the page index's first page.
    async fn titles(library: &LibraryStore) -> Vec<String> {
        library
            .library_works_page(&WorkPageQuery {
                limit: 50,
                ..WorkPageQuery::default()
            })
            .await
            .expect("page")
            .works
            .into_iter()
            .map(|w| w.title)
            .collect()
    }

    #[tokio::test]
    async fn a_scanned_title_reaches_the_index_through_its_events() {
        let files = tempfile::tempdir().expect("tempdir");
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let node = "node-a";
        upsert_catalog_row(&library, node).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        let book = library
            .upsert_book(&NewBook::minimal(
                "B0EVENT01",
                "acct",
                "us",
                "Evented Title",
            ))
            .await
            .expect("book");
        assert!(deliver_all(&library, node).await >= 1);
        assert_eq!(titles(&library).await, ["Evented Title"]);

        let work = library.work_of_holding(&book.holding_id).await.unwrap();
        let edition = library
            .edition_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        for change in [
            Change::Edition(edition.clone()),
            Change::Acquired {
                edition_id: Some(edition),
                title_id: "unused".into(),
            },
            Change::Acquired {
                edition_id: None,
                title_id: book.holding_id.clone(),
            },
        ] {
            assert_eq!(
                changed_work(&library, &change).await.unwrap(),
                work,
                "{change:?}"
            );
        }
        assert_eq!(
            changed_work(&library, &Change::Listing("gone".into()))
                .await
                .unwrap(),
            None
        );

        // The holding goes, and its event takes the row with it.
        library
            .remove_account_holdings("audible", "acct", bookclerk_library::HoldingSelection::All)
            .await
            .expect("remove");
        assert!(deliver_all(&library, node).await >= 1);
        assert!(titles(&library).await.is_empty());
        // Events alone do not make a built index.
        assert!(!library.library_index_built().await.unwrap());
    }

    /// A title acquired, reset and acquired again inside the event
    /// retention window ends with an acquired row: the second acquire
    /// publishes its own `book_acquired`, which the index consumer applies.
    #[tokio::test]
    async fn a_title_acquired_again_after_a_reset_reads_acquired_in_the_index() {
        use bookclerk_library::AcquireStatus;
        let files = tempfile::tempdir().expect("tempdir");
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let node = "node-a";
        upsert_catalog_row(&library, node).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        library
            .upsert_book(&NewBook::minimal("B0AGAIN1", "acct", "us", "Again"))
            .await
            .expect("book");
        deliver_all(&library, node).await;
        let status = || async {
            let page = library
                .library_works_page(&WorkPageQuery {
                    limit: 10,
                    ..WorkPageQuery::default()
                })
                .await
                .expect("page");
            assert_eq!(page.works.len(), 1);
            page.works[0].acquire_status
        };
        assert_eq!(status().await, AcquireStatus::NotAcquired);
        for (written, expected) in [
            (AcquireStatus::Acquired, AcquireStatus::Acquired),
            (AcquireStatus::NotAcquired, AcquireStatus::NotAcquired),
            (AcquireStatus::Queued, AcquireStatus::Queued),
            (AcquireStatus::Acquired, AcquireStatus::Acquired),
        ] {
            library
                .set_acquire_status("B0AGAIN1", "acct", written, Some("A/Again.m4b"), None)
                .await
                .expect("write");
            assert!(deliver_all(&library, node).await >= 1, "{written:?}");
            assert_eq!(status().await, expected, "after writing {written:?}");
        }
    }

    #[tokio::test]
    async fn ready_deliveries_are_handled_in_one_batch() {
        let files = tempfile::tempdir().expect("tempdir");
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let node = "node-a";
        upsert_catalog_row(&library, node).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        for (asin, title) in [("B0BATCH1", "First"), ("B0BATCH2", "Second")] {
            library
                .upsert_book(&NewBook::minimal(asin, "acct", "us", title))
                .await
                .expect("book");
        }
        // Dispatch every event to the consumer without handling any.
        let consumer = LIBRARY_INDEX_CONSUMER_ID.to_string();
        let mut dispatched = 0;
        while let Some(event) = library.next_undispatched_event().await.expect("next") {
            let catalog = library
                .list_live_event_subscribers()
                .await
                .expect("catalog");
            let subscribers = catalog_subscribers_for_event(&catalog, &event)
                .into_iter()
                .filter(|s| s.plugin_id == consumer)
                .collect::<Vec<_>>();
            dispatched += subscribers.len();
            library
                .dispatch_event_deliveries(
                    &event.id,
                    &subscribers,
                    &uuid::Uuid::new_v4().to_string(),
                )
                .await
                .expect("dispatch");
        }
        assert!(dispatched > 2, "each title publishes several events");
        let claim = || async {
            library
                .lease_next_event_delivery(
                    "test-owner",
                    60,
                    &uuid::Uuid::new_v4().to_string(),
                    std::slice::from_ref(&consumer),
                    DRAIN_BATCH,
                    node,
                )
                .await
        };
        let first = claim().await.expect("claim").expect("a delivery");
        let event = library
            .get_domain_event(&first.event_id)
            .await
            .expect("read")
            .expect("event");
        run_library_index_deliveries(&library, node, event, first).await;
        assert!(
            claim().await.expect("claim").is_none(),
            "the one claim took every ready delivery"
        );
        let ours = library
            .list_event_deliveries(None, 1000)
            .await
            .expect("deliveries")
            .into_iter()
            .filter(|d| d.plugin_id == consumer)
            .collect::<Vec<_>>();
        assert_eq!(ours.len(), dispatched);
        assert!(
            ours.iter().all(|d| d.state == "acked"),
            "every delivery the drain took is acked: {ours:?}"
        );
        assert_eq!(titles(&library).await, ["First", "Second"]);
    }

    #[tokio::test]
    async fn the_heartbeat_queues_one_rebuild_until_the_index_is_built() {
        let files = tempfile::tempdir().expect("tempdir");
        let (state, library) = crate::node_api::tests::test_state(&files).await;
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
        queue_rebuild_if_missing(&state).await;
        let key = JobKind::LibraryIndexRebuild.dedup_key(&rebuild_payload());
        assert!(library
            .job_admitted_since(&key, Utc::now() - chrono::Duration::minutes(1))
            .await
            .unwrap());
        // A second beat inside the backoff queues nothing new, and an
        // admission folds into the queued rebuild.
        queue_rebuild_if_missing(&state).await;
        let AdmitJob::Duplicate(id) = enqueue_rebuild(&state).await.expect("admit") else {
            panic!("the queued rebuild absorbs another");
        };
        let job = library.get_job(&id).await.expect("read").expect("row");
        assert_eq!(job.kind, JobKind::LibraryIndexRebuild);

        let summary = run_library_index_rebuild(&state, None)
            .await
            .expect("rebuild");
        assert!(summary.contains("1 page"), "{summary}");
        assert_eq!(titles(&library).await, ["Rebuilt Title"]);
        assert!(library.library_index_built().await.unwrap());
        // A built index needs no rebuild.
        queue_rebuild_if_missing(&state).await;
    }
}
