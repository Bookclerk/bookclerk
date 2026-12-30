//! Tests of when each store is asked about a watched book.

use std::sync::atomic::Ordering::SeqCst;

use super::*;
use crate::purchase::tests::{batch_query, one_store, sunlit_record, Answer};

/// A watched book of its own title, named by a product of `store`.
fn card(store: &str, name: &str) -> WatchCard {
    WatchCard {
        key: name.into(),
        query: PurchaseHintsQuery {
            candidate_source: Some(store.into()),
            candidate_product_id: Some(format!("{store}-{name}")),
            ..batch_query(&format!("{store} {name}"), &[])
        },
        work: None,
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
    let counted = library.price_asks_since(&key, since).await.unwrap();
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

/// A book is due again after less than a day, and each time it is asked
/// about counts.
#[tokio::test]
async fn a_book_asked_about_twice_in_a_day_costs_two_of_the_budget() {
    let library = library().await;
    let now = Utc::now();
    let half: Vec<WatchedAnswer> = (0..WATCH_DAILY_BUDGET / 2)
        .map(|n| sold(format!("book-{n}")))
        .collect();
    for hours in [22, 1] {
        library
            .record_price_watches("shop", &half, now - Duration::hours(hours))
            .await
            .unwrap();
    }
    assert_eq!(budget_left(&library, "shop", now).await.unwrap(), 0);
    let later = now + Duration::hours(3);
    let left = budget_left(&library, "shop", later).await.unwrap();
    assert_eq!(left, half.len(), "the first time is over a day ago");
}

/// Two nodes that sell from one store share its budget.
#[tokio::test]
async fn a_store_another_node_is_asking_is_left_to_it() {
    let library = library().await;
    let (registry, calls) = one_store("watch-leased", Answer::Priced);
    let key = registry
        .get("watch-leased")
        .unwrap()
        .plugin_key()
        .to_string();
    let cards = [card("watch-leased", "a")];
    let now = Utc::now();
    let name = format!("price_watch.{key}");
    let other = acquire_lease(&library, &name, "another-node", STORE_LEASE)
        .await
        .unwrap()
        .unwrap();
    let watch = || watch_prices(&registry, &library, &cards, &never, now);
    assert_eq!(watch().await.unwrap(), WatchReport::default());
    assert_eq!(calls.load(SeqCst), 0);
    assert!(due_cards(&registry, &library, &cards, now).await.unwrap());

    release_lease(&library, &other).await.unwrap();
    assert_eq!(watch().await.unwrap().answered, 1);
    let next = acquire_lease(&library, &name, "another-node", STORE_LEASE).await;
    assert!(next.unwrap().is_some(), "given back after the pass");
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

/// A product one patron's wish names is found for another's wish for the
/// same recording, which names none. Of that recording every listing of the
/// store counts, not only the one the store named.
#[tokio::test]
async fn a_product_a_wish_names_prices_the_others_for_its_recording() {
    let library = library().await;
    let (registry, _) = one_store("watch-shared", Answer::Priced);
    let source = registry.get("watch-shared").unwrap();
    let now = Utc::now();
    let kind = bookclerk_source::records::ExpressionKind::Narration;
    for (name, cents) in [("a", 2_000), ("b", 1_200)] {
        let quoted = now - Duration::hours(23);
        let product = format!("watch-shared-{name}");
        let hit = sunlit_record(&product, kind, None, cents).record;
        let listing = crate::pool::catalog_listing(source.plugin_key(), "us", &hit, quoted);
        library.record_catalog_listings(&[listing]).await.unwrap();
    }
    let named = card("watch-shared", "a");
    watch_prices(
        &registry,
        &library,
        std::slice::from_ref(&named),
        &never,
        now,
    )
    .await
    .unwrap();
    let silent = PurchaseHintsQuery {
        candidate_source: None,
        candidate_product_id: None,
        ..named.query.clone()
    };
    let books = [&named.query, &silent].map(|query| WatchedBook {
        key: "a",
        query,
        work: None,
    });
    let books = Vec::from(books);
    let stored = watched_prices(&registry, &library, books).await.unwrap();
    let products = |index| -> Vec<&str> {
        stored
            .listings_at(index, source.plugin_key())
            .map(|row| row.product_id.as_str())
            .collect()
    };
    assert_eq!(products(0), ["watch-shared-a"]);
    let both = ["watch-shared-a", "watch-shared-b"];
    assert_eq!(products(1), both);
    drop(stored);

    // A book watched in any recording has the listings of them all.
    let drama = bookclerk_source::records::ExpressionKind::Dramatisation;
    let hit = sunlit_record("watch-shared-c", drama, None, 900).record;
    let listing = crate::pool::catalog_listing(source.plugin_key(), "us", &hit, now);
    let ids = library.record_catalog_listings(&[listing]).await.unwrap();
    let ids: Vec<String> = ids.ids.into_iter().flatten().collect();
    let work = WatchedWork {
        work_id: library.works_of_listings(&ids).await.unwrap().remove(0),
        edition_id: None,
    };
    let any = WatchedBook {
        key: "any",
        query: &silent,
        work: Some(&work),
    };
    let stored = watched_prices(&registry, &library, vec![any])
        .await
        .unwrap();
    assert_eq!(stored.listings_of(0).len(), 3);
}
