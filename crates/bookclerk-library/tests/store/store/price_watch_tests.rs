//! Watched prices, what patrons were told of them and the prices wishes wait
//! for, under every database profile.

use std::collections::{BTreeSet, HashMap};

use bookclerk_plugin_abi::{NotificationAlertAction, NotificationAudience, NotificationSeverity};
use chrono::{DateTime, Duration, SubsecRound, Utc};

use super::catalog_listings::ListedProduct;
use super::notifications::{NotifyQueueLimits, RoutedPrices};
use super::price_watch::{
    EndedPrice, PriceAlert, ToldPrice, WatchedAnswer, MAX_TOLD_PRICES, PRICE_ALERT_DAYS,
    PRICE_WATCH_DAYS,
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
use crate::{ChangeOrigin, NewTitleRequest};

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

/// The product `id` at `store`.
fn product(store: &str, id: &str) -> ListedProduct {
    ListedProduct::new(store, "us", id)
}

/// `cents` US dollar cents for Libro.fm's product `id`.
fn told(id: &str, cents: i64) -> ToldPrice {
    ToldPrice {
        product: product("libro", id),
        currency: "USD".into(),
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

/// The price of `store`'s product `id` told at `alerted_at`, over.
fn over(id: &str, currency: &str, store: &str, alerted_at: DateTime<Utc>) -> EndedPrice {
    EndedPrice {
        product: product(store, id),
        currency: currency.into(),
        alerted_at,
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
        let since = |days| store.price_asks_since("libro", new - Duration::days(days));
        assert_eq!(since(1).await.unwrap(), 2, "{name}");
        assert_eq!(since(2).await.unwrap(), 42, "{name}: one book twice");
        store.record_price_watches("libro", &[], new).await.unwrap();
        assert_eq!(since(1).await.unwrap(), 2, "{name}: nothing asked");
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
        let books = BTreeSet::from([product("libro", "emma"), product("libro", "dune")]);
        let day = Duration::hours(24);
        // What they were told of one of Libro.fm's products, in dollars.
        let of = |kept: &[PriceAlert], id: &str| {
            let is_it = |a: &&PriceAlert| a.product.product_id == id && a.currency == "USD";
            let alert = kept.iter().find(is_it).unwrap();
            (alert.price_cents, alert.target_cents, alert.ended_at)
        };

        let nobody = notice(None, "a");
        let wrong = store.route_price_alert(&nobody, &[], None, day, LIMITS);
        assert!(
            matches!(wrong.await, Err(LibraryError::Invalid(_))),
            "{name}: for nobody"
        );
        let both = [told("emma", 499), told("dune", 799)];
        let new = notice(Some(patron), "a");
        let routed = store
            .route_price_alert(&new, &both, None, day, LIMITS)
            .await;
        assert!(is_told(&routed.unwrap()), "{name}");
        let kept = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(kept.len(), 2, "{name}");
        assert_eq!(of(&kept, "emma"), (499, None, None), "{name}");
        let theirs = store.price_alerts(other, &books).await.unwrap();
        assert_eq!(theirs, [], "{name}: each patron's own");

        let most = |more| vec![told("emma", 1); MAX_TOLD_PRICES + more];
        let many = notice(Some(patron), "many");
        let refused = store
            .route_price_alert(&many, &most(1), None, day, LIMITS)
            .await;
        assert!(
            matches!(refused, Err(LibraryError::Invalid(_))),
            "{name}: more than a batch takes"
        );
        let other_many = notice(Some(other), "many");
        let routed = store
            .route_price_alert(&other_many, &most(0), None, day, LIMITS)
            .await;
        assert!(is_told(&routed.unwrap()), "{name}");

        // A notice held back in its quiet time tells nothing.
        let lower = [told("emma", 299)];
        let last = store.last_price_alert(patron).await.unwrap();
        let routed = store
            .route_price_alert(&new, &lower, last, day, LIMITS)
            .await;
        assert_eq!(routed.unwrap(), RoutedPrices::Quiet, "{name}");
        let kept = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(of(&kept, "emma"), (499, None, None), "{name}: still");

        // A sale that ended, and the next one.
        let at = now();
        let when = |id| {
            let of_it = kept.iter().find(|a| a.product.product_id == id);
            of_it.unwrap().alerted_at
        };
        let earlier = when("emma") - Duration::seconds(1);
        let elsewhere = [
            over("dune", "USD", "chirp", when("dune")),
            over("emma", "GBP", "libro", when("emma")),
            // Another node told it again since this one read it.
            over("emma", "USD", "libro", earlier),
        ];
        store
            .end_price_alerts(patron, &elsewhere, at)
            .await
            .unwrap();
        let still = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(of(&still, "emma").2, None, "{name}: told since");
        let ended = [over("emma", "USD", "libro", when("emma"))];
        store.end_price_alerts(patron, &ended, at).await.unwrap();
        let later = at + Duration::hours(1);
        store.end_price_alerts(patron, &ended, later).await.unwrap();
        let kept = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(of(&kept, "emma").2, Some(at), "{name}: when first");
        assert_eq!(of(&kept, "dune").2, None, "{name}");
        let next = notice(Some(patron), "b");
        let last = store.last_price_alert(patron).await.unwrap();
        let routed = store
            .route_price_alert(&next, &lower, last, day, LIMITS)
            .await;
        assert!(is_told(&routed.unwrap()), "{name}");
        let kept = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(of(&kept, "emma"), (299, None, None), "{name}");

        // Another store's product with the same id, and another currency,
        // are told by themselves.
        let more = [
            ToldPrice {
                product: product("chirp", "emma"),
                ..told("emma", 899)
            },
            ToldPrice {
                currency: "CAD".into(),
                target_cents: Some(900),
                ..told("emma", 799)
            },
        ];
        let next = notice(Some(patron), "c");
        let last = store.last_price_alert(patron).await.unwrap();
        let routed = store
            .route_price_alert(&next, &more, last, day, LIMITS)
            .await;
        assert!(is_told(&routed.unwrap()), "{name}");
        let kept = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(kept.len(), 3, "{name}: not the other store's");
        assert_eq!(of(&kept, "emma"), (299, None, None), "{name}: as it was");
        let canadian = kept.iter().find(|a| a.currency == "CAD").unwrap();
        assert_eq!(canadian.target_cents, Some(900), "{name}");
        let theirs = BTreeSet::from([product("chirp", "emma")]);
        let kept = store.price_alerts(patron, &theirs).await.unwrap();
        assert_eq!(kept[0].price_cents, 899, "{name}");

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
            5,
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

        // Folded into another wish since the caller looked.
        let cancelled = RequestStatus::Cancelled;
        store
            .update_title_request_status(&wish.uuid, cancelled, None, ChangeOrigin::Import)
            .await
            .unwrap();
        let six = price(600, "USD");
        let closed = store.set_wish_target_price(&wish.uuid, Some(&six));
        assert!(
            matches!(closed.await, Err(LibraryError::Invalid(_))),
            "{name}"
        );
        let wish = store.get_title_request_by_uuid(&wish.uuid).await;
        assert_eq!(wish.unwrap().unwrap().target_price, None, "{name}");
    }
}

/// Whether a notice was stored.
fn is_told(routed: &RoutedPrices) -> bool {
    matches!(routed, RoutedPrices::Told { .. })
}

/// Two nodes that worked out the news before either told it.
#[tokio::test]
async fn a_price_told_meanwhile_stores_no_second_notice_under_every_profile() {
    for profile in Profile::ALL {
        let name = profile.name();
        let store = memory(profile).await.into_store();
        let patron = member(&store, "reader").await;
        let day = Duration::hours(24);
        let books = BTreeSet::from([product("libro", "emma"), product("libro", "dune")]);
        let inbox = || async {
            let unread = store.inbox_unread(patron).await;
            unread.unwrap()
        };

        assert_eq!(store.last_price_alert(patron).await.unwrap(), None);
        let one = notice(Some(patron), "one");
        let first = store
            .route_price_alert(&one, &[told("emma", 499)], None, day, LIMITS)
            .await
            .unwrap();
        let RoutedPrices::Told { at, .. } = first else {
            panic!("{name}: {first:?}");
        };
        assert_eq!(store.last_price_alert(patron).await.unwrap(), Some(at));

        // The other node counts more books, so its notice is of another group.
        let both = [told("emma", 499), told("dune", 799)];
        let two = notice(Some(patron), "two");
        let second = store.route_price_alert(&two, &both, None, day, LIMITS);
        assert_eq!(second.await.unwrap(), RoutedPrices::Changed, "{name}");
        assert_eq!(inbox().await, 1, "{name}: no second notice");
        let kept = store.price_alerts(patron, &books).await.unwrap();
        assert_eq!(kept.len(), 1, "{name}: and nothing kept as told");

        // It looks again, and tells what is left. A clock that is behind the
        // first node's still tells later.
        let ahead = Utc::now() + Duration::hours(1);
        let left = [told("dune", 799)];
        let second = store
            .route_price_alert(&two, &left, Some(ahead), day, LIMITS)
            .await
            .unwrap();
        let RoutedPrices::Told { at: later, .. } = second else {
            panic!("{name}: {second:?}");
        };
        assert!(later > ahead, "{name}");
        let last = store.last_price_alert(patron).await.unwrap();
        assert_eq!(last, Some(later), "{name}");
        assert_eq!(inbox().await, 2, "{name}");
    }
}
