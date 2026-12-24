use std::collections::BTreeSet;

use bookclerk_storefront::AccountMatch;

use super::*;
use crate::models::{EnqueueJobSpec, JobKind, JobPayload, JobResourceClass, JobState};
use crate::store::{LibraryStore, NewBook};

/// Queues one acquire of `title`; `paced` as the library starts them itself.
async fn queue(store: &LibraryStore, title: &str, paced: bool) -> String {
    queue_for(store, title, None, paced).await
}

/// [`queue`], limited to `account` when that is given.
async fn queue_for(
    store: &LibraryStore,
    title: &str,
    account: Option<&str>,
    paced: bool,
) -> String {
    let queued = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Acquire,
            payload: JobPayload {
                title: Some(title.to_string()),
                account: account.map(str::to_string),
                paced,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 1,
            max_pending: 100,
            run_after: None,
        })
        .await
        .unwrap();
    // Creation times order the list, so no two jobs share one.
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    match queued {
        crate::models::EnqueueOutcome::Created { id } => id,
        other => panic!("not queued: {other:?}"),
    }
}

/// Claims the next job and fails it for good.
async fn fail_next(store: &LibraryStore) -> String {
    let job = store
        .claim_next_job(JobResourceClass::Network, "test", 60)
        .await
        .unwrap()
        .expect("a job to fail");
    let fence = job.fence().unwrap();
    assert!(store
        .fail_job_without_retry(&fence, "store", "the store stopped answering")
        .await
        .unwrap());
    job.id
}

/// A store with one account, under `profile`.
async fn library(profile: crate::test_support::Profile) -> LibraryStore {
    let kit = crate::test_support::sqlite::memory(profile).await;
    let store = kit.store().clone();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    store
}

#[tokio::test]
async fn job_titles_name_their_book_by_any_id_under_every_profile() {
    for profile in crate::test_support::Profile::ALL {
        let store = library(profile).await;
        let name = profile.name();
        let hound = store
            .upsert_book(&NewBook::minimal("B0HOUND001", "acct", "us", "The Hound"))
            .await
            .unwrap();
        let mut printed = NewBook::minimal("9780000000017", "acct", "us", "Printed");
        printed.isbn = Some("9780000000017".into());
        store.upsert_book(&printed).await.unwrap();
        let edition = store
            .acquire_titles_named(None, "B0HOUND001")
            .await
            .unwrap()[0]
            .edition_id
            .clone();

        let ids: BTreeSet<String> = [
            "b0hound001",
            " B0HOUND001 ",
            hound.holding_id.as_str(),
            edition.as_str(),
            "9780000000017",
            "B0NOTHERE",
            "  ",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let books = store.books_of_job_titles(&ids).await.unwrap();
        for id in ["b0hound001", " B0HOUND001 ", &hound.holding_id, &edition] {
            assert_eq!(books[id].title, "The Hound", "{name}: {id}");
        }
        assert_eq!(books["9780000000017"].title, "Printed", "{name}");
        assert_eq!(books.len(), 5, "{name}");
        assert!(store
            .books_of_job_titles(&BTreeSet::new())
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn an_id_two_books_share_names_neither() {
    let store = library(crate::test_support::Profile::ALL[0]).await;
    store
        .upsert_account("libro", "other", "us", None, true, "libro")
        .await
        .unwrap();
    store
        .upsert_book(&NewBook::minimal("SAME01", "acct", "us", "One book"))
        .await
        .unwrap();
    let mut other = NewBook::minimal("SAME01", "other", "us", "Quite another");
    other.source = "libro".into();
    other.plugin_key = "libro".into();
    // Only the stores' own product ids match; one ASIN would be one book.
    other.asin = None;
    store.upsert_book(&other).await.unwrap();
    let books = store
        .books_of_job_titles(&BTreeSet::from(["SAME01".to_string()]))
        .await
        .unwrap();
    assert!(books.is_empty(), "{books:?}");
}

#[tokio::test]
async fn the_list_keeps_waiting_jobs_and_failures_nobody_repeated() {
    for profile in crate::test_support::Profile::ALL {
        let store = library(profile).await;
        let name = profile.name();
        store
            .upsert_book(&NewBook::minimal("B0HOUND001", "acct", "us", "The Hound"))
            .await
            .unwrap();
        // The library's own download failed, then someone asked by hand.
        let paced = queue(&store, "B0PACED001", true).await;
        assert_eq!(fail_next(&store).await, paced, "{name}");
        let failed = queue(&store, "B0HOUND001", false).await;
        assert_eq!(fail_next(&store).await, failed, "{name}");
        let by_hand = queue(&store, "B0PACED001", false).await;
        let waiting = queue(&store, "B0WAITING1", false).await;

        let all = store.activity_jobs(100).await.unwrap();
        let row = |id: &str| all.iter().find(|row| row.job.id == id).unwrap();
        let ids: Vec<&str> = all.iter().map(|row| row.job.id.as_str()).collect();
        assert_eq!(ids, [&waiting, &by_hand, &failed, &paced], "{name}");
        assert!(row(&paced).superseded, "{name}");
        assert!(!row(&failed).superseded, "{name}");
        assert!(!row(&by_hand).superseded, "{name}");
        assert_eq!(row(&failed).job.state, JobState::Failed);
        assert_eq!(row(&failed).book.as_ref().unwrap().title, "The Hound");
        assert_eq!(row(&waiting).book, None, "{name}");

        // With room for one, the waiting job and the open failure stay.
        let few = store.activity_jobs(1).await.unwrap();
        let ids: Vec<&str> = few.iter().map(|row| row.job.id.as_str()).collect();
        assert_eq!(ids, [&waiting, &by_hand, &failed], "{name}");
    }
}

/// Queues a scan of `account` as the plan (`ExactId`) or a person
/// (`IdOrLabel`) names it.
async fn queue_scan(store: &LibraryStore, account: &str, account_match: AccountMatch) -> String {
    let queued = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::Scan,
            payload: JobPayload {
                account: Some(account.to_string()),
                account_match,
                ..Default::default()
            },
            priority: 0,
            max_attempts: 1,
            max_pending: 100,
            run_after: None,
        })
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    match queued {
        crate::models::EnqueueOutcome::Created { id } => id,
        other => panic!("not queued: {other:?}"),
    }
}

/// Ids of the failures still open.
async fn open(store: &LibraryStore) -> Vec<String> {
    let rows = store.open_failures().await.unwrap();
    rows.into_iter().map(|row| row.job.id).collect()
}

#[tokio::test]
async fn asking_for_a_failed_scan_by_name_makes_up_for_the_planned_one() {
    for profile in crate::test_support::Profile::ALL {
        let store = library(profile).await;
        let name = profile.name();
        assert!(open(&store).await.is_empty(), "{name}");
        let planned = queue_scan(&store, "acct", AccountMatch::ExactId).await;
        assert_eq!(fail_next(&store).await, planned, "{name}");
        assert_eq!(open(&store).await, [planned.as_str()], "{name}");
        // Another account's scan says nothing about this one.
        queue_scan(&store, "other", AccountMatch::IdOrLabel).await;
        assert_eq!(open(&store).await, [planned.as_str()], "{name}");
        queue_scan(&store, "acct", AccountMatch::IdOrLabel).await;
        assert!(open(&store).await.is_empty(), "{name}");
    }
}

#[tokio::test]
async fn a_book_downloaded_under_another_id_needs_nobody() {
    for profile in crate::test_support::Profile::ALL {
        let store = library(profile).await;
        let name = profile.name();
        let hound = store
            .upsert_book(&NewBook::minimal("B0HOUND001", "acct", "us", "The Hound"))
            .await
            .unwrap();
        let by_asin = queue(&store, "B0HOUND001", false).await;
        assert_eq!(fail_next(&store).await, by_asin, "{name}");
        assert_eq!(open(&store).await, [by_asin.as_str()], "{name}");

        // Asked for again by the copy's own id: only the newer one is open.
        let by_copy = queue(&store, &hound.holding_id, false).await;
        assert!(open(&store).await.is_empty(), "{name}");
        assert_eq!(fail_next(&store).await, by_copy, "{name}");
        assert_eq!(open(&store).await, [by_copy.as_str()], "{name}");

        // Any later download of it, such as one of every waiting book.
        store
            .set_acquire_status(
                &hound.holding_id,
                "acct",
                crate::models::AcquireStatus::Acquired,
                Some("The Hound.m4b"),
                None,
            )
            .await
            .unwrap();
        assert!(open(&store).await.is_empty(), "{name}");
    }
}

#[tokio::test]
async fn work_that_keeps_failing_does_not_push_another_failure_off() {
    let store = library(crate::test_support::Profile::ALL[0]).await;
    let book = queue(&store, "B0HOUND001", false).await;
    assert_eq!(fail_next(&store).await, book);
    let mut last = String::new();
    for _ in 0..210 {
        last = queue_scan(&store, "acct", AccountMatch::ExactId).await;
        assert_eq!(fail_next(&store).await, last);
    }
    assert_eq!(open(&store).await, [last.clone(), book.clone()]);
    let listed = store.activity_jobs(100).await.unwrap();
    assert!(listed.iter().any(|row| row.job.id == book));
}

#[tokio::test]
async fn work_made_up_for_does_not_push_an_open_failure_off() {
    let store = library(crate::test_support::Profile::ALL[0]).await;
    let book = queue(&store, "B0HOUND001", false).await;
    assert_eq!(fail_next(&store).await, book);
    // More kinds of failed work than one read holds, each done since.
    for n in 0..205 {
        let account = format!("acct-{n}");
        let failed = queue_scan(&store, &account, AccountMatch::ExactId).await;
        assert_eq!(fail_next(&store).await, failed);
        let again = queue_scan(&store, &account, AccountMatch::ExactId).await;
        let job = store
            .claim_next_job(JobResourceClass::Network, "test", 60)
            .await
            .unwrap()
            .expect("the scan asked for again");
        assert_eq!(job.id, again);
        assert!(store
            .complete_job(&job.fence().unwrap(), None)
            .await
            .unwrap());
    }
    assert_eq!(open(&store).await, [book.as_str()]);
    let listed = store.activity_jobs(10).await.unwrap();
    assert!(listed.iter().any(|row| row.job.id == book));
}

#[tokio::test]
async fn a_planned_scan_makes_up_for_a_named_one_only_when_the_name_is_plain() {
    for profile in crate::test_support::Profile::ALL {
        let store = library(profile).await;
        let name = profile.name();
        let by_name = queue_scan(&store, "acct", AccountMatch::IdOrLabel).await;
        assert_eq!(fail_next(&store).await, by_name, "{name}");
        queue_scan(&store, "acct", AccountMatch::ExactId).await;
        assert!(open(&store).await.is_empty(), "{name}");

        // Once another account is labeled so, the name asked for both.
        store
            .upsert_account("libro", "other", "us", Some("Acct"), true, "libro")
            .await
            .unwrap();
        assert_eq!(open(&store).await, [by_name.as_str()], "{name}");
    }
}

#[tokio::test]
async fn a_planned_job_says_when_its_account_name_reaches_another() {
    let store = library(crate::test_support::Profile::ALL[0]).await;
    let planned = queue_scan(&store, "acct", AccountMatch::ExactId).await;
    assert_eq!(fail_next(&store).await, planned);
    assert!(!store.open_failures().await.unwrap()[0].account_unclear);
    store
        .upsert_account("libro", "other", "us", Some("Acct"), true, "libro")
        .await
        .unwrap();
    assert!(store.open_failures().await.unwrap()[0].account_unclear);
}

#[tokio::test]
async fn an_id_two_books_share_needs_both_downloaded() {
    let store = library(crate::test_support::Profile::ALL[0]).await;
    store
        .upsert_account("libro", "other", "us", None, true, "libro")
        .await
        .unwrap();
    let one = store
        .upsert_book(&NewBook::minimal("SAME01", "acct", "us", "One book"))
        .await
        .unwrap();
    let mut other = NewBook::minimal("SAME01", "other", "us", "Quite another");
    other.source = "libro".into();
    other.plugin_key = "libro".into();
    other.asin = None;
    let two = store.upsert_book(&other).await.unwrap();
    let failed = queue(&store, "SAME01", false).await;
    assert_eq!(fail_next(&store).await, failed);
    for (book, account, left) in [(&one, "acct", 1), (&two, "other", 0)] {
        store
            .set_acquire_status(
                &book.holding_id,
                account,
                crate::models::AcquireStatus::Acquired,
                Some("Book.m4b"),
                None,
            )
            .await
            .unwrap();
        assert_eq!(open(&store).await.len(), left, "{account}");
    }
}

#[tokio::test]
async fn a_download_for_another_account_makes_up_for_nothing() {
    for profile in crate::test_support::Profile::ALL {
        let store = library(profile).await;
        let name = profile.name();
        let hound = store
            .upsert_book(&NewBook::minimal("B0HOUND001", "acct", "us", "The Hound"))
            .await
            .unwrap();
        let failed = queue_for(&store, "B0HOUND001", Some("acct"), false).await;
        assert_eq!(fail_next(&store).await, failed, "{name}");
        // Asked by the copy's own id, so only the edition can match them.
        queue_for(&store, &hound.holding_id, Some("other"), false).await;
        assert_eq!(open(&store).await, [failed.as_str()], "{name}");
        queue_for(&store, &hound.holding_id, Some("acct"), false).await;
        assert!(open(&store).await.is_empty(), "{name}");
    }
}
