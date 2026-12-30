//! Tests of what counts as a lower price, on hand-made price histories and
//! on a library's stored prices.

use bookclerk_library::{ListingOffer, OfferTerms, TargetPrice};

use super::*;
use crate::purchase::tests::{one_store, Answer};

/// The time every test runs at.
fn now() -> DateTime<Utc> {
    DateTime::<Utc>::UNIX_EPOCH + Duration::days(20_000)
}

/// Everyone's price of `cents` from `from` until `until` days ago.
fn held(from: i64, until: i64, cents: i64, currency: &str) -> PriceStretch {
    PriceStretch {
        audience: OfferAudience::NonMember,
        first_seen_at: now() - Duration::days(from),
        last_seen_at: now() - Duration::days(until),
        price_cents: Some(cents),
        currency: Some(currency.into()),
        regular_price_cents: None,
        credit_price: None,
    }
}

/// Dollars, as a [`held`].
fn usd(from: i64, until: i64, cents: i64) -> PriceStretch {
    held(from, until, cents, "USD")
}

/// The price a patron waits for.
fn target(price_cents: i64, currency: &str) -> TargetPrice {
    TargetPrice {
        price_cents,
        currency: currency.into(),
    }
}

/// The current price, what is usual, and why it is worth telling.
fn judged(stretches: &[PriceStretch]) -> Option<(i64, Option<i64>, Option<DropReason>)> {
    let quote = Quote::read(stretches, now())?;
    Some((quote.price_cents, quote.usual_cents, quote.reason(None)))
}

#[test]
fn a_price_is_lower_by_fifteen_percent_and_a_dollar() {
    let from = |before: i64, after: i64| {
        judged(&[usd(30, 1, before), usd(0, 0, after)]).and_then(|(.., reason)| reason)
    };
    assert_eq!(from(1_499, 499), Some(DropReason::Lower));
    assert_eq!(from(2_000, 1_700), Some(DropReason::Lower));
    assert_eq!(from(2_000, 1_701), None, "under 15 %");
    assert_eq!(from(300, 201), None, "under a dollar");
    assert_eq!(from(300, 200), Some(DropReason::Lower));
    assert_eq!(from(50, 0), Some(DropReason::Free));
    assert_eq!(from(499, 1_499), None);
}

#[test]
fn a_first_price_needs_the_stores_own_word_to_be_a_sale() {
    assert_eq!(judged(&[usd(2, 0, 499)]), Some((499, None, None)));
    let mut named = usd(2, 0, 499);
    named.regular_price_cents = Some(1_499);
    assert_eq!(
        judged(&[named]),
        Some((499, Some(1_499), Some(DropReason::Lower)))
    );
    assert_eq!(judged(&[]), None);
}

#[test]
fn the_lower_of_the_named_and_the_usual_price_counts() {
    let mut sale = usd(0, 0, 1_000);
    sale.regular_price_cents = Some(4_000);
    let (_, usual, reason) = judged(&[usd(30, 1, 1_100), sale]).unwrap();
    assert_eq!((usual, reason), (Some(1_100), None));
}

#[test]
fn the_price_asked_longest_is_the_usual_one() {
    // A short sale last week is not what the store usually asks.
    let stretches = [
        usd(60, 9, 1_500),
        usd(8, 6, 500),
        usd(5, 1, 1_500),
        usd(0, 0, 900),
    ];
    assert_eq!(
        judged(&stretches),
        Some((900, Some(1_500), Some(DropReason::Lower)))
    );
    // What was asked more than 30 days before does not count.
    let stretches = [usd(400, 40, 3_000), usd(35, 1, 1_000), usd(0, 0, 950)];
    assert_eq!(judged(&stretches), Some((950, Some(1_000), None)));
}

#[test]
fn an_unchanged_price_keeps_when_it_began() {
    // The regular price changed, not the price itself.
    let mut named = usd(3, 0, 500);
    named.regular_price_cents = Some(1_500);
    let quote = Quote::read(&[usd(30, 8, 1_500), usd(7, 4, 500), named], now()).unwrap();
    assert_eq!(quote.began_at, now() - Duration::days(7));
    assert_eq!(quote.usual_cents, Some(1_500));
}

#[test]
fn an_old_price_and_another_currency_say_nothing() {
    assert_eq!(judged(&[usd(30, 5, 1_500), usd(4, 3, 500)]), None);
    let moved = [held(30, 1, 1_500, "EUR"), usd(0, 0, 500)];
    assert_eq!(judged(&moved), Some((500, None, None)));
    // Yen have no smaller unit: a hundred is the least.
    let yen = |after| {
        judged(&[held(30, 1, 400, "JPY"), held(0, 0, after, "JPY")]).and_then(|(.., reason)| reason)
    };
    assert_eq!(yen(301), None);
    assert_eq!(yen(300), Some(DropReason::Lower));
}

#[test]
fn a_price_the_patron_waits_for_counts_in_its_currency() {
    let quote = Quote::read(&[usd(30, 0, 900)], now()).unwrap();
    assert_eq!(quote.reason(Some(&target(899, "USD"))), None);
    assert_eq!(
        quote.reason(Some(&target(900, "USD"))),
        Some(DropReason::Target)
    );
    assert_eq!(quote.reason(Some(&target(5_000, "EUR"))), None);
}

#[test]
fn a_price_that_held_for_a_month_is_the_usual_one() {
    let since = |days| judged(&[usd(90, days + 1, 1_500), usd(days, 0, 500)]);
    assert_eq!(since(29), Some((500, Some(1_500), Some(DropReason::Lower))));
    assert_eq!(since(30), Some((500, None, None)));
    // Unless the store still names a regular price.
    let mut named = usd(40, 0, 500);
    named.regular_price_cents = Some(1_500);
    assert_eq!(
        judged(&[usd(90, 41, 1_000), named.clone()]),
        Some((500, Some(1_500), Some(DropReason::Lower)))
    );
    // One it stopped naming counts no more.
    named.last_seen_at = now() - Duration::days(3);
    assert_eq!(judged(&[named, usd(2, 0, 500)]), Some((500, None, None)));
}

/// A store names its regular price once, beside everyone's price; it counts
/// for a member, who may pay another, when their price is part of the sale.
#[test]
fn a_member_s_price_is_judged_by_the_regular_price_too() {
    let named = |stretch: PriceStretch, regular| PriceStretch {
        regular_price_cents: Some(regular),
        ..stretch
    };
    let member = |from, until, cents| PriceStretch {
        audience: OfferAudience::Member,
        ..usd(from, until, cents)
    };
    let read = |own: &[PriceStretch], everyone: &[PriceStretch]| {
        judged(&with_regular_prices(own.to_vec(), everyone))
    };
    let sale = named(usd(2, 0, 500), 2_000);
    let lower = |cents| Some((cents, Some(2_000), Some(DropReason::Lower)));
    let unknown = |cents| Some((cents, None, None));
    // Members pay the sale price too.
    let one = std::slice::from_ref(&sale);
    assert_eq!(read(&[member(2, 0, 500)], one), lower(500));
    // They pay less, and nothing says since when.
    assert_eq!(read(&[member(2, 0, 400)], one), unknown(400));
    // One from another time, or in another currency, says nothing.
    let mut old = sale.clone();
    old.last_seen_at = now() - Duration::days(1);
    assert_eq!(read(&[member(1, 0, 500)], &[old]), unknown(500));
    let euros = named(held(2, 0, 500, "EUR"), 2_000);
    assert_eq!(read(&[member(2, 0, 500)], &[euros]), unknown(500));

    // The store asked everyone more before the sale. A member's price that
    // changed with it is part of it, also a month later; one that is as it
    // was is what a member always pays.
    let long = [usd(90, 41, 2_000), named(usd(40, 0, 500), 2_000)];
    let changed = [member(90, 41, 1_400), member(40, 0, 400)];
    assert_eq!(read(&changed, &long), lower(400));
    let split = [member(90, 41, 1_400), member(40, 0, 1_400)];
    assert_eq!(read(&split, &long), unknown(1_400), "as it was");
    // One that changed during the sale is no part of it either.
    let later = [member(90, 21, 1_400), member(20, 0, 1_450)];
    assert_eq!(read(&later, &long), Some((1_450, Some(1_400), None)));
}

/// Stored prices of one book at two stores, read as one patron's.
#[tokio::test]
async fn stored_prices_tell_the_best_drop_once_per_currency() {
    let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let now = Utc::now();
    let mut registry = SourceRegistry::new();
    for id in ["drop-a", "drop-b"] {
        for source in one_store(id, Answer::Priced).0.all() {
            registry.register(source);
        }
    }
    let at = |store: usize| PricedProduct {
        product: {
            let id = ["drop-a", "drop-b"][store];
            let key = registry.get(id).unwrap().plugin_key().to_string();
            ListedProduct::new(key, "us", format!("{id}-1"))
        },
        currency: "USD".into(),
    };
    let mut ids = Vec::new();
    for id in ["drop-a", "drop-b"] {
        let hit = bookclerk_source::CatalogHit {
            product_id: format!("{id}-1"),
            title: "The Sunlit Man".into(),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..Default::default()
        };
        let key = registry.get(id).unwrap().plugin_key().to_string();
        let kept = library
            .record_catalog_listings(&[crate::pool::catalog_listing(&key, "us", &hit, now)])
            .await
            .unwrap();
        ids.push(kept.ids[0].clone().unwrap());
    }
    let quote = |store: usize, audience, cents: i64, hours: i64, ends_at| {
        let offer = ListingOffer {
            audience,
            price_cents: Some(cents),
            price_label: None,
            currency: Some("USD".into()),
            terms: OfferTerms {
                sale_ends_at: ends_at,
                ..OfferTerms::default()
            },
            observed_at: now - Duration::hours(hours),
        };
        let (library, listing) = (library.clone(), ids[store].clone());
        async move {
            library
                .record_listing_offers(&[(listing, offer)])
                .await
                .unwrap();
        }
    };
    let query = PurchaseHintsQuery {
        title: "The Sunlit Man".into(),
        candidate_source: Some("drop-a".into()),
        candidate_product_id: Some("drop-a-1".into()),
        store_editions: vec![crate::identity::StoreEdition::new("drop-b", "drop-b-1")],
        ..PurchaseHintsQuery::default()
    };
    let card = |since_hours: i64| PricedCard {
        key: "sunlit".into(),
        query: query.clone(),
        work: None,
        since: now - Duration::hours(since_hours),
        target: None,
    };
    let read = |cards: Vec<PricedCard>| {
        let (registry, library) = (registry.clone(), library.clone());
        async move {
            price_drops(&registry, &library, &cards, now)
                .await
                .unwrap()
                .remove(0)
        }
    };
    use OfferAudience::{Member, NonMember};
    let nothing = read(vec![card(0)]).await;
    assert!(nothing.lower.is_empty() && nothing.at_usual.is_empty());

    // Both stores ask their usual price.
    quote(0, NonMember, 1_499, 72, None).await;
    quote(1, NonMember, 1_000, 72, None).await;
    quote(1, NonMember, 1_000, 1, None).await;
    quote(0, NonMember, 1_499, 5, None).await;
    let usual = read(vec![card(100)]).await;
    assert!(usual.drops.is_empty());
    assert_eq!(usual.at_usual, [at(0), at(1)]);

    // A sale dearer than the other store's usual price is no news.
    quote(0, NonMember, 1_100, 4, None).await;
    let dearer = read(vec![card(100)]).await;
    assert!(dearer.drops.is_empty());
    assert_eq!(dearer.at_usual, [at(1)], "the sale goes on");
    assert_eq!(dearer.lower, [at(0)]);
    let both = [at(0).product, at(1).product];
    assert_eq!(dearer.listings, BTreeSet::from(both));

    let ends = DateTime::from_timestamp((now + Duration::days(2)).timestamp(), 0);
    quote(0, NonMember, 499, 3, ends).await;
    let on_sale = read(vec![card(100)]).await;
    assert_eq!(on_sale.at_usual, [at(1)]);
    assert_eq!(on_sale.lower, [at(0)]);
    let [told] = on_sale.drops.as_slice() else {
        panic!("one drop: {on_sale:?}");
    };
    assert!(told.is_news);
    assert_eq!(told.drop.source, "drop-a");
    assert_eq!(told.drop.product.product_id, "drop-a-1");
    assert_eq!(told.drop.reason, DropReason::Lower);
    assert_eq!(told.drop.price_label, "$4.99");
    assert_eq!(told.drop.usual_label.as_deref(), Some("$14.99"));
    assert_eq!(told.drop.ends_at, ends);
    // Wished after the sale began: the patron saw the price.
    let seen = read(vec![card(2)]).await;
    assert!(!seen.drops[0].is_news);

    // A member's price counts for a patron with an account there only.
    quote(1, Member, 300, 1, None).await;
    assert_eq!(read(vec![card(100)]).await.drops[0].drop.source, "drop-a");
    let mut member = card(100);
    member.query.preferred_sources = vec!["drop-b".into()];
    let best = read(vec![member]).await;
    assert_eq!(best.drops[0].drop.source, "drop-b");
    assert_eq!(best.drops[0].drop.price_cents, 300);

    // A price waited for is told though it is as it was.
    let mut waiting = card(0);
    waiting.target = Some(target(1_000, "USD"));
    let reached = read(vec![waiting]).await;
    assert!(reached.drops[0].is_news);
    assert_eq!(reached.drops[0].drop.reason, DropReason::Target);

    // A sale that is over says nothing.
    quote(0, NonMember, 499, 2, Some(now - Duration::minutes(1))).await;
    let over = read(vec![card(100)]).await;
    assert!(over.drops.is_empty());
    assert_eq!(over.at_usual, [at(1)]);
}
