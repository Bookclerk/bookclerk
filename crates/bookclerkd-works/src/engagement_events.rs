//! The host consumer that counts what followed a visit.
//!
//! A patron who opened a book from a message or a shelf may wish for it,
//! the library may get it, and they may start and finish it. Those are
//! ordinary domain events; [`ENGAGEMENT_CONSUMER_ID`] reads them and counts
//! each for the latest visit it follows
//! ([`LibraryStore::record_engagement_conversion`]). It never decides
//! anything about taste: Discover reads those same events itself. See
//! `docs/adr/link-attribution.md`.

use bookclerk_library::engagement::ConversionKind;
use bookclerk_library::{
    DomainEventRecord, EventCatalogSubscription, EventDeliveryRecord, LibraryStore, BOOK_ACQUIRED,
    PROGRESS_FINISHED, PROGRESS_STARTED, WISHLIST_ADDED,
};
use serde::Deserialize;
use tracing::{debug, warn};

/// Catalog id of the consumer: one for the library, whichever node handles
/// an event.
pub const ENGAGEMENT_CONSUMER_ID: &str = "host:engagement";

/// The event types that can follow a visit.
pub const CONVERSION_EVENT_TYPES: [&str; 4] = [
    WISHLIST_ADDED,
    BOOK_ACQUIRED,
    PROGRESS_STARTED,
    PROGRESS_FINISHED,
];

/// Redeliveries before a delivery is dead-lettered; only database errors
/// are retried.
const MAX_RETRIES: u32 = 10;

/// Who may have made a change that counts: the patron, in Bookclerk or a
/// player, or a plugin acting for them. A store sync, an import, another
/// library and the host itself report what was so already, or did it
/// without the patron asking.
const COUNTED_ORIGINS: [&str; 2] = ["patron", "plugin"];

/// True when `plugin_id` is this consumer.
#[must_use]
pub fn is_engagement_consumer_id(plugin_id: &str) -> bool {
    plugin_id == ENGAGEMENT_CONSUMER_ID
}

/// The consumer's catalog subscriptions: schema 1 of each event type.
#[must_use]
pub fn catalog_subscriptions() -> Vec<EventCatalogSubscription> {
    CONVERSION_EVENT_TYPES
        .iter()
        .map(|event_type| {
            let mut sub = EventCatalogSubscription::new(*event_type, vec![1]);
            sub.max_retries = Some(MAX_RETRIES);
            sub
        })
        .collect()
}

/// Heartbeats this node's row for the consumer.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id.
pub async fn upsert_catalog_row(library: &LibraryStore, node_id: &str) {
    if let Err(err) = library
        .upsert_event_subscriber(
            node_id,
            ENGAGEMENT_CONSUMER_ID,
            &catalog_subscriptions(),
            true,
        )
        .await
    {
        warn!(error = %err, "engagement consumer catalog upsert failed");
    }
}

/// What an event says happened to a book.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Happened {
    /// What it was.
    kind: ConversionKind,
    /// Who did it; `None` for the whole library.
    user_id: Option<i64>,
    /// The work, when the event names it.
    work_id: Option<String>,
    /// The edition, when the event names it.
    edition_id: Option<String>,
}

/// The parts of the events' payloads the consumer reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    /// The patron (`users.id`).
    #[serde(default)]
    user_id: Option<i64>,
    /// The work.
    #[serde(default)]
    work_id: Option<String>,
    /// The edition.
    #[serde(default)]
    edition_id: Option<String>,
    /// Who made the change.
    #[serde(default)]
    origin: Option<String>,
}

/// Reads what an event says happened.
///
/// # Returns
///
/// `None` for an event that counts for nobody: a change the patron did not
/// make, or one with no user.
///
/// # Errors
///
/// Returns why the event cannot be read: a type this consumer does not
/// subscribe to, or a body that is not the host's.
fn parse(event: &DomainEventRecord) -> Result<Option<Happened>, String> {
    let name = event.event_type.as_str();
    let kind = match name {
        WISHLIST_ADDED => ConversionKind::Wishlist,
        BOOK_ACQUIRED => ConversionKind::Acquisition,
        PROGRESS_STARTED => ConversionKind::Started,
        PROGRESS_FINISHED => ConversionKind::Finished,
        other => return Err(format!("not a conversion event: {other}")),
    };
    let payload: Payload =
        serde_json::from_str(&event.payload).map_err(|err| format!("bad {name} payload: {err}"))?;
    let personal = match kind {
        ConversionKind::Acquisition => false,
        ConversionKind::Wishlist | ConversionKind::Started | ConversionKind::Finished => true,
    };
    if personal {
        let counted = payload
            .origin
            .as_deref()
            .is_some_and(|origin| COUNTED_ORIGINS.contains(&origin));
        if !counted || payload.user_id.is_none() {
            return Ok(None);
        }
    }
    Ok(Some(Happened {
        kind,
        user_id: payload.user_id.filter(|_| personal),
        work_id: payload.work_id,
        edition_id: payload.edition_id,
    }))
}

/// Counts `happened` for the visits it followed.
///
/// # Errors
///
/// Returns the library error; trying again counts nothing twice.
async fn count(
    library: &LibraryStore,
    happened: &Happened,
    event: &DomainEventRecord,
) -> bookclerk_library::Result<usize> {
    let work = match (&happened.work_id, &happened.edition_id) {
        (Some(work), _) => Some(work.clone()),
        (None, Some(edition)) => library.work_of_edition(edition).await?,
        (None, None) => None,
    };
    let Some(work) = work else {
        return Ok(0);
    };
    let counted = library
        .record_engagement_conversion(&work, happened.user_id, happened.kind, event.occurred_at)
        .await?;
    Ok(counted.len())
}

/// Handles one claimed delivery: count it, then ack; retry later when the
/// database failed; dead-letter a body this consumer cannot read.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `event` - The delivered event.
/// * `delivery` - The claimed delivery.
pub async fn run_engagement_delivery(
    library: &LibraryStore,
    event: &DomainEventRecord,
    delivery: &EventDeliveryRecord,
) {
    let fence = delivery.fence();
    let happened = match parse(event) {
        Ok(happened) => happened,
        Err(reason) => {
            warn!(event_id = %event.id, %reason, "engagement consumer refused an event");
            let _ = library.dead_letter_event_delivery(&fence, &reason).await;
            return;
        }
    };
    let counted = match &happened {
        Some(happened) => count(library, happened, event).await,
        None => Ok(0),
    };
    let written = match counted {
        Ok(counted) => {
            debug!(event_id = %event.id, counted, "engagement counted");
            library.ack_event_delivery(&fence).await
        }
        Err(err) => {
            warn!(event_id = %event.id, error = %err, "engagement could not be counted");
            library.fail_event_delivery(&fence, &err.to_string()).await
        }
    };
    if let Err(err) = written {
        warn!(event_id = %event.id, error = %err, "engagement delivery could not be settled");
    }
}

#[cfg(test)]
#[path = "engagement_events_tests.rs"]
mod tests;
