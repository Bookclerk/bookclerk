//! Download requests: the body parse and the plan, under every database
//! profile.

use super::*;
use crate::models::{AcquireStatus, UserRole};
use crate::window_books::tests::hold;
use crate::FileRole;

/// The body parse keeps a trimmed work id and refuses everything else.
#[test]
fn the_body_names_one_work() {
    assert_eq!(
        parse_download_request(br#"{"work_id":"  w-1  "}"#).unwrap(),
        DownloadRequestAsk {
            work_id: "w-1".into()
        }
    );
    for body in [
        &br#"{"work_id":"w-1","node_id":"n"}"#[..],
        br#"{"work_id":""}"#,
        br#"{"work_id":"a b"}"#,
        br#"["w-1"]"#,
        br#"{}"#,
        br#"{"work_id":"w-1","work_id":"w-2"}"#,
    ] {
        assert!(
            matches!(parse_download_request(body), Err(LibraryError::Invalid(_))),
            "{}",
            String::from_utf8_lossy(body)
        );
    }
}

/// A work held on an account with no copy is planned through its
/// holding; one with a copy is a conflict, and one the library does not
/// hold (or does not know) is not found, under every profile.
#[tokio::test]
async fn a_held_work_without_a_copy_is_planned() {
    for profile in crate::test_support::Profile::ALL {
        let name = profile.name();
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        let riley = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        let asins: Vec<String> = ["B0WANTED01", "B0HAVEIT01"].map(String::from).to_vec();
        let works = hold(&store, riley, "riley-acct", &asins).await;

        let plan = plan_download_request(&store, &works[0]).await.unwrap();
        let book = store
            .held_title("B0WANTED01", "riley-acct")
            .await
            .unwrap()
            .unwrap();
        let held = store
            .held_titles_of_edition(&plan.edition_id)
            .await
            .unwrap();
        assert_eq!(held.len(), 1, "{name}");
        assert_eq!(plan.title, held[0].holding_id, "{name}");
        assert_eq!(held[0].product_id, book.product_id, "{name}");

        store
            .set_acquire_status(
                "B0HAVEIT01",
                "riley-acct",
                AcquireStatus::Acquired,
                Some("A/Have/Have.m4b"),
                None,
            )
            .await
            .unwrap();
        let have = store
            .held_title("B0HAVEIT01", "riley-acct")
            .await
            .unwrap()
            .unwrap();
        let owner = store
            .file_owner_of_holding(&have.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert!(store
            .record_edition_file("local", "A/Have/Have.m4b", &owner, FileRole::Audio)
            .await
            .unwrap());
        assert!(
            matches!(
                plan_download_request(&store, &works[1]).await,
                Err(LibraryError::Conflict(_))
            ),
            "{name}"
        );
        assert!(
            matches!(
                plan_download_request(&store, "no-such-work").await,
                Err(LibraryError::NotFound(_))
            ),
            "{name}"
        );
    }
}

/// A store under `profile` holding the test account `acct-1`, for the
/// ended-holding test (moved with it from the library's page index tests).
async fn ended_holding_store(profile: crate::test_support::Profile) -> LibraryStore {
    let store = crate::test_support::sqlite::memory(profile)
        .await
        .into_store();
    for account in ["acct-1", "acct-2"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
    }
    store
}

/// The page index row of `work`, when it has one, walking every page.
async fn library_row_of(
    store: &LibraryStore,
    work: &str,
) -> Option<bookclerk_library::LibraryWorkRow> {
    let mut query = bookclerk_library::WorkPageQuery {
        limit: 50,
        ..bookclerk_library::WorkPageQuery::default()
    };
    loop {
        let page = store.library_works_page(&query).await.unwrap();
        if let Some(row) = page.works.into_iter().find(|row| row.work_id == work) {
            return Some(row);
        }
        match page.next {
            Some(next) => query.after = Some(next),
            None => return None,
        }
    }
}

/// A title the store keeps in the account's library after its access
/// ended (a membership title that left the catalog) stays held, with
/// nothing to acquire, until another account can still download it.
#[tokio::test]
async fn an_ended_holding_stays_in_the_library_with_nothing_to_acquire() {
    use crate::{acquire_titles_of_editions, ScanRequester};
    use bookclerk_library::store::{NewBook, ScannedTitle};
    use bookclerk_resolve::{Entitlement, HoldingAccess};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    for profile in crate::test_support::Profile::ALL {
        let store = ended_holding_store(profile).await;
        let title = |account: &str, access: HoldingAccess| ScannedTitle {
            entitlement: Entitlement::Plus,
            access,
            ..ScannedTitle::from(NewBook::minimal("B0PLUS01", account, "us", "Red Rising"))
        };
        store
            .upsert_scanned_titles(&[title("acct-1", HoldingAccess::Available)])
            .await
            .unwrap();
        let edition = store
            .acquire_title("audible", "acct-1", "us", "B0PLUS01")
            .await
            .unwrap()
            .expect("held")
            .edition_id;
        let work = store
            .work_of_edition(&edition)
            .await
            .unwrap()
            .expect("work");
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(
            library_row_of(&store, &work)
                .await
                .unwrap()
                .acquirable_editions,
            1
        );

        // The store ends the account's access: still held, nothing to get,
        // and announced so the library index refreshes the work's row.
        store
            .upsert_scanned_titles(&[title("acct-1", HoldingAccess::Ended)])
            .await
            .unwrap();
        let announced = bookclerk_library::entities::domain_events::Entity::find()
            .filter(
                bookclerk_library::entities::domain_events::Column::EventType
                    .eq(bookclerk_library::HOLDING_ACCESS_ENDED),
            )
            .all(store.db())
            .await
            .unwrap();
        assert_eq!(announced.len(), 1, "{profile:?}");
        let payload: serde_json::Value = serde_json::from_str(&announced[0].payload).unwrap();
        assert_eq!(payload["holder"], "account:acct-1", "{profile:?}");
        assert!(payload["productId"].is_string(), "{profile:?}: {payload}");
        assert!(payload["editionId"].is_string(), "{profile:?}: {payload}");
        assert_eq!(announced[0].account_id, "acct-1", "{profile:?}");
        let plan = crate::plan_download_request(&store, &work).await;
        assert!(
            matches!(plan, Err(bookclerk_library::LibraryError::NotFound(_))),
            "{profile:?}: {plan:?}"
        );
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        let row = library_row_of(&store, &work)
            .await
            .expect("still in the library");
        assert_eq!(row.acquirable_editions, 0, "{profile:?}");
        assert_eq!(row.holding_count, 1, "{profile:?}");
        let detail = store.library_work_detail(&work).await.unwrap().unwrap();
        let holding = &detail.editions[0].listings[0].holdings[0];
        assert_eq!(holding.entitlement, Entitlement::Plus);
        assert_eq!(holding.access, HoldingAccess::Ended);
        let titles = store.held_titles_of_edition(&edition).await.unwrap();
        assert!(titles.iter().all(|t| !t.downloadable()));
        let refused = acquire_titles_of_editions(
            &store,
            ScanRequester::Operator,
            None,
            None,
            std::slice::from_ref(&edition),
            crate::TitleUse::Download,
        )
        .await;
        assert!(
            matches!(refused, Err(bookclerk_library::LibraryError::Invalid(_))),
            "{profile:?}: {refused:?}"
        );
        // Asked together with an edition that can still be downloaded, the
        // ended one is left out instead of refusing the whole request.
        store
            .upsert_scanned_titles(&[ScannedTitle::from(NewBook::minimal(
                "B0OPEN01",
                "acct-1",
                "us",
                "Golden Son",
            ))])
            .await
            .unwrap();
        let open_title = store
            .acquire_title("audible", "acct-1", "us", "B0OPEN01")
            .await
            .unwrap()
            .expect("held");
        let mixed = acquire_titles_of_editions(
            &store,
            ScanRequester::Operator,
            None,
            None,
            &[edition.clone(), open_title.edition_id.clone()],
            crate::TitleUse::Download,
        )
        .await
        .unwrap();
        assert_eq!(
            mixed,
            std::slice::from_ref(&open_title.holding_id),
            "{profile:?}"
        );
        // A write that is not a scan (an imported copy) keeps the access
        // the scan recorded.
        store
            .upsert_book(&NewBook::minimal("B0PLUS01", "acct-1", "us", "Red Rising"))
            .await
            .unwrap();
        let titles = store.held_titles_of_edition(&edition).await.unwrap();
        assert!(titles.iter().all(|t| !t.downloadable()), "{profile:?}");
        // Nor does it turn the membership title into a purchase.
        let detail = store.library_work_detail(&work).await.unwrap().unwrap();
        assert_eq!(
            detail.editions[0].listings[0].holdings[0].entitlement,
            Entitlement::Plus,
            "{profile:?}"
        );
        // A convert of a stored copy needs no store access.
        let stored = acquire_titles_of_editions(
            &store,
            ScanRequester::Operator,
            None,
            None,
            std::slice::from_ref(&edition),
            crate::TitleUse::StoredCopy,
        )
        .await
        .unwrap();
        assert_eq!(stored, [titles[0].holding_id.clone()], "{profile:?}");

        // Another account that can still download it is the one acquired.
        store
            .upsert_scanned_titles(&[title("acct-2", HoldingAccess::Available)])
            .await
            .unwrap();
        store
            .refresh_library_works(std::slice::from_ref(&work))
            .await
            .unwrap();
        assert_eq!(
            library_row_of(&store, &work)
                .await
                .unwrap()
                .acquirable_editions,
            1
        );
        let chosen = acquire_titles_of_editions(
            &store,
            ScanRequester::Operator,
            None,
            None,
            std::slice::from_ref(&edition),
            crate::TitleUse::Download,
        )
        .await
        .unwrap();
        let open = store
            .held_titles_of_edition(&edition)
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.account_id == "acct-2")
            .expect("acct-2 holds it");
        assert!(open.downloadable());
        assert_eq!(chosen, [open.holding_id], "{profile:?}");
    }
}
