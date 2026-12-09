//! A person's state carried between two libraries, under every database
//! profile.

use super::*;
use crate::models::UserRole;
use crate::test_support::{sqlite::memory, Profile};

/// A library where a new member holds the title `asin`; answers the store,
/// the member, the title's edition and its work.
async fn library(profile: Profile, asin: &str) -> (LibraryStore, i64, String, String) {
    let store = memory(profile).await.into_store();
    let user = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap()
        .id;
    store
        .upsert_account("audible", "riley-acct", "us", None, true, "audible")
        .await
        .unwrap();
    let book = crate::NewBook::minimal(asin, "riley-acct", "us", format!("Title {asin}"));
    let record = store.upsert_book(&book).await.unwrap();
    let work = store
        .work_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    let edition = store
        .edition_of_holding(&record.holding_id)
        .await
        .unwrap()
        .unwrap();
    (store, user, edition, work)
}

/// Milliseconds on the timeline.
fn ms(ms: u64) -> PlaybackMs {
    PlaybackMs::new(ms).expect("in range")
}

/// Turns `store`'s pending changes into records and reads everything
/// queued on `link`.
async fn outgoing(store: &LibraryStore, origin: &str, link: &str) -> PersonOutboxPage {
    store
        .materialize_person_changes(origin, 1_000_000)
        .await
        .unwrap();
    store.person_outbox_page(link, 0).await.unwrap()
}

#[tokio::test]
async fn progress_crosses_once_and_does_not_echo_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, b_work) = library(profile, "B0PERSON01").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON01").await;
        assert!(branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap());
        assert!(!branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap());
        assert!(lib.bind_person_link("node:n1", l_user).await.unwrap());

        branch
            .set_playback_progress(
                b_user,
                &b_edition,
                Some(&b_work),
                &PlaybackProgressEdit {
                    position: Some(ms(120_000)),
                    duration: None,
                    finished: Some(false),
                },
            )
            .await
            .unwrap();
        let page = outgoing(&branch, "lib-b", "library:lib-l").await;
        assert_eq!(page.records.len(), 1, "{name}: {page:?}");
        assert!(!page.more, "{name}");

        let receipt = lib
            .receive_person_records("node:n1", l_user, &page.records)
            .await
            .unwrap();
        assert_eq!(
            receipt,
            PersonReceipt {
                applied: 1,
                stale: 0
            },
            "{name}"
        );
        // The same batch again changes nothing.
        let again = lib
            .receive_person_records("node:n1", l_user, &page.records)
            .await
            .unwrap();
        assert_eq!(
            again,
            PersonReceipt {
                applied: 0,
                stale: 1
            },
            "{name}"
        );
        // An older version of the record is stale.
        let mut older = page.records.clone();
        older[0].hlc.ms -= 1;
        let stale = lib
            .receive_person_records("node:n1", l_user, &older)
            .await
            .unwrap();
        assert_eq!(
            stale,
            PersonReceipt {
                applied: 0,
                stale: 1
            },
            "{name}"
        );

        assert_eq!(
            lib.apply_pending_person_records(None).await.unwrap(),
            1,
            "{name}"
        );
        let progress = lib
            .playback_progress(l_user, &l_edition)
            .await
            .unwrap()
            .expect("progress applied");
        assert_eq!(progress.position.get(), 120_000, "{name}");

        // The write it caused reads back as the record it came from: nothing
        // new to send, and nothing goes back over the link it came on.
        let echo = outgoing(&lib, "lib-l", "node:n1").await;
        assert!(echo.records.is_empty(), "{name}: {echo:?}");

        // A later change on the library goes back to the branch.
        lib.set_playback_progress(
            l_user,
            &l_edition,
            None,
            &PlaybackProgressEdit {
                position: Some(ms(240_000)),
                duration: None,
                finished: None,
            },
        )
        .await
        .unwrap();
        let back = outgoing(&lib, "lib-l", "node:n1").await;
        assert_eq!(back.records.len(), 1, "{name}");
        assert!(back.records[0].hlc > page.records[0].hlc, "{name}");
        branch
            .receive_person_records("library:lib-l", b_user, &back.records)
            .await
            .unwrap();
        branch
            .apply_pending_person_records(Some(b_user))
            .await
            .unwrap();
        let moved = branch
            .playback_progress(b_user, &b_edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(moved.position.get(), 240_000, "{name}");
        // Acknowledged rows are dropped.
        let acked = lib.person_outbox_page("node:n1", back.next).await.unwrap();
        assert!(acked.records.is_empty(), "{name}");

        // Ending the link removes what only it put there.
        lib.forget_person_link("node:n1").await.unwrap();
        assert!(
            lib.person_link("node:n1").await.unwrap().is_none(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn bookmarks_follows_ratings_and_exclusions_cross_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, b_work) = library(profile, "B0PERSON02").await;
        let (lib, l_user, l_edition, l_work) = library(profile, "B0PERSON02").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();

        let mark = branch
            .add_bookmark(b_user, &b_edition, ms(5_000), "Chapter 3")
            .await
            .unwrap()
            .unwrap();
        branch
            .edit_user_title_state(
                b_user,
                &b_work,
                &UserStateEdit {
                    is_finished: Some(true),
                    rating_overall: FieldEdit::Set(4.5),
                    rating_performance: FieldEdit::Keep,
                    rating_story: FieldEdit::Keep,
                    tags: FieldEdit::Set("cozy reread".into()),
                },
            )
            .await
            .unwrap();
        let subject = DiscoverSubject::User(b_user);
        let work_id = TasteWorkId::parse(&b_work).unwrap();
        assert!(branch
            .set_taste_exclusion(&subject, &work_id, true)
            .await
            .unwrap());

        let page = outgoing(&branch, "lib-b", "library:lib-l").await;
        assert_eq!(page.records.len(), 3, "{name}: {page:?}");
        lib.receive_person_records("node:n1", l_user, &page.records)
            .await
            .unwrap();
        assert_eq!(
            lib.apply_pending_person_records(None).await.unwrap(),
            3,
            "{name}"
        );

        let copied = lib.bookmark(&mark.id).await.unwrap().expect("bookmark");
        assert_eq!(
            (
                copied.user_id,
                copied.edition_id.as_str(),
                copied.title.as_str()
            ),
            (l_user, l_edition.as_str(), "Chapter 3"),
            "{name}"
        );
        let state = lib
            .user_title_state(l_user, &l_work)
            .await
            .unwrap()
            .expect("title state");
        assert!(state.is_finished, "{name}");
        assert_eq!(state.rating_overall, Some(4.5), "{name}");
        let choices = lib
            .taste_choices(&DiscoverSubject::User(l_user))
            .await
            .unwrap();
        assert!(choices.excluded.contains(&l_work), "{name}");
        assert!(
            outgoing(&lib, "lib-l", "node:n1").await.records.is_empty(),
            "{name}"
        );

        // A delete crosses as a tombstone.
        branch.delete_bookmark(b_user, &mark.id).await.unwrap();
        let gone = outgoing(&branch, "lib-b", "library:lib-l").await;
        let tombstones: Vec<_> = gone
            .records
            .iter()
            .filter(|r| r.record.is_tombstone())
            .collect();
        assert_eq!(tombstones.len(), 1, "{name}: {gone:?}");
        lib.receive_person_records("node:n1", l_user, &gone.records)
            .await
            .unwrap();
        lib.apply_pending_person_records(None).await.unwrap();
        assert!(lib.bookmark(&mark.id).await.unwrap().is_none(), "{name}");
    }
}

#[tokio::test]
async fn an_unknown_book_waits_and_a_catalog_id_is_matched_first() {
    let (lib, l_user, l_edition, _) = library(Profile::FirstParty, "B0PERSON03").await;
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    let catalog = "E0123456789ABCDEFGHJKMNPQRS";
    let record = PersonRecord {
        hlc: Hlc {
            ms: 5,
            counter: 0,
            origin: "lib-b".into(),
        },
        record: PersonState::Progress {
            edition: ItemRef {
                catalog: Some(catalog.into()),
                ids: vec![LookupIdentifier {
                    scheme: LookupScheme::Asin,
                    value: "B0UNKNOWN9".into(),
                    marketplace: "us".into(),
                }],
            },
            state: Some(ProgressState {
                position_ms: 9_000,
                duration_ms: None,
                finished: false,
            }),
        },
    };
    lib.receive_person_records("node:n1", l_user, std::slice::from_ref(&record))
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
    // Once the catalog names the edition, the waiting record lands.
    lib.set_entity_catalog_id("edition", &l_edition, catalog)
        .await
        .unwrap();
    assert!(lib
        .set_entity_catalog_id("edition", &l_edition, "W0123456789ABCDEFGHJKMNPQRS")
        .await
        .is_err());
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
    let progress = lib
        .playback_progress(l_user, &l_edition)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(progress.position.get(), 9_000);
}

#[test]
fn ratings_round_to_tenths_and_tags_sort() {
    assert_eq!(tenths(Some(4.46)), Some(45));
    assert_eq!(tenths(Some(9.0)), Some(50));
    assert_eq!(tenths(Some(f64::NAN)), None);
    assert_eq!(
        tag_list(Some("b a  b")),
        vec!["a".to_string(), "b".to_string()]
    );
    assert_eq!(truncate_text("ééé", 3), "é");
}
