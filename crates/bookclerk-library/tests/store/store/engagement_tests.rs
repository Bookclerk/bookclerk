//! Exposures, visits and what follows them, under every database profile.

use bookclerk_plugin_abi::{NotificationAlertAction, NotificationAudience, NotificationSeverity};
use chrono::{DateTime, Duration, TimeZone as _, Utc};

use super::discover::DiscoverSubject;
use super::notifications::NotifyQueueLimits;
use super::LibraryStore;
use crate::engagement::{
    attribution_of, weekly_run, Attribution, ConversionKind, EngagementConsent, EngagementSettings,
    OpenedImage, RunTotals, Surface, VisitOutcome, CONVERSION_WINDOW_DAYS,
    ENGAGEMENT_RETENTION_DAYS, MAX_DISCOVER_VISITS, VISIT_WINDOW_DAYS,
};
use crate::models::UserRole;
use crate::notifications::NewNotification;
use crate::test_support::{sqlite::memory, Profile};

/// Room for every job these tests enqueue.
const LIMITS: NotifyQueueLimits = NotifyQueueLimits {
    max_pending: 1_000,
    max_attempts: 3,
};

/// The page every notice here links to.
const LANDING: &str = "/series/se_1";

/// A patron who allows everything.
const ALL: EngagementConsent = EngagementConsent {
    visits: true,
    taste: true,
    opens: true,
};

/// A patron with `consent`.
async fn patron(store: &LibraryStore, name: &str, consent: EngagementConsent) -> i64 {
    let id = store
        .create_user(UserRole::Member, Some(name), None)
        .await
        .unwrap()
        .id;
    store.set_engagement_consent(id, consent).await.unwrap();
    id
}

/// Sends `patron` a follow's notice about `works`, all the way through the
/// follow check's own write; answers what its link says about itself.
async fn notice(store: &LibraryStore, patron: i64, works: &[&str]) -> Attribution {
    use sea_orm::{ActiveValue::Set, EntityTrait as _};
    let subject = DiscoverSubject::User(patron).key();
    let before = "2026-12-01T00:00:00.000000Z".to_string();
    let follow = crate::entities::patron_follows::ActiveModel {
        subject_key: Set(subject.clone()),
        identity_id: Set(None),
        entity_kind: Set("series".into()),
        entity_id: Set("se_1".into()),
        notify: Set(1),
        wish_track: Set(None),
        wish_backlog_since: Set(None),
        seen_at: Set(before.clone()),
        created_at: Set(before.clone()),
        updated_at: Set(before),
    };
    // A second notice in the test comes from the same follow.
    let _ = crate::entities::patron_follows::Entity::insert(follow)
        .exec_without_returning(store.db())
        .await;
    let row = store
        .follows_page(None, 50)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.subject_key == subject)
        .unwrap();
    let new = NewNotification {
        notification_type: "follow_new_title".into(),
        audience: NotificationAudience::Patron,
        severity: NotificationSeverity::Info,
        title: "New from A".into(),
        text: "B".into(),
        link_path: Some(LANDING.into()),
        fields: Vec::new(),
        group_key: None,
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron: Some(patron),
    };
    let works: Vec<String> = works.iter().map(|w| (*w).to_owned()).collect();
    let seen = crate::FollowSeen {
        row,
        at: Utc::now(),
    };
    store
        .route_follow_notification(&new, &works, &seen, LIMITS)
        .await
        .unwrap();
    attribution_of(&new, Utc::now()).unwrap()
}

/// The only run's totals.
async fn totals(store: &LibraryStore) -> RunTotals {
    let mut all = store.engagement_totals(10).await.unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

/// Visits `at` on the page it leads to.
async fn visit(store: &LibraryStore, patron: i64, at: &Attribution) -> VisitOutcome {
    store
        .record_engagement_visit(patron, at, LANDING, Utc::now())
        .await
        .unwrap()
}

/// A notice of one new book in the library is shown by its link too.
#[tokio::test]
async fn a_new_book_notice_records_what_it_showed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let reader = patron(&store, "Ada", ALL).await;
        let new = NewNotification {
            notification_type: "new_books".into(),
            audience: NotificationAudience::Patron,
            severity: NotificationSeverity::Info,
            title: "New book: A".into(),
            text: "B".into(),
            link_path: Some("/books/wk_new".into()),
            fields: Vec::new(),
            group_key: Some("new_book:wk_new".into()),
            alert_action: NotificationAlertAction::None,
            alert_key: None,
            source: String::new(),
            patron: Some(reader),
        };
        store
            .route_new_books(&new, &["wk_new".into()], Duration::days(1), LIMITS)
            .await
            .unwrap()
            .expect("stored");
        let at = attribution_of(&new, Utc::now()).unwrap();
        assert!(
            store.engagement_exposed(reader, &at).await.unwrap(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn nothing_is_recorded_without_consent_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        // Never asked, and the taste choice alone, which visits must back.
        let never = store
            .create_user(UserRole::Member, Some("Ada"), None)
            .await
            .unwrap()
            .id;
        let only_taste = patron(
            &store,
            "Bo",
            EngagementConsent {
                visits: false,
                ..ALL
            },
        )
        .await;
        assert!(!store.engagement_consent(only_taste).await.unwrap().taste);
        for who in [never, only_taste] {
            let at = notice(&store, who, &["wk_1"]).await;
            assert!(!store.engagement_exposed(who, &at).await.unwrap(), "{name}");
            store
                .record_engagement_shown(who, &at, Utc::now())
                .await
                .unwrap();
            assert_eq!(visit(&store, who, &at).await, VisitOutcome::Ignored);
            assert_eq!(
                store
                    .record_discover_visit(who, "similar", "wk_1", Utc::now())
                    .await
                    .unwrap(),
                VisitOutcome::Ignored
            );
        }
        // The library's own switch stops a patron who allows it.
        store
            .set_engagement_settings(EngagementSettings {
                visits: false,
                opens: false,
            })
            .await
            .unwrap();
        let cy = patron(&store, "Cy", ALL).await;
        let at = notice(&store, cy, &["wk_1"]).await;
        assert!(!store.engagement_exposed(cy, &at).await.unwrap(), "{name}");
        assert_eq!(visit(&store, cy, &at).await, VisitOutcome::Ignored);
        assert_eq!(store.engagement_totals(10).await.unwrap(), [], "{name}");
    }
}

#[tokio::test]
async fn a_visit_counts_once_for_the_patron_it_was_sent_to_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        let bo = patron(&store, "Bo", ALL).await;
        let at = notice(&store, ada, &["wk_2", "wk_1"]).await;
        assert!(store.engagement_exposed(ada, &at).await.unwrap());
        // Sent to two addresses, and again: one patron, one page.
        for _ in 0..2 {
            store
                .record_engagement_shown(ada, &at, Utc::now())
                .await
                .unwrap();
        }
        let shown = totals(&store).await;
        assert_eq!(
            (shown.patrons, shown.exposures, shown.visits),
            (1, 1, 0),
            "{name}"
        );
        assert_eq!(shown.surface, Surface::Email);

        // A forwarded link, forged parts and another page count for nobody.
        assert_eq!(visit(&store, bo, &at).await, VisitOutcome::Ignored);
        for forged in [
            Attribution::new("weekly", at.run(), at.placement()),
            Attribution::new(at.campaign(), "2020-w01", at.placement()),
            Attribution::new(at.campaign(), at.run(), "series-se_2"),
        ] {
            assert_eq!(
                visit(&store, ada, &forged.unwrap()).await,
                VisitOutcome::Ignored
            );
        }
        assert_eq!(
            store
                .record_engagement_visit(ada, &at, "/series/se_2", Utc::now())
                .await
                .unwrap(),
            VisitOutcome::Ignored
        );
        assert_eq!(totals(&store).await, shown, "{name}");

        // The page's own patron counts, once, however often it is replayed
        // and however many nodes hear it at the same time.
        let (one, two) = tokio::join!(visit(&store, ada, &at), visit(&store, ada, &at));
        let recorded = VisitOutcome::Recorded {
            works: vec!["wk_1".into(), "wk_2".into()],
        };
        assert_eq!(
            [&one, &two].iter().filter(|o| ***o == recorded).count(),
            1,
            "{name}: {one:?} {two:?}"
        );
        assert_eq!(visit(&store, ada, &at).await, VisitOutcome::Ignored);
        assert_eq!(totals(&store).await.visits, 1, "{name}");
    }
}

#[tokio::test]
async fn an_old_message_no_longer_counts() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let ada = patron(&store, "Ada", ALL).await;
    let at = notice(&store, ada, &["wk_1"]).await;
    let late = Utc::now() + Duration::days(VISIT_WINDOW_DAYS + 1);
    assert_eq!(
        store
            .record_engagement_visit(ada, &at, LANDING, late)
            .await
            .unwrap(),
        VisitOutcome::Ignored
    );
}

#[tokio::test]
async fn what_follows_a_visit_counts_once_for_the_latest_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        let bo = patron(&store, "Bo", ALL).await;
        let now = Utc::now();
        let convert = |user, kind, at: DateTime<Utc>| {
            let store = &store;
            async move {
                store
                    .record_engagement_conversion("wk_1", user, kind, at)
                    .await
                    .unwrap()
            }
        };
        let mail = notice(&store, ada, &["wk_1"]).await;
        notice(&store, bo, &["wk_1"]).await;
        // Nothing was visited yet.
        assert!(convert(Some(ada), ConversionKind::Wishlist, now)
            .await
            .is_empty());
        visit(&store, ada, &mail).await;
        // Then the same book from a shelf: the later visit gets the credit.
        store
            .record_discover_visit(ada, "similar", "wk_1", now + Duration::minutes(5))
            .await
            .unwrap();
        let after = now + Duration::minutes(10);
        let counted = convert(Some(ada), ConversionKind::Wishlist, after).await;
        assert_eq!(counted.len(), 1, "{name}");
        assert_eq!(counted[0].surface, Surface::Discover);
        assert_eq!(counted[0].attribution.placement(), "similar.wk_1");
        assert!(
            convert(Some(ada), ConversionKind::Wishlist, after)
                .await
                .is_empty(),
            "{name}: repeated"
        );
        // Before the later visit, the message was the latest.
        let counted = convert(
            Some(ada),
            ConversionKind::Started,
            now + Duration::minutes(2),
        )
        .await;
        assert_eq!(counted[0].surface, Surface::Email, "{name}");
        // An acquisition is everyone's who visited; Bo did not.
        let counted = convert(None, ConversionKind::Acquisition, after).await;
        assert_eq!(
            counted.iter().map(|c| c.user_id).collect::<Vec<_>>(),
            [ada],
            "{name}"
        );
        assert!(convert(Some(bo), ConversionKind::Finished, after)
            .await
            .is_empty());
        // Nothing new is kept while the administrators have it off.
        let allow = |visits| {
            store.set_engagement_settings(EngagementSettings {
                visits,
                opens: false,
            })
        };
        allow(false).await.unwrap();
        assert!(
            convert(Some(ada), ConversionKind::Finished, after)
                .await
                .is_empty(),
            "{name}: off"
        );
        allow(true).await.unwrap();
        // Too late to follow from the visit.
        let late = after + Duration::days(CONVERSION_WINDOW_DAYS + 1);
        assert!(convert(Some(ada), ConversionKind::Finished, late)
            .await
            .is_empty());

        let all = store.engagement_totals(10).await.unwrap();
        let of = |surface| all.iter().find(|t| t.surface == surface).unwrap();
        let (mail, shelf) = (of(Surface::Email), of(Surface::Discover));
        assert_eq!((mail.visits, mail.wishes, mail.starts), (1, 0, 1), "{name}");
        assert_eq!(
            (
                shelf.visits,
                shelf.wishes,
                shelf.acquisitions,
                shelf.finishes
            ),
            (1, 1, 1, 0),
            "{name}"
        );
    }
}

#[tokio::test]
async fn turning_it_off_forgets_the_person_and_keeps_the_totals_under_every_profile() {
    use sea_orm::{EntityTrait as _, PaginatorTrait as _};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        let at = notice(&store, ada, &["wk_1"]).await;
        visit(&store, ada, &at).await;
        let after = Utc::now() + Duration::seconds(1);
        let subject = DiscoverSubject::User(ada);
        for moves in [true, false] {
            let seeded = store.taste_input_fence(&subject).await.unwrap();
            store
                .record_engagement_conversion("wk_1", Some(ada), ConversionKind::Wishlist, after)
                .await
                .unwrap();
            let now = store.taste_input_fence(&subject).await.unwrap();
            assert_eq!(
                now.subject != seeded.subject,
                moves,
                "{name}: a visit something followed is no seed any more"
            );
        }
        let before = totals(&store).await;
        let fence = store
            .taste_input_fence(&DiscoverSubject::User(ada))
            .await
            .unwrap();
        store
            .set_engagement_consent(ada, EngagementConsent::default())
            .await
            .unwrap();
        let left = crate::entities::engagement_exposures::Entity::find()
            .count(store.db())
            .await
            .unwrap()
            + crate::entities::engagement_exposure_works::Entity::find()
                .count(store.db())
                .await
                .unwrap()
            + crate::entities::engagement_conversions::Entity::find()
                .count(store.db())
                .await
                .unwrap();
        assert_eq!(left, 0, "{name}");
        // Only the number of patrons forgets them too.
        let kept = RunTotals {
            patrons: before.patrons - 1,
            ..before
        };
        assert_eq!(totals(&store).await, kept, "{name}");
        assert_ne!(
            store
                .taste_input_fence(&DiscoverSubject::User(ada))
                .await
                .unwrap()
                .subject,
            fence.subject,
            "{name}: a stored taste may count a visit no longer allowed"
        );
        assert_eq!(visit(&store, ada, &at).await, VisitOutcome::Ignored);
    }
}

#[tokio::test]
async fn only_visits_nothing_else_followed_may_count_toward_taste() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let ada = patron(&store, "Ada", ALL).await;
    let now = Utc::now();
    for (minute, work) in ["wk_1", "wk_2", "wk_3"].into_iter().enumerate() {
        store
            .record_discover_visit(
                ada,
                "similar",
                work,
                now + Duration::minutes(i64::try_from(minute).unwrap()),
            )
            .await
            .unwrap();
    }
    // A page about several books says nothing about one of them.
    let at = notice(&store, ada, &["wk_8", "wk_9"]).await;
    visit(&store, ada, &at).await;
    store
        .record_engagement_conversion(
            "wk_2",
            Some(ada),
            ConversionKind::Wishlist,
            now + Duration::hours(1),
        )
        .await
        .unwrap();
    assert_eq!(
        store.engagement_taste_visits(ada).await.unwrap(),
        ["wk_3", "wk_1"]
    );
    store
        .set_engagement_consent(
            ada,
            EngagementConsent {
                taste: false,
                ..ALL
            },
        )
        .await
        .unwrap();
    assert!(store.engagement_taste_visits(ada).await.unwrap().is_empty());
}

/// Only the visit switch makes stored tastes old, and only when it moves.
#[tokio::test]
async fn the_visit_switch_makes_stored_tastes_old_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = DiscoverSubject::User(patron(&store, "Ada", ALL).await);
        let save =
            |visits, opens| store.set_engagement_settings(EngagementSettings { visits, opens });
        save(true, false).await.unwrap();
        for (visits, opens, moves) in [
            (true, true, false),
            (false, true, true),
            (false, false, false),
            (true, false, true),
        ] {
            let before = store.taste_input_fence(&ada).await.unwrap();
            save(visits, opens).await.unwrap();
            let after = store.taste_input_fence(&ada).await.unwrap();
            assert_eq!(
                !after.same_decisions(&before),
                moves,
                "{name}: visits {visits}, opens {opens}"
            );
        }
    }
}

#[tokio::test]
async fn shelf_visits_are_capped_each_week() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let ada = patron(&store, "Ada", ALL).await;
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 12, 0, 0).unwrap();
    let mut recorded = 0;
    for n in 0..MAX_DISCOVER_VISITS + 3 {
        let outcome = store
            .record_discover_visit(ada, "similar", &format!("wk_{n}"), now)
            .await
            .unwrap();
        recorded += i64::from(outcome != VisitOutcome::Ignored);
    }
    assert_eq!(recorded, MAX_DISCOVER_VISITS);
    // The same book on the same shelf counts again the next week only.
    let again = store
        .record_discover_visit(ada, "similar", "wk_0", now + Duration::days(7))
        .await
        .unwrap();
    assert_ne!(again, VisitOutcome::Ignored);
    // Malformed parts, which the daemon checks first, are ignored too.
    for (shelf, work) in [("si milar", "wk_1"), ("similar", "wk/1")] {
        assert_eq!(
            store
                .record_discover_visit(ada, shelf, work, now + Duration::days(7))
                .await
                .unwrap(),
            VisitOutcome::Ignored
        );
    }
}

#[tokio::test]
async fn shelf_visits_made_at_once_share_the_weekly_bound() {
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 12, 0, 0).unwrap();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        for n in 1..MAX_DISCOVER_VISITS {
            store
                .record_discover_visit(ada, "similar", &format!("wk_{n}"), now)
                .await
                .unwrap();
        }
        // One is left, and four tabs ask for it.
        let visit = |tab: &'static str| {
            let store = &store;
            async move {
                store
                    .record_discover_visit(ada, "similar", tab, now)
                    .await
                    .unwrap()
            }
        };
        let (a, b, c, d) = tokio::join!(visit("a"), visit("b"), visit("c"), visit("d"));
        let recorded = [a, b, c, d]
            .iter()
            .filter(|outcome| **outcome != VisitOutcome::Ignored)
            .count();
        assert_eq!(recorded, 1, "{name}");
    }
}

/// What is written about a patron after their message was made.
#[derive(Debug, Clone, Copy)]
enum Late {
    /// The message was handed over.
    Shown,
    /// They visited from it.
    Visit,
    /// They wished for the book they had visited.
    Wish,
}

/// On PostgreSQL, a patron turning visits off holds their consent row, and
/// a record about them that comes meanwhile waits for it and then writes
/// nothing: no patron or event stays counted for someone who said no.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_a_record_waits_for_the_patron_turning_visits_off() {
    use sea_orm::{ConnectionTrait as _, TransactionTrait as _};
    let (store, _) = crate::test_support::postgres::postgres_stores().await;
    for late in [Late::Shown, Late::Visit, Late::Wish] {
        let ada = patron(&store, "Ada", ALL).await;
        let at = notice(&store, ada, &["wk_1"]).await;
        if matches!(late, Late::Wish) {
            visit(&store, ada, &at).await;
        }
        let before = store.engagement_totals(10).await.unwrap();
        #[allow(clippy::disallowed_methods)]
        let choice = store.db().begin().await.unwrap();
        choice
            .execute_unprepared(&format!(
                "UPDATE engagement_consents SET visits = 0, taste = 0 WHERE user_id = {ada}"
            ))
            .await
            .unwrap();
        let record = {
            let (store, at) = (store.clone(), at.clone());
            bookclerk_config::task::spawn(async move {
                match late {
                    Late::Shown => store
                        .record_engagement_shown(ada, &at, Utc::now())
                        .await
                        .unwrap(),
                    Late::Visit => {
                        assert_eq!(visit(&store, ada, &at).await, VisitOutcome::Ignored);
                    }
                    Late::Wish => {
                        let counted = store
                            .record_engagement_conversion(
                                "wk_1",
                                Some(ada),
                                ConversionKind::Wishlist,
                                Utc::now(),
                            )
                            .await
                            .unwrap();
                        assert!(counted.is_empty(), "{counted:?}");
                    }
                }
            })
        };
        crate::store::event_outbox::guard_tests::wait_for_a_lock_waiter(&choice).await;
        choice
            .execute_unprepared(&format!(
                "DELETE FROM engagement_exposures WHERE user_id = {ada}"
            ))
            .await
            .unwrap();
        choice.commit().await.unwrap();
        record.await.unwrap();
        let after = store.engagement_totals(10).await.unwrap();
        let sums = |all: &[RunTotals]| {
            all.iter()
                .map(|run| run.patrons + run.exposures + run.visits + run.wishes)
                .sum::<i64>()
        };
        assert_eq!(sums(&after), sums(&before), "{late:?}");
    }
}

/// Stored open images, and patrons stored as sent one.
async fn kept_open_records(store: &LibraryStore) -> (u64, u64) {
    use sea_orm::{EntityTrait as _, PaginatorTrait as _};
    (
        crate::entities::engagement_open_images::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
        crate::entities::engagement_open_patrons::Entity::find()
            .count(store.db())
            .await
            .unwrap(),
    )
}

#[tokio::test]
async fn an_open_image_counts_once_and_only_while_allowed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let now = Utc::now();
        let ada = patron(&store, "Ada", ALL).await;
        let at = Attribution::new("follow_new_title", &weekly_run(now), "series-se_1").unwrap();
        let image = OpenedImage {
            campaign: at.campaign().into(),
            run: at.run().into(),
            nonce: rand::random(),
            expires_at: 0,
        };
        let allow = |opens| {
            store.set_engagement_settings(EngagementSettings {
                visits: true,
                opens,
            })
        };
        let send = || async {
            store
                .record_open_image(ada, &at, &image.nonce, now + Duration::days(30), now)
                .await
                .unwrap();
        };
        // Off by default, and an image sent as it is turned off is no record
        // of the patron.
        send().await;
        assert_eq!(kept_open_records(&store).await, (0, 0), "{name}");
        allow(true).await.unwrap();
        send().await;
        assert_eq!(kept_open_records(&store).await, (1, 1), "{name}");
        // Turned off after it was sent, it does not count.
        allow(false).await.unwrap();
        assert!(!store.record_open_image_fetched(&image).await.unwrap());
        allow(true).await.unwrap();
        assert!(store.record_open_image_fetched(&image).await.unwrap());
        assert!(!store.record_open_image_fetched(&image).await.unwrap());
        let unknown = OpenedImage {
            nonce: rand::random(),
            ..image.clone()
        };
        assert!(!store.record_open_image_fetched(&unknown).await.unwrap());
        let run = totals(&store).await;
        assert_eq!(
            (run.open_images, run.opens, run.visits),
            (1, 1, 0),
            "{name}"
        );
        // Another message to the same patron is about no more patrons, and
        // one who says no is not counted among them, whatever they choose
        // about visits.
        let bo = patron(&store, "Bo", ALL).await;
        for user in [ada, bo] {
            store
                .record_open_image(user, &at, &rand::random(), now + Duration::days(30), now)
                .await
                .unwrap();
        }
        let run = totals(&store).await;
        assert_eq!((run.open_patrons, run.open_images), (2, 3), "{name}");
        let no_opens = EngagementConsent {
            opens: false,
            ..ALL
        };
        for _ in 0..2 {
            store.set_engagement_consent(ada, no_opens).await.unwrap();
            let run = totals(&store).await;
            assert_eq!((run.open_patrons, run.open_images), (1, 3), "{name}");
        }
        // Their message was on its way while they said no.
        let kept = kept_open_records(&store).await;
        store
            .record_open_image(ada, &at, &rand::random(), now + Duration::days(30), now)
            .await
            .unwrap();
        assert_eq!(kept_open_records(&store).await, kept, "{name}");
        assert_eq!(totals(&store).await.open_images, 3, "{name}");
    }
}

#[tokio::test]
async fn records_and_totals_are_deleted_when_due_under_every_profile() {
    use sea_orm::{EntityTrait as _, PaginatorTrait as _};
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        let at = notice(&store, ada, &["wk_1"]).await;
        visit(&store, ada, &at).await;
        store
            .set_engagement_settings(EngagementSettings {
                visits: true,
                opens: true,
            })
            .await
            .unwrap();
        store
            .record_open_image(ada, &at, &rand::random(), Utc::now(), Utc::now())
            .await
            .unwrap();
        assert_eq!(store.prune_engagement(Utc::now()).await.unwrap(), 0);
        let later = Utc::now() + Duration::days(ENGAGEMENT_RETENTION_DAYS + 1);
        assert_eq!(store.prune_engagement(later).await.unwrap(), 1, "{name}");
        assert_eq!(
            crate::entities::engagement_open_images::Entity::find()
                .count(store.db())
                .await
                .unwrap(),
            0,
            "{name}"
        );
        assert_eq!(totals(&store).await.visits, 1, "{name}");
        store
            .prune_engagement(Utc::now() + Duration::days(731))
            .await
            .unwrap();
        assert!(store.engagement_totals(10).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_patron_who_leaves_and_returns_is_one_patron_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        for _ in 0..2 {
            store.set_engagement_consent(ada, ALL).await.unwrap();
            let at = notice(&store, ada, &["wk_1"]).await;
            store
                .record_engagement_shown(ada, &at, Utc::now())
                .await
                .unwrap();
            assert_eq!(totals(&store).await.patrons, 1, "{name}");
            store
                .set_engagement_consent(ada, EngagementConsent::default())
                .await
                .unwrap();
            assert_eq!(totals(&store).await.patrons, 0, "{name}");
        }
    }
}

#[tokio::test]
async fn a_visited_place_keeps_the_works_it_showed_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let ada = patron(&store, "Ada", ALL).await;
        notice(&store, ada, &["wk_1"]).await;
        let at = notice(&store, ada, &["wk_2"]).await;
        visit(&store, ada, &at).await;
        // They have not seen the third.
        notice(&store, ada, &["wk_3"]).await;
        assert_eq!(
            store.engagement_exposed_works(ada, &at).await.unwrap(),
            ["wk_1", "wk_2"],
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_visit_and_what_follows_are_events_only_the_host_reads() {
    let store = memory(Profile::ALL[0]).await.into_store();
    let ada = patron(&store, "Ada", ALL).await;
    let at = notice(&store, ada, &["wk_1"]).await;
    visit(&store, ada, &at).await;
    store
        .record_engagement_conversion(
            "wk_1",
            Some(ada),
            ConversionKind::Finished,
            Utc::now() + Duration::seconds(1),
        )
        .await
        .unwrap();
    use sea_orm::EntityTrait as _;
    let mut events: Vec<(String, serde_json::Value)> =
        crate::entities::domain_events::Entity::find()
            .all(store.db())
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.event_type.contains("recommendation"))
            .map(|e| (e.event_type, serde_json::from_str(&e.payload).unwrap()))
            .collect();
    events.sort_by(|a, b| b.0.cmp(&a.0));
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, crate::RECOMMENDATION_VISITED);
    assert_eq!(events[0].1, serde_json::json!({ "userId": ada }));
    assert_eq!(events[1].0, crate::RECOMMENDATION_CONVERTED);
    assert_eq!(
        events[1].1,
        serde_json::json!({
            "kind": "finished",
            "surface": "email",
            "campaign": at.campaign(),
            "run": at.run(),
        })
    );
    // The operator's list leaves them out.
    let listed = store.list_domain_events(100).await.unwrap();
    assert!(listed.iter().all(|e| !e.event_type.starts_with("host:")));
    for (name, _) in &events {
        assert!(name.starts_with(crate::HOST_ONLY_PREFIX));
        assert!(!crate::host_events::ALL.contains(&name.as_str()));
    }
}
