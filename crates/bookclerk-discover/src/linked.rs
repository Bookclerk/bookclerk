//! Recommendations between linked installs (`docs/adr/person-state.md`,
//! *Linked recommendations*).
//!
//! An install shares a person's stored feed with the other side of each
//! link the person is bound on, as [`LinkedCard`]s that name books by
//! identifier ([`linked_feed_for`]). The cards it receives are stored by
//! `bookclerk_library::LibraryStore::store_linked_cards` as `library:<id>`
//! listings and candidates, which the ranking here orders with the
//! person's own profile, whatever seed scope they are ranked under
//! ([`ranked_in`]), and which link to the store page the sender gave
//! ([`linked_store_edition`]).
//!
//! What a card shares: its storefront editions (store, marketplace,
//! product id, ASIN, ISBN, store page, non-member price), its display
//! metadata and its global catalog work id. Not its local work id, its
//! shelf, its reasons, the seeds a shelf is named from, a wish or anyone's
//! member price. A card from a request queue (a wish) is never shared.

use std::collections::{BTreeSet, HashMap};

use bookclerk_library::{
    parse_linked_store_key, DiscoverSubject, LibraryStore, OfferAudience, SeedScope,
    StoredCandidate, LINKED_SOURCE_PREFIX, LINKED_STORE_PREFIX,
};
use bookclerk_node_proto::{
    fit_linked_feed, is_linked_url, CatalogMetadata, LinkedCard, LinkedEdition, LinkedPrice,
    MAX_LINKED_CARDS, MAX_LINKED_EDITIONS, MAX_LINKED_LABEL_BYTES, MAX_LINKED_PRICE_CENTS,
    MAX_LINKED_PRICE_LABEL_BYTES, MAX_LINKED_TEXT_BYTES,
};
use chrono::Utc;

use crate::error::Result;
use crate::precompute::{feed_standing, stored_subject_feed, FeedStanding, FeedWindow};
use crate::recommend::Recommendation;
use crate::stored_feed::CandidatePool;
use crate::stored_prices::{is_current, named_offer, OFFER_MAX_AGE};

/// Cards per shelf read when a feed is shared: enough that the best
/// [`MAX_LINKED_CARDS`] across shelves are among them.
const SHARED_ROWS: usize = MAX_LINKED_CARDS;

/// What an install calls a linked install it has no name for.
const UNNAMED_LINK: &str = "a linked library";

/// Whether the ranking reads `row` when it ranks under seed scope `scope`:
/// a row fetched for that scope, or any linked install's card, which that
/// install ranked for the person themselves.
pub(crate) fn ranked_in(row: &StoredCandidate, scope: SeedScope) -> bool {
    row.seed_scope == scope || row.store_key.starts_with(LINKED_STORE_PREFIX)
}

/// The store edition a linked install's listing sells: `(store, product
/// id)` from a `library:<id>` source's `<store>:<product id>`; `None` for
/// any other source.
pub(crate) fn linked_store_edition<'a>(
    source: &'a str,
    product: &'a str,
) -> Option<(&'a str, &'a str)> {
    source.strip_prefix(LINKED_SOURCE_PREFIX)?;
    product.split_once(':')
}

/// A person's feed as shared over one link.
#[derive(Debug, Clone, Default)]
pub struct LinkedFeed {
    /// The cards, best first.
    pub cards: Vec<LinkedCard>,
    /// True when the stored feed is missing or older than its inputs: the
    /// caller queues its ranking, and the other side asks again later.
    pub refreshing: bool,
}

/// `text` without control characters, cut to `max` bytes at a character
/// boundary; `None` when nothing is left.
fn clip(text: &str, max: usize) -> Option<String> {
    let mut out = String::new();
    for c in text.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then_some(out)
}

/// [`clip`] to [`MAX_LINKED_TEXT_BYTES`] for an optional field.
fn clip_opt(text: Option<&str>) -> Option<String> {
    text.and_then(|t| clip(t, MAX_LINKED_TEXT_BYTES))
}

/// Which install's stores ranked a pool row, and how far its card came:
/// `None` for this install's own stores.
fn class_of(row: &StoredCandidate) -> Option<(String, u8)> {
    parse_linked_store_key(&row.store_key).map(|linked| (linked.origin, linked.hops))
}

/// The shared form of one pool row of a card.
fn shared_edition(
    row: &StoredCandidate,
    card: &Recommendation,
    now: chrono::DateTime<Utc>,
) -> Option<LinkedEdition> {
    let listing = &row.listing;
    let (store, product) = if class_of(row).is_some() {
        listing.product_id.split_once(':')?
    } else {
        (row.source.as_str(), listing.product_id.as_str())
    };
    let hint_url = card
        .purchase_hints
        .iter()
        .find(|h| h.source == store && h.product_id == product)
        .and_then(|h| h.url.clone());
    let url = listing
        .detail
        .url
        .clone()
        .filter(|u| is_linked_url(u))
        .or(hint_url.filter(|u| is_linked_url(u)));
    let price = named_offer(&listing.offers, OfferAudience::NonMember)
        .filter(|offer| is_current(offer, OFFER_MAX_AGE, now))
        .and_then(|offer| {
            let cents = offer
                .price_cents
                .filter(|c| (0..=MAX_LINKED_PRICE_CENTS).contains(c))?;
            let currency = offer
                .currency
                .clone()
                .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()))?;
            Some(LinkedPrice {
                cents,
                currency,
                label: offer
                    .price_label
                    .as_deref()
                    .and_then(|l| clip(l, MAX_LINKED_PRICE_LABEL_BYTES)),
            })
        });
    let id = |value: Option<&String>| {
        value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty() && v.len() <= 64)
    };
    Some(LinkedEdition {
        store: store.to_string(),
        marketplace: listing.marketplace.clone(),
        product_id: product.to_string(),
        asin: id(listing.asin.as_ref()),
        isbn: id(listing.isbn.as_ref()),
        url,
        price,
    })
}

/// The linked listing key a received card stores the storefront edition
/// `key` under: `(library:<origin>, <store>:<product>)`, when the card's
/// own source is a linked install and `key` is a storefront pair.
///
/// # Arguments
///
/// * `source` - The card's candidate source.
/// * `key` - One of the card's edition keys.
fn linked_key(source: Option<&str>, key: (&str, &str)) -> Option<(String, String)> {
    let source = source.filter(|s| s.starts_with(LINKED_SOURCE_PREFIX))?;
    if key.0.starts_with(LINKED_SOURCE_PREFIX) {
        return None;
    }
    Some((source.to_string(), format!("{}:{}", key.0, key.1)))
}

/// The person's stored feed on this install, as the cards it shares with
/// the install `receiver` over a link.
///
/// The feed is read as the person's page would read it, their scope
/// applied; cards are shared best first, at most [`MAX_LINKED_CARDS`] and
/// within the list size limit. A card of this install's own stores goes as
/// hop 1; a card that came straight from the install that ranked it goes
/// on as hop 2, named `labels[link]`, unless that install is `receiver`;
/// any other card stays here.
///
/// # Arguments
///
/// * `library` - This install's library.
/// * `user_id` - The person, as a local user.
/// * `own_origin` - This install's library id.
/// * `receiver` - The other side's library id, when known.
/// * `labels` - What this install calls each of its person links' other
///   side, by link id.
///
/// # Errors
///
/// Returns the library read error.
pub async fn linked_feed_for(
    library: &LibraryStore,
    user_id: i64,
    own_origin: &str,
    receiver: Option<&str>,
    labels: &HashMap<String, String>,
) -> Result<LinkedFeed> {
    let subject = DiscoverSubject::User(user_id);
    let scope = bookclerk_control_plane::work_scope_for_subject(library, &subject).await?;
    let Some(stored) = stored_subject_feed(
        library,
        &subject,
        &[],
        &FeedWindow::Rows(SHARED_ROWS),
        scope.as_ref(),
    )
    .await?
    else {
        return Ok(LinkedFeed {
            cards: Vec::new(),
            refreshing: true,
        });
    };
    let refreshing = match feed_standing(library, &subject, &stored).await? {
        FeedStanding::Current => false,
        FeedStanding::Outdated => true,
        // It may hold what the person may no longer see.
        FeedStanding::Withheld => {
            return Ok(LinkedFeed {
                cards: Vec::new(),
                refreshing: true,
            })
        }
    };
    let ranked: Vec<Recommendation> = crate::shelves::flatten_feed(&stored.feed, SHARED_ROWS * 2)
        .into_iter()
        .filter(|card| !card.from_request && card.candidate_source.is_some())
        .collect();
    let products: Vec<String> = ranked
        .iter()
        .flat_map(|card| {
            let source = card.candidate_source.as_deref();
            CandidatePool::edition_keys(card)
                .into_iter()
                .flat_map(move |key| {
                    let linked = linked_key(source, key);
                    std::iter::once(key.1.to_string()).chain(linked.map(|(_, product)| product))
                })
                .collect::<Vec<_>>()
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let rows = library
        .list_discover_candidates_for_products(&subject, &products)
        .await?;
    let by_key: HashMap<(&str, &str), &StoredCandidate> = rows
        .iter()
        .map(|row| ((row.source.as_str(), row.listing.product_id.as_str()), row))
        .collect();
    let now = Utc::now();
    let mut used: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut cards = Vec::new();
    for card in &ranked {
        let keys = CandidatePool::edition_keys(card);
        let Some(first) = keys.first().and_then(|key| by_key.get(key)) else {
            continue;
        };
        let class = class_of(first);
        let (origin, hops, origin_label) = match &class {
            None => (own_origin.to_string(), 1, None),
            Some((origin, 1)) if Some(origin.as_str()) != receiver => {
                let link = parse_linked_store_key(&first.store_key)
                    .map(|row| row.link_id)
                    .unwrap_or_default();
                let label = labels
                    .get(&link)
                    .and_then(|l| clip(l, MAX_LINKED_LABEL_BYTES))
                    .unwrap_or_else(|| UNNAMED_LINK.to_string());
                (origin.clone(), 2, Some(label))
            }
            Some(_) => continue,
        };
        let mut editions = Vec::new();
        for key in &keys {
            // A received card's other editions are stored under its
            // linked listing keys, not the store's own pair.
            let linked = linked_key(card.candidate_source.as_deref(), *key);
            let row = by_key.get(key).or_else(|| {
                linked
                    .as_ref()
                    .and_then(|(source, product)| by_key.get(&(source.as_str(), product.as_str())))
            });
            let Some(row) = row else {
                continue;
            };
            if class_of(row) != class || editions.len() == MAX_LINKED_EDITIONS {
                continue;
            }
            let Some(edition) = shared_edition(row, card, now) else {
                continue;
            };
            let id = (
                edition.store.clone(),
                edition.marketplace.clone(),
                edition.product_id.clone(),
            );
            if used.contains(&id)
                || editions.iter().any(|e: &LinkedEdition| {
                    (&e.store, &e.marketplace, &e.product_id) == (&id.0, &id.1, &id.2)
                })
            {
                continue;
            }
            editions.push(edition);
        }
        let Some(title) = clip(&card.title, MAX_LINKED_TEXT_BYTES) else {
            continue;
        };
        let catalog = match card.work_id.as_deref() {
            Some(work) => library.work_catalog_id(work).await?,
            None => None,
        };
        let shared = LinkedCard {
            origin,
            origin_label,
            hops,
            position: u32::try_from(cards.len()).unwrap_or(u32::MAX),
            catalog: catalog.filter(|id| bookclerk_node_proto::is_catalog_id(id, b'W')),
            metadata: CatalogMetadata {
                title,
                subtitle: clip_opt(card.subtitle.as_deref()),
                authors: clip_opt(card.authors.as_deref()),
                narrators: clip_opt(card.narrators.as_deref()),
                series: clip_opt(card.series.as_deref()),
                series_index: clip_opt(card.series_index.as_deref()),
                publisher: clip_opt(card.publisher.as_deref()),
                length_minutes: card.length_minutes.filter(|m| (0..=1_000_000).contains(m)),
                language: clip_opt(card.language.as_deref()),
                published_at: clip_opt(card.published_at.as_deref()),
                ..CatalogMetadata::default()
            },
            cover_url: card.cover_url.clone().filter(|u| is_linked_url(u)),
            editions,
        };
        // A card whose store gave something the rules refuse (an odd store
        // id) stays here rather than failing the whole list.
        if shared.problem().is_some() {
            continue;
        }
        for edition in &shared.editions {
            used.insert((
                edition.store.clone(),
                edition.marketplace.clone(),
                edition.product_id.clone(),
            ));
        }
        cards.push(shared);
        if cards.len() == MAX_LINKED_CARDS {
            break;
        }
    }
    Ok(LinkedFeed {
        cards: fit_linked_feed(cards),
        refreshing,
    })
}
