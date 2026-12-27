//! Store cards for the books of a series, author or narrator page.
//!
//! A page reads only what is stored: the books the library holds come
//! from the Library's own rows, and every other book of the series or
//! person is shown from the shared listing pool (`store_listings` with
//! their offers), one card per work, as Discover shows a store's listing.
//! Nothing here asks a store; a page with missing store text queues a
//! catalog fill instead (see `docs/internals/discovery.md`).

use std::collections::{BTreeMap, HashMap};

use bookclerk_library::{CatalogListing, CatalogListingRecord, LibraryStore};
use chrono::{DateTime, Utc};

use crate::error::Result;
use crate::pool::{candidate_from_listing, catalog_listing};
use crate::recommend::{listed_card, upsert_recommendation, ShelfLanguages};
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
/// * `storefront_of` - The storefront id (`audible`) each listing's
///   PluginKey is registered under; links and trusted store URLs are built
///   from that id, as Discover's shelves do. A listing whose plugin is not
///   registered here keeps its PluginKey as its source and gets a plain
///   link.
/// * `now` - The time prices are judged against: an offer older than a day
///   is left off, as on Discover.
/// * `languages` - The reader's languages, when the card should be of a
///   recording they can follow: a work sold in one of them (or with a
///   listing that names no language) is shown by those listings alone, so
///   a translation gives the card neither its title, cover nor price. A
///   work sold only in other languages is shown by all its listings.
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
    storefront_of: &HashMap<String, String>,
    now: DateTime<Utc>,
    languages: Option<&ShelfLanguages>,
) -> Result<BTreeMap<String, Recommendation>> {
    let by_work = library.pool_listings_of_works(work_ids).await?;
    cards_in(library, by_work, storefront_of, now, languages).await
}

/// The store cards of works from chosen pool listings, one per work.
///
/// As [`work_cards`], but the caller picks each work's listings: a series
/// page showing one kind of recording passes only that recording's
/// listings ([`bookclerk_library::TrackWork::listing_ids`]), so the card's
/// prices and editions are that recording's.
///
/// # Arguments
///
/// * `library` - The library holding the pool.
/// * `by_work` - Each work's listing ids (`store_listings.id`); a work
///   whose listings are all gone gets no card.
/// * `storefront_of` - As for [`work_cards`].
/// * `now` - As for [`work_cards`].
///
/// # Errors
///
/// Returns the library read error.
pub async fn listing_cards(
    library: &LibraryStore,
    by_work: BTreeMap<String, Vec<String>>,
    storefront_of: &HashMap<String, String>,
    now: DateTime<Utc>,
) -> Result<BTreeMap<String, Recommendation>> {
    cards_in(library, by_work, storefront_of, now, None).await
}

/// [`listing_cards`], each work's from its listings in `languages` when it
/// has any (see [`work_cards`]).
///
/// # Errors
///
/// Returns the library read error.
async fn cards_in(
    library: &LibraryStore,
    by_work: BTreeMap<String, Vec<String>>,
    storefront_of: &HashMap<String, String>,
    now: DateTime<Utc>,
    languages: Option<&ShelfLanguages>,
) -> Result<BTreeMap<String, Recommendation>> {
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
        let mut of_work: Vec<&CatalogListingRecord> = listing_ids
            .iter()
            .filter_map(|id| listings.get(id))
            .collect();
        if let Some(languages) = languages {
            let theirs = |l: &CatalogListingRecord| {
                languages
                    .other_language(l.detail.language.as_deref())
                    .is_none()
            };
            if of_work.iter().any(|l| theirs(l)) {
                of_work.retain(|l| theirs(l));
            }
        }
        for listing in of_work {
            let region = if listing.marketplace.is_empty() {
                DEFAULT_REGION
            } else {
                listing.marketplace.as_str()
            };
            let source = storefront_of
                .get(&listing.plugin_key)
                .map_or(listing.plugin_key.as_str(), String::as_str);
            let candidate = candidate_from_listing(source, listing, now);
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

/// The store card of the recording one pooled listing sells: that listing
/// and the other stores' listings of the same recording, with their prices.
///
/// Unlike [`work_cards`], the work's other recordings stay out, so the page
/// of a dramatisation never shows the narration's cover or price.
///
/// # Arguments
///
/// * `library` - The library holding the pool.
/// * `listing` - The listing the page names.
/// * `storefront_of` - As for [`work_cards`].
/// * `now` - As for [`work_cards`].
///
/// # Returns
///
/// The card; `None` when the listing belongs to no work or is gone.
///
/// # Errors
///
/// Returns the library read error.
pub async fn recording_card(
    library: &LibraryStore,
    listing: &CatalogListingRecord,
    storefront_of: &HashMap<String, String>,
    now: DateTime<Utc>,
) -> Result<Option<Recommendation>> {
    let Some(work) = listing.work_id.clone() else {
        return Ok(None);
    };
    let of_work: Vec<String> = library
        .pool_listings_of_works(std::slice::from_ref(&work))
        .await?
        .remove(&work)
        .unwrap_or_default();
    let mut same: Vec<String> = library
        .catalog_listings(&of_work)
        .await?
        .into_iter()
        .filter(|l| l.id != listing.id && l.expression_id == listing.expression_id)
        .map(|l| l.id)
        .collect();
    // The listing the page names comes first, so the card is its edition's.
    same.insert(0, listing.id.clone());
    let mut cards = listing_cards(
        library,
        BTreeMap::from([(work.clone(), same)]),
        storefront_of,
        now,
    )
    .await?;
    Ok(cards.remove(&work))
}

/// Longest a live store lookup of one product may take, so a slow store
/// cannot hold a book page open.
const PRODUCT_LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(3500);

/// A store's own answer about one product.
#[derive(Debug, Clone)]
pub struct StoreProduct {
    /// The product as a card, from this answer alone.
    pub card: Recommendation,
    /// The same answer as the shared listing pool records it.
    pub listing: CatalogListing,
}

/// One store product the shared pool does not hold, asked of the store
/// itself.
///
/// Used by the book page of a title found in a live store search, whose
/// address names only the store and its product id.
///
/// # Arguments
///
/// * `store` - The deployed storefront the address names.
/// * `product_id` - The store's own id for the product.
/// * `region` - Marketplace the card's store link and the listing are for
///   (`us`, `uk`, …).
///
/// # Returns
///
/// The product, or `None` when the store has no lookup by product id, does
/// not know the product, or did not answer in time (logged).
pub async fn store_product_card(
    store: &dyn bookclerk_source::ContentSource,
    product_id: &str,
    region: &str,
) -> Option<StoreProduct> {
    if !store.answers_catalog_detail_by_product_id() {
        return None;
    }
    let answer = tokio::time::timeout(PRODUCT_LOOKUP_TIMEOUT, store.catalog_detail(product_id));
    match answer.await {
        Ok(Ok(Some(hit))) => {
            let listing = catalog_listing(store.plugin_key(), region, &hit, Utc::now());
            Some(StoreProduct {
                card: catalog_hit_card(store.id(), hit, region),
                listing,
            })
        }
        Ok(Ok(None)) => None,
        Ok(Err(err)) => {
            tracing::debug!(source = %store.id(), error = %err, "store product lookup failed");
            None
        }
        Err(_) => {
            tracing::debug!(source = %store.id(), "store product lookup timed out");
            None
        }
    }
}

/// The card of a product as its store described it.
///
/// # Arguments
///
/// * `store_id` - The storefront's id.
/// * `hit` - The store's catalog record.
/// * `region` - Marketplace the card's store link is for (`us`, `uk`, …).
///
/// # Returns
///
/// The card, with no score and no work id.
#[must_use]
pub fn catalog_hit_card(
    store_id: &str,
    hit: bookclerk_source::CatalogHit,
    region: &str,
) -> Recommendation {
    listed_card(crate::candidates::hit_to_candidate(store_id, hit), region)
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

/// The sum of the cheapest current price of each of `books`.
///
/// The sum is in the currency the most books have a price in; each book
/// adds its lowest `price_cents` in that currency. A book priced only in
/// another currency, or not at all, counts as unpriced.
///
/// # Arguments
///
/// * `books` - The cards of each book: more than one when stores' copies of
///   it are separate works, any of which would do.
///
/// # Returns
///
/// `None` when no book has a price.
pub fn missing_price<'a>(
    books: impl IntoIterator<Item = Vec<&'a Recommendation>>,
) -> Option<MissingPrice> {
    // Each book's prices, currency upper-cased: (cents, currency, store).
    let prices: Vec<Vec<(i64, String, String)>> = books
        .into_iter()
        .map(|cards| {
            cards
                .iter()
                .flat_map(|card| &card.purchase_hints)
                .filter_map(|h| {
                    Some((
                        h.price_cents?,
                        h.currency.clone()?.to_ascii_uppercase(),
                        h.source.clone(),
                    ))
                })
                .collect()
        })
        .collect();
    // The currency is the one the most books have a price in, so a book
    // whose cheapest offer is in another currency still counts when it has
    // one in this currency too.
    let mut by_currency: BTreeMap<&str, usize> = BTreeMap::new();
    for card in &prices {
        let mut seen: Vec<&str> = card.iter().map(|(_, c, _)| c.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        for currency in seen {
            *by_currency.entry(currency).or_default() += 1;
        }
    }
    let currency = by_currency
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(c, _)| (*c).to_string())?;
    let mut total: i64 = 0;
    let mut priced = 0;
    let mut sources: Vec<&str> = Vec::new();
    for card in &prices {
        let best = card
            .iter()
            .filter(|(_, cur, _)| *cur == currency)
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        if let Some((cents, _, source)) = best {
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
        unpriced: prices.len() - priced,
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
        let sum = missing_price(cards.iter().map(|card| vec![card])).unwrap();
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
        assert_eq!(
            missing_price(mixed.iter().map(|card| vec![card]))
                .unwrap()
                .source,
            None
        );
        // Two copies of one book: either would do.
        let either = missing_price([mixed.iter().collect()]).unwrap();
        assert_eq!((either.total_cents, either.priced), (100, 1));
        assert_eq!(missing_price([vec![&card(&[])]]), None);
        assert_eq!(missing_price(std::iter::empty()), None);
    }

    #[test]
    fn a_book_cheaper_in_another_currency_still_counts_in_the_sums_currency() {
        let cards = [
            card(&[("chirp", 500, "EUR"), ("audible", 1499, "USD")]),
            card(&[("libro", 999, "USD")]),
        ];
        let sum = missing_price(cards.iter().map(|card| vec![card])).unwrap();
        assert_eq!(sum.currency, "USD");
        assert_eq!(sum.total_cents, 2498);
        assert_eq!((sum.priced, sum.unpriced), (2, 0));
    }
}
