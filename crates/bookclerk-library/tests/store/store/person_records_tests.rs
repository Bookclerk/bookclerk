//! A person's state carried between two libraries, under every database
//! profile.

use super::*;
use crate::models::UserRole;
use crate::store::FollowChoice;
use crate::test_support::{sqlite::memory, Profile};
use crate::BookmarkPlace;
use sea_orm::{ConnectionTrait as _, EntityTrait as _};

/// A library where a new member holds the title `asin`, ten hours long;
/// answers the store, the member, the title's edition and its work.
async fn library(profile: Profile, asin: &str) -> (LibraryStore, i64, String, String) {
    library_of(profile, asin, Some(600)).await
}

/// [`library`] with the title's runtime in whole minutes.
async fn library_of(
    profile: Profile,
    asin: &str,
    length_minutes: Option<i64>,
) -> (LibraryStore, i64, String, String) {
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
    let mut book = crate::NewBook::minimal(asin, "riley-acct", "us", format!("Title {asin}"));
    book.length_minutes = length_minutes;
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

/// A place in an edition whose copy has no choice of languages.
fn plain(position: PlaybackMs) -> BookmarkPlace<'static> {
    BookmarkPlace {
        position,
        language: None,
    }
}

/// Milliseconds on the timeline.
fn ms(ms: u64) -> PlaybackMs {
    PlaybackMs::new(ms).expect("in range")
}

/// Turns `store`'s pending changes into records and reads everything
/// queued on `link`.
/// Receives `records` over `link` the way a host does: the store's own
/// local writes become records first.
async fn deliver(
    store: &LibraryStore,
    origin: &str,
    link: &str,
    user: i64,
    records: &[PersonRecord],
) -> Result<PersonReceipt> {
    store.materialize_person_changes(origin, 1_000_000).await?;
    store.receive_person_records(link, user, records).await
}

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
            .set_edition_progress(
                b_user,
                &b_edition,
                Some(&b_work),
                &EditionProgressEdit {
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

        let receipt = deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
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
        let again = deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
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
        let stale = deliver(&lib, "lib-l", "node:n1", l_user, &older)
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
            .edition_progress(l_user, &l_edition)
            .await
            .unwrap()
            .expect("progress applied");
        assert_eq!(progress.position.get(), 120_000, "{name}");

        // The write it caused reads back as the record it came from: nothing
        // new to send, and nothing goes back over the link it came on.
        let echo = outgoing(&lib, "lib-l", "node:n1").await;
        assert!(echo.records.is_empty(), "{name}: {echo:?}");

        // A later change on the library goes back to the branch.
        lib.set_edition_progress(
            l_user,
            &l_edition,
            None,
            &EditionProgressEdit {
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
        deliver(&branch, "lib-b", "library:lib-l", b_user, &back.records)
            .await
            .unwrap();
        branch
            .apply_pending_person_records(Some(b_user))
            .await
            .unwrap();
        let moved = branch
            .edition_progress(b_user, &b_edition)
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
async fn the_furthest_place_heard_crosses_and_a_bare_position_is_not_one_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON31").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON31").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        let furthest = |lib: &LibraryStore| {
            let (lib, edition) = (lib.clone(), l_edition.clone());
            async move {
                lib.furthest_heard(l_user, &edition)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|heard| heard.position.get())
                    .collect::<Vec<_>>()
            }
        };

        // A place set by hand crosses as a place, not as heard; two minutes
        // listened to without a connection cross as both.
        for (position, listened, expected) in [
            (3_000_000, None, vec![]),
            (200_000, Some(120_000), vec![200_000]),
            (50_000, None, vec![200_000]),
        ] {
            branch
                .store_edition_progress(
                    b_user,
                    &b_edition,
                    None,
                    &EditionProgressEdit {
                        position: Some(ms(position)),
                        duration: None,
                        finished: None,
                    },
                    crate::PositionCopy::Unknown,
                    listened.map(|listened| crate::OfflineListening {
                        at: chrono::Utc::now(),
                        listened: ms(listened),
                        origin: crate::ChangeOrigin::Patron,
                    }),
                )
                .await
                .unwrap();
            let page = outgoing(&branch, "lib-b", "library:lib-l").await;
            deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
                .await
                .unwrap();
            lib.apply_pending_person_records(None).await.unwrap();
            let place = lib
                .edition_progress(l_user, &l_edition)
                .await
                .unwrap()
                .expect("progress applied");
            assert_eq!(place.position.get(), position, "{name}");
            assert_eq!(furthest(&lib).await, expected, "{name} {position}");
        }
        let echo = outgoing(&lib, "lib-l", "node:n1").await;
        assert!(echo.records.is_empty(), "{name}: {echo:?}");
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
            .add_bookmark(
                b_user,
                &b_edition,
                BookmarkPlace {
                    position: ms(5_000),
                    language: Some("es"),
                },
                "Chapter 3",
            )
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
                    ..UserStateEdit::default()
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
        deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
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
                copied.title.as_str(),
                copied.language.as_deref(),
            ),
            (l_user, l_edition.as_str(), "Chapter 3", Some("es")),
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
        deliver(&lib, "lib-l", "node:n1", l_user, &gone.records)
            .await
            .unwrap();
        lib.apply_pending_person_records(None).await.unwrap();
        assert!(lib.bookmark(&mark.id).await.unwrap().is_none(), "{name}");
    }
}

/// Book 1 of a series at Audible US, with the series' and author's store
/// ids.
fn series_book() -> bookclerk_resolve::Listing {
    series_listing("B0SERIES01", "Sky Road", "Sky Saga", "SER-SKY")
}

/// A store listing of the title `title` in the series `series` (store id
/// `series_id`), sold as `product_id`.
fn series_listing(
    product_id: &str,
    title: &str,
    series: &str,
    series_id: &str,
) -> bookclerk_resolve::Listing {
    use bookclerk_resolve as resolve;
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product_id.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: title.into(),
        credits: vec![("Ann Author".into(), resolve::CreditRole::Author, None)],
        series: vec![(series.into(), Some("1".into()))],
        store_ids: vec![
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: series.into(),
                value: series_id.into(),
            },
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Contributor),
                name: "Ann Author".into(),
                value: "AU-ANN".into(),
            },
        ],
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).unwrap()
}

/// The id of the only series in `store`.
async fn only_series(store: &LibraryStore) -> String {
    crate::entities::series::Entity::find()
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .id
}

#[tokio::test]
async fn follows_and_their_removal_cross_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, b_work) = library(profile, "B0PERSON04").await;
        let (lib, l_user, _, l_work) = library(profile, "B0PERSON04").await;
        for store in [&branch, &lib] {
            store.record_catalog_listing(&series_book()).await.unwrap();
        }
        let (b_series, l_series) = (only_series(&branch).await, only_series(&lib).await);
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        let b_subject = DiscoverSubject::User(b_user);
        let l_subject = DiscoverSubject::User(l_user);

        branch
            .set_follow(
                &b_subject,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &b_series,
                    notify: Some(false),
                    wish_track: None,
                },
                crate::ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .expect("followed");
        let page = outgoing(&branch, "lib-b", "library:lib-l").await;
        assert_eq!(page.records.len(), 1, "{name}: {page:?}");
        assert_eq!(page.records[0].record.kind(), PersonKind::Follow, "{name}");
        deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
            .await
            .unwrap();
        assert_eq!(
            lib.apply_pending_person_records(None).await.unwrap(),
            1,
            "{name}"
        );
        let follows = lib.list_follows(&l_subject).await.unwrap();
        assert_eq!(follows.len(), 1, "{name}: {follows:?}");
        assert_eq!(follows[0].id, l_series, "{name}");
        assert!(!follows[0].notify, "{name}");
        // The applied follow does not echo back.
        assert!(
            outgoing(&lib, "lib-l", "node:n1").await.records.is_empty(),
            "{name}"
        );

        // An unfollow, a cleared title state and an exclusion taken back
        // cross as tombstones.
        let work_id = TasteWorkId::parse(&b_work).unwrap();
        assert!(branch
            .set_taste_exclusion(&b_subject, &work_id, true)
            .await
            .unwrap());
        branch
            .set_edition_progress(
                b_user,
                &b_edition,
                Some(&b_work),
                &EditionProgressEdit {
                    position: Some(ms(1_000)),
                    duration: None,
                    finished: Some(true),
                },
            )
            .await
            .unwrap();
        let sent = outgoing(&branch, "lib-b", "library:lib-l").await;
        deliver(&lib, "lib-l", "node:n1", l_user, &sent.records)
            .await
            .unwrap();
        lib.apply_pending_person_records(Some(l_user))
            .await
            .unwrap();
        assert!(lib
            .taste_choices(&l_subject)
            .await
            .unwrap()
            .excluded
            .contains(&l_work));
        branch
            .person_outbox_page("library:lib-l", sent.next)
            .await
            .unwrap();

        assert!(branch
            .remove_follow(
                &b_subject,
                FollowKind::Series,
                &b_series,
                crate::ChangeOrigin::Patron
            )
            .await
            .unwrap());
        assert!(branch
            .set_taste_exclusion(&b_subject, &work_id, false)
            .await
            .unwrap());
        branch
            .edit_user_title_state(
                b_user,
                &b_work,
                &UserStateEdit {
                    is_finished: Some(false),
                    rating_overall: FieldEdit::Clear,
                    rating_performance: FieldEdit::Clear,
                    rating_story: FieldEdit::Clear,
                    tags: FieldEdit::Clear,
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let gone = outgoing(&branch, "lib-b", "library:lib-l").await;
        let tombstones: Vec<PersonKind> = gone
            .records
            .iter()
            .filter(|r| r.record.is_tombstone())
            .map(|r| r.record.kind())
            .collect();
        assert!(tombstones.contains(&PersonKind::Follow), "{name}: {gone:?}");
        assert!(
            tombstones.contains(&PersonKind::Exclusion),
            "{name}: {gone:?}"
        );
        deliver(&lib, "lib-l", "node:n1", l_user, &gone.records)
            .await
            .unwrap();
        lib.apply_pending_person_records(None).await.unwrap();
        assert!(
            lib.list_follows(&l_subject).await.unwrap().is_empty(),
            "{name}"
        );
        assert!(!lib
            .taste_choices(&l_subject)
            .await
            .unwrap()
            .excluded
            .contains(&l_work));
    }
}

#[tokio::test]
async fn a_pass_pages_past_records_that_wait_for_their_book() {
    let (lib, l_user, l_edition, _) = library(Profile::FirstParty, "B0PERSON05").await;
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    let progress = |n: u64, asin: &str| PersonRecord {
        hlc: Hlc {
            ms: n,
            counter: 0,
            origin: "lib-b".into(),
        },
        record: PersonState::Progress {
            edition: ItemRef {
                catalog: None,
                ids: vec![LookupIdentifier {
                    scheme: LookupScheme::Asin,
                    value: asin.into(),
                    marketplace: "us".into(),
                }],
            },
            state: Some(ProgressState {
                position_ms: 7_000,
                duration_ms: Some(36_000_000),
                finished: false,
                language: None,
                furthest_ms: None,
            }),
        },
    };
    // More waiting records than one pass reads, older than the one that
    // lands.
    let pass = u64::try_from(PERSON_APPLY_PAGES).unwrap() * PERSON_APPLY_PAGE;
    let waiting: Vec<PersonRecord> = (1..=pass + 5)
        .map(|n| progress(n, &format!("B0WAIT{n:05}")))
        .collect();
    for chunk in waiting.chunks(MAX_PERSON_RECORDS) {
        deliver(&lib, "lib-l", "node:n1", l_user, chunk)
            .await
            .unwrap();
    }
    let last = progress(pass + 10, "B0PERSON05");
    deliver(
        &lib,
        "lib-l",
        "node:n1",
        l_user,
        std::slice::from_ref(&last),
    )
    .await
    .unwrap();
    // The first pass reads only waiting records; they move to the back,
    // so the next pass reaches the one that lands.
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
    assert!(lib
        .edition_progress(l_user, &l_edition)
        .await
        .unwrap()
        .is_none());
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
    let landed = lib
        .edition_progress(l_user, &l_edition)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(landed.position.get(), 7_000);
    // Refused input never reaches the tables.
    let too_many: Vec<PersonRecord> = (0..=MAX_PERSON_RECORDS as u64)
        .map(|n| progress(n, "B0PERSON05"))
        .collect();
    assert!(deliver(&lib, "lib-l", "node:n1", l_user, &too_many)
        .await
        .is_err());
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
                duration_ms: Some(36_000_000),
                finished: false,
                language: None,
                furthest_ms: None,
            }),
        },
    };
    deliver(
        &lib,
        "lib-l",
        "node:n1",
        l_user,
        std::slice::from_ref(&record),
    )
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
        .edition_progress(l_user, &l_edition)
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

/// The marker a person's row carries: (token, changed_at).
async fn marker(store: &LibraryStore, user: i64, local_ref: &str) -> Vec<(String, String)> {
    bookclerk_db_exec::query_canonical(
        store.db(),
        "SELECT token, changed_at FROM person_changes WHERE user_id = ? AND local_ref = ?",
        [Value::from(user), Value::from(local_ref)],
    )
    .await
    .unwrap()
    .iter()
    .map(|row| {
        (
            text_col(row, "token").unwrap(),
            text_col(row, "changed_at").unwrap(),
        )
    })
    .collect()
}

#[tokio::test]
async fn a_write_during_a_pass_keeps_its_marker() {
    let (lib, user, edition, _) = library(Profile::FirstParty, "B0PERSON07").await;
    lib.bind_person_link("node:n1", user).await.unwrap();
    let edit = |position| EditionProgressEdit {
        position: Some(ms(position)),
        duration: None,
        finished: None,
    };
    lib.set_edition_progress(user, &edition, None, &edit(1_000))
        .await
        .unwrap();
    let first = marker(&lib, user, &edition).await;
    assert_eq!(first.len(), 1, "{first:?}");
    // A second write gives the one marker a new token, so a pass that
    // read the first deletes nothing.
    lib.set_edition_progress(user, &edition, None, &edit(2_000))
        .await
        .unwrap();
    let second = marker(&lib, user, &edition).await;
    assert_eq!(second.len(), 1, "{second:?}");
    assert_ne!(first[0].0, second[0].0);
    let statements = vec![batch::exec(
        "DELETE FROM person_changes WHERE user_id = ? AND local_ref = ? AND token = ?",
        vec![
            batch::int(user),
            batch::text(&edition),
            batch::text(&first[0].0),
        ],
    )];
    lib.execute_host_batch(batch::request("test-stale-token", statements))
        .await
        .unwrap();
    assert_eq!(marker(&lib, user, &edition).await, second);
    // The pass after turns the latest write into a record.
    let page = outgoing(&lib, "lib-l", "node:n1").await;
    assert_eq!(page.records.len(), 1, "{page:?}");
    match &page.records[0].record {
        PersonState::Progress { state, .. } => {
            assert_eq!(state.as_ref().map(|s| s.position_ms), Some(2_000));
        }
        other => panic!("not progress: {other:?}"),
    }
    assert!(marker(&lib, user, &edition).await.is_empty());
}

#[tokio::test]
async fn a_local_write_and_a_received_record_settle_by_time() {
    let (lib, user, edition, _) = library(Profile::FirstParty, "B0PERSON08").await;
    lib.bind_person_link("node:n1", user).await.unwrap();
    let position = |lib: &LibraryStore| {
        let edition = edition.clone();
        let lib = lib.clone();
        async move {
            lib.edition_progress(user, &edition)
                .await
                .unwrap()
                .map(|p| p.position.get())
        }
    };
    let record = |at: u64, position_ms: u64| PersonRecord {
        hlc: Hlc {
            ms: at,
            counter: 0,
            origin: "lib-b".into(),
        },
        record: PersonState::Progress {
            edition: ItemRef {
                catalog: None,
                ids: vec![LookupIdentifier {
                    scheme: LookupScheme::Asin,
                    value: "B0PERSON08".into(),
                    marketplace: "us".into(),
                }],
            },
            state: Some(ProgressState {
                position_ms,
                duration_ms: Some(36_000_000),
                finished: false,
                language: None,
                furthest_ms: None,
            }),
        },
    };
    lib.set_edition_progress(
        user,
        &edition,
        None,
        &EditionProgressEdit {
            position: Some(ms(7_000)),
            duration: None,
            finished: None,
        },
    )
    .await
    .unwrap();
    // A record older than the local write (versioned at 1_000_000 here)
    // does not replace it.
    let receipt = deliver(&lib, "lib-l", "node:n1", user, &[record(500_000, 3_000)])
        .await
        .unwrap();
    assert_eq!(receipt.stale, 1);
    lib.apply_pending_person_records(None).await.unwrap();
    assert_eq!(position(&lib).await, Some(7_000));

    // A newer record received while a local write is not yet a record
    // waits for it; the record then wins as the newer of the two.
    lib.set_edition_progress(
        user,
        &edition,
        None,
        &EditionProgressEdit {
            position: Some(ms(8_000)),
            duration: None,
            finished: None,
        },
    )
    .await
    .unwrap();
    lib.receive_person_records("node:n1", user, &[record(2_000_000, 9_000)])
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
    assert_eq!(position(&lib).await, Some(8_000));
    lib.materialize_person_changes("lib-l", 1_000_000)
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
    assert_eq!(position(&lib).await, Some(9_000));
}

#[tokio::test]
async fn a_bookmark_on_another_runtime_is_not_carried() {
    let (branch, b_user, b_edition, _) =
        library_of(Profile::FirstParty, "B0PERSON09", Some(600)).await;
    let (lib, l_user, l_edition, _) =
        library_of(Profile::FirstParty, "B0PERSON09", Some(300)).await;
    branch
        .bind_person_link("library:lib-l", b_user)
        .await
        .unwrap();
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    branch
        .add_bookmark(b_user, &b_edition, plain(ms(5_000)), "Chapter 3")
        .await
        .unwrap()
        .expect("bookmark");
    let page = outgoing(&branch, "lib-b", "library:lib-l").await;
    let sent: Vec<PersonRecord> = page
        .records
        .into_iter()
        .filter(|r| r.record.kind() == PersonKind::Bookmark)
        .collect();
    assert_eq!(sent.len(), 1);
    match &sent[0].record {
        PersonState::Bookmark { state, .. } => {
            assert_eq!(state.as_ref().and_then(|s| s.runtime_ms), Some(36_000_000));
        }
        other => panic!("not a bookmark: {other:?}"),
    }
    deliver(&lib, "lib-l", "node:n1", l_user, &sent)
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
    assert!(lib
        .list_bookmarks(l_user, &l_edition)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_bookmark_title_with_line_breaks_crosses_as_plain_text() {
    let (branch, b_user, b_edition, _) = library(Profile::FirstParty, "B0PERSON10").await;
    branch
        .bind_person_link("library:lib-l", b_user)
        .await
        .unwrap();
    branch
        .add_bookmark(
            b_user,
            &b_edition,
            plain(ms(5_000)),
            "Chapter\t3\nthe storm ",
        )
        .await
        .unwrap()
        .expect("bookmark");
    let page = outgoing(&branch, "lib-b", "library:lib-l").await;
    let titles: Vec<&str> = page
        .records
        .iter()
        .filter_map(|r| match &r.record {
            PersonState::Bookmark { state, .. } => state.as_ref().map(|s| s.title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["Chapter 3 the storm"]);
    assert_eq!(
        bookclerk_node_proto::person_records_problem(&page.records, 1_000_000),
        None
    );
}

#[tokio::test]
async fn outgoing_pages_stay_within_a_frame() {
    let (lib, user, _, _) = library(Profile::FirstParty, "B0PERSON11").await;
    lib.bind_person_link("node:n1", user).await.unwrap();
    lib.bind_person_link("node:n2", user).await.unwrap();
    // The longest tags a record may carry, on as many records as a frame.
    let tags: Vec<String> = (0..bookclerk_node_proto::MAX_PERSON_TAGS)
        .map(|n| {
            format!(
                "{n:02}{}",
                "t".repeat(bookclerk_node_proto::MAX_PERSON_TAG_BYTES - 2)
            )
        })
        .collect();
    let records: Vec<PersonRecord> = (0..MAX_PERSON_RECORDS)
        .map(|n| PersonRecord {
            hlc: Hlc {
                ms: 500_000 + u64::try_from(n).unwrap(),
                counter: 0,
                origin: "lib-b".into(),
            },
            record: PersonState::TitleState {
                work: ItemRef {
                    catalog: None,
                    ids: vec![LookupIdentifier {
                        scheme: LookupScheme::Asin,
                        value: format!("B0BIG{n:05}"),
                        marketplace: "us".into(),
                    }],
                },
                state: Some(TitleState {
                    finished: true,
                    rating_overall: None,
                    rating_performance: None,
                    rating_story: None,
                    tags: tags.clone(),
                    reading_status: None,
                    started_on: None,
                    finished_on: None,
                    changed_at_ms: bookclerk_node_proto::TitleChangeTimes::default(),
                }),
            },
        })
        .collect();
    let receipt = deliver(&lib, "lib-l", "node:n1", user, &records)
        .await
        .unwrap();
    assert_eq!(
        usize::try_from(receipt.applied).unwrap(),
        MAX_PERSON_RECORDS
    );
    // Forwarded to the other link in pages a receiver parses.
    let mut after = 0;
    let mut sent = 0;
    loop {
        let page = lib.person_outbox_page("node:n2", after).await.unwrap();
        let bytes = serde_json::to_vec(&page.records).unwrap();
        assert!(bytes.len() <= bookclerk_node_proto::MAX_PERSON_BATCH_BYTES);
        assert!(bookclerk_node_proto::parse_person_records(&bytes, 1_000_000).is_ok());
        sent += page.records.len();
        after = page.next;
        if !page.more {
            break;
        }
        assert!(!page.records.is_empty());
    }
    assert_eq!(sent, MAX_PERSON_RECORDS);
}

#[tokio::test]
async fn resetting_many_exclusions_marks_each_in_small_batches() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (lib, user, _, _) = library(profile, "B0PERSON12").await;
        lib.bind_person_link("node:n1", user).await.unwrap();
        lib.materialize_person_changes("lib-l", 1_000_000)
            .await
            .unwrap();
        let subject = DiscoverSubject::User(user);
        for n in 0..60 {
            let work = TasteWorkId::parse(&format!("work-{n:03}")).unwrap();
            assert!(lib
                .set_taste_exclusion(&subject, &work, true)
                .await
                .unwrap());
        }
        assert!(lib.reset_taste_choices(&subject).await.unwrap(), "{name}");
        assert!(lib
            .taste_choices(&subject)
            .await
            .unwrap()
            .excluded
            .is_empty());
        let marked = bookclerk_db_exec::query_canonical(
            lib.db(),
            "SELECT local_ref FROM person_changes WHERE user_id = ? AND kind = 'exclusion'",
            [Value::from(user)],
        )
        .await
        .unwrap();
        assert_eq!(marked.len(), 60, "{name}");
    }
}

#[tokio::test]
async fn a_position_waits_while_the_edition_length_is_unknown() {
    let (branch, b_user, b_edition, b_work) = library(Profile::FirstParty, "B0PERSON12").await;
    let (lib, l_user, l_edition, _) = library_of(Profile::FirstParty, "B0PERSON12", None).await;
    branch
        .bind_person_link("library:lib-l", b_user)
        .await
        .unwrap();
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    branch
        .set_edition_progress(
            b_user,
            &b_edition,
            Some(&b_work),
            &EditionProgressEdit {
                position: Some(ms(120_000)),
                duration: None,
                finished: Some(false),
            },
        )
        .await
        .unwrap();
    let page = outgoing(&branch, "lib-b", "library:lib-l").await;
    // The sender measures a position without a saved duration on its
    // edition's runtime.
    match &page.records[0].record {
        PersonState::Progress { state, .. } => {
            assert_eq!(state.as_ref().and_then(|s| s.duration_ms), Some(36_000_000));
        }
        other => panic!("not progress: {other:?}"),
    }
    deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
    assert!(lib
        .edition_progress(l_user, &l_edition)
        .await
        .unwrap()
        .is_none());
    // It waits: once the library learns the edition's length, it lands.
    let mut book = crate::NewBook::minimal(
        "B0PERSON12",
        "riley-acct",
        "us",
        "Title B0PERSON12".to_string(),
    );
    book.length_minutes = Some(600);
    lib.upsert_book(&book).await.unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
    assert!(lib
        .edition_progress(l_user, &l_edition)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn a_bookmark_past_the_limit_waits_for_room() {
    let (branch, b_user, b_edition, _) = library(Profile::FirstParty, "B0PERSON13").await;
    let (lib, l_user, l_edition, _) = library(Profile::FirstParty, "B0PERSON13").await;
    branch
        .bind_person_link("library:lib-l", b_user)
        .await
        .unwrap();
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    let mut local = Vec::new();
    for n in 0..MAX_BOOKMARKS_PER_EDITION {
        local.push(
            lib.add_bookmark(l_user, &l_edition, plain(ms(10_000 + n)), "mine")
                .await
                .unwrap()
                .expect("room"),
        );
    }
    lib.materialize_person_changes("lib-l", 1_000_000)
        .await
        .unwrap();
    branch
        .add_bookmark(b_user, &b_edition, plain(ms(5_000)), "theirs")
        .await
        .unwrap()
        .expect("bookmark");
    let page = outgoing(&branch, "lib-b", "library:lib-l").await;
    deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
        .await
        .unwrap();
    // Full: the record waits instead of pushing a bookmark out of the list.
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
    let marks = lib.list_bookmarks(l_user, &l_edition).await.unwrap();
    assert!(marks.iter().all(|m| m.title == "mine"));
    // Room made: it lands on a later pass.
    lib.delete_bookmark(l_user, &local[0].id).await.unwrap();
    lib.materialize_person_changes("lib-l", 1_000_000)
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
    let marks = lib.list_bookmarks(l_user, &l_edition).await.unwrap();
    assert!(marks.iter().any(|m| m.title == "theirs"));
}

#[tokio::test]
async fn unfollowing_after_a_merge_drops_the_follow_held_under_the_old_id() {
    use sea_orm::{ActiveModelTrait as _, ActiveValue::Set, EntityTrait as _};
    let (branch, b_user, _, _) = library(Profile::FirstParty, "B0PERSON14").await;
    let (lib, l_user, _, _) = library(Profile::FirstParty, "B0PERSON14").await;
    for store in [&branch, &lib] {
        store.record_catalog_listing(&series_book()).await.unwrap();
    }
    let (b_series, l_series) = (only_series(&branch).await, only_series(&lib).await);
    branch
        .bind_person_link("library:lib-l", b_user)
        .await
        .unwrap();
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    let l_subject = DiscoverSubject::User(l_user);
    branch
        .set_follow(
            &DiscoverSubject::User(b_user),
            None,
            &FollowChoice {
                kind: FollowKind::Series,
                id: &b_series,
                notify: Some(true),
                wish_track: None,
            },
            crate::ChangeOrigin::Patron,
        )
        .await
        .unwrap()
        .expect("followed");
    let page = outgoing(&branch, "lib-b", "library:lib-l").await;
    deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
        .await
        .unwrap();
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
    let seen = outgoing(&lib, "lib-l", "node:n1").await;
    lib.person_outbox_page("node:n1", seen.next).await.unwrap();

    // The series the follow landed on merges into another one.
    lib.record_catalog_listing(&series_listing(
        "B0SERIES02",
        "Cloud Harbor",
        "Cloud Saga",
        "SER-CLOUD",
    ))
    .await
    .unwrap();
    let survivor = crate::entities::series::Entity::find()
        .all(lib.db())
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .find(|id| *id != l_series)
        .expect("a second series");
    crate::entities::entity_merges::ActiveModel {
        id: Set(format!("merge-{l_series}")),
        kind: Set("series".into()),
        loser_id: Set(l_series.clone()),
        survivor_id: Set(survivor.clone()),
        merged_at: Set(chrono::Utc::now().to_rfc3339()),
    }
    .insert(lib.db())
    .await
    .unwrap();

    assert!(lib
        .remove_follow(
            &l_subject,
            FollowKind::Series,
            &survivor,
            crate::ChangeOrigin::Patron
        )
        .await
        .unwrap());
    let gone = outgoing(&lib, "lib-l", "node:n1").await;
    assert!(
        gone.records
            .iter()
            .any(|r| r.record.kind() == PersonKind::Follow && r.record.is_tombstone()),
        "{gone:?}"
    );
    // The branch drops the follow it sent.
    deliver(&branch, "lib-b", "library:lib-l", b_user, &gone.records)
        .await
        .unwrap();
    branch.apply_pending_person_records(None).await.unwrap();
    assert!(branch
        .list_follows(&DiscoverSubject::User(b_user))
        .await
        .unwrap()
        .is_empty());
}

/// A follow made just before its series is joined into another still
/// reaches the other library, named by the row that stays.
#[tokio::test]
async fn a_follow_waiting_to_cross_survives_a_merge_under_every_profile() {
    use crate::sql_plan::{entity_merge_statements, EntityTable};
    use crate::store_support::batch;
    for profile in Profile::ALL {
        let name = profile.name();
        let (lib, user, _, _) = library(profile, "B0PERSON15").await;
        lib.record_catalog_listing(&series_book()).await.unwrap();
        let followed = only_series(&lib).await;
        lib.record_catalog_listing(&series_listing(
            "B0SERIES02",
            "Cloud Harbor",
            "Cloud Saga",
            "SER-CLOUD",
        ))
        .await
        .unwrap();
        let survivor = crate::entities::series::Entity::find()
            .all(lib.db())
            .await
            .unwrap()
            .into_iter()
            .map(|series| series.id)
            .find(|id| *id != followed)
            .expect("a second series");
        lib.bind_person_link("node:n1", user).await.unwrap();
        lib.set_follow(
            &DiscoverSubject::User(user),
            None,
            &FollowChoice {
                kind: FollowKind::Series,
                id: &followed,
                notify: Some(true),
                wish_track: None,
            },
            crate::ChangeOrigin::Patron,
        )
        .await
        .unwrap()
        .expect("followed");
        let mut statements = vec![batch::exec(
            "INSERT INTO entity_merges (id, kind, loser_id, survivor_id, merged_at) \
             VALUES (?, 'series', ?, ?, ?)",
            vec![
                batch::text("merge"),
                batch::text(&followed),
                batch::text(&survivor),
                batch::text(&now_str()),
            ],
        )];
        statements.extend(entity_merge_statements(EntityTable::Series, "merge"));
        lib.execute_host_batch(batch::request("merge-followed", statements))
            .await
            .unwrap();

        let page = outgoing(&lib, "lib-l", "node:n1").await;
        let follow = page
            .records
            .iter()
            .find(|sent| sent.record.kind() == PersonKind::Follow)
            .unwrap_or_else(|| panic!("{name}: {page:?}"));
        assert!(!follow.record.is_tombstone(), "{name}");
    }
}

#[tokio::test]
async fn an_imported_finish_keeps_the_ratings_that_came_with_it() {
    let (branch, b_user, b_edition, b_work) = library(Profile::FirstParty, "B0PERSON13").await;
    let (lib, l_user, l_edition, l_work) = library(Profile::FirstParty, "B0PERSON13").await;
    branch
        .bind_person_link("library:lib-l", b_user)
        .await
        .unwrap();
    lib.bind_person_link("node:n1", l_user).await.unwrap();
    branch
        .set_edition_progress(
            b_user,
            &b_edition,
            Some(&b_work),
            &EditionProgressEdit {
                position: Some(ms(36_000_000)),
                duration: Some(ms(36_000_000)),
                finished: Some(true),
            },
        )
        .await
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
                tags: FieldEdit::Set("cozy".into()),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    let page = outgoing(&branch, "lib-b", "library:lib-l").await;
    assert_eq!(page.records.len(), 2, "{page:?}");
    deliver(&lib, "lib-l", "node:n1", l_user, &page.records)
        .await
        .unwrap();
    // The imported finish does not hold the title state back as a local
    // edit: both land in one pass.
    assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 2);
    lib.materialize_person_changes("lib-l", 2_000_000)
        .await
        .unwrap();
    lib.apply_pending_person_records(None).await.unwrap();
    assert!(lib
        .edition_progress(l_user, &l_edition)
        .await
        .unwrap()
        .is_some_and(|p| p.is_finished));
    let state = lib
        .user_title_state(l_user, &l_work)
        .await
        .unwrap()
        .expect("title state");
    assert!(state.is_finished);
    assert_eq!(state.rating_overall, Some(4.5));
    // Nothing goes back the way it came.
    assert!(lib
        .person_outbox_page("node:n1", 0)
        .await
        .unwrap()
        .records
        .is_empty());
}

/// A progress record from the branch at `position_ms`, read from what the
/// branch queued on its link.
async fn sent_progress(
    branch: &LibraryStore,
    user: i64,
    edition: &str,
    position_ms: u64,
) -> PersonRecord {
    branch
        .set_edition_progress(
            user,
            edition,
            None,
            &EditionProgressEdit {
                position: Some(ms(position_ms)),
                duration: None,
                finished: Some(false),
            },
        )
        .await
        .unwrap();
    let page = outgoing(branch, "lib-b", "library:lib-l").await;
    page.records
        .into_iter()
        .rev()
        .find(|r| r.record.kind() == PersonKind::Progress)
        .expect("a progress record")
}

/// `record`, one millisecond newer, with a player runtime far from the
/// edition's, so it is kept but not written onto the edition.
fn on_another_runtime(record: &PersonRecord) -> PersonRecord {
    let mut newer = record.clone();
    newer.hlc.ms += 1;
    if let PersonState::Progress {
        state: Some(progress),
        ..
    } = &mut newer.record
    {
        progress.position_ms = 9_000;
        progress.duration_ms = Some(60_000);
    }
    newer
}

/// The waiting rows a pass reads.
async fn waiting_rows(store: &LibraryStore) -> Vec<sea_orm::QueryResult> {
    bookclerk_db_exec::query_canonical(
        store.db(),
        "SELECT user_id, kind, record_key, version, body, target, applied \
         FROM person_records WHERE applied = 0",
        [],
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_local_write_after_the_pass_read_its_markers_is_not_overwritten() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON31").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON31").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        let record = sent_progress(&branch, b_user, &b_edition, 120_000).await;
        deliver(&lib, "lib-l", "node:n1", l_user, &[record])
            .await
            .unwrap();
        // The pass reads the markers (none), then the person seeks here
        // before the record is written.
        let marked = lib.marked_rows(None).await.unwrap();
        lib.set_edition_progress(
            l_user,
            &l_edition,
            None,
            &EditionProgressEdit {
                position: Some(ms(50_000)),
                duration: None,
                finished: None,
            },
        )
        .await
        .unwrap();
        let rows = waiting_rows(&lib).await;
        assert_eq!(rows.len(), 1, "{name}");
        let written = lib
            .apply_person_rows(&rows, &marked, "pass-1")
            .await
            .unwrap();
        assert_eq!(written, 0, "{name}");
        let progress = lib
            .edition_progress(l_user, &l_edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(progress.position.get(), 50_000, "{name}");
        // The record still waits; the local write settles with it by
        // version on the next pass.
        assert_eq!(waiting_rows(&lib).await.len(), 1, "{name}");
    }
}

#[tokio::test]
async fn leaving_takes_back_a_write_whose_newer_record_was_not_carried() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON32").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON32").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        let record = sent_progress(&branch, b_user, &b_edition, 120_000).await;
        deliver(
            &lib,
            "lib-l",
            "node:n1",
            l_user,
            std::slice::from_ref(&record),
        )
        .await
        .unwrap();
        assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
        // A newer version on another runtime is kept but not written.
        deliver(
            &lib,
            "lib-l",
            "node:n1",
            l_user,
            &[on_another_runtime(&record)],
        )
        .await
        .unwrap();
        assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
        let progress = lib
            .edition_progress(l_user, &l_edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(progress.position.get(), 120_000, "{name}");
        // Leaving still finds what the link wrote, and takes it back.
        lib.forget_person_link("node:n1").await.unwrap();
        assert!(
            lib.edition_progress(l_user, &l_edition)
                .await
                .unwrap()
                .is_none(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn leaving_returns_a_held_record_to_the_local_write_it_waited_on() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON33").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON33").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        lib.set_edition_progress(
            l_user,
            &l_edition,
            None,
            &EditionProgressEdit {
                position: Some(ms(50_000)),
                duration: None,
                finished: None,
            },
        )
        .await
        .unwrap();
        lib.materialize_person_changes("lib-l", 1_000)
            .await
            .unwrap();
        let record = sent_progress(&branch, b_user, &b_edition, 120_000).await;
        let mut newer = on_another_runtime(&record);
        newer.hlc.ms = 2_000_000;
        lib.receive_person_records("node:n1", l_user, &[newer])
            .await
            .unwrap();
        assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 0);
        lib.forget_person_link("node:n1").await.unwrap();
        let progress = lib
            .edition_progress(l_user, &l_edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(progress.position.get(), 50_000, "{name}");
        let held = bookclerk_db_exec::query_canonical(
            lib.db(),
            "SELECT via_link, applied FROM person_records WHERE kind = 'progress'",
            [],
        )
        .await
        .unwrap();
        assert_eq!(held.len(), 1, "{name}");
        assert_eq!(text_col(&held[0], "via_link").unwrap(), "", "{name}");
        assert_eq!(int_col(&held[0], "applied").unwrap(), APPLY_DONE, "{name}");
    }
}

#[tokio::test]
async fn removals_are_swept_after_their_keep_time_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON34").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        sent_progress(&branch, b_user, &b_edition, 120_000).await;
        branch
            .delete_edition_progress(b_user, &b_edition)
            .await
            .unwrap();
        outgoing(&branch, "lib-b", "library:lib-l").await;
        let now = chrono::Utc::now();
        assert_eq!(
            branch.sweep_person_tombstones(now).await.unwrap(),
            0,
            "{name}"
        );
        let later = now + chrono::Duration::days(PERSON_TOMBSTONE_DAYS + 1);
        assert_eq!(
            branch.sweep_person_tombstones(later).await.unwrap(),
            1,
            "{name}"
        );
        assert_eq!(
            branch.sweep_person_tombstones(later).await.unwrap(),
            0,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_daily_reconcile_queues_every_record_again_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON35").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        sent_progress(&branch, b_user, &b_edition, 120_000).await;
        let page = branch.person_outbox_page("library:lib-l", 0).await.unwrap();
        assert_eq!(page.records.len(), 1, "{name}");
        let acked = branch
            .person_outbox_page("library:lib-l", page.next)
            .await
            .unwrap();
        assert!(acked.records.is_empty(), "{name}");
        let now = chrono::Utc::now();
        assert_eq!(
            branch.reconcile_person_links(now).await.unwrap(),
            1,
            "{name}"
        );
        let again = branch
            .person_outbox_page("library:lib-l", page.next)
            .await
            .unwrap();
        assert_eq!(again.records.len(), 1, "{name}: {again:?}");
        // Not due again within the day.
        assert_eq!(
            branch.reconcile_person_links(now).await.unwrap(),
            0,
            "{name}"
        );
        // A new patron link makes the person's links due at once; other
        // prefixes are left alone.
        assert_eq!(
            branch.reconcile_person_links_soon("clerk:").await.unwrap(),
            0,
            "{name}"
        );
        assert_eq!(
            branch
                .reconcile_person_links_soon("library:")
                .await
                .unwrap(),
            1,
            "{name}"
        );
        assert_eq!(
            branch.reconcile_person_links(now).await.unwrap(),
            1,
            "{name}"
        );
        let next_day = now + chrono::Duration::hours(PERSON_RECONCILE_INTERVAL_HOURS + 1);
        assert_eq!(
            branch.reconcile_person_links(next_day).await.unwrap(),
            1,
            "{name}"
        );
        // Already queued: not queued twice.
        let queued = branch
            .person_outbox_page("library:lib-l", page.next)
            .await
            .unwrap();
        assert_eq!(queued.records.len(), 1, "{name}");
    }
}

#[tokio::test]
async fn a_clerk_pulling_from_the_start_is_sent_what_came_over_its_own_link_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON36").await;
        let (lib, l_user, _, _) = library(profile, "B0PERSON36").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        let link = format!("clerk:{l_user}:branch-b");
        lib.bind_person_link(&link, l_user).await.unwrap();
        // One patron of the branch sends a record.
        let sent = sent_progress(&branch, b_user, &b_edition, 120_000).await;
        deliver(&lib, "lib-l", &link, l_user, &[sent])
            .await
            .unwrap();
        let first = outgoing(&lib, "lib-l", &link).await;
        let after = first.next;
        let echoed = lib.person_outbox_page(&link, after).await.unwrap();
        assert!(
            !echoed
                .records
                .iter()
                .any(|r| r.record.kind() == PersonKind::Progress),
            "{name}: not sent back over the link it came from"
        );
        // The daily pass leaves it out too.
        let later =
            chrono::Utc::now() + chrono::Duration::hours(PERSON_RECONCILE_INTERVAL_HOURS + 1);
        lib.reconcile_person_links(later).await.unwrap();
        let daily = lib.person_outbox_page(&link, after).await.unwrap();
        assert!(
            !daily
                .records
                .iter()
                .any(|r| r.record.kind() == PersonKind::Progress),
            "{name}: {daily:?}"
        );
        // A clerk pulling from the start is queued the record. Another
        // patron of the same branch pulls from the start while the first
        // one's confirmation of that page is still on its way: the second
        // replay comes after that page.
        lib.replay_person_link(&link, l_user).await.unwrap();
        let seen = lib.person_outbox_page(&link, after).await.unwrap();
        assert!(
            seen.records
                .iter()
                .any(|r| r.record.kind() == PersonKind::Progress),
            "{name}: {seen:?}"
        );
        assert!(
            lib.replay_person_link(&link, l_user).await.unwrap() >= 1,
            "{name}"
        );
        // The first patron's confirmation lands.
        lib.person_outbox_page(&link, seen.next).await.unwrap();
        let fresh = lib.person_outbox_page(&link, 0).await.unwrap();
        assert!(
            fresh
                .records
                .iter()
                .any(|r| r.record.kind() == PersonKind::Progress),
            "{name}: {fresh:?}"
        );
    }
}

/// The open wishes of `user`'s identities, as (work, status).
async fn wishes_of(store: &LibraryStore, user: i64) -> Vec<(String, String)> {
    let rows = bookclerk_db_exec::query_canonical(
        store.db(),
        "SELECT r.work_id, r.status FROM title_requests r \
         JOIN portal_identities p ON p.id = r.identity_id WHERE p.user_id = ? \
         ORDER BY r.work_id",
        [Value::from(user)],
    )
    .await
    .unwrap();
    rows.iter()
        .map(|row| {
            (
                text_col(row, "work_id").unwrap(),
                text_col(row, "status").unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_wish_and_its_cancel_cross_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, _, b_work) = library(profile, "B0PERSON36").await;
        let (lib, l_user, _, l_work) = library(profile, "B0PERSON36").await;
        // A library that does not hold the book places the wish anyway.
        let (other, o_user, _, _) = library(profile, "B0PERSON37").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        other.bind_person_link("node:n2", o_user).await.unwrap();
        let identity = branch
            .ensure_local_portal_identity(b_user, None)
            .await
            .unwrap();
        lib.ensure_local_portal_identity(l_user, None)
            .await
            .unwrap();
        other
            .ensure_local_portal_identity(o_user, None)
            .await
            .unwrap();
        let wish = branch
            .create_title_request(&crate::NewTitleRequest {
                uuid: None,
                identity_id: Some(identity.id),
                title: "Title B0PERSON36".into(),
                authors: None,
                asin: Some("B0PERSON36".into()),
                isbn: None,
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        assert_eq!(wish.work_id, b_work, "{name}");
        let page = outgoing(&branch, "lib-b", "library:lib-l").await;
        let sent: Vec<PersonRecord> = page
            .records
            .into_iter()
            .filter(|r| r.record.kind() == PersonKind::Wish)
            .collect();
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");
        for (store, link, user) in [(&lib, "node:n1", l_user), (&other, "node:n2", o_user)] {
            deliver(store, "lib-l", link, user, &sent).await.unwrap();
            assert_eq!(
                store.apply_pending_person_records(None).await.unwrap(),
                1,
                "{name}"
            );
        }
        assert_eq!(
            wishes_of(&lib, l_user).await,
            vec![(l_work.clone(), "open".to_string())],
            "{name}"
        );
        let placed = wishes_of(&other, o_user).await;
        assert_eq!(placed.len(), 1, "{name}: {placed:?}");
        // Nothing echoes back.
        let echo = outgoing(&lib, "lib-l", "node:n1").await;
        assert!(echo.records.is_empty(), "{name}: {echo:?}");

        branch
            .update_title_request_status(
                &wish.uuid,
                crate::RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        let page = outgoing(&branch, "lib-b", "library:lib-l").await;
        let cancel: Vec<PersonRecord> = page
            .records
            .into_iter()
            .filter(|r| r.record.kind() == PersonKind::Wish)
            .collect();
        assert!(cancel[0].record.is_tombstone(), "{name}");
        deliver(&lib, "lib-l", "node:n1", l_user, &cancel)
            .await
            .unwrap();
        assert_eq!(
            lib.apply_pending_person_records(None).await.unwrap(),
            1,
            "{name}"
        );
        assert_eq!(
            wishes_of(&lib, l_user).await,
            vec![(l_work.clone(), "cancelled".to_string())],
            "{name}"
        );
    }
}

/// The works `user` holds in their other libraries, as this one knows.
async fn held_elsewhere(store: &LibraryStore, user: i64) -> Vec<String> {
    let mut works: Vec<String> = store
        .works_held_elsewhere(&[user])
        .await
        .unwrap()
        .into_iter()
        .collect();
    works.sort();
    works
}

/// The held records `page` carries.
fn held_records(page: PersonOutboxPage) -> Vec<PersonRecord> {
    page.records
        .into_iter()
        .filter(|r| r.record.kind() == PersonKind::Held)
        .collect()
}

#[tokio::test]
async fn what_a_person_holds_crosses_as_evidence_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, _, _) = library(profile, "B0PERSON38").await;
        let (lib, l_user, _, l_work) = library(profile, "B0PERSON38").await;
        let identity = branch
            .ensure_local_portal_identity(b_user, None)
            .await
            .unwrap();
        branch
            .link_account(identity.id, "audible", "riley-acct", "audible")
            .await
            .unwrap();
        // Binding the link seeds a held record for what the account holds.
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        let sent = held_records(outgoing(&branch, "lib-b", "library:lib-l").await);
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");
        assert!(!sent[0].record.is_tombstone(), "{name}");
        deliver(&lib, "lib-l", "node:n1", l_user, &sent)
            .await
            .unwrap();
        assert_eq!(
            lib.apply_pending_person_records(None).await.unwrap(),
            1,
            "{name}"
        );
        assert_eq!(
            held_elsewhere(&lib, l_user).await,
            vec![l_work.clone()],
            "{name}"
        );
        // Evidence, never a holding: nothing echoes back, and the
        // library's own reconcile marks nothing of it.
        lib.reconcile_person_links(chrono::Utc::now())
            .await
            .unwrap();
        let echo = held_records(outgoing(&lib, "lib-l", "node:n1").await);
        assert!(echo.is_empty(), "{name}: {echo:?}");

        // The account goes; the next daily pass says so.
        branch
            .unlink_account(identity.id, "audible", "riley-acct")
            .await
            .unwrap();
        let page = branch.person_outbox_page("library:lib-l", 0).await.unwrap();
        let acked = page.next;
        branch
            .person_outbox_page("library:lib-l", acked)
            .await
            .unwrap();
        branch
            .reconcile_person_links(chrono::Utc::now())
            .await
            .unwrap();
        let gone: Vec<PersonRecord> =
            held_records(outgoing(&branch, "lib-b", "library:lib-l").await)
                .into_iter()
                .filter(|r| r.record.is_tombstone())
                .collect();
        assert_eq!(gone.len(), 1, "{name}: {gone:?}");
        deliver(&lib, "lib-l", "node:n1", l_user, &gone)
            .await
            .unwrap();
        lib.apply_pending_person_records(None).await.unwrap();
        assert!(held_elsewhere(&lib, l_user).await.is_empty(), "{name}");
    }
}

#[tokio::test]
async fn leaving_keeps_a_row_a_newer_record_of_another_key_wrote() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON39").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON39").await;
        let catalog = "E0123456789ABCDEFGHJKMNPQRT";
        lib.set_entity_catalog_id("edition", &l_edition, catalog)
            .await
            .unwrap();
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        lib.bind_person_link("node:n2", l_user).await.unwrap();
        // Over one link the book is named by its store id only.
        let record = sent_progress(&branch, b_user, &b_edition, 120_000).await;
        deliver(
            &lib,
            "lib-l",
            "node:n1",
            l_user,
            std::slice::from_ref(&record),
        )
        .await
        .unwrap();
        assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
        // Over another, a newer record names it by its catalog id too: a
        // record of another key, written onto the same row.
        let mut newer = record.clone();
        newer.hlc.ms += 1;
        if let PersonState::Progress {
            edition,
            state: Some(progress),
        } = &mut newer.record
        {
            edition.catalog = Some(catalog.into());
            progress.position_ms = 300_000;
        }
        assert_ne!(newer.record.key(), record.record.key(), "{name}");
        deliver(&lib, "lib-l", "node:n2", l_user, &[newer])
            .await
            .unwrap();
        assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
        // Leaving the first link does not take back the second's write.
        lib.forget_person_link("node:n1").await.unwrap();
        let progress = lib
            .edition_progress(l_user, &l_edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(progress.position.get(), 300_000, "{name}");
    }
}

#[tokio::test]
async fn an_idle_card_link_is_let_go_and_keeps_what_it_brought_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, b_edition, _) = library(profile, "B0PERSON40").await;
        let (lib, l_user, l_edition, _) = library(profile, "B0PERSON40").await;
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        let link = format!("clerk:{l_user}:lib-b");
        lib.bind_person_link(&link, l_user).await.unwrap();
        lib.bind_person_link("node:n9", l_user).await.unwrap();
        let record = sent_progress(&branch, b_user, &b_edition, 60_000).await;
        deliver(&lib, "lib-l", &link, l_user, std::slice::from_ref(&record))
            .await
            .unwrap();
        assert_eq!(lib.apply_pending_person_records(None).await.unwrap(), 1);
        let now = chrono::Utc::now();
        lib.touch_person_link(&link, now).await.unwrap();
        // Used within the month: kept.
        let soon = now + chrono::Duration::days(PERSON_IDLE_LINK_DAYS - 1);
        assert_eq!(
            lib.retire_idle_person_links("clerk:", soon).await.unwrap(),
            0,
            "{name}"
        );
        let later = now + chrono::Duration::days(PERSON_IDLE_LINK_DAYS + 1);
        assert_eq!(
            lib.retire_idle_person_links("clerk:", later).await.unwrap(),
            1,
            "{name}"
        );
        assert!(lib.person_link(&link).await.unwrap().is_none(), "{name}");
        // Another kind of link is never let go this way.
        assert!(
            lib.person_link("node:n9").await.unwrap().is_some(),
            "{name}"
        );
        // What the card brought stays.
        let progress = lib
            .edition_progress(l_user, &l_edition)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(progress.position.get(), 60_000, "{name}");
        // A small page holds at least one record.
        let page = lib
            .person_outbox_page_within("node:n9", 0, 1)
            .await
            .unwrap();
        assert_eq!(page.records.len(), 1, "{name}: {page:?}");
    }
}

/// The notified records `page` carries.
fn notified_records(page: PersonOutboxPage) -> Vec<PersonRecord> {
    page.records
        .into_iter()
        .filter(|r| r.record.kind() == PersonKind::Notified)
        .collect()
}

#[tokio::test]
async fn a_follow_notice_crosses_and_waits_for_its_book_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, b_user, _, b_work) = library(profile, "B0PERSON40").await;
        // The library does not know the book yet.
        let (lib, l_user, _, _) = library(profile, "B0PERSON41").await;
        // A notice from before the link is seeded when the link is bound.
        branch
            .record_follow_notices(b_user, std::slice::from_ref(&b_work))
            .await
            .unwrap();
        assert!(!branch.person_has_links(b_user).await.unwrap(), "{name}");
        branch
            .bind_person_link("library:lib-l", b_user)
            .await
            .unwrap();
        lib.bind_person_link("node:n1", l_user).await.unwrap();
        assert!(branch.person_has_links(b_user).await.unwrap(), "{name}");
        let sent = notified_records(outgoing(&branch, "lib-b", "library:lib-l").await);
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");
        assert!(!sent[0].record.is_tombstone(), "{name}");
        deliver(&lib, "lib-l", "node:n1", l_user, &sent)
            .await
            .unwrap();
        // Unknown here: it waits for the book.
        assert_eq!(
            lib.apply_pending_person_records(None).await.unwrap(),
            0,
            "{name}"
        );
        // The library learns of the book; the waiting notice lands on it.
        let mut book =
            crate::NewBook::minimal("B0PERSON40", "riley-acct", "us", "Title B0PERSON40");
        book.length_minutes = Some(600);
        let record = lib.upsert_book(&book).await.unwrap();
        let l_work = lib
            .work_of_holding(&record.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            lib.apply_pending_person_records(Some(l_user))
                .await
                .unwrap(),
            1,
            "{name}"
        );
        let asked = vec![l_work.clone(), "no-such-work".to_string()];
        assert_eq!(
            lib.notified_works(l_user, &asked).await.unwrap(),
            BTreeSet::from([l_work.clone()]),
            "{name}"
        );
        // Not echoed back; and a second notice here changes nothing.
        lib.record_follow_notices(l_user, std::slice::from_ref(&l_work))
            .await
            .unwrap();
        let echo = notified_records(outgoing(&lib, "lib-l", "node:n1").await);
        assert!(echo.is_empty(), "{name}: {echo:?}");
        // Leaving takes back what crossed.
        lib.forget_person_link("node:n1").await.unwrap();
        assert!(
            lib.notified_works(l_user, &asked).await.unwrap().is_empty(),
            "{name}"
        );
    }
}

/// One library of a linked pair: its store, the person, the title's
/// edition and its work.
type Side = (LibraryStore, i64, String, String);

/// Two linked libraries that both hold the title `asin`: the branch
/// (linked as `library:lib-l`), then the library (as `node:n1`).
async fn linked(profile: Profile, asin: &str) -> (Side, Side) {
    let branch = library(profile, asin).await;
    let lib = library(profile, asin).await;
    branch
        .0
        .bind_person_link("library:lib-l", branch.1)
        .await
        .unwrap();
    lib.0.bind_person_link("node:n1", lib.1).await.unwrap();
    (branch, lib)
}

/// Wall-clock milliseconds, for passes that keep real change times.
fn wall_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap()
}

/// Turns the branch's local writes into records, delivers them to the
/// library and writes them there; answers the records sent.
async fn cross(branch: &Side, lib: &Side) -> Vec<PersonRecord> {
    branch
        .0
        .materialize_person_changes("lib-b", wall_ms())
        .await
        .unwrap();
    let page = branch
        .0
        .person_outbox_page("library:lib-l", 0)
        .await
        .unwrap();
    branch
        .0
        .person_outbox_page("library:lib-l", page.next)
        .await
        .unwrap();
    assert_eq!(
        bookclerk_node_proto::person_records_problem(&page.records, wall_ms()),
        None
    );
    lib.0
        .materialize_person_changes("lib-l", wall_ms())
        .await
        .unwrap();
    lib.0
        .receive_person_records("node:n1", lib.1, &page.records)
        .await
        .unwrap();
    lib.0.apply_pending_person_records(None).await.unwrap();
    page.records
}

/// What the library would send back to the branch.
async fn echo(lib: &Side) -> Vec<PersonRecord> {
    lib.0
        .materialize_person_changes("lib-l", wall_ms())
        .await
        .unwrap();
    lib.0
        .person_outbox_page("node:n1", 0)
        .await
        .unwrap()
        .records
}

/// The stored title-state row, with its change times.
async fn state_row(side: &Side) -> crate::entities::user_title_state::Model {
    crate::entities::user_title_state::Entity::find_by_id((side.1, side.3.clone()))
        .one(side.0.db())
        .await
        .unwrap()
        .expect("title state")
}

/// A stored time in unix milliseconds.
fn stored_ms(text: Option<&str>) -> Option<i64> {
    text.map(|t| {
        chrono::DateTime::parse_from_rfc3339(t)
            .unwrap()
            .timestamp_millis()
    })
}

#[tokio::test]
async fn reading_status_and_days_cross_with_their_change_times_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, lib) = linked(profile, "B0PERSON40").await;
        branch
            .0
            .edit_user_title_state(
                branch.1,
                &branch.3,
                &UserStateEdit {
                    reading_status: FieldEdit::Set(crate::models::ReadingShelf::Reading),
                    started_on: FieldEdit::Set("2026-02-28".into()),
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let sent = cross(&branch, &lib).await;
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");

        let (from, to) = (state_row(&branch).await, state_row(&lib).await);
        assert_eq!(to.reading_status.as_deref(), Some("reading"), "{name}");
        assert_eq!(to.started_on.as_deref(), Some("2026-02-28"), "{name}");
        assert_eq!(to.finished_on, None, "{name}");
        // The sender's change times, not the time the record arrived; a
        // field nobody set stays undated.
        assert_eq!(
            stored_ms(to.reading_status_changed_at.as_deref()),
            stored_ms(from.reading_status_changed_at.as_deref()),
            "{name}"
        );
        assert_eq!(
            stored_ms(to.reading_dates_changed_at.as_deref()),
            stored_ms(from.reading_dates_changed_at.as_deref()),
            "{name}"
        );
        assert_eq!(to.finished_changed_at, None, "{name}");
        assert_eq!(to.ratings_changed_at, None, "{name}");
        assert!(echo(&lib).await.is_empty(), "{name}");

        // Taking the work off its shelf crosses as a cleared state.
        branch
            .0
            .edit_user_title_state(
                branch.1,
                &branch.3,
                &UserStateEdit {
                    reading_status: FieldEdit::Clear,
                    started_on: FieldEdit::Clear,
                    ..UserStateEdit::default()
                },
            )
            .await
            .unwrap();
        let sent = cross(&branch, &lib).await;
        assert!(sent.iter().all(|r| r.record.is_tombstone()), "{name}");
        let cleared = state_row(&lib).await;
        assert_eq!(cleared.reading_status, None, "{name}");
        assert_eq!(cleared.started_on, None, "{name}");
        assert!(cleared.reading_status_changed_at.is_some(), "{name}");
    }
}

#[tokio::test]
async fn a_review_and_its_removal_cross_under_every_profile() {
    use crate::Review;
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, lib) = linked(profile, "B0PERSON41").await;
        let review = Review {
            title: Some("Loved it".into()),
            text: "First line.\n\nSecond\u{b}line.".into(),
        };
        branch
            .0
            .write_user_review(branch.1, &branch.3, Some(&review), Some(true))
            .await
            .unwrap();
        let sent = cross(&branch, &lib).await;
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");
        let copied = lib
            .0
            .user_review(lib.1, &lib.3)
            .await
            .unwrap()
            .expect("review");
        assert_eq!(copied.review.title.as_deref(), Some("Loved it"), "{name}");
        assert_eq!(copied.review.text, "First line.\n\nSecond line.", "{name}");
        assert!(copied.post_to_store, "{name}");
        assert!(echo(&lib).await.is_empty(), "{name}");

        // The choice about posting crosses on its own, and an edit made
        // with the title state crosses too.
        branch
            .0
            .edit_title_state_and_review(
                branch.1,
                &branch.3,
                &UserStateEdit {
                    rating_overall: FieldEdit::Set(4.5),
                    ..UserStateEdit::default()
                },
                Some((Some(&review), Some(false))),
            )
            .await
            .unwrap();
        assert_eq!(cross(&branch, &lib).await.len(), 2, "{name}");
        let kept = lib.0.user_review(lib.1, &lib.3).await.unwrap().unwrap();
        assert!(!kept.post_to_store, "{name}");

        branch
            .0
            .write_user_review(branch.1, &branch.3, None, None)
            .await
            .unwrap();
        let sent = cross(&branch, &lib).await;
        assert!(
            sent.iter().any(|r| r.record.is_tombstone()),
            "{name}: {sent:?}"
        );
        assert!(
            lib.0.user_review(lib.1, &lib.3).await.unwrap().is_none(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_review_from_before_the_link_crosses_and_leaves_with_it() {
    let branch = library(Profile::FirstParty, "B0PERSON42").await;
    let lib = library(Profile::FirstParty, "B0PERSON42").await;
    let review = crate::Review {
        title: None,
        text: "Written before the link.".into(),
    };
    branch
        .0
        .write_user_review(branch.1, &branch.3, Some(&review), None)
        .await
        .unwrap();
    branch
        .0
        .bind_person_link("library:lib-l", branch.1)
        .await
        .unwrap();
    lib.0.bind_person_link("node:n1", lib.1).await.unwrap();
    cross(&branch, &lib).await;
    assert!(lib.0.user_review(lib.1, &lib.3).await.unwrap().is_some());
    lib.0.forget_person_link("node:n1").await.unwrap();
    assert!(lib.0.user_review(lib.1, &lib.3).await.unwrap().is_none());
}

#[tokio::test]
async fn a_position_carries_its_language_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let (branch, lib) = linked(profile, "B0PERSON43").await;
        let place = |position, duration| EditionProgressEdit {
            position: Some(ms(position)),
            duration,
            finished: Some(false),
        };
        // The library was on another language's timeline.
        lib.0
            .set_edition_progress(lib.1, &lib.2, None, &place(5_000, Some(ms(36_000_000))))
            .await
            .unwrap();
        lib.0
            .materialize_person_changes("lib-l", wall_ms())
            .await
            .unwrap();
        set_language(&lib, "de").await;
        set_language_of_a_new_place(&branch, &place(120_000, Some(ms(36_000_000))), "fr").await;
        cross(&branch, &lib).await;
        let copied = lib
            .0
            .edition_progress(lib.1, &lib.2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(copied.position.get(), 120_000, "{name}");
        assert_eq!(copied.language.as_deref(), Some("fr"), "{name}");
        // A position measured on no named language replaces the language.
        set_language_of_a_new_place(&branch, &place(180_000, Some(ms(36_000_000))), "").await;
        cross(&branch, &lib).await;
        let copied = lib
            .0
            .edition_progress(lib.1, &lib.2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(copied.position.get(), 180_000, "{name}");
        assert_eq!(copied.language, None, "{name}");
    }
}

/// Labels the stored position with `language`, as a play session does.
async fn set_language(side: &Side, language: &str) {
    side.0
        .db()
        .execute_unprepared(&format!(
            "UPDATE edition_progress SET language = '{language}' \
             WHERE user_id = {} AND edition_id = '{}'",
            side.1, side.2
        ))
        .await
        .unwrap();
}

/// Stores a new place measured in `language`.
async fn set_language_of_a_new_place(side: &Side, edit: &EditionProgressEdit, language: &str) {
    side.0
        .set_edition_progress(side.1, &side.2, None, edit)
        .await
        .unwrap();
    set_language(side, language).await;
}

#[tokio::test]
async fn a_waiting_finish_does_not_undo_a_newer_reading_status() {
    use crate::models::ReadingShelf;
    let (branch, lib) = linked(Profile::FirstParty, "B0PERSON44").await;
    branch
        .0
        .set_edition_progress(
            branch.1,
            &branch.2,
            Some(&branch.3),
            &EditionProgressEdit {
                position: Some(ms(36_000_000)),
                duration: Some(ms(36_000_000)),
                finished: Some(true),
            },
        )
        .await
        .unwrap();
    branch
        .0
        .materialize_person_changes("lib-b", wall_ms())
        .await
        .unwrap();
    let finish = branch
        .0
        .person_outbox_page("library:lib-l", 0)
        .await
        .unwrap()
        .records;
    let (progress, _): (Vec<_>, Vec<_>) = finish
        .into_iter()
        .partition(|r| r.record.kind() == PersonKind::Progress);
    // Changed since: the person put the book down for good.
    branch
        .0
        .edit_user_title_state(
            branch.1,
            &branch.3,
            &UserStateEdit {
                is_finished: Some(false),
                reading_status: FieldEdit::Set(ReadingShelf::DidNotFinish),
                ..UserStateEdit::default()
            },
        )
        .await
        .unwrap();
    let state: Vec<_> = {
        branch
            .0
            .materialize_person_changes("lib-b", wall_ms())
            .await
            .unwrap();
        branch
            .0
            .person_outbox_page("library:lib-l", 0)
            .await
            .unwrap()
            .records
            .into_iter()
            .filter(|r| r.record.kind() == PersonKind::TitleState)
            .collect()
    };
    // The newer title state lands first, the older position after it.
    for records in [state, progress] {
        lib.0
            .receive_person_records("node:n1", lib.1, &records)
            .await
            .unwrap();
        assert_eq!(lib.0.apply_pending_person_records(None).await.unwrap(), 1);
    }
    assert!(lib
        .0
        .edition_progress(lib.1, &lib.2)
        .await
        .unwrap()
        .is_some_and(|p| p.is_finished));
    let row = state_row(&lib).await;
    assert_eq!(row.is_finished, 0);
    assert_eq!(row.reading_status.as_deref(), Some("did_not_finish"));
}

#[tokio::test]
async fn a_review_pulled_from_a_store_crosses_and_so_does_its_removal() {
    use super::super::personal_merge::PersonalPull;
    let (branch, lib) = linked(Profile::FirstParty, "B0PERSON45").await;
    for review in [
        Some(crate::Review {
            title: None,
            text: "Written at the store.".into(),
        }),
        None,
    ] {
        let titles = branch
            .0
            .personal_sync_titles("audible", "riley-acct", branch.1, None)
            .await
            .unwrap();
        let pull = PersonalPull {
            review: Some(review.clone()),
            ..PersonalPull::default()
        };
        let written = branch
            .0
            .apply_personal_pull(
                branch.1,
                crate::ChangeOrigin::Store("audible"),
                &titles[0],
                &pull,
            )
            .await
            .unwrap();
        assert!(written.review, "{review:?}");
        assert_eq!(cross(&branch, &lib).await.len(), 1, "{review:?}");
        let copied = lib.0.user_review(lib.1, &lib.3).await.unwrap();
        assert_eq!(copied.map(|r| r.review), review);
    }
}

#[tokio::test]
async fn a_place_in_another_language_does_not_claim_the_catalog_runtime() {
    let (branch, _) = linked(Profile::FirstParty, "B0PERSON46").await;
    branch
        .0
        .db()
        .execute_unprepared("UPDATE expressions SET language = 'en'")
        .await
        .unwrap();
    let place = EditionProgressEdit {
        position: Some(ms(120_000)),
        duration: None,
        finished: Some(false),
    };
    for (language, runtime) in [("en", Some(36_000_000)), ("fr", None)] {
        set_language_of_a_new_place(&branch, &place, language).await;
        branch
            .0
            .materialize_person_changes("lib-b", wall_ms())
            .await
            .unwrap();
        let sent = branch
            .0
            .person_outbox_page("library:lib-l", 0)
            .await
            .unwrap()
            .records;
        match &sent[0].record {
            PersonState::Progress {
                state: Some(state), ..
            } => {
                assert_eq!(state.language.as_deref(), Some(language));
                assert_eq!(state.duration_ms, runtime, "{language}");
            }
            other => panic!("not progress: {other:?}"),
        }
    }
}
