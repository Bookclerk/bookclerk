//! Follows under every database profile: one per series or person, merges
//! resolved on read, new titles found by when the library first knew them.

use bookclerk_resolve as resolve;
use chrono::{Duration, Utc};
use sea_orm::{EntityTrait as _, QueryFilter as _};

use super::{FollowChoice, FollowKind, MAX_FOLLOWS};
use crate::store::{DiscoverSubject, LibraryStore};
use crate::test_support::Profile;
use crate::ChangeOrigin;

/// A store over a fresh in-memory library under `profile`.
async fn store_under(profile: Profile) -> LibraryStore {
    crate::test_support::sqlite::memory(profile)
        .await
        .into_store()
}

/// Book `n` of The Expanse at Audible US, with the series' and author's
/// store ids.
fn expanse(product: &str, title: &str, n: &str) -> resolve::Listing {
    let draft = resolve::ListingDraft {
        plugin_key: "audible".into(),
        marketplace: Some("us".into()),
        product_id: product.into(),
        work_kind: Some(resolve::WorkKind::Book),
        expression_kind: Some(resolve::ExpressionKind::Narration),
        media_kind: Some(resolve::MediaKind::Audio),
        language: Some("en".into()),
        title: title.into(),
        credits: vec![(
            "James S. A. Corey".into(),
            resolve::CreditRole::Author,
            None,
        )],
        series: vec![("The Expanse".into(), Some(n.into()))],
        store_ids: vec![
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: "The Expanse".into(),
                value: "SER-EXP".into(),
            },
            resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Contributor),
                name: "James S. A. Corey".into(),
                value: "AU-COREY".into(),
            },
        ],
        ..resolve::ListingDraft::default()
    };
    resolve::Listing::from_draft(&draft).unwrap()
}

/// The id of the only series.
async fn the_series(store: &LibraryStore) -> String {
    crate::entities::series::Entity::find()
        .one(store.db())
        .await
        .unwrap()
        .unwrap()
        .id
}

/// The follow events published so far, oldest first: each one's type and
/// payload.
async fn follow_events(store: &LibraryStore) -> Vec<(String, serde_json::Value)> {
    use sea_orm::{ColumnTrait as _, QueryOrder as _};
    crate::entities::domain_events::Entity::find()
        .filter(crate::entities::domain_events::Column::EventType.starts_with("follow_"))
        .order_by_asc(crate::entities::domain_events::Column::OccurredAt)
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.event_type, serde_json::from_str(&e.payload).unwrap()))
        .collect()
}

#[tokio::test]
async fn a_follow_is_kept_once_and_announced() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "1"))
            .await
            .unwrap();
        let series = the_series(&store).await;
        let subject = DiscoverSubject::User(7);

        let unknown = store
            .set_follow(
                &subject,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: "nope",
                    notify: Some(true),
                    wish_track: None,
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert!(unknown.is_none(), "{profile:?}");

        let follow = store
            .set_follow(
                &subject,
                Some(3),
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: Some(true),
                    wish_track: Some("narration:full:en"),
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .expect("the series exists");
        let owed = follow.backlog.expect("the track's entries are owed");
        assert_eq!(owed.track, "narration:full:en");
        assert_eq!(owed.entity_id, series);
        let follow = follow.follow;
        assert_eq!(follow.name, "The Expanse");
        assert_eq!(follow.wish_track.as_deref(), Some("narration:full:en"));
        // Following again changes the follow rather than adding one.
        let changed = store
            .set_follow(
                &subject,
                Some(3),
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: Some(false),
                    wish_track: None,
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(changed.backlog, None, "no track, nothing owed");
        assert_eq!(changed.follow.created_at, follow.created_at, "{profile:?}");
        let listed = store.list_follows(&subject).await.unwrap();
        assert_eq!(listed.len(), 1, "{profile:?}");
        assert!(!listed[0].notify);
        assert_eq!(listed[0].wish_track, None);
        // Someone else follows nothing.
        assert!(store
            .list_follows(&DiscoverSubject::Operator)
            .await
            .unwrap()
            .is_empty());
        let rows = store.follows_page(None, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].subject_key, "user:7");
        assert_eq!(rows[0].identity_id, Some(3));

        assert!(store
            .remove_follow(&subject, FollowKind::Series, &series, ChangeOrigin::Patron)
            .await
            .unwrap());
        assert!(!store
            .remove_follow(&subject, FollowKind::Series, &series, ChangeOrigin::Patron)
            .await
            .unwrap());
        assert!(store.list_follows(&subject).await.unwrap().is_empty());
        let events = follow_events(&store).await;
        let types: Vec<&str> = events.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            types,
            [
                crate::FOLLOW_ADDED,
                crate::FOLLOW_UPDATED,
                crate::FOLLOW_REMOVED
            ],
            "{profile:?}"
        );
        for (event, payload) in &events {
            assert_eq!(payload["subjectKey"], "user:7", "{profile:?} {event}");
            assert_eq!(payload["entityKind"], "series", "{profile:?} {event}");
            assert_eq!(payload["entityId"], series, "{profile:?} {event}");
            assert_eq!(payload["name"], "The Expanse", "{profile:?} {event}");
        }
    }
}

#[tokio::test]
async fn a_followed_series_lists_its_works_and_finds_the_new_ones() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "1"))
            .await
            .unwrap();
        let series = the_series(&store).await;
        let before = Utc::now() - Duration::milliseconds(1);
        // Taken after book 1 was known, so book 2 alone is new.
        let seen = Utc::now();
        store
            .record_catalog_listing(&expanse("B2", "Caliban's War", "2"))
            .await
            .unwrap();

        let followed = store
            .followed_works(FollowKind::Series, &series)
            .await
            .unwrap()
            .expect("the series exists");
        assert_eq!(followed.work_ids.len(), 2, "{profile:?}");
        assert_eq!(followed.keys.len(), 1);
        assert_eq!(followed.keys[0].value, "SER-EXP");
        let new = store
            .works_known_after(&followed.work_ids, seen, chrono::Utc::now())
            .await
            .unwrap();
        assert_eq!(new.len(), 1, "{profile:?}");
        assert_eq!(new.iter().next(), followed.work_ids.get(1));
        let both = store
            .works_known_after(
                &followed.work_ids,
                before - Duration::hours(1),
                chrono::Utc::now(),
            )
            .await
            .unwrap();
        assert_eq!(both.len(), 2);
        // A title known after the check began is left to the next one.
        let by_seen = store
            .works_known_after(&followed.work_ids, before - Duration::hours(1), seen)
            .await
            .unwrap();
        assert_eq!(by_seen.len(), 1, "{profile:?}");
        assert!(store
            .followed_works(FollowKind::Author, "nope")
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
async fn a_person_keeps_a_bounded_number_of_follows() {
    let store = store_under(Profile::FirstParty).await;
    store
        .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "1"))
        .await
        .unwrap();
    let series = the_series(&store).await;
    let subject = DiscoverSubject::Portal(4);
    // Fill the person's follows to the limit with rows of their own.
    use sea_orm::ActiveValue::Set;
    let now = Utc::now().to_rfc3339();
    let rows: Vec<_> = (0..MAX_FOLLOWS)
        .map(|i| crate::entities::patron_follows::ActiveModel {
            subject_key: Set(subject.key()),
            identity_id: Set(Some(4)),
            entity_kind: Set("author".into()),
            entity_id: Set(format!("person-{i}")),
            notify: Set(1),
            wish_track: Set(None),
            wish_backlog_since: Set(None),
            seen_at: Set(now.clone()),
            created_at: Set(now.clone()),
            updated_at: Set(now.clone()),
        })
        .collect();
    for chunk in rows.chunks(100) {
        crate::entities::patron_follows::Entity::insert_many(chunk.to_vec())
            .exec(store.db())
            .await
            .unwrap();
    }
    let refused = store
        .set_follow(
            &subject,
            Some(4),
            &FollowChoice {
                kind: FollowKind::Series,
                id: &series,
                notify: Some(true),
                wish_track: None,
            },
            ChangeOrigin::Patron,
        )
        .await;
    assert!(matches!(refused, Err(crate::LibraryError::Invalid(_))));
}

#[tokio::test]
async fn a_followed_track_is_wished_for_once() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for (product, title, n) in [("B1", "Leviathan Wakes", "1"), ("B2", "Caliban's War", "2")] {
            store
                .record_catalog_listing(&expanse(product, title, n))
                .await
                .unwrap();
        }
        let series = the_series(&store).await;
        let works = store
            .followed_works(FollowKind::Series, &series)
            .await
            .unwrap()
            .unwrap()
            .work_ids;
        // Another track wishes for nothing.
        assert_eq!(
            store
                .wish_followed_track(None, &works, "dramatisation:full:en", None, 10)
                .await
                .unwrap(),
            0
        );
        // The entry first in the order the helper reads them (by id), so
        // the limited call below must skip it to make its one wish.
        let first = works.iter().min().expect("works").clone();
        let only_second = std::collections::BTreeSet::from([first]);
        assert_eq!(
            store
                .wish_followed_track(None, &works, "narration:full:en", Some(&only_second), 10)
                .await
                .unwrap(),
            1,
            "{profile:?}"
        );
        // The limit counts wishes made: the entry wished for already does
        // not use it up.
        assert_eq!(
            store
                .wish_followed_track(None, &works, "narration:full:en", None, 1)
                .await
                .unwrap(),
            1,
            "{profile:?}"
        );
        assert_eq!(
            store
                .wish_followed_track(None, &works, "narration:full:en", None, 10)
                .await
                .unwrap(),
            0
        );
        let wishes = store.list_wishlist(None).await.unwrap();
        assert_eq!(wishes.len(), 2, "{profile:?}");
        assert!(wishes
            .iter()
            .all(|w| w.recording.as_ref().map(crate::RecordingTrack::key)
                == Some("narration:full:en".into())));
    }
}

/// Records that the series `loser` merged into `survivor`.
async fn merge_series(store: &LibraryStore, loser: &str, survivor: &str) {
    use sea_orm::{ActiveModelTrait as _, ActiveValue::Set};
    crate::entities::entity_merges::ActiveModel {
        id: Set(format!("merge-{loser}")),
        kind: Set("series".into()),
        loser_id: Set(loser.into()),
        survivor_id: Set(survivor.into()),
        merged_at: Set(Utc::now().to_rfc3339()),
    }
    .insert(store.db())
    .await
    .unwrap();
}

/// Stores a follow of the series `id` for `subject` directly, as one made
/// before a merge.
async fn stored_follow(store: &LibraryStore, subject: &DiscoverSubject, id: &str, at: &str) {
    use sea_orm::ActiveValue::Set;
    crate::entities::patron_follows::Entity::insert(crate::entities::patron_follows::ActiveModel {
        subject_key: Set(subject.key()),
        identity_id: Set(Some(9)),
        entity_kind: Set("series".into()),
        entity_id: Set(id.into()),
        notify: Set(1),
        wish_track: Set(Some("narration:full:en".into())),
        wish_backlog_since: Set(None),
        seen_at: Set(at.into()),
        created_at: Set(at.into()),
        updated_at: Set(at.into()),
    })
    .exec_without_returning(store.db())
    .await
    .unwrap();
}

/// The stored rows of `subject`'s follows.
async fn stored_rows(
    store: &LibraryStore,
    subject: &DiscoverSubject,
) -> Vec<crate::entities::patron_follows::Model> {
    use sea_orm::ColumnTrait as _;
    crate::entities::patron_follows::Entity::find()
        .filter(crate::entities::patron_follows::Column::SubjectKey.eq(subject.key()))
        .all(store.db())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_follow_under_a_merged_id_is_changed_and_removed_as_one() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "1"))
            .await
            .unwrap();
        let series = the_series(&store).await;
        let subject = DiscoverSubject::User(7);
        // Followed under two ids that a merge has since made one.
        stored_follow(&store, &subject, "old-a", "2026-01-01T00:00:00.000000Z").await;
        stored_follow(&store, &subject, "old-b", "2026-02-01T00:00:00.000000Z").await;
        merge_series(&store, "old-a", &series).await;
        merge_series(&store, "old-b", &series).await;
        assert_eq!(store.list_follows(&subject).await.unwrap().len(), 1);
        // The check reads the row the list shows: the oldest.
        let effective = store
            .effective_follow_row(&subject.key(), FollowKind::Series, &series)
            .await
            .unwrap()
            .expect("followed");
        assert_eq!(effective.entity_id, "old-a", "{profile:?}");

        // Changing it through the survivor folds both rows into one, keeps
        // the oldest time and the stored identity.
        let set = store
            .set_follow(
                &subject,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: Some(false),
                    wish_track: Some("narration:full:en"),
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(set.backlog, None, "the track had started before");
        assert_eq!(set.follow.created_at, "2026-01-01T00:00:00.000000Z");
        let rows = stored_rows(&store, &subject).await;
        assert_eq!(rows.len(), 1, "{profile:?}");
        assert_eq!(rows[0].entity_id, series);
        assert_eq!(rows[0].identity_id, Some(9), "None keeps the identity");
        assert_eq!(rows[0].notify, 0);
        // Setting only the track keeps how it notifies.
        let kept = store
            .set_follow(
                &subject,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: None,
                    wish_track: Some("narration:full:en"),
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap();
        assert!(!kept.follow.notify, "{profile:?}");
        assert_eq!(stored_rows(&store, &subject).await[0].notify, 0);

        // Folding into a newer row under the survivor keeps the oldest
        // row's settings, the follow the list showed.
        let other = DiscoverSubject::User(8);
        stored_follow(&store, &other, "old-e", "2026-01-01T00:00:00.000000Z").await;
        stored_follow(&store, &other, &series, "2026-05-01T00:00:00.000000Z").await;
        merge_series(&store, "old-e", &series).await;
        {
            use sea_orm::sea_query::Expr;
            use sea_orm::ColumnTrait as _;
            crate::entities::patron_follows::Entity::update_many()
                .col_expr(
                    crate::entities::patron_follows::Column::Notify,
                    Expr::value(0),
                )
                .filter(crate::entities::patron_follows::Column::EntityId.eq("old-e"))
                .exec(store.db())
                .await
                .unwrap();
        }
        {
            use sea_orm::sea_query::Expr;
            use sea_orm::ColumnTrait as _;
            // The older row had not started wishing; the newer one had.
            crate::entities::patron_follows::Entity::update_many()
                .col_expr(
                    crate::entities::patron_follows::Column::WishTrack,
                    Expr::value(Option::<String>::None),
                )
                .filter(crate::entities::patron_follows::Column::EntityId.eq("old-e"))
                .exec(store.db())
                .await
                .unwrap();
        }
        let folded = store
            .set_follow(
                &other,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: None,
                    wish_track: Some("narration:full:en"),
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap();
        assert!(!folded.follow.notify, "{profile:?}");
        assert!(
            folded.backlog.is_some(),
            "the oldest row's track decides whether wishing started"
        );
        let rows = stored_rows(&store, &other).await;
        assert_eq!(rows.len(), 1, "{profile:?}");
        assert_eq!(rows[0].notify, 0, "{profile:?}");
        assert_eq!(rows[0].seen_at, "2026-01-01T00:00:00.000000Z");

        // A follow left under a merged id is removed through the survivor.
        stored_follow(&store, &subject, "old-c", "2026-03-01T00:00:00.000000Z").await;
        merge_series(&store, "old-c", &series).await;
        assert!(store
            .remove_follow(&subject, FollowKind::Series, &series, ChangeOrigin::Patron)
            .await
            .unwrap());
        assert!(
            stored_rows(&store, &subject).await.is_empty(),
            "{profile:?}"
        );
        assert!(store
            .effective_follow_row(&subject.key(), FollowKind::Series, &series)
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
async fn a_follow_seen_time_only_moves_forward() {
    let store = store_under(Profile::FirstParty).await;
    store
        .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "1"))
        .await
        .unwrap();
    let series = the_series(&store).await;
    let subject = DiscoverSubject::User(7);
    stored_follow(&store, &subject, &series, "2026-06-01T00:00:00.000000Z").await;
    let row = store.follows_page(None, 10).await.unwrap().remove(0);
    let later = chrono::DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    store.mark_follow_seen(&row, later).await.unwrap();
    // A check that started earlier but finished later leaves it.
    store
        .mark_follow_seen(&row, later - Duration::days(10))
        .await
        .unwrap();
    let after = store.follows_page(None, 10).await.unwrap().remove(0);
    assert_eq!(after.seen_at, later);
}

/// A backlog that stops part way is owed until a later pass ends it, and
/// that pass leaves out an entry the person dropped in between.
#[tokio::test]
async fn an_interrupted_backlog_is_finished_without_the_dropped_entries() {
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for (product, title, n) in [
            ("B1", "Leviathan Wakes", "1"),
            ("B2", "Caliban's War", "2"),
            ("B3", "Abaddon's Gate", "3"),
        ] {
            store
                .record_catalog_listing(&expanse(product, title, n))
                .await
                .unwrap();
        }
        let series = the_series(&store).await;
        let works = store
            .followed_works(FollowKind::Series, &series)
            .await
            .unwrap()
            .unwrap()
            .work_ids;
        let subject = DiscoverSubject::Operator;
        let follow = |track: Option<&'static str>| {
            let (store, series, subject) = (&store, &series, &subject);
            async move {
                store
                    .set_follow(
                        subject,
                        None,
                        &FollowChoice {
                            kind: FollowKind::Series,
                            id: series,
                            notify: None,
                            wish_track: track,
                        },
                        ChangeOrigin::Patron,
                    )
                    .await
                    .unwrap()
                    .unwrap()
                    .backlog
            }
        };
        let owed = follow(Some("narration:full:en")).await.expect("owed");
        store
            .db()
            .execute_unprepared(
                "CREATE TRIGGER one_wish BEFORE INSERT ON title_requests \
                 WHEN (SELECT COUNT(*) FROM title_requests) >= 1 \
                 BEGIN SELECT RAISE(ABORT, 'injected wish fault'); END",
            )
            .await
            .unwrap();
        store
            .wish_follow_backlog(None, &works, &owed, 10)
            .await
            .unwrap_err();
        store
            .db()
            .execute_unprepared("DROP TRIGGER one_wish")
            .await
            .unwrap();
        let first = store.list_wishlist(None).await.unwrap();
        assert_eq!(first.len(), 1, "{profile:?}");
        store
            .update_title_request_status(
                &first[0].uuid,
                crate::RequestStatus::Cancelled,
                None,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();

        // The same choice again still owes the same entries, and the check
        // reads them too.
        assert_eq!(follow(Some("narration:full:en")).await, Some(owed.clone()));
        let row = store
            .effective_follow_row(&subject.key(), FollowKind::Series, &series)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.backlog, Some(owed.clone()), "{profile:?}");
        let made = store
            .wish_follow_backlog(None, &works, &owed, 10)
            .await
            .unwrap();
        assert_eq!(made, 2, "{profile:?}");
        let wishes = store.list_wishlist(None).await.unwrap();
        assert!(
            wishes.iter().all(|w| w.work_id != first[0].work_id),
            "{profile:?}: the dropped entry stays dropped"
        );
        assert_eq!(follow(Some("narration:full:en")).await, None);

        // Wishing for nothing owes nothing; starting again owes afresh, and
        // an old pass ending does not settle the new one.
        assert_eq!(follow(None).await, None);
        let again = follow(Some("narration:full:en")).await.expect("owed");
        assert_ne!(again.since, owed.since);
        store.finish_follow_backlog(&owed).await.unwrap();
        assert_eq!(follow(Some("narration:full:en")).await, Some(again));
    }
}

/// What one of two follows a merge joined still owes is found through the
/// follow the list shows, and folding the rows keeps it owed without
/// bringing back what the older follow's person dropped.
#[tokio::test]
async fn a_merged_follow_still_owes_what_either_did() {
    use sea_orm::ColumnTrait as _;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        store
            .record_catalog_listing(&expanse("B1", "Leviathan Wakes", "1"))
            .await
            .unwrap();
        let series = the_series(&store).await;
        let subject = DiscoverSubject::User(7);
        let (older, newer) = ("2026-01-01T00:00:00.000000Z", "2026-02-01T00:00:00.000000Z");
        stored_follow(&store, &subject, "old-a", older).await;
        stored_follow(&store, &subject, "old-b", newer).await;
        crate::entities::patron_follows::Entity::update_many()
            .col_expr(
                crate::entities::patron_follows::Column::WishBacklogSince,
                sea_orm::sea_query::Expr::value(newer),
            )
            .filter(crate::entities::patron_follows::Column::EntityId.eq("old-b"))
            .exec(store.db())
            .await
            .unwrap();
        merge_series(&store, "old-a", &series).await;
        merge_series(&store, "old-b", &series).await;
        let effective = store
            .effective_follow_row(&subject.key(), FollowKind::Series, &series)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effective.entity_id, "old-a", "{profile:?}");
        let owed = effective.backlog.expect("the newer row owes");
        assert_eq!(owed.entity_id, "old-b");
        assert_eq!(owed.since, newer);
        assert_eq!(owed.dropped_since, older);

        // No recording in the track to wish for: still owed.
        assert_eq!(
            store
                .wish_follow_backlog(Some(9), &[], &owed, 10)
                .await
                .unwrap(),
            0
        );
        let set = store
            .set_follow(
                &subject,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: None,
                    wish_track: Some("narration:full:en"),
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap();
        let folded = set.backlog.expect("still owed");
        assert_eq!(folded.entity_id, series);
        assert_eq!(folded.since, older);
        let rows = stored_rows(&store, &subject).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].wish_backlog_since.as_deref(), Some(older));
        store.finish_follow_backlog(&folded).await.unwrap();
        let rows = stored_rows(&store, &subject).await;
        assert_eq!(rows[0].wish_backlog_since, None, "{profile:?}");
    }
}

/// Two passes over one backlog at once, a route still wishing and a check,
/// make each wish once; asking for the whole series brings back a dropped
/// entry all the same.
#[tokio::test]
async fn two_passes_over_one_backlog_wish_once() {
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        // The second entry's store never said its language.
        let mut unsaid = expanse("B2", "Caliban's War", "2");
        unsaid.language = None;
        for listing in [expanse("B1", "Leviathan Wakes", "1"), unsaid] {
            store.record_catalog_listing(&listing).await.unwrap();
        }
        let series = the_series(&store).await;
        let works = store
            .followed_works(FollowKind::Series, &series)
            .await
            .unwrap()
            .unwrap()
            .work_ids;
        let track = "narration:full:en";
        let owed = store
            .set_follow(
                &DiscoverSubject::Operator,
                None,
                &FollowChoice {
                    kind: FollowKind::Series,
                    id: &series,
                    notify: None,
                    wish_track: Some(track),
                },
                ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap()
            .backlog
            .expect("owed");
        let (one, two) = tokio::join!(
            store.wish_follow_backlog(None, &works, &owed, 10),
            store.wish_follow_backlog(None, &works, &owed, 10),
        );
        // A pass that finds the other's wish just made counts it too: the
        // person did not wish for the entry when that pass looked.
        let counted = one.unwrap() + two.unwrap();
        assert!((2..=4).contains(&counted), "{profile:?}: {counted}");
        let wishes = store.list_wishlist(None).await.unwrap();
        assert_eq!(wishes.len(), 2, "{profile:?}: {wishes:?}");

        // Closed, both stay dropped for a pass over the backlog, also the
        // one whose recording names no language.
        store
            .db()
            .execute_unprepared("UPDATE title_requests SET status = 'cancelled'")
            .await
            .unwrap();
        let again = store
            .wish_follow_backlog(None, &works, &owed, 10)
            .await
            .unwrap();
        assert_eq!(again, 0, "{profile:?}");
        let whole = store
            .wish_whole_series(None, &works, track, Some(&owed), 10)
            .await
            .unwrap();
        assert_eq!(whole, 2, "{profile:?}: the person asked for the series");
    }
}
