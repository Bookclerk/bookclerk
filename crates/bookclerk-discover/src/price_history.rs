//! What a book cost at each store over time (`docs/adr/store-prices.md`).

use chrono::{DateTime, Utc};

use bookclerk_library::{
    LibraryStore, OfferAudience, PriceStretch, PricedListingRow, SAME_QUOTE_LAG,
};
use bookclerk_source::{money_label, SourceRegistry};

use crate::error::Result;
use crate::purchase::{
    preferred_source_set, query_region, source_is_preferred, stored_card, PurchaseHintsQuery,
};
use crate::stored_prices::{price_paid, StoredPrices};

/// What a title cost at the stores since the library first saw a price.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct PriceHistory {
    /// One history per store, in the order the library lists its stores. A
    /// store no price is known from is left out.
    pub stores: Vec<StorePriceHistory>,
}

/// What one store asked for a title over time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct StorePriceHistory {
    /// Storefront id.
    #[schema(example = "libro")]
    pub source: String,
    /// The store's product the prices are for.
    #[schema(example = "9780441478125")]
    pub product_id: String,
    /// Whether these are the prices the caller pays with their account at the
    /// store: a member's, and everyone's while the store had no member price.
    #[schema(example = false)]
    pub member: bool,
    /// ISO 4217 code of every price here.
    #[schema(example = "USD")]
    pub currency: String,
    /// The prices, oldest first, each for the time nothing changed.
    pub periods: Vec<PricePeriod>,
}

/// A stretch of time in which a store's price stayed the same.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct PricePeriod {
    /// When the store was first seen asking this.
    #[schema(example = "2026-11-24T09:00:00Z")]
    pub from: DateTime<Utc>,
    /// When it was last seen asking this. Between this and the next period's
    /// `from` nobody looked.
    #[schema(example = "2026-12-01T21:00:00Z")]
    pub until: DateTime<Utc>,
    /// Price in minor units of the currency; `0` is free.
    #[schema(example = 499)]
    pub price_cents: i64,
    /// The price as text.
    #[schema(example = "$4.99")]
    pub price_label: String,
    /// The usual price while this was a sale, in minor units.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 1999)]
    pub regular_price_cents: Option<i64>,
    /// The usual price as text.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "$19.99")]
    pub regular_price_label: Option<String>,
}

/// What an account holder paid over time: the member price, and everyone's
/// at the times the store stated no member price, such as during a sale open
/// to everyone. Oldest first.
///
/// Everyone's price counts only at the times it was surely quoted, the first
/// and the last of its stretch: between two member prices nobody may have
/// looked. Whether the store stated a member price then is exact: the
/// library moves that price's last-seen time along with everyone's.
fn member_stretches(stretches: &[PriceStretch]) -> Vec<PriceStretch> {
    let priced = |audience| {
        stretches
            .iter()
            .filter(move |s| s.audience == audience && s.price_cents.is_some())
    };
    let with_member = |at: DateTime<Utc>| {
        priced(OfferAudience::Member).any(|m| {
            m.first_seen_at - SAME_QUOTE_LAG <= at && at <= m.last_seen_at + SAME_QUOTE_LAG
        })
    };
    let mut out: Vec<PriceStretch> = priced(OfferAudience::Member).cloned().collect();
    for everyone in priced(OfferAudience::NonMember) {
        let (from, until) = (everyone.first_seen_at, everyone.last_seen_at);
        let member_between = priced(OfferAudience::Member)
            .any(|m| m.first_seen_at >= from && m.last_seen_at <= until);
        let at = |first_seen_at, last_seen_at| PriceStretch {
            first_seen_at,
            last_seen_at,
            ..everyone.clone()
        };
        match (with_member(from), with_member(until)) {
            (true, true) => {}
            (false, false) if !member_between => out.push(at(from, until)),
            (false, false) => out.extend([at(from, from), at(until, until)]),
            (false, true) => out.push(at(from, from)),
            (true, false) => out.push(at(until, until)),
        }
    }
    out.sort_by_key(|s| s.first_seen_at);
    out
}

/// The periods `stretches` (oldest first) make, in the currency the store
/// asks now, with that currency; `None` when none names a price.
fn periods(stretches: &[PriceStretch]) -> Option<(String, Vec<PricePeriod>)> {
    let priced = || {
        stretches
            .iter()
            .filter_map(|s| Some((s, s.price_cents?, s.currency.as_deref()?)))
    };
    let currency = priced().next_back()?.2.to_string();
    let mut out: Vec<PricePeriod> = Vec::new();
    for (stretch, price, _) in priced().filter(|(_, _, code)| *code == currency) {
        // Only the credit price, or who it is for, changed between the two.
        if let Some(last) = out.last_mut().filter(|last| {
            last.price_cents == price && last.regular_price_cents == stretch.regular_price_cents
        }) {
            last.until = last.until.max(stretch.last_seen_at);
            continue;
        }
        out.push(PricePeriod {
            from: stretch.first_seen_at,
            until: stretch.last_seen_at,
            price_cents: price,
            price_label: money_label(price, &currency),
            regular_price_cents: stretch.regular_price_cents,
            regular_price_label: stretch
                .regular_price_cents
                .map(|cents| money_label(cents, &currency)),
        });
    }
    Some((currency, out))
}

/// What a title cost at each store, read from the prices the library kept.
/// No store is asked.
///
/// Per store it is the listing the card names there, else the one of the
/// same recording that is cheapest for the caller. The prices are the ones the caller
/// pays: with an account at the store a member's while it had one, else
/// everyone's. Prices a lookup is still writing are waited for.
///
/// # Arguments
///
/// * `registry` - The stores.
/// * `library` - The library that kept the prices.
/// * `query` - The title, as for a price lookup.
///
/// # Errors
///
/// Returns the library read error.
pub async fn price_history(
    registry: &SourceRegistry,
    library: &LibraryStore,
    query: &PurchaseHintsQuery,
) -> Result<PriceHistory> {
    crate::stored_prices::writes_done().await;
    let region = query_region(query);
    let card = stored_card(registry, query, &region);
    let stored = StoredPrices::read(library, vec![(0, card)]).await?;
    let preferred = preferred_source_set(&query.preferred_sources);
    let sources = registry.all();
    let mut seen = std::collections::BTreeSet::new();
    let listings: Vec<(&str, &PricedListingRow)> = sources
        .iter()
        // Two instances of one store share its listings.
        .filter(|source| seen.insert(source.plugin_key().to_string()))
        .filter_map(|source| {
            let as_member = source_is_preferred(source.id(), &preferred);
            let row = stored
                .listings_at(0, source.plugin_key())
                .min_by_key(|row| {
                    let price = price_paid(row, as_member);
                    (price.is_none(), price)
                })?;
            Some((source.id(), row))
        })
        .collect();
    let ids: Vec<String> = listings
        .iter()
        .map(|(_, row)| row.listing_id.clone())
        .collect();
    let history = library.price_history(&ids).await?;
    let stores = listings
        .into_iter()
        .filter_map(|(source, row)| {
            let stretches = history.get(&row.listing_id)?;
            let is_member = source_is_preferred(source, &preferred)
                && stretches
                    .iter()
                    .any(|s| s.audience == OfferAudience::Member && s.price_cents.is_some());
            let own: Vec<PriceStretch> = if is_member {
                member_stretches(stretches)
            } else {
                stretches
                    .iter()
                    .filter(|s| s.audience == OfferAudience::NonMember)
                    .cloned()
                    .collect()
            };
            let (currency, periods) = periods(&own)?;
            Some(StorePriceHistory {
                source: source.to_string(),
                product_id: row.product_id.clone(),
                member: is_member,
                currency,
                periods,
            })
        })
        .collect();
    Ok(PriceHistory { stores })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stretch of days `from..=until` at `cents`.
    fn stretch(
        audience: OfferAudience,
        (from, until): (i64, i64),
        cents: Option<i64>,
        currency: &str,
        credits: Option<i64>,
    ) -> PriceStretch {
        let day = |n: i64| DateTime::<Utc>::UNIX_EPOCH + chrono::Duration::days(n);
        PriceStretch {
            audience,
            first_seen_at: day(from),
            last_seen_at: day(until),
            price_cents: cents,
            currency: Some(currency.into()),
            regular_price_cents: None,
            credit_price: credits,
        }
    }

    #[test]
    fn periods_join_equal_prices_and_keep_one_currency_and_audience() {
        use OfferAudience::{Member, NonMember};
        let stretches = [
            stretch(NonMember, (0, 1), Some(500), "EUR", None),
            stretch(NonMember, (2, 3), Some(1_000), "USD", None),
            stretch(NonMember, (4, 6), Some(1_000), "USD", Some(1)),
            stretch(Member, (4, 6), Some(700), "USD", None),
            stretch(NonMember, (7, 7), None, "USD", Some(1)),
            stretch(NonMember, (8, 9), Some(0), "USD", Some(1)),
        ];
        let of = |audience| -> Vec<PriceStretch> {
            let own = stretches.iter().filter(|s| s.audience == audience);
            own.cloned().collect()
        };
        let (currency, everyone) = periods(&of(NonMember)).unwrap();
        assert_eq!(currency, "USD");
        let days: Vec<_> = everyone
            .iter()
            .map(|p| {
                let day = |at: DateTime<Utc>| (at - DateTime::<Utc>::UNIX_EPOCH).num_days();
                (day(p.from), day(p.until), p.price_label.as_str())
            })
            .collect();
        assert_eq!(days, vec![(2, 6, "$10.00"), (8, 9, "FREE")]);
        assert_eq!(periods(&of(Member)).unwrap().1.len(), 1);
        assert!(periods(&stretches[4..5]).is_none());
    }

    /// A public sale leaves no member price, and shows in a member's history.
    #[test]
    fn a_member_sees_public_sales_between_member_prices() {
        use OfferAudience::{Member, NonMember};
        let read = |stretches: &[PriceStretch]| -> Vec<(i64, i64, i64)> {
            let day = |at: DateTime<Utc>| (at - DateTime::<Utc>::UNIX_EPOCH).num_days();
            periods(&member_stretches(stretches))
                .unwrap()
                .1
                .iter()
                .map(|p| (day(p.from), day(p.until), p.price_cents))
                .collect()
        };
        let usd = |audience, days, cents| stretch(audience, days, Some(cents), "USD", None);
        let mut stretches = vec![
            usd(NonMember, (0, 10), 2_999),
            usd(Member, (0, 10), 1_495),
            usd(NonMember, (20, 25), 499),
        ];
        assert_eq!(read(&stretches), vec![(0, 10, 1_495), (20, 25, 499)]);
        stretches.extend([
            usd(NonMember, (30, 40), 2_999),
            usd(Member, (30, 33), 1_495),
            usd(Member, (36, 40), 1_295),
        ]);
        // Nobody looked between the two member prices.
        assert_eq!(
            read(&stretches),
            vec![
                (0, 10, 1_495),
                (20, 25, 499),
                (30, 33, 1_495),
                (36, 40, 1_295)
            ]
        );
        // A member price that ends while everyone's stays the same.
        let ended = [usd(NonMember, (0, 9), 999), usd(Member, (0, 3), 799)];
        assert_eq!(read(&ended), vec![(0, 3, 799), (9, 9, 999)]);
        // A sale between two equal member prices.
        let sale = [
            usd(NonMember, (0, 1), 2_999),
            usd(Member, (0, 1), 1_000),
            usd(NonMember, (2, 2), 500),
            usd(NonMember, (3, 4), 2_999),
            usd(Member, (3, 4), 1_000),
        ];
        assert_eq!(read(&sale), vec![(0, 1, 1_000), (2, 2, 500), (3, 4, 1_000)]);
        // One that begins while everyone's stays the same.
        let begun = [usd(NonMember, (0, 9), 999), usd(Member, (6, 9), 799)];
        assert_eq!(read(&begun), vec![(0, 0, 999), (6, 9, 799)]);
        // One that comes and goes within it.
        let brief = [usd(NonMember, (0, 9), 999), usd(Member, (3, 5), 799)];
        assert_eq!(read(&brief), vec![(0, 0, 999), (3, 5, 799), (9, 9, 999)]);
        // A sale just before the first member price is not one quote with it.
        let mut sale_first = [usd(NonMember, (3, 3), 500), usd(Member, (3, 5), 1_000)];
        sale_first[0].first_seen_at -= chrono::Duration::minutes(30);
        sale_first[0].last_seen_at -= chrono::Duration::minutes(30);
        assert_eq!(read(&sale_first), vec![(2, 2, 500), (3, 5, 1_000)]);
        // Nor is one within the hour after a member price.
        let mut sale_after = [
            usd(Member, (3, 3), 1_000),
            usd(NonMember, (3, 3), 500),
            usd(Member, (4, 4), 1_000),
        ];
        sale_after[1].first_seen_at += chrono::Duration::minutes(30);
        sale_after[1].last_seen_at += chrono::Duration::minutes(30);
        assert_eq!(
            read(&sale_after),
            vec![(3, 3, 1_000), (3, 3, 500), (4, 4, 1_000)]
        );
    }
}
