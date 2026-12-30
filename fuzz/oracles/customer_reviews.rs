//! Shared oracle for the `customer_reviews` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `ContentSource.listReviews` reply a storefront guest
//! could return, framed with the request it answers: byte 0 is the page the
//! host asked for, byte 1 the page size, and the rest is the unpacked
//! `CustomerReviews` message. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_customer_reviews`] accepts the reply exactly when the
//!   independent restatement below finds every rule kept: no more reviews
//!   than asked for (or than `MAX_CUSTOMER_REVIEWS`), a next page past the
//!   one asked for, and each review with text, within its byte bounds and at
//!   most five stars;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_customer_reviews_bytes, encode_customer_reviews_bytes, validate_customer_reviews,
    CustomerReview, CustomerReviews, MAX_CUSTOMER_REVIEWS, MAX_CUSTOMER_REVIEW_FIELD_BYTES,
    MAX_CUSTOMER_REVIEW_TEXT_BYTES,
};

/// Largest input worth decoding.
pub const MAX_INPUT_BYTES: usize = 512 * 1024;

/// One review restated: some text that is not only white space, everything
/// within its bound, no rating over five.
fn review_ok(review: &CustomerReview) -> bool {
    let fits = |text: &Option<String>| match text {
        None => true,
        Some(text) => text.len() <= MAX_CUSTOMER_REVIEW_FIELD_BYTES,
    };
    let starred = |stars: Option<u32>| matches!(stars, None | Some(0..=5));
    review.body.chars().any(|c| !c.is_whitespace())
        && review.body.len() <= MAX_CUSTOMER_REVIEW_TEXT_BYTES
        && fits(&review.review_id)
        && fits(&review.title)
        && fits(&review.author_name)
        && fits(&review.submitted_at)
        && starred(review.rating_overall)
        && starred(review.rating_performance)
        && starred(review.rating_story)
}

/// The reply rules restated directly: true when the reply keeps them all.
fn keeps_every_rule(reply: &CustomerReviews, page: u32, limit: u32) -> bool {
    let cap = if limit == 0 {
        MAX_CUSTOMER_REVIEWS
    } else {
        MAX_CUSTOMER_REVIEWS.min(limit as usize)
    };
    let first = if page == 0 { 1 } else { page };
    let next_ok = match reply.next_page {
        None | Some(0) => true,
        Some(next) => next > first,
    };
    reply.reviews.len() <= cap && next_ok && reply.reviews.iter().all(review_ok)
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
    let Ok(reply) = decode_customer_reviews_bytes(message) else {
        return;
    };
    let verdict = validate_customer_reviews(&reply, page, limit);
    assert_eq!(
        verdict.is_ok(),
        keeps_every_rule(&reply, page, limit),
        "validation disagrees with the oracle: {verdict:?}"
    );
    if verdict.is_ok() {
        let bytes = encode_customer_reviews_bytes(&reply)
            .unwrap_or_else(|err| panic!("an accepted reply must encode: {err}"));
        let again = decode_customer_reviews_bytes(&bytes)
            .unwrap_or_else(|err| panic!("an encoded reply must decode: {err}"));
        assert_eq!(again, reply, "an accepted reply round-trips");
        assert!(validate_customer_reviews(&again, page, limit).is_ok());
    }
}
