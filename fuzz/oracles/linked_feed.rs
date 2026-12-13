//! Shared oracle for the `linked_feed` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the `cards` list of a `discover.feed` or `discover.cards`
//! frame: recommendations another library or branch sends, which the
//! receiver stores as listings in its catalog pool. The invariants are:
//!
//! - parsing never panics, and refuses bytes over the list size limit;
//! - an accepted list holds at most the card limit; every card names an
//!   origin of 1 to its limit of ASCII letters, digits, `-` or `_`, has 1
//!   or 2 hops and a label only when it has 2, a non-empty title, only
//!   `https` links without whitespace, 1 to the edition limit of editions
//!   with a store id, product id and marketplace within their rules and
//!   prices within their bounds in an upper-case three-letter currency; no
//!   storefront edition appears twice in the list. These are checked here
//!   rather than through the parser's own rule;
//! - an accepted list serializes and parses back to an equal list.

use std::collections::BTreeSet;

use bookclerk_node_proto::{
    parse_linked_feed, MAX_HLC_ORIGIN_BYTES, MAX_LINKED_CARDS, MAX_LINKED_EDITIONS,
    MAX_LINKED_FEED_BYTES, MAX_LINKED_LABEL_BYTES, MAX_LINKED_PRICE_CENTS, MAX_LINKED_URL_BYTES,
};

/// Panics unless `url` is a link a receiver may show.
fn assert_url(url: &str) {
    assert!(
        url.starts_with("https://")
            && url.len() <= MAX_LINKED_URL_BYTES
            && !url.chars().any(|c| c.is_whitespace() || c.is_control()),
        "link {url:?} accepted"
    );
}

/// Checks one input against every invariant.
///
/// # Returns
///
/// Whether the list was accepted.
// Oracle code: re-encoding a parsed list cannot fail, so a panic here is
// the finding.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) -> bool {
    let parsed = parse_linked_feed(data);
    if data.len() > MAX_LINKED_FEED_BYTES {
        assert!(parsed.is_err(), "oversized list accepted");
        return false;
    }
    let Ok(cards) = parsed else {
        return false;
    };
    assert!(cards.len() <= MAX_LINKED_CARDS, "too many cards accepted");
    let mut editions = BTreeSet::new();
    for card in &cards {
        assert!(
            !card.origin.is_empty()
                && card.origin.len() <= MAX_HLC_ORIGIN_BYTES
                && card
                    .origin
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "origin {:?} accepted",
            card.origin
        );
        assert!(
            card.hops == 1 || card.hops == 2,
            "{} hops accepted",
            card.hops
        );
        if let Some(label) = &card.origin_label {
            assert_eq!(card.hops, 2, "a label on a hop-1 card accepted");
            assert!(
                !label.trim().is_empty()
                    && label.len() <= MAX_LINKED_LABEL_BYTES
                    && !label.chars().any(char::is_control),
                "label {label:?} accepted"
            );
        }
        assert!(
            !card.metadata.title.trim().is_empty(),
            "empty title accepted"
        );
        assert!(
            !card.metadata.title.chars().any(char::is_control),
            "title with control characters accepted"
        );
        if let Some(url) = &card.cover_url {
            assert_url(url);
        }
        assert!(
            !card.editions.is_empty() && card.editions.len() <= MAX_LINKED_EDITIONS,
            "{} editions accepted",
            card.editions.len()
        );
        for edition in &card.editions {
            assert!(
                !edition.store.is_empty()
                    && edition
                        .store
                        .bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.')),
                "store {:?} accepted",
                edition.store
            );
            assert!(
                !edition.product_id.is_empty()
                    && edition.product_id.trim() == edition.product_id
                    && !edition.product_id.chars().any(char::is_control),
                "product id {:?} accepted",
                edition.product_id
            );
            assert!(
                edition
                    .marketplace
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
                "marketplace {:?} accepted",
                edition.marketplace
            );
            if let Some(url) = &edition.url {
                assert_url(url);
            }
            if let Some(price) = &edition.price {
                assert!(
                    (0..=MAX_LINKED_PRICE_CENTS).contains(&price.cents),
                    "price {} accepted",
                    price.cents
                );
                assert!(
                    price.currency.len() == 3
                        && price.currency.bytes().all(|b| b.is_ascii_uppercase()),
                    "currency {:?} accepted",
                    price.currency
                );
            }
            assert!(
                editions.insert((
                    edition.store.clone(),
                    edition.marketplace.clone(),
                    edition.product_id.clone()
                )),
                "an edition named twice accepted"
            );
        }
    }
    let again = serde_json::to_vec(&cards).expect("encode accepted list");
    assert_eq!(
        parse_linked_feed(&again).expect("re-parse accepted list"),
        cards,
        "an accepted list does not round-trip"
    );
    true
}
