//! Recommendations from linked libraries (`docs/adr/person-state.md`,
//! *Linked recommendations*).
//!
//! Each install keeps a ranked, stored Discover feed per person, built from
//! its own storefronts. Over a link the person is bound on, the two sides
//! trade those feeds as [`LinkedCard`]s, so a branch that runs only one
//! store still shows the person picks from the stores its library runs, and
//! the library learns the branch's picks the same way.
//!
//! A card names its book by identifiers only: its storefront editions
//! (store, marketplace, product id, ASIN, ISBN, the store's link and the
//! price someone without an account pays), its display metadata and its
//! global catalog work id when the sender has one. It never names a local
//! work id, a shelf seed (the seeds are the sender's books), a wish, a
//! member price or an account.
//!
//! A card keeps the library whose stores ranked it ([`LinkedCard::origin`])
//! and how many links it has crossed ([`LinkedCard::hops`]). An install
//! shares the cards of its own stores (hop 1) and the cards it received
//! straight from the library that ranked them (hop 2), never further, and
//! drops a card whose origin is itself.
//!
//! The exchange, always opened by the side that dials:
//!
//! - branch → library: [`crate::Body::DiscoverFeed`] with the branch's own
//!   cards for the person; answered with [`crate::Body::DiscoverCards`].
//! - clerk → library: the clerk socket's `discover.feed`, answered with
//!   `discover.cards` (`crate::ClerkFrame::DiscoverFeed`).
//!
//! [`linked_feed_problem`] is the sans-IO check both sides run on a list
//! before anything is written; the `linked_feed` fuzz target drives it
//! through [`parse_linked_feed`].

use serde::{Deserialize, Serialize};

use crate::catalog::{is_marketplace, is_product_id, is_store_id, CatalogMetadata};
use crate::person::{is_catalog_id, is_hlc_origin};

/// Most cards one feed carries.
pub const MAX_LINKED_CARDS: usize = 60;

/// Most storefront editions one card names.
pub const MAX_LINKED_EDITIONS: usize = 4;

/// Most links a card may have crossed: from the library that ranked it to
/// its neighbour, and on from there once.
pub const MAX_LINKED_HOPS: u8 = 2;

/// Longest [`LinkedCard::origin_label`], in bytes.
pub const MAX_LINKED_LABEL_BYTES: usize = 80;

/// Longest cover or store link, in bytes.
pub const MAX_LINKED_URL_BYTES: usize = 2048;

/// Longest text field of a card's metadata, in bytes.
pub const MAX_LINKED_TEXT_BYTES: usize = 1024;

/// Longest price label, in bytes.
pub const MAX_LINKED_PRICE_LABEL_BYTES: usize = 32;

/// Highest price carried, in minor units.
pub const MAX_LINKED_PRICE_CENTS: i64 = 1_000_000;

/// Largest serialized card list, in bytes: well under a clerk socket frame,
/// so one list and its frame's other fields always fit.
pub const MAX_LINKED_FEED_BYTES: usize = 48 * 1024;

/// One card of a person's feed, as one install recommends it to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedCard {
    /// The library id of the install whose stores ranked the card.
    pub origin: String,
    /// What the sender calls the origin, for a card it forwards (hop 2);
    /// the receiver of a hop-1 card names its sender itself. Shown as
    /// text only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_label: Option<String>,
    /// Links crossed: 1 from the ranking library to its neighbour, 2 for a
    /// card that neighbour passes on.
    pub hops: u8,
    /// The card's place in the sender's feed, from 0: a receiver that
    /// cannot rank the book yet keeps this order.
    pub position: u32,
    /// Global catalog work id (`W…`), when the sender has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Display metadata, as the sender's pool has it.
    pub metadata: CatalogMetadata,
    /// Cover image link (`https`), when the sender has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// The storefront editions the card sells, 1 to
    /// [`MAX_LINKED_EDITIONS`], none twice.
    pub editions: Vec<LinkedEdition>,
}

/// One storefront edition of a [`LinkedCard`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedEdition {
    /// The store's plain id (`audible`, `libro`, ...).
    pub store: String,
    /// Lower-cased marketplace of the listing; empty when the store has
    /// none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub marketplace: String,
    /// The store's product id.
    pub product_id: String,
    /// The edition's ASIN, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asin: Option<String>,
    /// An ISBN of the edition, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    /// The store's page for it (`https`), when the sender has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What someone without a store account pays, as the sender last saw
    /// it. A member price never crosses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<LinkedPrice>,
}

/// A store's non-member price.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedPrice {
    /// The price in minor units of [`Self::currency`], 0 to
    /// [`MAX_LINKED_PRICE_CENTS`].
    pub cents: i64,
    /// ISO 4217 code: three upper-case letters.
    pub currency: String,
    /// The store's own text (`$14.95`), when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// True when `text` is at most `max` bytes with no control characters.
fn plain(text: &str, max: usize) -> bool {
    text.len() <= max && !text.chars().any(char::is_control)
}

/// True for an optional [`plain`] text field.
fn plain_opt(text: Option<&str>, max: usize) -> bool {
    text.is_none_or(|text| plain(text, max))
}

/// True for a link a receiver may show: `https://`, at most
/// [`MAX_LINKED_URL_BYTES`], no whitespace or control characters.
#[must_use]
pub fn is_linked_url(url: &str) -> bool {
    url.len() > "https://".len()
        && url.len() <= MAX_LINKED_URL_BYTES
        && url.starts_with("https://")
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl LinkedPrice {
    /// Why the price is refused, or `None`.
    fn problem(&self) -> Option<&'static str> {
        if !(0..=MAX_LINKED_PRICE_CENTS).contains(&self.cents) {
            return Some("bad_price");
        }
        if self.currency.len() != 3 || !self.currency.bytes().all(|b| b.is_ascii_uppercase()) {
            return Some("bad_currency");
        }
        if !plain_opt(self.label.as_deref(), MAX_LINKED_PRICE_LABEL_BYTES) {
            return Some("bad_price");
        }
        None
    }
}

impl LinkedEdition {
    /// Why the edition is refused, or `None`.
    fn problem(&self) -> Option<&'static str> {
        if !is_store_id(&self.store) {
            return Some("invalid_store");
        }
        if !is_product_id(&self.product_id) {
            return Some("invalid_product_id");
        }
        if !is_marketplace(&self.marketplace) {
            return Some("invalid_marketplace");
        }
        let ids = [self.asin.as_deref(), self.isbn.as_deref()];
        if !ids
            .into_iter()
            .all(|id| id.is_none_or(|id| !id.is_empty() && plain(id, 64) && id.trim() == id))
        {
            return Some("bad_identifier");
        }
        if self.url.as_deref().is_some_and(|url| !is_linked_url(url)) {
            return Some("bad_url");
        }
        self.price.as_ref().and_then(LinkedPrice::problem)
    }
}

impl LinkedCard {
    /// Why the card is refused, or `None`: an origin, 1 to
    /// [`MAX_LINKED_HOPS`] hops, a label only on a forwarded card, a
    /// catalog work id when one is named, a non-empty title, bounded
    /// metadata, an `https` cover and 1 to [`MAX_LINKED_EDITIONS`]
    /// well-formed editions, none twice.
    #[must_use]
    pub fn problem(&self) -> Option<&'static str> {
        if !is_hlc_origin(&self.origin) {
            return Some("bad_origin");
        }
        if self.hops == 0 || self.hops > MAX_LINKED_HOPS {
            return Some("bad_hops");
        }
        if let Some(label) = &self.origin_label {
            if self.hops == 1 || label.trim().is_empty() || !plain(label, MAX_LINKED_LABEL_BYTES) {
                return Some("bad_label");
            }
        }
        if self
            .catalog
            .as_deref()
            .is_some_and(|id| !is_catalog_id(id, b'W'))
        {
            return Some("bad_catalog_id");
        }
        let meta = &self.metadata;
        if meta.title.trim().is_empty() || !plain(&meta.title, MAX_LINKED_TEXT_BYTES) {
            return Some("invalid_title");
        }
        let texts = [
            meta.subtitle.as_deref(),
            meta.authors.as_deref(),
            meta.narrators.as_deref(),
            meta.series.as_deref(),
            meta.series_index.as_deref(),
            meta.asin.as_deref(),
            meta.isbn.as_deref(),
            meta.publisher.as_deref(),
            meta.content_kind.as_deref(),
            meta.language.as_deref(),
            meta.published_at.as_deref(),
        ];
        if !texts
            .into_iter()
            .all(|text| plain_opt(text, MAX_LINKED_TEXT_BYTES))
        {
            return Some("invalid_metadata");
        }
        if meta
            .length_minutes
            .is_some_and(|m| !(0..=1_000_000).contains(&m))
        {
            return Some("invalid_metadata");
        }
        if self
            .cover_url
            .as_deref()
            .is_some_and(|url| !is_linked_url(url))
        {
            return Some("bad_url");
        }
        if self.editions.is_empty() || self.editions.len() > MAX_LINKED_EDITIONS {
            return Some("invalid_editions");
        }
        let mut seen = std::collections::BTreeSet::new();
        for edition in &self.editions {
            if let Some(problem) = edition.problem() {
                return Some(problem);
            }
            if !seen.insert((
                edition.store.as_str(),
                edition.marketplace.as_str(),
                edition.product_id.as_str(),
            )) {
                return Some("invalid_editions");
            }
        }
        None
    }
}

/// Why a card list is refused, or `None`: at most [`MAX_LINKED_CARDS`]
/// cards, each well formed ([`LinkedCard::problem`]), and no storefront
/// edition named by two cards.
#[must_use]
pub fn linked_feed_problem(cards: &[LinkedCard]) -> Option<&'static str> {
    if cards.len() > MAX_LINKED_CARDS {
        return Some("too_many_cards");
    }
    let mut seen = std::collections::BTreeSet::new();
    for card in cards {
        if let Some(problem) = card.problem() {
            return Some(problem);
        }
        for edition in &card.editions {
            if !seen.insert((
                edition.store.as_str(),
                edition.marketplace.as_str(),
                edition.product_id.as_str(),
            )) {
                return Some("duplicate_edition");
            }
        }
    }
    None
}

/// Why a card list arrives broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedFeedError {
    /// Over [`MAX_LINKED_FEED_BYTES`].
    TooLarge,
    /// Not JSON of a card list.
    Malformed,
    /// A card list that breaks a rule of [`linked_feed_problem`].
    Refused(&'static str),
}

/// Parses a serialized card list (the `cards` of a
/// [`crate::Body::DiscoverFeed`] or [`crate::Body::DiscoverCards`]) and
/// checks it with [`linked_feed_problem`]. Sans-IO: the receiver of a frame
/// and the `linked_feed` fuzz target run the same code.
///
/// # Errors
///
/// Returns [`LinkedFeedError`].
pub fn parse_linked_feed(bytes: &[u8]) -> Result<Vec<LinkedCard>, LinkedFeedError> {
    if bytes.len() > MAX_LINKED_FEED_BYTES {
        return Err(LinkedFeedError::TooLarge);
    }
    let cards: Vec<LinkedCard> =
        serde_json::from_slice(bytes).map_err(|_| LinkedFeedError::Malformed)?;
    match linked_feed_problem(&cards) {
        Some(problem) => Err(LinkedFeedError::Refused(problem)),
        None => Ok(cards),
    }
}

/// Why a card list a frame carried is refused, or `None`: what
/// [`parse_linked_feed`] checks, on a list already decoded with its frame.
#[must_use]
pub fn linked_cards_problem(cards: &[LinkedCard]) -> Option<&'static str> {
    if let Some(problem) = linked_feed_problem(cards) {
        return Some(problem);
    }
    match serde_json::to_vec(cards) {
        Ok(bytes) if bytes.len() <= MAX_LINKED_FEED_BYTES => None,
        _ => Some("too_large"),
    }
}

/// The longest prefix of `cards` (at most [`MAX_LINKED_CARDS`]) whose
/// serialized list fits [`MAX_LINKED_FEED_BYTES`]: what a sender sends, so
/// a feed of long titles loses its last cards rather than the frame.
#[must_use]
pub fn fit_linked_feed(mut cards: Vec<LinkedCard>) -> Vec<LinkedCard> {
    cards.truncate(MAX_LINKED_CARDS);
    // Two brackets, and a comma between cards.
    let mut size = 2usize;
    let mut keep = 0usize;
    for (index, card) in cards.iter().enumerate() {
        let len = serde_json::to_vec(card).map_or(usize::MAX, |bytes| bytes.len());
        let next = size
            .saturating_add(len)
            .saturating_add(usize::from(index > 0));
        if next > MAX_LINKED_FEED_BYTES {
            break;
        }
        size = next;
        keep += 1;
    }
    cards.truncate(keep);
    cards
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(origin: &str, product: &str) -> LinkedCard {
        LinkedCard {
            origin: origin.into(),
            origin_label: None,
            hops: 1,
            position: 0,
            catalog: None,
            metadata: CatalogMetadata {
                title: "Dune".into(),
                authors: Some("Frank Herbert".into()),
                ..CatalogMetadata::default()
            },
            cover_url: Some("https://images.example/dune.jpg".into()),
            editions: vec![LinkedEdition {
                store: "audible".into(),
                marketplace: "us".into(),
                product_id: product.into(),
                asin: Some(product.into()),
                isbn: None,
                url: Some(format!("https://www.audible.com/pd/{product}")),
                price: Some(LinkedPrice {
                    cents: 2499,
                    currency: "USD".into(),
                    label: Some("$24.99".into()),
                }),
            }],
        }
    }

    #[test]
    fn a_feed_round_trips_and_its_rules_hold() {
        let cards = vec![card("lib-a", "B001"), card("lib-a", "B002")];
        let bytes = serde_json::to_vec(&cards).unwrap();
        assert_eq!(parse_linked_feed(&bytes).unwrap(), cards);

        let mut forwarded = card("lib-b", "B003");
        forwarded.hops = 2;
        forwarded.origin_label = Some("Riley's library".into());
        assert_eq!(forwarded.problem(), None);
        forwarded.hops = 3;
        assert_eq!(forwarded.problem(), Some("bad_hops"));

        let mut labelled = card("lib-a", "B004");
        labelled.origin_label = Some("x".into());
        assert_eq!(
            labelled.problem(),
            Some("bad_label"),
            "a hop-1 card names no origin"
        );

        let mut insecure = card("lib-a", "B005");
        insecure.editions[0].url = Some("http://audible.com/x".into());
        assert_eq!(insecure.problem(), Some("bad_url"));

        let mut twice = vec![card("lib-a", "B006"), card("lib-b", "B006")];
        assert_eq!(linked_feed_problem(&twice), Some("duplicate_edition"));
        twice.pop();
        assert_eq!(linked_feed_problem(&twice), None);

        let mut priced = card("lib-a", "B007");
        priced.editions[0].price.as_mut().unwrap().currency = "usd".into();
        assert_eq!(priced.problem(), Some("bad_currency"));

        let mut unknown = serde_json::to_value(&cards).unwrap();
        unknown[0]["member_price"] = serde_json::json!(999);
        assert_eq!(
            parse_linked_feed(&serde_json::to_vec(&unknown).unwrap()),
            Err(LinkedFeedError::Malformed),
            "a stray field such as a member price is refused"
        );
    }

    #[test]
    fn a_long_feed_is_cut_to_fit() {
        let mut cards = Vec::new();
        for n in 0..MAX_LINKED_CARDS + 5 {
            let mut c = card("lib-a", &format!("B{n:04}"));
            c.metadata.subtitle = Some("s".repeat(MAX_LINKED_TEXT_BYTES));
            cards.push(c);
        }
        let fitted = fit_linked_feed(cards);
        assert!(fitted.len() < MAX_LINKED_CARDS);
        let bytes = serde_json::to_vec(&fitted).unwrap();
        assert!(bytes.len() <= MAX_LINKED_FEED_BYTES);
        assert_eq!(linked_cards_problem(&fitted), None);
        assert_eq!(parse_linked_feed(&bytes).unwrap(), fitted);
    }
}
