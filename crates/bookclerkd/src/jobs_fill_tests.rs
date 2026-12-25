//! Tests for fill jobs: queued over the web API, then run against stored
//! books and a destination that lacks them.

// Test code: a failed fixture write or read is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::missing_panics_doc)]

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::routing::post;
use axum::Router;
use bookclerk_acquire::{AcquireDestination, AcquireDestinations};
use bookclerk_config::{DestinationFilter, DestinationId, MultiDestinationMode};
use bookclerk_library::{
    AcquireStatus, CopyLabel, CopyState, FileOwner, FileRole, JobKind, JobRecord, JobState,
    LibraryStore, NewBook,
};
use http_body_util::BodyExt;
use sea_orm::ConnectionTrait as _;
use tower::ServiceExt;

use super::*;

/// The destination that holds the books, and the one that lacks them.
const BOTH: &[&str] = &["local", "second"];

/// The destinations `ids`, each a folder of its name under `root`; the
/// first is the primary. Their settings would send an ordinary acquire to
/// the store.
fn folders(root: &Path, ids: &[&str]) -> AcquireDestinations {
    AcquireDestinations {
        items: ids
            .iter()
            .map(|id| AcquireDestination {
                id: DestinationId::new(*id).unwrap(),
                backend: Box::new(bookclerk_storage::LocalFsBackend::new(root.join(id)).unwrap()),
                options: bookclerk_source::DownloadOptions {
                    download_clips_bookmarks: true,
                    overwrite_existing: true,
                    ..bookclerk_source::DownloadOptions::default()
                },
                filter: DestinationFilter::default(),
            })
            .collect(),
        primary: DestinationId::new(ids[0]).unwrap(),
        multi_destination: MultiDestinationMode::RefetchAll,
        store: bookclerk_acquire::StoreAccess::Open,
    }
}

/// [`fill_destinations`] with the destinations `ids` ([`folders`]).
async fn fill(
    state: &AppState,
    root: &Path,
    ids: &[&str],
    title: Option<&str>,
    account: Option<&str>,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let deployed = || -> BoxFuture<'_, anyhow::Result<AcquireDestinations>> {
        Box::pin(async { Ok(folders(root, ids)) })
    };
    let scope = FillScope {
        title,
        account,
        plugin_instance_id: None,
    };
    fill_destinations(state, &deployed, &scope, ctx).await
}

/// `title`'s acquire state and storage key as recorded now.
async fn recorded(store: &LibraryStore, title: &AcquireTitle) -> (AcquireStatus, Option<String>) {
    let now = store
        .title_of_holding(&title.holding_id)
        .await
        .unwrap()
        .unwrap();
    (now.status, now.storage_key)
}

/// Adds the book `asin`, held by `user-1`, as downloaded with `state`.
async fn book(store: &LibraryStore, asin: &str, status: AcquireStatus) -> AcquireTitle {
    store
        .upsert_account("audible", "user-1", "us", None, true, "audible")
        .await
        .unwrap();
    store
        .upsert_book(&NewBook::minimal(asin, "user-1", "us", asin))
        .await
        .unwrap();
    let key = format!("{asin}/{asin}.m4b");
    let acquired = status == AcquireStatus::Acquired;
    store
        .set_acquire_status(asin, "user-1", status, acquired.then_some(&key), None)
        .await
        .unwrap();
    store
        .acquire_title("audible", "user-1", "us", asin)
        .await
        .unwrap()
        .expect("title")
}

/// Adds the book `asin` with a recorded copy in `root/local`, whose file is
/// there when `on_disk`.
async fn stored(store: &LibraryStore, root: &Path, asin: &str, on_disk: bool) -> AcquireTitle {
    let title = book(store, asin, AcquireStatus::Acquired).await;
    let key = format!("{asin}/{asin}.m4b");
    let owner = FileOwner::Edition(title.edition_id.clone());
    store
        .record_edition_file("local", &key, &owner, FileRole::Audio)
        .await
        .unwrap();
    store
        .set_copy_stored(&title.edition_id, "local", &CopyLabel::default(), &key)
        .await
        .unwrap();
    if on_disk {
        let path = root.join("local").join(&key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, asin.as_bytes()).unwrap();
    }
    title
}

/// Turns the account's holding of `title` into a branch's.
async fn give_to_branch(store: &LibraryStore, title: &AcquireTitle) {
    for sql in [
        "INSERT INTO nodes (node_id, library_id, created_at, incarnation, \
           heartbeat_at, software_version, schema_state, compatible) VALUES \
           ('branch-1', 'c1', '2026-01-01T00:00:00Z', 'i', \
            '2026-01-01T00:00:00Z', 'v', 's', 1)"
            .to_string(),
        format!(
            "UPDATE holdings SET holder = 'node:branch-1', holder_kind = 'node', \
               plugin_key = NULL, account_id = NULL, node_id = 'branch-1', \
               share_ref = 'audible:{}' WHERE id = '{}'",
            title.product_id, title.holding_id
        ),
    ] {
        store.db().execute_unprepared(&sql).await.unwrap();
    }
}

/// The state of `title`'s copy on `destination`, when it has one.
async fn copy_on(
    store: &LibraryStore,
    title: &AcquireTitle,
    destination: &str,
) -> Option<CopyState> {
    store
        .copies_of_editions(std::slice::from_ref(&title.edition_id))
        .await
        .unwrap()
        .into_iter()
        .find(|copy| copy.destination == destination)
        .map(|copy| copy.state)
}

/// Queues a fill and claims it.
async fn claimed_fill(store: &LibraryStore) -> JobRecord {
    store
        .enqueue_job(bookclerk_library::EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                copies_only: true,
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts: 3,
            max_pending: 100,
            run_after: None,
        })
        .await
        .unwrap();
    claim(store).await
}

/// Claims the next job.
async fn claim(store: &LibraryStore) -> JobRecord {
    store
        .claim_next_job(bookclerk_library::JobResourceClass::Network, "worker", 60)
        .await
        .unwrap()
        .expect("a job to claim")
}

/// What a worker hands the handler for `job`.
fn ctx_of(job: &JobRecord) -> JobExecCtx {
    JobExecCtx {
        fence: job.fence().unwrap(),
        cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        attempt_count: job.attempt_count,
        dedup_key: job.dedup_key.clone(),
        lease_expires_at: job.lease_expires_at,
        checkpoint: job.payload.checkpoint.clone(),
        invocation_sequence: 1,
        host: None,
        host_bindings: None,
    }
}

/// A fill gives a new destination the library's own books and the one a
/// branch shares, byte for byte, and leaves the book that waits for its
/// download alone. A second fill finds nothing to do.
#[tokio::test]
async fn a_new_destination_gets_every_stored_book() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    let shared = stored(&store, root, "B00BRANCH", true).await;
    give_to_branch(&store, &shared).await;
    let waiting = book(&store, "B00WAIT", AcquireStatus::NotAcquired).await;

    let done = fill(&state, root, BOTH, None, None, None).await.unwrap();
    assert_eq!(done, "filled=2 failed=0");
    for title in [&own, &shared] {
        let copy = store
            .copies_of_editions(std::slice::from_ref(&title.edition_id))
            .await
            .unwrap()
            .into_iter()
            .find(|copy| copy.destination == "second")
            .expect("a copy on the new destination");
        assert_eq!(copy.state, CopyState::Stored);
        let path = root.join("second").join(copy.storage_key.unwrap());
        assert_eq!(std::fs::read(path).unwrap(), title.product_id.as_bytes());
    }
    assert_eq!(
        recorded(&store, &waiting).await.0,
        AcquireStatus::NotAcquired
    );

    let again = fill(&state, root, BOTH, None, None, None).await.unwrap();
    assert_eq!(again, "filled=0 failed=0");
}

/// Naming an account leaves out what only a branch shares; its product id
/// names that one. A title with nothing stored fails for good.
#[tokio::test]
async fn a_fill_can_name_an_account_or_a_title() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    let shared = stored(&store, root, "B00BRANCH", true).await;
    give_to_branch(&store, &shared).await;
    book(&store, "B00WAIT", AcquireStatus::NotAcquired).await;

    let done = fill(&state, root, BOTH, None, Some("user-1"), None)
        .await
        .unwrap();
    assert_eq!(done, "filled=1 failed=0");
    assert_eq!(
        copy_on(&store, &own, "second").await,
        Some(CopyState::Stored)
    );
    assert_eq!(copy_on(&store, &shared, "second").await, None);

    let done = fill(&state, root, BOTH, Some("B00BRANCH"), None, None)
        .await
        .unwrap();
    assert_eq!(done, "filled=1 failed=0");
    let err = fill(&state, root, BOTH, Some("B00WAIT"), None, None)
        .await
        .unwrap_err();
    assert!(err.downcast_ref::<JobFailedForGood>().is_some(), "{err}");
    assert!(err.to_string().contains("names no stored book"), "{err}");
    // No destination is deployed in this daemon state.
    assert!(run_fill(&state, &FillScope::default(), None).await.is_err());
}

/// A book whose recorded file is gone fails without a download, and leaves
/// no pending copy whose background retry could ask the store. The books
/// after it are still filled.
#[tokio::test]
async fn a_book_that_cannot_be_copied_is_left_as_it_was() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let gone = stored(&store, root, "B00GONE", false).await;
    let own = stored(&store, root, "B00OWN", true).await;

    let err = fill(&state, root, BOTH, None, None, None)
        .await
        .unwrap_err();
    assert!(err.downcast_ref::<JobFailedForGood>().is_some(), "{err}");
    assert!(err.to_string().starts_with("filled=1 failed=1"), "{err}");
    assert_eq!(
        copy_on(&store, &own, "second").await,
        Some(CopyState::Stored)
    );
    assert_eq!(copy_on(&store, &gone, "second").await, None);
    // Still acquired: an acquire run would download it otherwise.
    assert_eq!(
        recorded(&store, &gone).await,
        (gone.status, gone.storage_key)
    );
    assert!(
        store
            .due_copy_editions(
                Utc::now() + chrono::Duration::days(30),
                &["local".into(), "second".into()],
                10,
            )
            .await
            .unwrap()
            .is_empty(),
        "nothing is left for the background retry"
    );
}

/// A fill interrupted part way goes on after the last title it dealt with,
/// keeps its counts, and gives its worker to a waiting job after a turn.
#[tokio::test]
async fn a_fill_goes_on_where_it_stopped() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let total = u64::from(FILL_TURN_TITLES) + 2;
    for n in 0..total {
        stored(&store, root, &format!("B00N{n:04}"), true).await;
    }
    let job = claimed_fill(&store).await;

    // Another job waits, so the fill parks itself after its turn.
    crate::jobs::enqueue_listen_sync(Arc::clone(&state), bookclerk_library::JobTrigger::Api)
        .await
        .unwrap();
    let parked = fill(&state, root, BOTH, None, None, Some(&ctx_of(&job)))
        .await
        .unwrap();
    assert!(parked.starts_with(JOB_SUSPENDED_DETAIL_PREFIX), "{parked}");
    let row = store.get_job(&job.id).await.unwrap().unwrap();
    assert_eq!(row.state, JobState::Pending);
    let mut ctx = ctx_of(&job);
    ctx.checkpoint.clone_from(&row.payload.checkpoint);
    let walk = FillWalk::resume(Some(&ctx));
    assert_eq!(walk.filled, u64::from(FILL_TURN_TITLES));
    let after = walk.place.after.clone().expect("a place in the walk");
    assert_eq!(
        store
            .stored_titles_page(None, Some(&after), 64)
            .await
            .unwrap()
            .titles
            .len(),
        2,
        "only the last two are left"
    );

    // The parked job is claimed again and finishes the rest.
    store
        .db()
        .execute_unprepared(&format!(
            "UPDATE jobs SET run_after = '2026-01-01T00:00:00+00:00' WHERE id = '{}'",
            job.id
        ))
        .await
        .unwrap();
    let resumed = loop {
        let next = claim(&store).await;
        if next.id == job.id {
            break next;
        }
    };
    let done = fill(&state, root, BOTH, None, None, Some(&ctx_of(&resumed)))
        .await
        .unwrap();
    assert_eq!(done, format!("filled={total} failed=0"));
}

/// While the destination that holds the books does not answer, none can be
/// copied; each stays downloaded, and the next fill copies it.
#[tokio::test]
async fn books_stay_acquired_while_their_destination_is_away() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    let was = recorded(&store, &own).await;
    assert_eq!(was.0, AcquireStatus::Acquired);

    let err = fill(&state, root, &["second"], None, None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().starts_with("filled=0 failed=1"), "{err}");
    assert_eq!(recorded(&store, &own).await, was);
    assert_eq!(copy_on(&store, &own, "second").await, None);

    let done = fill(&state, root, BOTH, None, None, None).await.unwrap();
    assert_eq!(done, "filled=1 failed=0");
}

/// A fill makes a copy that failed for good or waits for its retry. One
/// whose file went missing is made only when its title is named.
#[tokio::test]
async fn a_fill_makes_failed_copies_again() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let failed = stored(&store, root, "B00FAILED", true).await;
    let waits = stored(&store, root, "B00WAITS", true).await;
    let missing = stored(&store, root, "B00MISSING", true).await;
    let attempts = [
        (&failed, bookclerk_library::MAX_COPY_ATTEMPTS),
        (&waits, 1),
        (&missing, 1),
    ];
    for (title, times) in attempts {
        for _ in 0..times {
            store
                .set_copy_pending(
                    &title.edition_id,
                    "second",
                    &CopyLabel::default(),
                    "refused",
                    Utc::now(),
                )
                .await
                .unwrap();
        }
    }
    store
        .db()
        .execute_unprepared(&format!(
            "UPDATE edition_copies SET state = 'missing', next_attempt_at = NULL \
             WHERE destination = 'second' AND edition_id = '{}'",
            missing.edition_id
        ))
        .await
        .unwrap();
    assert_eq!(
        copy_on(&store, &failed, "second").await,
        Some(CopyState::Failed)
    );

    // The source is away: nothing is counted against the copies.
    fill(&state, root, &["second"], None, None, None)
        .await
        .unwrap_err();
    assert_eq!(
        copy_on(&store, &failed, "second").await,
        Some(CopyState::Failed)
    );
    assert_eq!(
        copy_on(&store, &waits, "second").await,
        Some(CopyState::Pending)
    );

    let done = fill(&state, root, BOTH, None, None, None).await.unwrap();
    assert_eq!(done, "filled=2 failed=0");
    assert_eq!(
        copy_on(&store, &missing, "second").await,
        Some(CopyState::Missing)
    );
    let done = fill(&state, root, BOTH, Some("B00MISSING"), None, None)
        .await
        .unwrap();
    assert_eq!(done, "filled=1 failed=0");
    for title in [&failed, &waits, &missing] {
        assert_eq!(
            copy_on(&store, title, "second").await,
            Some(CopyState::Stored)
        );
    }
}

/// A destination deployed while a fill runs gets the books the walk had
/// passed too.
#[tokio::test]
async fn a_destination_deployed_meanwhile_is_filled_too() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    let asked = AtomicUsize::new(0);
    let deployed = || -> BoxFuture<'_, anyhow::Result<AcquireDestinations>> {
        let ids: &[&str] = match asked.fetch_add(1, Ordering::SeqCst) {
            0 => BOTH,
            _ => &["local", "second", "third"],
        };
        Box::pin(async move { Ok(folders(root, ids)) })
    };
    let done = fill_destinations(&state, &deployed, &FillScope::default(), None)
        .await
        .unwrap();
    assert_eq!(done, "filled=2 failed=0");
    assert_eq!(
        copy_on(&store, &own, "third").await,
        Some(CopyState::Stored)
    );

    // So does a fill of named books.
    let named = stored(&store, root, "B00NAMED", true).await;
    asked.store(0, Ordering::SeqCst);
    let scope = FillScope {
        title: Some("B00NAMED"),
        ..FillScope::default()
    };
    let done = fill_destinations(&state, &deployed, &scope, None)
        .await
        .unwrap();
    assert_eq!(done, "filled=2 failed=0");
    assert_eq!(
        copy_on(&store, &named, "third").await,
        Some(CopyState::Stored)
    );
}

/// The safety-net copy of the store's own file cannot be made from the
/// stored M4B. A fill counts it as not made, keeps its row, and still
/// copies the M4B to the new destination.
#[tokio::test]
async fn a_copy_only_the_store_can_bring_blocks_no_other() {
    for times in [1, bookclerk_library::MAX_COPY_ATTEMPTS] {
        let files = tempfile::tempdir().unwrap();
        let (state, store) = crate::test_support::test_state(&files).await;
        let root = files.path();
        let own = stored(&store, root, "B00OWN", true).await;
        let original = bookclerk_config::OutputCopy::parse("original:original").unwrap();
        let original = CopyLabel::new(Some(original), None);
        for _ in 0..times {
            store
                .set_copy_pending(&own.edition_id, "local", &original, "refused", Utc::now())
                .await
                .unwrap();
        }
        let kept = || async {
            store
                .copies_of_editions(std::slice::from_ref(&own.edition_id))
                .await
                .unwrap()
                .into_iter()
                .find(|copy| copy.label == original)
                .map(|copy| (copy.state, copy.attempts))
        };
        let before = kept().await;
        assert!(before.is_some());
        let err = fill(&state, root, BOTH, None, None, None)
            .await
            .unwrap_err();
        assert!(err.to_string().starts_with("filled=1 failed=1"), "{err}");
        assert_eq!(
            copy_on(&store, &own, "second").await,
            Some(CopyState::Stored)
        );
        assert_eq!(kept().await, before);
    }
}

/// Makes one rule the filter of `destination`.
async fn set_rule(
    store: &LibraryStore,
    destination: &str,
    field: bookclerk_config::FilterField,
    value: &str,
    effect: bookclerk_config::FilterEffect,
) {
    let filter = DestinationFilter {
        rules: vec![bookclerk_config::FilterRule {
            field,
            value: value.into(),
            effect,
        }],
    };
    bookclerk_control_plane::set_destination_filter(
        store,
        &bookclerk_control_plane::ConfigActor::Operator {
            id: "operator:test".into(),
        },
        destination,
        filter,
    )
    .await
    .unwrap();
}

/// A destination whose filter takes none of the copies the library makes
/// lacks nothing, and neither does one whose failed copy is of a kind the
/// library no longer makes.
#[tokio::test]
async fn copies_the_library_does_not_make_are_passed_over() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    set_rule(
        &store,
        "phone",
        bookclerk_config::FilterField::Format,
        "mp3",
        bookclerk_config::FilterEffect::Include,
    )
    .await;
    let done = fill(&state, root, &["local", "phone"], None, None, None)
        .await
        .unwrap();
    assert_eq!(done, "filled=0 failed=0");

    // `second` once received an MP3 copy too, which failed for good.
    let dropped = bookclerk_config::OutputCopy::parse("mp3:96k").unwrap();
    for _ in 0..bookclerk_library::MAX_COPY_ATTEMPTS {
        store
            .set_copy_pending(
                &own.edition_id,
                "second",
                &CopyLabel::new(Some(dropped.clone()), None),
                "refused",
                Utc::now(),
            )
            .await
            .unwrap();
    }
    let done = fill(&state, root, BOTH, None, None, None).await.unwrap();
    assert_eq!(done, "filled=1 failed=0", "it lacks the main copy");
    let again = fill(&state, root, BOTH, None, None, None).await.unwrap();
    assert_eq!(again, "filled=0 failed=0");
}

/// A fill whose write fails leaves the copy's retry as it was. A file under
/// a name the library did not give it is not looked for.
#[tokio::test]
async fn a_failed_write_keeps_the_retry() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    let stray = root.join("third/elsewhere/B00OWN.m4b");
    std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
    std::fs::write(&stray, b"stray").unwrap();
    fill(&state, root, &["local", "third"], None, None, None)
        .await
        .unwrap();
    let key = store
        .copies_of_editions(std::slice::from_ref(&own.edition_id))
        .await
        .unwrap()
        .into_iter()
        .find(|copy| copy.destination == "third")
        .and_then(|copy| copy.storage_key)
        .expect("a copy on the third destination");
    assert_ne!(key, "elsewhere/B00OWN.m4b");

    store
        .set_copy_pending(
            &own.edition_id,
            "second",
            &CopyLabel::default(),
            "offline",
            Utc::now(),
        )
        .await
        .unwrap();
    // A file where the book's folder goes refuses the write.
    let folder = key.split('/').next().unwrap();
    std::fs::create_dir_all(root.join("second")).unwrap();
    std::fs::write(root.join("second").join(folder), b"in the way").unwrap();
    let err = fill(&state, root, BOTH, None, None, None)
        .await
        .unwrap_err();
    assert!(err.to_string().starts_with("filled=0 failed=1"), "{err}");
    assert_eq!(
        copy_on(&store, &own, "second").await,
        Some(CopyState::Pending),
        "the background retry still knows of the copy"
    );
}

/// Nodes with different destinations that take turns at one fill each go
/// on from their own place, so the walk always gets further.
#[test]
fn each_set_of_destinations_keeps_its_place() {
    let set = |id: &str| vec!["shared".to_owned(), id.to_owned()];
    let mut walk = FillWalk::default();
    for turn in 1..=3u64 {
        for node in ["a", "b"] {
            walk.go_on_with(set(node));
            let before = (turn > 1).then(|| format!("{node}{}", turn - 1));
            assert_eq!(walk.place.after, before);
            assert_eq!(walk.place.failed, turn - 1);
            walk.place.after = Some(format!("{node}{turn}"));
            walk.add(FillOutcome {
                filled: true,
                failed: true,
            });
        }
    }
    assert_eq!((walk.filled, walk.others.len()), (6, 1));
    // `b` ends the job: what `a` had begun is named, not taken as done.
    walk.place.failed = 0;
    let err = walk.clone().finish().unwrap_err().to_string();
    assert!(
        err.starts_with("filled=6 failed=0; not finished: a;"),
        "{err}"
    );
    for n in 0..2 * MAX_OTHER_PLACES {
        walk.go_on_with(set(&n.to_string()));
    }
    assert_eq!(walk.others.len(), MAX_OTHER_PLACES);
}

/// A book moved to another destination by its filters is copied there from
/// the one that no longer takes it, whether that refuses the book or the
/// format. The old copy stays recorded.
#[tokio::test]
async fn a_destination_that_no_longer_takes_a_book_is_still_a_source() {
    for refused in [
        (bookclerk_config::FilterField::Storefront, "audible"),
        (bookclerk_config::FilterField::Format, "m4b"),
    ] {
        let files = tempfile::tempdir().unwrap();
        let (state, store) = crate::test_support::test_state(&files).await;
        let root = files.path();
        let own = stored(&store, root, "B00OWN", true).await;
        let main = bookclerk_config::OutputCopy::parse("m4b:original").unwrap();
        let key = own.storage_key.clone().unwrap();
        // Recorded under its own name, as an acquire records it.
        store
            .set_copy_stored(
                &own.edition_id,
                "local",
                &CopyLabel::new(Some(main), None),
                &key,
            )
            .await
            .unwrap();
        set_rule(
            &store,
            "local",
            refused.0,
            refused.1,
            bookclerk_config::FilterEffect::Exclude,
        )
        .await;
        let done = fill(&state, root, BOTH, None, None, None).await.unwrap();
        assert_eq!(done, "filled=1 failed=0", "{refused:?}");
        for destination in BOTH {
            assert_eq!(
                copy_on(&store, &own, destination).await,
                Some(CopyState::Stored),
                "{destination} {refused:?}"
            );
        }
        assert!(root.join("local").join(&key).exists());
        assert_eq!(recorded(&store, &own).await.0, AcquireStatus::Acquired);
        // The backend's own bookkeeping is hidden.
        let mut there: Vec<_> = std::fs::read_dir(root.join("local"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with('.'))
            .collect();
        there.sort();
        assert_eq!(there, ["B00OWN"], "nothing is written to the source");
    }
}

/// A job pinned to an instance fills only its plugin's books, whether they
/// are named or not, although an account on another plugin has the same id.
#[tokio::test]
async fn a_pinned_fill_stays_on_its_plugin() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let root = files.path();
    let own = stored(&store, root, "B00OWN", true).await;
    let actor = bookclerk_control_plane::ConfigActor::Operator {
        id: "operator:test".into(),
    };
    let mut pins = Vec::new();
    for plugin in ["path:file:///tmp/other#other", "audible"] {
        let instance = bookclerk_control_plane::create_plugin_instance(&store, &actor, plugin, "")
            .await
            .unwrap();
        pins.push(instance.id.to_string());
    }
    let deployed = || -> BoxFuture<'_, anyhow::Result<AcquireDestinations>> {
        Box::pin(async { Ok(folders(root, BOTH)) })
    };
    let scope = |title, pin| FillScope {
        title,
        account: Some("user-1"),
        plugin_instance_id: Some(pin),
    };
    let done = fill_destinations(&state, &deployed, &scope(None, &pins[0]), None)
        .await
        .unwrap();
    assert_eq!(done, "filled=0 failed=0");
    fill_destinations(&state, &deployed, &scope(Some("B00OWN"), &pins[0]), None)
        .await
        .unwrap_err();
    assert_eq!(copy_on(&store, &own, "second").await, None);
    let gone = "00000000-0000-4000-8000-000000000000";
    fill_destinations(&state, &deployed, &scope(None, gone), None)
        .await
        .unwrap_err();

    let done = fill_destinations(&state, &deployed, &scope(None, &pins[1]), None)
        .await
        .unwrap();
    assert_eq!(done, "filled=1 failed=0");
}

/// A fill cancelled while another job holds the work lock copies nothing
/// once it gets it.
#[tokio::test]
async fn a_fill_cancelled_at_the_lock_copies_nothing() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let own = stored(&store, files.path(), "B00OWN", true).await;
    let job = claimed_fill(&store).await;
    let ctx = ctx_of(&job);
    let held = state.work_lock.lock().await;
    let run = fill(&state, files.path(), BOTH, Some("B00OWN"), None, Some(&ctx));
    tokio::pin!(run);
    // Time for the fill to come to the lock.
    let waited = tokio::time::timeout(std::time::Duration::from_secs(1), &mut run).await;
    assert!(waited.is_err(), "the fill waits for the lock");
    ctx.request_cancel();
    drop(held);
    let err = run.await.unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert_eq!(copy_on(&store, &own, "second").await, None);
}

/// A cancelled fill stops before its next title.
#[tokio::test]
async fn a_cancelled_fill_stops() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let own = stored(&store, files.path(), "B00OWN", true).await;
    let root = files.path();
    let job = claimed_fill(&store).await;
    let ctx = ctx_of(&job);
    ctx.request_cancel();
    let err = fill(&state, root, BOTH, None, None, Some(&ctx))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert_eq!(copy_on(&store, &own, "second").await, None);
}

/// Sends `body` to the fill route as the operator.
async fn post_fill(
    state: &Arc<AppState>,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let app = Router::new()
        .route("/api/library/fill", post(crate::api::trigger_fill))
        .layer(axum::Extension(
            bookclerk_control_plane::ScanRequester::Operator,
        ))
        .with_state(Arc::clone(state));
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/library/fill")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// The route queues one job for the whole library that no download stands
/// in for, folds a repeat into it, and refuses a list of blank ids.
#[tokio::test]
async fn the_fill_route_queues_a_job_of_its_own() {
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::test_support::test_state(&files).await;
    let (status, answer) = post_fill(&state, serde_json::json!({"titles": [" "]})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    crate::jobs::enqueue_acquire(
        Arc::clone(&state),
        bookclerk_control_plane::ScanRequester::Operator,
        AcquireAsk::default(),
        bookclerk_library::JobTrigger::Api,
    )
    .await
    .unwrap();

    let (status, answer) = post_fill(&state, serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let id = answer["job_id"].as_str().unwrap();
    let job = store.get_job(id).await.unwrap().unwrap();
    assert_eq!(job.kind, JobKind::Acquire);
    assert!(job.payload.copies_only && !job.payload.force);
    assert_eq!(job.payload.title, None);
    assert_eq!(store.list_jobs(10).await.unwrap().len(), 2);

    // `null` asks for the same as no body.
    let (status, again) = post_fill(&state, serde_json::Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["job_id"], id);
}
