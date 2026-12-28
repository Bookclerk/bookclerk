//! Notices that new books arrived: `library_new_books` for shared channels
//! and `new_books` for patrons' own addresses
//! (`docs/server/notifications.md`).
//!
//! The daemon registers one library-wide consumer,
//! [`NEW_BOOKS_CONSUMER_ID`], for `book_acquired`. Every node registers the
//! same id, so each arrival is handled once in the library. Neither type
//! goes anywhere until an administrator routes or offers it, and a delivery
//! nobody waits for is acknowledged without reading the book.
//!
//! A patron's notice names only books their scope lets them see. A book is
//! named once, on its own or in a burst's notice: a second copy, or a
//! delivery that runs twice, raises nothing while the first notice is kept.

use std::collections::BTreeSet;

use bookclerk_library::notifications::{
    host_notification_type, NewNotification, LIBRARY_NEW_BOOKS_NOTIFICATION_TYPE,
    NEW_BOOKS_NOTIFICATION_TYPE,
};
use bookclerk_library::{
    DiscoverSubject, DomainEventRecord, EventCatalogSubscription, EventDeliveryRecord,
    LibraryError, LibraryStore, WorkRecord, BOOK_ACQUIRED,
};
use bookclerk_plugin_abi::{
    NotificationAlertAction, MAX_NOTIFICATION_TEXT_BYTES, MAX_NOTIFICATION_TITLE_BYTES,
};
use serde::Deserialize;
use tracing::{warn, Instrument as _};

use crate::api::AppState;
use crate::follows::{admitted, clipped, notification_cap, one_line};

/// Catalog id of the consumer. The `host:` scheme never collides with a
/// plugin's or a node queue's deliveries.
pub const NEW_BOOKS_CONSUMER_ID: &str = "host:new-books";

/// Redeliveries before a delivery is dead-lettered: a failure is a database
/// error, and an old arrival is no longer news.
const MAX_RETRIES: u32 = 5;

/// Most books of one burst that get a notice each; a larger burst, such as
/// an import, gets one notice that counts them.
const MAX_SINGLE_NOTICES: usize = 5;

/// Titles a burst's notice names before it counts the rest.
const MAX_TITLES_NAMED: usize = 10;

/// How long a book that was named is not named again: as long as the first
/// notice is kept.
const QUIET: chrono::Duration =
    chrono::Duration::days(bookclerk_library::notifications::NOTIFICATION_RETENTION_DAYS);

/// The `book_acquired` payload.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcquiredPayload {
    /// The edition whose files arrived.
    edition_id: String,
}

/// True when `plugin_id` is the new-books consumer.
#[must_use]
pub fn is_new_books_consumer_id(plugin_id: &str) -> bool {
    plugin_id == NEW_BOOKS_CONSUMER_ID
}

/// Heartbeats this node's row for the new-books consumer.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id.
pub async fn upsert_catalog_row(library: &LibraryStore, node_id: &str) {
    let mut subscription = EventCatalogSubscription::new(BOOK_ACQUIRED, vec![1]);
    subscription.max_retries = Some(MAX_RETRIES);
    if let Err(err) = library
        .upsert_event_subscriber(node_id, NEW_BOOKS_CONSUMER_ID, &[subscription], true)
        .await
    {
        warn!(error = %err, "new books consumer catalog upsert failed");
    }
}

/// Handles a claimed delivery together with the consumer's others that are
/// ready now, so a burst of arrivals makes one notice: raises the notices,
/// then acknowledges them all, or returns them all for a retry.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - Open library store.
/// * `node_id` - This node's catalog id, for claiming more deliveries.
/// * `event` - The claimed delivery's event.
/// * `delivery` - The claimed delivery.
pub async fn run_new_book_deliveries(
    state: &AppState,
    library: &LibraryStore,
    node_id: &str,
    event: DomainEventRecord,
    delivery: EventDeliveryRecord,
) {
    let batch =
        crate::library_index::claim_ready(library, node_id, NEW_BOOKS_CONSUMER_ID, event, delivery)
            .await;
    let mut editions = Vec::new();
    let mut readable = Vec::new();
    for (event, delivery) in &batch {
        match serde_json::from_str::<AcquiredPayload>(&event.payload) {
            Ok(payload) => {
                editions.push(payload.edition_id);
                readable.push(delivery);
            }
            Err(err) => {
                warn!(event_id = %event.id, error = %err, "new books consumer refused an event");
                let _ = library
                    .dead_letter_event_delivery(&delivery.fence(), "bad book_acquired payload")
                    .await;
            }
        }
    }
    if readable.is_empty() {
        return;
    }
    let raised = announce(state, library, &editions).await;
    if let Err(err) = &raised {
        warn!(error = %err, books = editions.len(), "new book notices failed");
    }
    for delivery in readable {
        async {
            let fence = delivery.fence();
            let result = match &raised {
                Ok(()) => library.ack_event_delivery(&fence).await,
                Err(err) => library.fail_event_delivery(&fence, &err.to_string()).await,
            };
            if let Err(err) = result {
                warn!(delivery_id = %delivery.id, error = %err, "new books delivery update failed");
            }
        }
        .instrument(crate::event_worker::delivery_span(delivery))
        .await;
    }
}

/// Raises the notices for the books of `editions` that just arrived.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - Open library store.
/// * `editions` - The editions whose files arrived.
///
/// # Errors
///
/// A read or write that another try may get past. Books already named are
/// not named again by that try.
async fn announce(
    state: &AppState,
    library: &LibraryStore,
    editions: &[String],
) -> anyhow::Result<()> {
    let routed = library
        .notify_routes()
        .await?
        .contains_key(LIBRARY_NEW_BOOKS_NOTIFICATION_TYPE);
    let patrons = library
        .patrons_reached_by(NEW_BOOKS_NOTIFICATION_TYPE)
        .await?;
    if !routed && patrons.is_empty() {
        return Ok(());
    }
    let mut ids = BTreeSet::new();
    for edition in editions {
        ids.extend(library.work_of_edition(edition).await?);
    }
    let ids: Vec<String> = ids.into_iter().collect();
    let mut works = library.works_by_ids(&ids).await?;
    // A podcast's episodes arrive all the time and are not books.
    works.retain(|_, work| !work.kind.starts_with("podcast"));
    let ids: Vec<String> = works.keys().cloned().collect();
    let limits = crate::jobs::notify_queue_limits(state).await;
    let raise = async |books: &[&WorkRecord], patron: Option<i64>| -> anyhow::Result<()> {
        let ids: Vec<String> = books.iter().map(|book| book.id.clone()).collect();
        let named = library
            .announced_works(new_books_type(patron), patron, &ids, QUIET)
            .await?;
        let books: Vec<&WorkRecord> = books
            .iter()
            .copied()
            .filter(|book| !named.contains(&book.id))
            .collect();
        for (notice, named) in notices(&books, patron) {
            match library
                .route_new_books(&notice, &named, QUIET, limits)
                .await
            {
                Ok(_) => {}
                // Another try would be refused the same way.
                Err(err @ (LibraryError::Invalid(_) | LibraryError::NotFound(_))) => {
                    warn!(error = %err, "a new book notice was refused");
                }
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    };
    if routed {
        raise(&works.values().collect::<Vec<_>>(), None).await?;
    }
    for patron in patrons {
        let scope = bookclerk_control_plane::work_scope_for_subject(
            library,
            &DiscoverSubject::User(patron),
        )
        .await?;
        let visible = admitted(state, library, &ids, None, scope.as_ref(), "new_books")
            .await
            .map_err(|(status, _)| {
                anyhow::anyhow!("a patron's scope could not be applied ({status})")
            })?;
        let books: Vec<&WorkRecord> = visible.iter().filter_map(|id| works.get(id)).collect();
        raise(&books, Some(patron)).await?;
    }
    Ok(())
}

/// The notices for `books`, each with the ids of the works it announces: one
/// each for a few, one that counts them for more.
///
/// # Arguments
///
/// * `books` - The books that arrived, of those the reader may see and was
///   not told of yet.
/// * `patron` - The patron they are for; `None` for shared channels.
fn notices(books: &[&WorkRecord], patron: Option<i64>) -> Vec<(NewNotification, Vec<String>)> {
    if books.len() <= MAX_SINGLE_NOTICES {
        return books
            .iter()
            .filter_map(|book| {
                let authors = one_line(&book.credits.join(", "));
                let text = if authors.trim().is_empty() {
                    "It is in the library now.".to_owned()
                } else {
                    format!("By {authors}. It is in the library now.")
                };
                notice(
                    format!("New book: {}", one_line(&book.title)),
                    text,
                    format!("/books/{}", book.id),
                    format!("new_book:{}", book.id),
                    patron,
                )
                .map(|notice| (notice, vec![book.id.clone()]))
            })
            .collect();
    }
    let Some(first) = books.first() else {
        return Vec::new();
    };
    let mut text = books
        .iter()
        .take(MAX_TITLES_NAMED)
        .map(|book| one_line(&book.title))
        .collect::<Vec<_>>()
        .join("\n");
    if books.len() > MAX_TITLES_NAMED {
        text.push_str(&format!("\nand {} more", books.len() - MAX_TITLES_NAMED));
    }
    notice(
        format!("{} new books", books.len()),
        text,
        "/library".to_owned(),
        // Named after a book in it, not after the events that brought it:
        // when those are delivered again together with newer ones, the notice
        // for the newer books must not count as the one already raised.
        format!("new_books:{}", first.id),
        patron,
    )
    .map(|notice| (notice, books.iter().map(|book| book.id.clone()).collect()))
    .into_iter()
    .collect()
}

/// The type of a notice for `patron`, or for shared channels when `None`.
fn new_books_type(patron: Option<i64>) -> &'static str {
    match patron {
        Some(_) => NEW_BOOKS_NOTIFICATION_TYPE,
        None => LIBRARY_NEW_BOOKS_NOTIFICATION_TYPE,
    }
}

/// One notice, cut to what a notification may hold.
fn notice(
    title: String,
    text: String,
    link_path: String,
    group_key: String,
    patron: Option<i64>,
) -> Option<NewNotification> {
    let host_type = host_notification_type(new_books_type(patron))?;
    Some(NewNotification {
        notification_type: host_type.id.into(),
        audience: host_type.audience,
        severity: host_type.severity,
        title: clipped(title, notification_cap(MAX_NOTIFICATION_TITLE_BYTES)),
        text: clipped(text, notification_cap(MAX_NOTIFICATION_TEXT_BYTES)),
        link_path: Some(link_path),
        fields: Vec::new(),
        group_key: Some(group_key),
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron,
    })
}

#[cfg(test)]
#[path = "new_books_tests.rs"]
mod tests;
