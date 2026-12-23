//! The request queue ranking job read through its route.

use axum::extract::State;
use bookclerk_library::{JobState, NewTitleRequest, RequestStatus};

use super::*;

/// An open operator wish for `title` by `authors`.
fn wish(title: &str, isbn: &str) -> NewTitleRequest {
    NewTitleRequest {
        uuid: None,
        identity_id: None,
        title: title.into(),
        authors: Some("Ada Author".into()),
        asin: None,
        isbn: Some(isbn.into()),
        notes: None,
        status: RequestStatus::Open,
        resolved_edition_id: None,
        cover_url: None,
    }
}

/// Pending ranking passes of the shared queue.
async fn pending_passes(library: &LibraryStore) -> usize {
    library
        .list_jobs(100)
        .await
        .expect("jobs")
        .into_iter()
        .filter(|j| j.kind == JobKind::DiscoverRequestQueue && j.state == JobState::Pending)
        .count()
}

/// The job stores a ranking the route then only reads; a wish made after
/// the pass still shows, and makes the route queue the next pass.
#[tokio::test]
async fn the_route_reads_the_stored_ranking() {
    let files = tempfile::tempdir().expect("tempdir");
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    let first = library
        .create_title_request(&wish("First", "9780000000001"))
        .await
        .expect("wish");

    // Nothing ranked yet: the read still answers, and queues a pass.
    let axum::Json(rows) =
        crate::api::list_request_queue(State(state.clone()), axum::http::HeaderMap::new())
            .await
            .expect("read");
    assert_eq!(rows.len(), 1);
    assert_eq!(pending_passes(&library).await, 1);
    // Another read folds into the waiting pass.
    let _ = crate::api::list_request_queue(State(state.clone()), axum::http::HeaderMap::new())
        .await
        .expect("read");
    assert_eq!(pending_passes(&library).await, 1);

    let summary = run_discover_request_queue(&state, None)
        .await
        .expect("pass");
    assert_eq!(summary, "entries=1 owned=0");
    let stored = library.list_request_queue_ranks().await.expect("ranks");
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].rank.entry_key,
        bookclerk_library::queue_entry_key(&first.work_id, first.recording.as_ref())
    );
    let queue = bookclerk_discover::read_request_queue(&library)
        .await
        .expect("read");
    assert!(!queue.stale, "every entry is ranked");
    assert_eq!(queue.entries[0].reasons, vec!["on the wishlist"]);

    // A new wish shows before the next pass and marks the ranking stale.
    library
        .create_title_request(&wish("Second", "9780000000002"))
        .await
        .expect("wish");
    let queue = bookclerk_discover::read_request_queue(&library)
        .await
        .expect("read");
    assert!(queue.stale);
    assert_eq!(queue.entries.len(), 2);
}
