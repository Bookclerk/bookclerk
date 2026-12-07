//! Store cards for the books of a series, author or narrator page.
//!
//! A page reads only what is stored: the books the library holds come
//! from the Library's own rows, and every other book of the series or
//! person is shown from the shared listing pool (`store_listings` with
//! their offers), one card per work, as Discover shows a store's listing.
//! Nothing here asks a store; a page with missing store text queues a
//! catalog fill instead (see `docs/internals/discovery.md`).

use std::collections::{BTreeMap, HashMap};

use bookclerk_library::{CatalogListingRecord, LibraryStore};
use chrono::{DateTime, Utc};

use crate::error::Result;
use crate::pool::candidate_from_listing;
use crate::recommend::{listed_card, upsert_recommendation};
use crate::Recommendation;

/// The marketplace a listing without one is linked in.
const DEFAULT_REGION: &str = "us";

/// The store cards of `work_ids`, one per work that has pool listings.
///
/// Every listing of every recording of a work is read; listings of one
/// recording add their prices and editions to one card, as Discover's
/// shelves merge them, and a work's other recordings fold into that card.
///
/// # Arguments
///
/// * `library` - The library holding the pool.
/// * `work_ids` - The works to show; a work with no pool listing gets no
///   card.
/// * `now` - The time prices are judged against: an offer older than a day
///   is left off, as on Discover.
///
/// # Returns
///
/// Each work's card, by work id.
///
/// # Errors
///
/// Returns the library read error.
pub async fn work_cards(
    library: &LibraryStore,
    work_ids: &[String],
    now: DateTime<Utc>,
) -> Result<BTreeMap<String, Recommendation>> {
    let by_work = library.pool_listings_of_works(work_ids).await?;
    let ids: Vec<String> = by_work.values().flatten().cloned().collect();
    let listings: HashMap<String, CatalogListingRecord> = library
        .catalog_listings(&ids)
        .await?
        .into_iter()
        .map(|l| (l.id.clone(), l))
        .collect();
    let mut out = BTreeMap::new();
    for (work, listing_ids) in by_work {
        let mut cards: HashMap<String, Recommendation> = HashMap::new();
        for id in &listing_ids {
            let Some(listing) = listings.get(id) else {
                continue;
            };
            let region = if listing.marketplace.is_empty() {
                DEFAULT_REGION
            } else {
                listing.marketplace.as_str()
            };
            let candidate = candidate_from_listing(&listing.plugin_key, listing, now);
            upsert_recommendation(&mut cards, listed_card(candidate, region));
        }
        // Every listing read here is of this work, so one card is left;
        // should two remain (no identity tied them), the first by key wins.
        let mut cards: Vec<(String, Recommendation)> = cards.into_iter().collect();
        cards.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, mut card)) = cards.into_iter().next() {
            card.work_id = Some(work.clone());
            out.insert(work, card);
        }
    }
    Ok(out)
}

/// What the books a patron is missing from a series cost together.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct MissingPrice {
    /// The sum of each priced book's cheapest price, in minor units of
    /// `currency`.
    #[schema(example = 4497)]
    pub total_cents: i64,
    /// ISO 4217 currency of `total_cents`.
    #[schema(example = "USD")]
    pub currency: String,
    /// The store every priced book's cheapest price is from; absent when
    /// they come from more than one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "audible")]
    pub source: Option<String>,
    /// Books the sum covers.
    #[schema(example = 3)]
    pub priced: usize,
    /// Missing books with no current price (or one in another currency),
    /// left out of the sum.
    #[schema(example = 1)]
    pub unpriced: usize,
}

/// The sum of the cheapest current price of each of `cards`.
///
/// A card's cheapest price is the lowest `price_cents` among its purchase
/// hints. The sum is in the currency most priced cards use; a card priced
/// only in another currency, or not at all, counts as unpriced.
///
/// # Returns
///
/// `None` when no card has a price.
pub fn missing_price<'a>(
    cards: impl IntoIterator<Item = &'a Recommendation>,
) -> Option<MissingPrice> {
    let mut cheapest: Vec<Option<(i64, String, String)>> = Vec::new();
    for card in cards {
        let best = card
            .purchase_hints
            .iter()
            .filter_map(|h| {
                Some((
                    h.price_cents?,
                    h.currency.clone()?.to_ascii_uppercase(),
                    h.source.clone(),
                ))
            })
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        cheapest.push(best);
    }
    let mut by_currency: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, currency, _) in cheapest.iter().flatten() {
        *by_currency.entry(currency.as_str()).or_default() += 1;
    }
    let currency = by_currency
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(c, _)| (*c).to_string())?;
    let mut total: i64 = 0;
    let mut priced = 0;
    let mut sources: Vec<&str> = Vec::new();
    for (cents, cur, source) in cheapest.iter().flatten() {
        if *cur == currency {
            total = total.saturating_add(*cents);
            priced += 1;
            sources.push(source);
        }
    }
    sources.sort_unstable();
    sources.dedup();
    Some(MissingPrice {
        total_cents: total,
        currency,
        source: match sources.as_slice() {
            [one] => Some((*one).to_string()),
            _ => None,
        },
        priced,
        unpriced: cheapest.len() - priced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PurchaseHint;

    /// A card with one price per `(source, cents, currency)`.
    fn card(prices: &[(&str, i64, &str)]) -> Recommendation {
        Recommendation {
            purchase_hints: prices
                .iter()
                .map(|(source, cents, currency)| {
                    let mut h = PurchaseHint::link(*source, "P1", None, None);
                    h.price_cents = Some(*cents);
                    h.currency = Some((*currency).to_string());
                    h
                })
                .collect(),
            ..Recommendation::default()
        }
    }

    #[test]
    fn the_sum_takes_each_books_cheapest_price() {
        let cards = [
            card(&[("audible", 1499, "USD"), ("libro", 1299, "usd")]),
            card(&[("libro", 999, "USD")]),
            card(&[]),
            card(&[("chirp", 500, "EUR")]),
        ];
        let sum = missing_price(&cards).unwrap();
        assert_eq!(
            sum,
            MissingPrice {
                total_cents: 2298,
                currency: "USD".into(),
                source: Some("libro".into()),
                priced: 2,
                unpriced: 2,
            }
        );
        let mixed = [
            card(&[("audible", 100, "USD")]),
            card(&[("libro", 200, "USD")]),
        ];
        assert_eq!(missing_price(&mixed).unwrap().source, None);
        assert_eq!(missing_price(&[card(&[])]), None);
        assert_eq!(missing_price(std::iter::empty()), None);
    }
}
