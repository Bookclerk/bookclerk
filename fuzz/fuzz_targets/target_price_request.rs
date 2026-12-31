//! Coverage-guided checks of the price a wish waits for
//! (`bookclerk-library::parse_target_price_request`): the body of
//! `PUT /api/wishlist/{uuid}/target-price`. The oracle in
//! `fuzz/oracles/target_price_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/target_price_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
