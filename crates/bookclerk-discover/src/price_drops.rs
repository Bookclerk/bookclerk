//! Which watched books cost less than they usually do
//! (`docs/adr/store-prices.md`).
//!
//! Only stored prices are read, whoever's lookup brought them. A price
//! counts as lower against what the same store usually asks the same
//! patron, never against another store's price.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};

use bookclerk_library::{
    LibraryStore, ListedProduct, ListingOffer, OfferAudience, PriceStretch, PricedListingRow,
    SAME_QUOTE_LAG,
};
use bookclerk_source::{minor_digits, money_label, SourceRegistry};

use crate::error::Result;
use crate::price_history::member_stretches;
use crate::price_watch::{watched_prices, WatchedBook};
use crate::purchase::{preferred_source_set, source_is_preferred, PurchaseHintsQuery, WatchedWork};
use crate::stored_prices::{is_current, named_offer, price_paid, OFFER_MAX_AGE};

/// How far back a store's usual price is looked for, before the sale began.
/// A price that held as long is the usual one itself.
const USUAL_OVER: Duration = Duration::days(30);

/// The least a price must be below the usual one, in percent.
const LEAST_PERCENT: i64 = 15;

/// A book as its prices are judged for one patron.
#[derive(Debug, Clone)]
pub struct PricedCard {
    /// Names the book in the stores' record of what they were asked
    /// ([`WatchCard::key`](crate::WatchCard::key)).
    pub key: String,
    /// The book, with the stores the patron has an account at in
    /// `preferred_sources`: only there a member's price is theirs.
    pub query: PurchaseHintsQuery,
    /// What the library knows the book as
    /// ([`WatchCard::work`](crate::WatchCard::work)).
    pub work: Option<WatchedWork>,
    /// Only a price that began after this is news: before it, the patron
    /// saw the price when they wished for the book.
    pub since: DateTime<Utc>,
    /// The price the patron waits for, and its currency.
    pub target: Option<bookclerk_library::TargetPrice>,
}

/// Why a price is worth telling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// It is at least 15 % and one unit of money below the usual price.
    Lower,
    /// It costs nothing now, and did before.
    Free,
    /// It is at or below the price the patron waits for.
    Target,
}

/// A price worth telling a patron of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceDrop {
    /// Storefront id.
    pub source: String,
    /// The product that costs it, and its store.
    pub product: ListedProduct,
    /// The store's page of it.
    pub url: Option<String>,
    /// Why it is worth telling.
    pub reason: DropReason,
    /// The price, in minor units of [`Self::currency`].
    pub price_cents: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// The price as text.
    pub price_label: String,
    /// What the store usually asks, as text, when that is known and higher.
    pub usual_label: Option<String>,
    /// When the store began to ask it.
    pub began_at: DateTime<Utc>,
    /// When the sale ends, when the store said so.
    pub ends_at: Option<DateTime<Utc>>,
}

/// What the stored prices say about one card.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardPrices {
    /// The best lower price, in each currency the book has one in. It holds
    /// also when the price is no news to the patron any more.
    pub drops: Vec<CardDrop>,
    /// The listings with a lower price, also those that are not the best.
    pub lower: Vec<PricedProduct>,
    /// The listings whose store asks what it usually does.
    pub at_usual: Vec<PricedProduct>,
    /// Every listing of the book's recordings, also at stores that are not
    /// deployed here: a sale the patron was told of may be one of them.
    pub listings: BTreeSet<ListedProduct>,
}

/// A store's product and the currency it has a price in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PricedProduct {
    /// The product, and its store.
    pub product: ListedProduct,
    /// ISO 4217 currency code of its price.
    pub currency: String,
}

/// One entry of [`CardPrices::drops`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardDrop {
    /// The price.
    pub drop: PriceDrop,
    /// Whether it began after [`PricedCard::since`], or is the price the
    /// patron waits for.
    pub is_news: bool,
}

/// One store's current price of a card, with what it is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Quote {
    /// Minor units.
    price_cents: i64,
    /// ISO 4217 currency code.
    currency: String,
    /// When the store began to ask it.
    began_at: DateTime<Utc>,
    /// What it usually asks; `None` when nothing says so.
    usual_cents: Option<i64>,
}

impl Quote {
    /// The current price in `stretches` (one patron's prices at one store,
    /// oldest first), and what the store usually asks. `None` when the last
    /// one is older than a price is shown.
    ///
    /// The usual price is the one asked longest in the 30 days before this
    /// one, or the regular price the store itself names; the lower of the
    /// two, so a drop is never made larger than it is. A price that held for
    /// 30 days is what the store usually asks now, and lower only than a
    /// regular price the store still names.
    fn read(stretches: &[PriceStretch], now: DateTime<Utc>) -> Option<Self> {
        let priced: Vec<(&PriceStretch, i64)> = stretches
            .iter()
            .filter_map(|s| Some((s, s.price_cents?)))
            .collect();
        let (last, price_cents) = *priced.last()?;
        let currency = last.currency.clone()?;
        if last.last_seen_at + OFFER_MAX_AGE <= now {
            return None;
        }
        let same = |(s, price): &(&PriceStretch, i64)| {
            *price == price_cents && s.currency.as_deref() == Some(currency.as_str())
        };
        let before = priced.iter().rposition(|entry| !same(entry));
        let began_at = priced
            .get(before.map_or(0, |last_other| last_other + 1))?
            .0
            .first_seen_at;
        // How long each earlier price stood, up to the next one: nobody
        // looked in between, so the earlier one is taken to have held.
        let earliest = began_at - USUAL_OVER;
        let mut held: BTreeMap<i64, Duration> = BTreeMap::new();
        for pair in priced.windows(2) {
            let [(stretch, price), (next, _)] = pair else {
                continue;
            };
            let until = next.first_seen_at.min(began_at);
            let from = stretch.first_seen_at.max(earliest);
            if until <= from || stretch.currency.as_deref() != Some(currency.as_str()) {
                continue;
            }
            let time = held.entry(*price).or_insert_with(Duration::zero);
            *time += until - from;
        }
        let settled = began_at + USUAL_OVER <= now;
        let longest = held
            .into_iter()
            .filter(|_| !settled)
            .max_by_key(|(price, time)| (*time, *price))
            .map(|(price, _)| price);
        let regular = priced
            .iter()
            .rev()
            .take_while(|entry| same(entry))
            .find_map(|(s, _)| s.regular_price_cents);
        let usual_cents = match (longest, regular) {
            (Some(longest), Some(regular)) => Some(longest.min(regular)),
            (longest, regular) => longest.or(regular),
        };
        Some(Self {
            price_cents,
            currency,
            began_at,
            usual_cents,
        })
    }

    /// Why this price is worth telling a patron who waits for `target`;
    /// `None` when it is not.
    fn reason(&self, target: Option<&bookclerk_library::TargetPrice>) -> Option<DropReason> {
        if target.is_some_and(|t| t.currency == self.currency && self.price_cents <= t.price_cents)
        {
            return Some(DropReason::Target);
        }
        let usual = self.usual_cents?;
        if self.price_cents == 0 && usual > 0 {
            return Some(DropReason::Free);
        }
        let less = usual - self.price_cents;
        // One dollar; a hundred of a currency without a smaller unit.
        let least = 10_i64.pow(minor_digits(&self.currency).max(2));
        let percent = usual.checked_mul(LEAST_PERCENT)?;
        (less >= least && less.checked_mul(100)? >= percent).then_some(DropReason::Lower)
    }
}

/// The product `listing` is of.
fn product_of(listing: &PricedListingRow) -> ListedProduct {
    ListedProduct::new(
        &listing.plugin_key,
        &listing.marketplace,
        &listing.product_id,
    )
}

/// One listing's quote.
struct StoreQuote<'a> {
    /// Storefront id.
    source: &'a str,
    /// The store's product.
    listing: &'a PricedListingRow,
    /// What it asks.
    quote: Quote,
}

/// The offers of `listing` in the store's newest quote.
fn named_offers(listing: &PricedListingRow) -> Vec<&ListingOffer> {
    [OfferAudience::NonMember, OfferAudience::Member]
        .into_iter()
        .filter_map(|audience| named_offer(&listing.offers, audience))
        .collect()
}

/// When the price of `stretches[at]` began: the start of the first of the
/// stretches before it that name the same price, one after the other.
fn began(stretches: &[&PriceStretch], at: usize) -> Option<DateTime<Utc>> {
    let last = stretches.get(at)?;
    stretches
        .get(..=at)?
        .iter()
        .rev()
        .take_while(|s| s.price_cents == last.price_cents && s.currency == last.currency)
        .last()
        .map(|s| s.first_seen_at)
}

/// `member` (an account holder's prices) with the regular price the store
/// named in the same quote: it stands on everyone's price in `all`, also
/// when a member pays another.
///
/// It says what a member usually pays only when their price is part of the
/// sale: it is everyone's sale price, or it changed when the sale began. A
/// member price from before the sale is the store's standing one.
fn with_regular_prices(mut member: Vec<PriceStretch>, all: &[PriceStretch]) -> Vec<PriceStretch> {
    let everyone: Vec<&PriceStretch> = all
        .iter()
        .filter(|s| s.audience == OfferAudience::NonMember && s.price_cents.is_some())
        .collect();
    let regular_of = |at: usize, own: &PriceStretch| {
        let stood: Vec<&PriceStretch> = member.iter().collect();
        let sale = everyone.iter().rposition(|s| {
            s.currency == own.currency
                && s.first_seen_at <= own.last_seen_at + SAME_QUOTE_LAG
                && own.last_seen_at <= s.last_seen_at + SAME_QUOTE_LAG
        })?;
        let named = everyone.get(sale)?;
        let sale_began = began(&everyone, sale)?;
        // Without an earlier price of the store's nothing says when the
        // sale began, nor that the member price came with it.
        let saw_it_begin = everyone
            .first()
            .is_some_and(|first| first.first_seen_at < sale_began);
        let own_began = began(&stood, at)?;
        let came_with_it = saw_it_begin && (own_began - sale_began).abs() <= SAME_QUOTE_LAG;
        (own.price_cents == named.price_cents || came_with_it)
            .then_some(named.regular_price_cents)
            .flatten()
    };
    let regular: Vec<Option<i64>> = member
        .iter()
        .enumerate()
        .map(|(at, own)| own.regular_price_cents.or_else(|| regular_of(at, own)))
        .collect();
    for (own, regular) in member.iter_mut().zip(regular) {
        own.regular_price_cents = regular;
    }
    member
}

/// The best lower price among `quotes` of one card in one currency.
///
/// It must beat every listing whose store asks its usual price: a sale that
/// is still dearer than the shop next door is no news. A price the patron waits for
/// needs to beat none.
fn best_drop(quotes: &[&StoreQuote<'_>], card: &PricedCard) -> Option<CardDrop> {
    let reason_of = |q: &StoreQuote<'_>| q.quote.reason(card.target.as_ref());
    let (best, reason) = quotes
        .iter()
        .filter_map(|q| Some((q, reason_of(q)?)))
        .min_by_key(|(q, _)| q.quote.price_cents)?;
    let elsewhere = quotes
        .iter()
        .filter(|q| reason_of(q).is_none())
        .map(|q| q.quote.price_cents)
        .min();
    let is_target = reason == DropReason::Target;
    if !is_target && elsewhere.is_some_and(|other| other <= best.quote.price_cents) {
        return None;
    }
    let quote = &best.quote;
    let label = |cents| money_label(cents, &quote.currency);
    Some(CardDrop {
        is_news: is_target || quote.began_at > card.since,
        drop: PriceDrop {
            source: best.source.to_string(),
            product: product_of(best.listing),
            url: best.listing.url.clone(),
            reason,
            price_cents: quote.price_cents,
            currency: quote.currency.clone(),
            price_label: label(quote.price_cents),
            usual_label: quote
                .usual_cents
                .filter(|usual| *usual > quote.price_cents)
                .map(label),
            began_at: quote.began_at,
            ends_at: named_offers(best.listing)
                .iter()
                .find_map(|offer| offer.terms.sale_ends_at),
        },
    })
}

/// Which of `cards` cost less than usual now, from the prices the library
/// kept. No store is asked.
///
/// # Arguments
///
/// * `registry` - The stores deployed here; another store's prices do not
///   count.
/// * `library` - Holds the prices.
/// * `cards` - The books, each as one patron is charged for it.
/// * `now` - The time.
///
/// # Returns
///
/// One answer per card, in order.
///
/// # Errors
///
/// Returns the library read error.
pub async fn price_drops(
    registry: &SourceRegistry,
    library: &LibraryStore,
    cards: &[PricedCard],
    now: DateTime<Utc>,
) -> Result<Vec<CardPrices>> {
    let books = cards
        .iter()
        .map(|card| WatchedBook {
            key: &card.key,
            query: &card.query,
            work: card.work.as_ref(),
        })
        .collect();
    let stored = watched_prices(registry, library, books).await?;
    let sources = registry.all();
    let mut seen = BTreeSet::new();
    let sources: Vec<_> = sources
        .iter()
        // Two instances of one store share its listings.
        .filter(|source| seen.insert(source.plugin_key().to_string()))
        .collect();
    // The listings that count for each card at each store: the one the card
    // names there, else every one of its recording.
    let mut listings: Vec<(usize, &str, bool, &PricedListingRow)> = Vec::new();
    for (index, card) in cards.iter().enumerate() {
        let preferred = preferred_source_set(&card.query.preferred_sources);
        for source in &sources {
            let as_member = source_is_preferred(source.id(), &preferred);
            let current = stored
                .listings_at(index, source.plugin_key())
                .filter(|row| {
                    // An old price, or one of a sale that is over, says
                    // nothing about today.
                    named_offers(row)
                        .into_iter()
                        .all(|offer| is_current(offer, OFFER_MAX_AGE, now))
                })
                .filter(|row| price_paid(row, as_member).is_some());
            listings.extend(current.map(|row| (index, source.id(), as_member, row)));
        }
    }
    let ids: Vec<String> = listings
        .iter()
        .map(|(.., row)| row.listing_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let history = library.price_history(&ids).await?;
    let mut quotes: Vec<Vec<StoreQuote<'_>>> = cards.iter().map(|_| Vec::new()).collect();
    for (index, source, as_member, listing) in listings {
        let Some(stretches) = history.get(&listing.listing_id) else {
            continue;
        };
        let own: Vec<PriceStretch> = if as_member {
            with_regular_prices(member_stretches(stretches), stretches)
        } else {
            stretches
                .iter()
                .filter(|s| s.audience == OfferAudience::NonMember)
                .cloned()
                .collect()
        };
        if let Some(quote) = Quote::read(&own, now) {
            quotes[index].push(StoreQuote {
                source,
                listing,
                quote,
            });
        }
    }
    Ok(cards
        .iter()
        .zip(&quotes)
        .enumerate()
        .map(|(index, (card, quotes))| {
            let currencies: BTreeSet<&str> =
                quotes.iter().map(|q| q.quote.currency.as_str()).collect();
            let mut out = CardPrices {
                listings: stored.listings_of(index).iter().map(product_of).collect(),
                ..CardPrices::default()
            };
            for currency in currencies {
                let here: Vec<&StoreQuote<'_>> = quotes
                    .iter()
                    .filter(|q| q.quote.currency == currency)
                    .collect();
                out.drops.extend(best_drop(&here, card));
                for q in here {
                    let priced = PricedProduct {
                        product: product_of(q.listing),
                        currency: currency.to_string(),
                    };
                    if q.quote.reason(card.target.as_ref()).is_some() {
                        out.lower.push(priced);
                    } else {
                        out.at_usual.push(priced);
                    }
                }
            }
            out
        })
        .collect())
}

#[cfg(test)]
#[path = "price_drops_tests.rs"]
mod tests;
