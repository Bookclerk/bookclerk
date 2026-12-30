//! Watched prices, what patrons were told of them and the prices wishes wait
//! for, under every database profile.

use std::collections::HashMap;

use bookclerk_plugin_abi::{NotificationAlertAction, NotificationAudience, NotificationSeverity};
use chrono::{DateTime, Duration, SubsecRound, Utc};

use super::notifications::NotifyQueueLimits;
use super::price_watch::{
    EndedPrice, ToldPrice, WatchedAnswer, MAX_TOLD_PRICES, PRICE_ALERT_DAYS, PRICE_WATCH_DAYS,
};
use super::retention::RecordPruneStep;
use super::LibraryStore;
use crate::error::LibraryError;
use crate::models::{RequestStatus, TargetPrice, UserRole};
use crate::notifications::{
    NewDestination, NewNotification, PatronChoice, PatronOffer,
    RECOMMENDED_PRICE_DROP_NOTIFICATION_TYPE, WISH_PRICE_DROP_NOTIFICATION_TYPE,
};
use crate::test_support::{sqlite::memory, Profile};
use crate::NewTitleRequest;

/// Room for every job these tests enqueue.
const LIMITS: NotifyQueueLimits = NotifyQueueLimits {
    max_pending: 1_000,
    max_attempts: 3,
};

/// Now, as the database keeps it.
fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(0)
}

/// A new member.
async fn member(store: &LibraryStore, name: &str) -> i64 {
    let user = store.create_user(UserRole::Member, Some(name), None).await;
    user.unwrap().id
}

/// A work with this id.
async fn work(store: &LibraryStore, id: &str) {
    use crate::entities::works;
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    let at = now().to_rfc3339();
    works::ActiveModel {
        id: Set(id.into()),
        kind: Set("book".into()),
        title: Set(id.into()),
        created_at: Set(at.clone()),
        updated_at: Set(at),
        ..Default::default()
    }
    .insert(store.db())
    .await
    .unwrap();
}

/// A price notice to `patron` in `group`.
fn notice(patron: Option<i64>, group: &str) -> NewNotification {
    NewNotification {
        notification_type: WISH_PRICE_DROP_NOTIFICATION_TYPE.into(),
        audience: NotificationAudience::Patron,
        severity: NotificationSeverity::Info,
        title: "Emma is on sale".into(),
        text: "$4.99 at Libro.fm, usually $14.99.".into(),
        link_path: Some("/wishlist".into()),
        fields: Vec::new(),
        group_key: Some(group.into()),
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: "host".into(),
        patron,
    }
}

/// `cents` US dollar cents for `work`.
fn told(work: &str, cents: i64) -> ToldPrice {
    ToldPrice {
        work_id: work.into(),
        edition_id: None,
        currency: "USD".into(),
        plugin_key: "libro".into(),
        price_cents: cents,
        target_cents: None,
    }
}

/// What a store said about the book `card`.
fn said(card: &str, sold: Option<bool>, product: Option<&str>) -> WatchedAnswer {
    WatchedAnswer {
        card_key: card.into(),
        sold,
        product_id: product.map(str::to_owned),
    }
}

/// The price of `work` at `store`, over.
fn over(work: &str, currency: &str, store: &str) -> EndedPrice {
    EndedPrice {
        work_id: work.into(),
        edition_id: None,
        currency: currency.into(),
        plugin_key: store.into(),
    }
}

#[tokio::test]
async fn a_store_s_last_answer_about_a_watched_book_is_kept_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let (old, new) = (now() - Duration::hours(30), now());
        let cards: Vec<String> = (0..40).map(|n| format!("isbn:{n}")).collect();
        let first: Vec<_> = cards.iter().map(|c| said(c, Some(true), None)).collect();
        store
            .record_price_watches("libro", &first, old)
            .await
            .unwrap();
        store
            .record_price_watches("chirp", &first[..1], old)
            .await
            .unwrap();
        let again = [
            said(&cards[0], Some(false), Some("p-0")),
            said("isbn:new", None, None),
        ];
        store
            .record_price_watches("libro", &again, new)
            .await
            .unwrap();
        let mut asked = cards.clone();
        asked.push("isbn:never".into());
        let kept = store.price_watches("libro", &asked).await.unwrap();
        assert_eq!(kept.len(), 40, "{name}");
        let one = kept[&cards[0]];
        assert_eq!((one.asked_at, one.sold), (new, false), "{name}");
        let other = kept[&cards[1]];
        assert_eq!((other.asked_at, other.sold), (old, true), "{name}");
        let since = |days| store.price_watches_since("libro", new - Duration::days(days));
        assert_eq!(since(1).await.unwrap(), 2, "{name}");
        assert_eq!(since(2).await.unwrap(), 41, "{name}");
        store.record_price_watches("libro", &[], new).await.unwrap();
        // No answer leaves what the store said before.
        let later = new + Duration::hours(1);
        let silent = [said(&cards[0], None, None)];
        store
            .record_price_watches("libro", &silent, later)
            .await
            .unwrap();
        let ids = [cards[0].clone(), "isbn:new".to_owned()];
        let kept = store.price_watches("libro", &ids).await.unwrap();
        let one = kept[&cards[0]];
        assert_eq!((one.asked_at, one.sold), (later, false), "{name}");
        assert!(kept["isbn:new"].sold, "{name}: until the store says no");
        let named = store.watched_products(&asked).await.unwrap();
        let product = vec![("libro".to_owned(), "p-0".to_owned())];
        assert_eq!(
            named,
            HashMap::from([(cards[0].clone(), product)]),
            "{name}: the last one named stays"
        );

        let later = new + Duration::days(PRICE_WATCH_DAYS) - Duration::hours(1);
        let gone = store
            .prune_record_step(RecordPruneStep::PriceWatches, later)
            .await
            .unwrap();
        assert_eq!(gone, 40, "{name}: 39 of Libro.fm's and Chirp's one");
    }
}

#[tokio::test]
async fn a_price_notice_keeps_what_it_told_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let patron = member(&store, "reader").await;
        let other = member(&store, "other").await;
        for id in ["emma", "dune"] {
            work(&store, id).await;
        }
        let works = vec!["emma".to_owned(), "dune".to_owned()];
        let day = Duration::hours(24);
        let key = |work: &str| (work.to_owned(), "USD".to_owned());

        let nobody = notice(None, "a");
        let wrong = store.route_price_alert(&nobody, &[], day, LIMITS);
        assert!(
            matches!(wrong.await, Err(LibraryError::Invalid(_))),
            "{name}: for nobody"
        );
        let both = [told("emma", 499), told("dune", 799)];
        let new = notice(Some(patron), "a");
        let routed = store.route_price_alert(&new, &both, day, LIMITS).await;
        assert!(routed.unwrap().is_some(), "{name}");
        let kept = store.price_alerts(patron, &works).await.unwrap();
        assert_eq!(kept.len(), 2, "{name}");
        assert_eq!(kept[&key("emma")][0].price_cents, 499, "{name}");
        assert_eq!(kept[&key("emma")][0].ended_at, None, "{name}");
        let theirs = store.price_alerts(other, &works).await.unwrap();
        assert_eq!(theirs, HashMap::new(), "{name}: each patron's own");

        let most = |more| vec![told("emma", 1); MAX_TOLD_PRICES + more];
        let many = notice(Some(patron), "many");
        let refused = store.route_price_alert(&many, &most(1), day, LIMITS).await;
        assert!(
            matches!(refused, Err(LibraryError::Invalid(_))),
            "{name}: more than a batch takes"
        );
        let other_many = notice(Some(other), "many");
        let routed = store
            .route_price_alert(&other_many, &most(0), day, LIMITS)
            .await;
        assert!(routed.unwrap().is_some(), "{name}");

        // A notice held back in its quiet time tells nothing.
        let lower = [told("emma", 299)];
        let routed = store.route_price_alert(&new, &lower, day, LIMITS).await;
        assert!(routed.unwrap().is_none(), "{name}");
        let kept = store.price_alerts(patron, &works).await.unwrap();
        assert_eq!(kept[&key("emma")][0].price_cents, 499, "{name}: still");

        // A sale that ended, and the next one.
        let at = now();
        let elsewhere = [over("dune", "USD", "chirp"), over("emma", "GBP", "libro")];
        store
            .end_price_alerts(patron, &elsewhere, at)
            .await
            .unwrap();
        let ended = [over("emma", "USD", "libro")];
        store.end_price_alerts(patron, &ended, at).await.unwrap();
        let later = at + Duration::hours(1);
        store.end_price_alerts(patron, &ended, later).await.unwrap();
        let kept = store.price_alerts(patron, &works).await.unwrap();
        assert_eq!(
            kept[&key("emma")][0].ended_at,
            Some(at),
            "{name}: when first"
        );
        assert_eq!(kept[&key("dune")][0].ended_at, None, "{name}");
        let next = notice(Some(patron), "b");
        let routed = store.route_price_alert(&next, &lower, day, LIMITS).await;
        assert!(routed.unwrap().is_some(), "{name}");
        let kept = store.price_alerts(patron, &works).await.unwrap();
        let emma = &kept[&key("emma")][0];
        assert_eq!((emma.price_cents, emma.ended_at), (299, None), "{name}");

        // Another recording of the work is told, and ends, by itself.
        let drama = ToldPrice {
            edition_id: Some("drama".into()),
            target_cents: Some(900),
            ..told("emma", 899)
        };
        let next = notice(Some(patron), "c");
        let routed = store.route_price_alert(&next, &[drama], day, LIMITS).await;
        assert!(routed.unwrap().is_some(), "{name}");
        let ended = [EndedPrice {
            edition_id: Some("drama".into()),
            ..over("emma", "USD", "libro")
        }];
        store.end_price_alerts(patron, &ended, at).await.unwrap();
        let mut kept = store.price_alerts(patron, &works).await.unwrap();
        let mut both = kept.remove(&key("emma")).unwrap();
        both.sort_by_key(|alert| alert.price_cents);
        let both: Vec<_> = both
            .iter()
            .map(|a| (a.price_cents, a.target_cents, a.ended_at))
            .collect();
        assert_eq!(
            both,
            [(299, None, None), (899, Some(900), Some(at))],
            "{name}"
        );

        let late = now() + Duration::days(PRICE_ALERT_DAYS);
        let step = RecordPruneStep::PriceAlerts;
        let early = late - Duration::hours(1);
        assert_eq!(
            store.prune_record_step(step, early).await.unwrap(),
            0,
            "{name}"
        );
        let late = late + Duration::hours(1);
        assert_eq!(
            store.prune_record_step(step, late).await.unwrap(),
            4,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_type_a_patron_asks_for_is_off_until_they_do_under_every_profile() {
    let _dek = crate::master_key::master_key_test_read_lock_async().await;
    crate::master_key::ensure_shared_test_dek();
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let patron = member(&store, "reader").await;
        let kind = RECOMMENDED_PRICE_DROP_NOTIFICATION_TYPE;
        let asked = async || store.patron_asked_for(patron, kind).await.unwrap();
        let choose = async |enabled: bool| {
            let choice = PatronChoice {
                notification_type: kind.into(),
                enabled,
                destination_ids: Vec::new(),
            };
            store.set_patron_choice(patron, &choice).await.unwrap();
        };
        assert!(!asked().await, "{name}: nothing chosen or offered");
        choose(true).await;
        assert!(asked().await, "{name}: in the bell only");
        choose(false).await;
        assert!(!asked().await, "{name}");
        store.clear_patron_choice(patron, kind).await.unwrap();

        // An offer that is on by default reaches who has an address there.
        let offer = PatronOffer {
            plugin_instance_id: "discord-1".into(),
            default_on: true,
            min_role: UserRole::Member,
        };
        store.set_patron_offers(kind, &[offer]).await.unwrap();
        assert!(!asked().await, "{name}: no address");
        let address = store
            .create_notify_destination(&NewDestination {
                plugin_instance_id: "discord-1".into(),
                kind: crate::notifications::DestinationKind::Personal,
                user_id: Some(patron),
                label: "Mine".into(),
                address_json: "{}".into(),
            })
            .await
            .unwrap();
        assert!(asked().await, "{name}: by default");
        use crate::entities::notify_destinations;
        use sea_orm::{sea_query::Expr, ColumnTrait, EntityTrait, QueryFilter};
        notify_destinations::Entity::update_many()
            .col_expr(
                notify_destinations::Column::PausedAt,
                Expr::value(now().to_rfc3339()),
            )
            .filter(notify_destinations::Column::Id.eq(&address.id))
            .exec(store.db())
            .await
            .unwrap();
        assert!(asked().await, "{name}: a pause is no answer");
        choose(false).await;
        assert!(!asked().await, "{name}: a choice wins");
    }
}

#[tokio::test]
async fn a_wish_waits_for_a_price_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let wish = store
            .create_title_request(&NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "Emma".into(),
                authors: None,
                asin: Some("B00EMMA".into()),
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        assert_eq!(wish.target_price, None, "{name}");
        let price = |cents: i64, currency: &str| TargetPrice {
            price_cents: cents,
            currency: currency.into(),
        };
        for wrong in [
            price(-1, "USD"),
            price(1, "usd"),
            price(1, "US"),
            price(1, "ÜS"),
        ] {
            let refused = store.set_wish_target_price(&wish.uuid, Some(&wrong)).await;
            assert!(
                matches!(refused, Err(LibraryError::Invalid(_))),
                "{name}: {wrong:?}"
            );
        }
        let five = price(500, "USD");
        let unknown = store.set_wish_target_price("no-such-wish", Some(&five));
        assert!(
            matches!(unknown.await, Err(LibraryError::NotFound(_))),
            "{name}"
        );
        let set = store
            .set_wish_target_price(&wish.uuid, Some(&five))
            .await
            .unwrap();
        assert_eq!(set.target_price, Some(five), "{name}");
        assert_eq!(
            set.updated_at, wish.updated_at,
            "{name}: the wish is as it was"
        );
        let cleared = store.set_wish_target_price(&wish.uuid, None).await.unwrap();
        assert_eq!(cleared.target_price, None, "{name}");
    }
}
