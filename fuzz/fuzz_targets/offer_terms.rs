//! Coverage-guided conversion of the offer a storefront guest puts on a
//! catalog hit and a purchase hint (`bookclerk-storefront::abi`): prices, the
//! regular price and end of a sale, and credits. The guest controls every
//! field, and the terms are shown on book pages, kept in the library and
//! compared between stores. The oracle in `fuzz/oracles/offer_terms.rs` is
//! shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/offer_terms.rs"]
mod oracle;

/// Largest input worth converting; a real offer is about 100 bytes.
const MAX_INPUT_BYTES: usize = 4 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
