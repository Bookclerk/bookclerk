//! Joins people, series and books held twice, soon after the library
//! learned of new ones.
//!
//! A store without ids for its people starts a new person for every book it
//! lists, and so does each Discover shelf, search and page that stores what
//! a storefront answered. [`LibraryStore::reconcile_entities`] makes one of
//! them again, and this service runs it whenever this node wrote people or
//! series. Books other nodes wrote, and libraries filled before a rule
//! existed, are left to the hourly `maintenance.entities` duty.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::LibraryStore;
use tokio::sync::watch;
use tracing::warn;

use crate::api::AppState;

/// How long after the first new person or series a pass begins, and the least
/// time between two passes. A scan or a shelf brings many books in a row.
const JOIN_AFTER: Duration = Duration::from_secs(30);

/// How often the service looks whether the daemon opened another library
/// database, whose writes the old one does not report.
const LIBRARY_CHECKED_EVERY: Duration = Duration::from_secs(60);

/// Starts this daemon's joining service.
pub fn spawn_entity_join(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("entity-join", async move {
        join_as_written(&state, JOIN_AFTER).await;
    });
}

/// Runs a pass after each time people or series were written, for ever.
///
/// A pass waits at least `every`, and ten times as long as the last one took,
/// so passes over a large library on a small machine take little from a scan
/// that goes on meanwhile. One that fails is logged, and the next write tries
/// again.
async fn join_as_written(state: &AppState, every: Duration) {
    let mut library = state.library_snapshot().await;
    let mut written = library.entities_written();
    let mut wait = every;
    loop {
        if !wait_for_write(&mut written).await {
            let current = state.library_snapshot().await;
            if !current.same_store(&library) {
                written = current.entities_written();
                library = current;
            }
            continue;
        }
        tokio::time::sleep(wait).await;
        // What was written while this waited is part of the pass.
        written.mark_unchanged();
        let took = join_once(&library).await;
        wait = every.max(took.saturating_mul(10));
    }
}

/// Waits for a write, for [`LIBRARY_CHECKED_EVERY`] at most.
///
/// # Returns
///
/// Whether there was one.
async fn wait_for_write(written: &mut watch::Receiver<u64>) -> bool {
    matches!(
        tokio::time::timeout(LIBRARY_CHECKED_EVERY, written.changed()).await,
        Ok(Ok(()))
    )
}

/// Runs one pass, which gives way to page loads on a small server.
///
/// # Returns
///
/// How long it took.
async fn join_once(library: &LibraryStore) -> Duration {
    use tracing::Instrument as _;
    let began = tokio::time::Instant::now();
    async {
        let pass = library.reconcile_entities();
        if let Err(err) = bookclerk_config::foreground::background(pass).await {
            warn!(error = %err, "people and books held twice could not be joined");
            bookclerk_config::task::fail_pass();
        }
    }
    .instrument(bookclerk_config::task::pass_span("entity-join"))
    .await;
    began.elapsed()
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{CatalogListing, ListingDetail, PersonRole};
    use bookclerk_resolve as resolve;

    use super::*;

    /// A narrator a store lists without an id is one person soon after the
    /// store's answers to Discover or a search are stored, with no scan.
    #[tokio::test]
    async fn people_are_joined_soon_after_their_books_are_stored() {
        let files = tempfile::tempdir().expect("dir");
        let (state, library) = crate::test_support::test_state(&files).await;
        let books = async {
            // The service listens from its first turn on.
            tokio::task::yield_now().await;
            let mut works = Vec::new();
            // Nothing but the narrator's name connects the books.
            for (product, title, author) in [
                ("C1", "Tax Law for Beginners", "Ann Lee"),
                ("C2", "The Two Towers", "J. R. R. Tolkien"),
                ("C3", "Bread at Home", "Max Roe"),
            ] {
                let draft = resolve::ListingDraft {
                    plugin_key: "chirp".into(),
                    marketplace: Some("us".into()),
                    product_id: product.into(),
                    work_kind: Some(resolve::WorkKind::Book),
                    expression_kind: Some(resolve::ExpressionKind::Narration),
                    media_kind: Some(resolve::MediaKind::Audio),
                    language: Some("en".into()),
                    title: title.into(),
                    credits: vec![
                        (author.into(), resolve::CreditRole::Author, None),
                        ("Andy Serkis".into(), resolve::CreditRole::Narrator, None),
                    ],
                    ..resolve::ListingDraft::default()
                };
                let answer = [CatalogListing {
                    draft,
                    detail: ListingDetail::default(),
                    offers: Vec::new(),
                }];
                let stored = library.record_catalog_listings(&answer).await;
                let id = stored.expect("stored").ids.remove(0).expect("listing");
                works.extend(library.works_of_listings(&[id]).await.expect("works"));
            }
            loop {
                let narrators = library
                    .people_of_works(&works, PersonRole::Narrator)
                    .await
                    .expect("narrators");
                // The credits are read before the people, so a row merged
                // away in between is missing with its books for one read.
                if narrators.len() == 1 && narrators[0].work_ids.len() == works.len() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let joined = async {
            tokio::select! {
                () = join_as_written(&state, Duration::from_millis(20)) => unreachable!(),
                () = books => {}
            }
        };
        tokio::time::timeout(Duration::from_secs(60), joined)
            .await
            .expect("one narrator of all three books");
    }
}
