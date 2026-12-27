//! What a book cost at each store over time (`docs/adr/store-prices.md`).

use chrono::{DateTime, Utc};

use bookclerk_library::{LibraryStore, OfferAudience, PriceStretch, PricedListingRow};
use bookclerk_source::{money_label, SourceRegistry};

use crate::error::Result;
use crate::purchase::{
    preferred_source_set, query_region, source_is_preferred, stored_card, PurchaseHintsQuery,
};
use crate::stored_prices::StoredPrices;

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
    /// Whether these are the store's member prices, which the caller pays
    /// with their account there.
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

/// The periods `stretches` make for `audience`, in the currency the store
/// asks now, with that currency; `None` when it never named a price.
fn periods(
    stretches: &[PriceStretch],
    audience: OfferAudience,
) -> Option<(String, Vec<PricePeriod>)> {
    let priced = || {
        stretches
            .iter()
            .filter(|s| s.audience == audience)
            .filter_map(|s| Some((s, s.price_cents?, s.currency.as_deref()?)))
    };
    let currency = priced().next_back()?.2.to_string();
    let mut out: Vec<PricePeriod> = Vec::new();
    for (stretch, price, _) in priced().filter(|(_, _, code)| *code == currency) {
        // Only the credit price changed between the two.
        if let Some(last) = out.last_mut().filter(|last| {
            last.price_cents == price && last.regular_price_cents == stretch.regular_price_cents
        }) {
            last.until = stretch.last_seen_at;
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
/// same recording that is cheapest now. The prices are the ones the caller
/// pays: a member's where they have an account and the store has member
/// prices, else everyone's.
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
    let region = query_region(query);
    let card = stored_card(registry, query, &region);
    let stored = StoredPrices::read(library, vec![(0, card)]).await?;
    let price = |row: &PricedListingRow| {
        let offer = row.offer(OfferAudience::NonMember)?;
        offer.price_cents
    };
    let sources = registry.all();
    let mut seen = std::collections::BTreeSet::new();
    let listings: Vec<(&str, &PricedListingRow)> = sources
        .iter()
        // Two instances of one store share its listings.
        .filter(|source| seen.insert(source.plugin_key().to_string()))
        .filter_map(|source| {
            let row = stored
                .listings_at(0, source.plugin_key())
                .min_by_key(|row| (price(row).is_none(), price(row)))?;
            Some((source.id(), row))
        })
        .collect();
    let ids: Vec<String> = listings
        .iter()
        .map(|(_, row)| row.listing_id.clone())
        .collect();
    let history = library.price_history(&ids).await?;
    let preferred = preferred_source_set(&query.preferred_sources);
    let stores = listings
        .into_iter()
        .filter_map(|(source, row)| {
            let stretches = history.get(&row.listing_id)?;
            let member = source_is_preferred(source, &preferred)
                .then(|| periods(stretches, OfferAudience::Member))
                .flatten();
            let is_member = member.is_some();
            let (currency, periods) =
                member.or_else(|| periods(stretches, OfferAudience::NonMember))?;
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
        let (currency, everyone) = periods(&stretches, NonMember).unwrap();
        assert_eq!(currency, "USD");
        let days: Vec<_> = everyone
            .iter()
            .map(|p| {
                let day = |at: DateTime<Utc>| (at - DateTime::<Utc>::UNIX_EPOCH).num_days();
                (day(p.from), day(p.until), p.price_label.as_str())
            })
            .collect();
        assert_eq!(days, vec![(2, 6, "$10.00"), (8, 9, "FREE")]);
        assert_eq!(periods(&stretches, Member).unwrap().1.len(), 1);
        assert!(periods(&stretches[4..5], NonMember).is_none());
    }
}
