//! Store personal-state sync storage under every database profile.

use super::*;
use crate::models::UserRole;
use crate::test_support::{sqlite, Profile, ProfileStore};

/// A library where Riley's identity is linked to the Audible account
/// `riley-acct`, which holds `asin` (ten hours long); answers the kit,
/// Riley's user id and the title's work.
async fn library(profile: Profile, asin: &str) -> (ProfileStore, i64, String) {
    let kit = sqlite::memory(profile).await;
    let store = kit.store();
    let user = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    store
        .upsert_account("audible", "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user, Some("Riley"))
        .await
        .unwrap()
        .id;
    store
        .link_account(identity, "audible", "riley-acct", "audible")
        .await
        .unwrap();
    let mut book = crate::NewBook::minimal(asin, "riley-acct", "us", format!("Title {asin}"));
    book.length_minutes = Some(600);
    let record = store.upsert_book(&book).await.unwrap();
    let work = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    (kit, user, work)
}

#[tokio::test]
async fn the_sync_target_follows_the_switch_and_the_linked_patron_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, _) = library(profile, "B0SYNC0001").await;
        let store = kit.store();
        assert_eq!(
            store
                .personal_sync_target("audible", "riley-acct")
                .await
                .unwrap_or_else(|err| panic!("{name}: {err}")),
            PersonalSyncTarget::Ready {
                user_id: user,
                sync_token: None
            },
            "{name}"
        );
        store
            .finish_personal_sync(
                "audible",
                "riley-acct",
                &PersonalSyncRun {
                    sync_token: Some("tok-1".into()),
                    pulled: true,
                    pushed: false,
                    error: Some("é".repeat(600)),
                },
            )
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let status = store
            .personal_sync_status("audible", "riley-acct")
            .await
            .unwrap();
        assert!(status.enabled && status.pulled_at.is_some(), "{name}");
        assert!(status.pushed_at.is_none(), "{name}");
        assert!(
            status
                .last_error
                .as_deref()
                .is_some_and(|e| e.len() <= 1024),
            "{name}: the error is cut on a character boundary"
        );
        assert_eq!(
            store
                .personal_sync_target("audible", "riley-acct")
                .await
                .unwrap(),
            PersonalSyncTarget::Ready {
                user_id: user,
                sync_token: Some("tok-1".into())
            },
            "{name}"
        );
        assert!(store
            .set_personal_sync_enabled("audible", "riley-acct", false)
            .await
            .unwrap());
        assert_eq!(
            store
                .personal_sync_target("audible", "riley-acct")
                .await
                .unwrap(),
            PersonalSyncTarget::Disabled,
            "{name}"
        );
        assert!(
            !store
                .set_personal_sync_enabled("audible", "nobody", true)
                .await
                .unwrap(),
            "{name}: an unknown account has no switch"
        );
        store
            .upsert_account("audible", "unlinked", "us", None, true, "audible")
            .await
            .unwrap();
        assert_eq!(
            store
                .personal_sync_target("audible", "unlinked")
                .await
                .unwrap(),
            PersonalSyncTarget::NoPatron,
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

#[tokio::test]
async fn pulls_land_in_the_patrons_state_and_baselines_read_back_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0002").await;
        let store = kit.store();
        let titles = store
            .personal_sync_titles("audible", "riley-acct", user, None)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let [title] = titles.as_slice() else {
            panic!("{name}: one held title, got {titles:?}");
        };
        assert_eq!(title.product_id, "B0SYNC0002", "{name}");
        assert_eq!(title.work_id, work, "{name}");
        assert_eq!(title.local.runtime_ms, Some(36_000_000), "{name}");
        assert!(title.baseline.is_none(), "{name}");

        let review = Review {
            title: Some("Good".into()),
            text: "Really good.".into(),
        };
        let pull = PersonalPull {
            position: Some(600_000),
            finished: Some(true),
            ratings: Some(Some(Ratings {
                overall: Some(4),
                performance: None,
                story: Some(5),
            })),
            review: Some(Some(review.clone())),
        };
        store
            .apply_personal_pull(user, title, &pull)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let baseline = PersonalBaseline {
            position: Some(super::super::personal_merge::Agreed {
                value: Some(600_000),
            }),
            ..PersonalBaseline::default()
        };
        store
            .record_personal_baselines(
                "audible",
                "riley-acct",
                &[(title.product_id.clone(), baseline.clone())],
            )
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));

        let again = store
            .personal_sync_titles("audible", "riley-acct", user, Some(&work))
            .await
            .unwrap();
        let [title] = again.as_slice() else {
            panic!("{name}: one title of the work");
        };
        assert_eq!(title.local.position.value, Some(600_000), "{name}");
        assert_eq!(title.local.finished.value, Some(true), "{name}");
        assert_eq!(
            title.local.ratings.value,
            Some(Ratings {
                overall: Some(4),
                performance: None,
                story: Some(5),
            }),
            "{name}"
        );
        assert_eq!(title.local.review.value, Some(review), "{name}");
        assert!(
            !title.local.post_review,
            "{name}: a pulled review is not posted"
        );
        assert_eq!(title.baseline.as_ref(), Some(&baseline), "{name}");
        assert!(
            store
                .personal_sync_titles("audible", "riley-acct", user, Some("no-such-work"))
                .await
                .unwrap()
                .is_empty(),
            "{name}"
        );
        assert_eq!(
            store.personal_sync_accounts_for(user, &work).await.unwrap(),
            vec![("audible".to_owned(), "riley-acct".to_owned())],
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}

#[tokio::test]
async fn a_review_keeps_the_posting_choice_and_blank_text_removes_it_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (kit, user, work) = library(profile, "B0SYNC0003").await;
        let store = kit.store();
        let mine = Review {
            title: Some("  Headline  ".into()),
            text: format!("  {}  ", "x".repeat(MAX_USER_REVIEW_BYTES + 10)),
        };
        store
            .write_user_review(user, &work, Some(&mine), Some(true))
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let saved = store.user_review(user, &work).await.unwrap().unwrap();
        assert_eq!(saved.review.title.as_deref(), Some("Headline"), "{name}");
        assert_eq!(saved.review.text.len(), MAX_USER_REVIEW_BYTES, "{name}");
        assert!(saved.post_to_store, "{name}");

        let edited = Review {
            title: None,
            text: "Shorter.".into(),
        };
        store
            .write_user_review(user, &work, Some(&edited), None)
            .await
            .unwrap();
        let saved = store.user_review(user, &work).await.unwrap().unwrap();
        assert_eq!(saved.review, edited, "{name}");
        assert!(saved.post_to_store, "{name}: None keeps the choice");

        let blank = Review {
            title: Some("t".into()),
            text: "   ".into(),
        };
        store
            .write_user_review(user, &work, Some(&blank), None)
            .await
            .unwrap();
        assert!(
            store.user_review(user, &work).await.unwrap().is_none(),
            "{name}"
        );
        assert_eq!(kit.refused_begins(), 0, "{name}");
    }
}
