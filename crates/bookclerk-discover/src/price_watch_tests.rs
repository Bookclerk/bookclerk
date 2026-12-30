//! Tests of when each store is asked about a watched book.

use std::sync::atomic::Ordering::SeqCst;

use super::*;
use crate::purchase::tests::{batch_query, one_store, Answer};

/// A watched book of its own title, named by a product of `store`.
fn card(store: &str, name: &str) -> WatchCard {
    WatchCard {
        key: name.into(),
        query: PurchaseHintsQuery {
            candidate_source: Some(store.into()),
            candidate_product_id: Some(format!("{store}-{name}")),
            ..batch_query(&format!("{store} {name}"), &[])
        },
        every: WISH_EVERY,
    }
}

/// That a store sells the book `card`.
fn sold(card: impl Into<String>) -> WatchedAnswer {
    WatchedAnswer {
        card_key: card.into(),
        sold: Some(true),
        product_id: None,
    }
}

/// What a watch that nobody cancels is told.
fn never() -> BoxFuture<'static, bool> {
    Box::pin(async { false })
}

/// An empty library.
async fn library() -> LibraryStore {
    bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_store_is_asked_once_until_the_book_is_due_again() {
    let library = library().await;
    let (registry, calls) = one_store("watch-priced", Answer::Priced);
    let cards = [card("watch-priced", "a"), card("watch-priced", "b")];
    let now = Utc::now();
    let due = |at| due_cards(&registry, &library, &cards, at);
    let watch = |at| watch_prices(&registry, &library, &cards, &never, at);
    assert!(due(now).await.unwrap());
    let report = watch(now).await.unwrap();
    assert_eq!((report.answered, report.unanswered), (2, 0));
    let asked = calls.load(SeqCst);
    assert!(asked > 0);
    assert!(!due(now).await.unwrap());
    assert_eq!(watch(now).await.unwrap(), WatchReport::default());
    assert_eq!(calls.load(SeqCst), asked);
    assert!(due(now + Duration::hours(21)).await.unwrap());
}

#[tokio::test]
async fn a_store_that_does_not_sell_a_book_is_asked_weekly() {
    let library = library().await;
    let (registry, _) = one_store("watch-unsold", Answer::NotSold);
    let cards = [card("watch-unsold", "a")];
    let now = Utc::now();
    let report = watch_prices(&registry, &library, &cards, &never, now)
        .await
        .unwrap();
    assert_eq!(report.answered, 1);
    let due = |days| due_cards(&registry, &library, &cards, now + Duration::days(days));
    assert!(!due(5).await.unwrap());
    assert!(due(7).await.unwrap());
}

#[tokio::test]
async fn a_store_that_fails_is_asked_again_the_next_day() {
    let library = library().await;
    let (registry, _) = one_store("watch-broken", Answer::Broken);
    let cards = [card("watch-broken", "a")];
    let now = Utc::now();
    let report = watch_prices(&registry, &library, &cards, &never, now)
        .await
        .unwrap();
    assert_eq!((report.answered, report.unanswered), (0, 1));
    let key = registry
        .get("watch-broken")
        .unwrap()
        .plugin_key()
        .to_string();
    let since = now - Duration::hours(1);
    let counted = library.price_watches_since(&key, since).await.unwrap();
    assert_eq!(counted, 1, "it costs the budget what an answer does");
    assert!(!due_cards(&registry, &library, &cards, now).await.unwrap());
    let next = now + Duration::hours(21);
    assert!(due_cards(&registry, &library, &cards, next).await.unwrap());
}

#[tokio::test]
async fn books_asked_about_longest_ago_come_first_and_wishes_before_all() {
    let library = library().await;
    let wish = |name| card("shop", name);
    let recommended = WatchCard {
        every: RECOMMENDATION_EVERY,
        ..card("shop", "r-new")
    };
    let cards = [recommended, wish("w-1"), wish("w-9"), wish("w-new")];
    let now = Utc::now();
    for (name, days) in [("w-1", 1), ("w-9", 9)] {
        library
            .record_price_watches("shop", &[sold(name)], now - Duration::days(days))
            .await
            .unwrap();
    }
    let due = due_at(&library, "shop", &cards, now).await.unwrap();
    let keys: Vec<(usize, &str)> = due.iter().map(|(i, c)| (*i, c.key.as_str())).collect();
    assert_eq!(keys, [(3, "w-new"), (2, "w-9"), (1, "w-1"), (0, "r-new")]);
}

#[tokio::test]
async fn a_cancelled_pass_asks_nobody() {
    let library = library().await;
    let (registry, calls) = one_store("watch-cancelled", Answer::Priced);
    let cards = [card("watch-cancelled", "a")];
    let report = watch_prices(
        &registry,
        &library,
        &cards,
        &|| Box::pin(async { true }),
        Utc::now(),
    )
    .await
    .unwrap();
    assert_eq!(report, WatchReport::default());
    assert_eq!(calls.load(SeqCst), 0);
}

#[tokio::test]
async fn a_store_is_asked_about_no_more_than_its_budget_in_a_day() {
    let library = library().await;
    let (registry, calls) = one_store("watch-budget", Answer::Priced);
    let key = registry
        .get("watch-budget")
        .unwrap()
        .plugin_key()
        .to_string();
    let now = Utc::now();
    let asked: Vec<WatchedAnswer> = (1..WATCH_DAILY_BUDGET)
        .map(|n| sold(format!("old-{n}")))
        .collect();
    library
        .record_price_watches(&key, &asked, now - Duration::hours(2))
        .await
        .unwrap();
    let cards = [card("watch-budget", "a"), card("watch-budget", "b")];
    let report = watch_prices(&registry, &library, &cards, &never, now)
        .await
        .unwrap();
    assert_eq!(report.answered, 1, "the first card only");
    assert!(calls.load(SeqCst) > 0);
    assert!(!due_cards(&registry, &library, &cards, now).await.unwrap());
    let tomorrow = now + Duration::hours(23);
    assert!(due_cards(&registry, &library, &cards, tomorrow)
        .await
        .unwrap());
}

/// A price someone else's lookup brought today is not asked for again.
#[tokio::test]
async fn a_price_from_today_is_not_asked_for() {
    let library = library().await;
    let (registry, calls) = one_store("watch-fresh", Answer::Priced);
    let source = registry.get("watch-fresh").unwrap();
    let hit = bookclerk_source::CatalogHit {
        product_id: "watch-fresh-a".into(),
        title: "The Sunlit Man".into(),
        price_cents: Some(777),
        currency: Some("USD".into()),
        work_kind: bookclerk_source::records::WorkKind::Book,
        expression_kind: bookclerk_source::records::ExpressionKind::Narration,
        media_kind: bookclerk_source::records::MediaKind::Audio,
        ..Default::default()
    };
    let now = Utc::now();
    let quoted = now - Duration::hours(12);
    library
        .record_catalog_listings(&[crate::pool::catalog_listing(
            source.plugin_key(),
            "us",
            &hit,
            quoted,
        )])
        .await
        .unwrap();
    let cards = [card("watch-fresh", "a")];
    let watch = |at| watch_prices(&registry, &library, &cards, &never, at);
    assert_eq!(watch(now).await.unwrap().fresh, 1);
    assert_eq!(calls.load(SeqCst), 0);
    let later = watch(now + Duration::hours(9)).await.unwrap();
    assert_eq!((later.answered, later.fresh), (1, 0));
}
