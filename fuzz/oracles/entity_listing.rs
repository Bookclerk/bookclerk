//! Shared oracle for the `entity_listing` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `ContentSource.listSeries` / `listContributor` reply a
//! storefront guest could return, framed with the request it answers: byte
//! 0 is the page the host asked for, byte 1 the page size, and the rest is
//! the unpacked `EntityListing` message. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_entity_listing`] accepts the reply exactly when the
//!   independent restatement below finds every rule kept: no more books than
//!   asked for (or than `MAX_ENTITY_PAGE`), none when not found, a next page
//!   past the one asked for, and a profile within its byte bounds with only
//!   `https://` links;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_entity_listing_bytes, encode_entity_listing_bytes, validate_entity_listing,
    EntityListing, MAX_ENTITY_DESCRIPTION_BYTES, MAX_ENTITY_NAME_BYTES, MAX_ENTITY_PAGE,
    MAX_ENTITY_URL_BYTES,
};

/// Largest input worth decoding; real replies at every cap are far smaller.
pub const MAX_INPUT_BYTES: usize = 512 * 1024;

/// A profile link restated: absent, or short enough and on `https`.
fn link_ok(link: Option<&String>) -> bool {
    match link {
        None => true,
        Some(link) => link.len() <= MAX_ENTITY_URL_BYTES && link.get(..8) == Some("https://"),
    }
}

/// The reply rules restated directly: true when the reply keeps them all.
fn keeps_every_rule(listing: &EntityListing, page: u32, limit: u32) -> bool {
    let cap = if limit == 0 {
        MAX_ENTITY_PAGE
    } else {
        MAX_ENTITY_PAGE.min(limit as usize)
    };
    let first = if page == 0 { 1 } else { page };
    let next_ok = match listing.next_page {
        None | Some(0) => true,
        Some(next) => next > first,
    };
    listing.hits.len() <= cap
        && (listing.found || listing.hits.is_empty())
        && next_ok
        && listing
            .profile
            .name
            .as_ref()
            .is_none_or(|n| n.len() <= MAX_ENTITY_NAME_BYTES)
        && listing
            .profile
            .description
            .as_ref()
            .is_none_or(|d| d.len() <= MAX_ENTITY_DESCRIPTION_BYTES)
        && link_ok(listing.profile.image_url.as_ref())
        && link_ok(listing.profile.url.as_ref())
}

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let [page, limit, message @ ..] = data else {
        return;
    };
    let (page, limit) = (u32::from(*page), u32::from(*limit));
    let Ok(listing) = decode_entity_listing_bytes(message) else {
        return;
    };
    let verdict = validate_entity_listing(&listing, page, limit);
    assert_eq!(
        verdict.is_ok(),
        keeps_every_rule(&listing, page, limit),
        "validation disagrees with the oracle: {verdict:?}"
    );
    if verdict.is_ok() {
        let bytes = encode_entity_listing_bytes(&listing)
            .unwrap_or_else(|err| panic!("an accepted reply must encode: {err}"));
        let again = decode_entity_listing_bytes(&bytes)
            .unwrap_or_else(|err| panic!("an encoded reply must decode: {err}"));
        // Compared through `Debug`: a rating of NaN is not equal to itself
        // under `PartialEq`, but prints the same both times.
        assert_eq!(
            format!("{again:?}"),
            format!("{listing:?}"),
            "an accepted reply round-trips"
        );
        assert!(validate_entity_listing(&again, page, limit).is_ok());
    }
}
