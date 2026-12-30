//! Coverage-guided validation of storefront customer reviews
//! (`bookclerk-plugin-abi::validate_customer_reviews`). A page of reviews is
//! a jailed guest's `ContentSource.listReviews` reply, holding text strangers
//! wrote on the store, and the host validates it before showing it. The
//! oracle in `fuzz/oracles/customer_reviews.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/customer_reviews.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
