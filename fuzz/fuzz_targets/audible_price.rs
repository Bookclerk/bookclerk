//! Coverage-guided reading of the `price` object of an Audible catalog
//! product (`bookclerk-plugin-source-audible::catalog::price_hint`). The
//! store controls these bytes, and the prices are shown on cards, kept in the
//! library and compared between stores. The oracle in
//! `fuzz/oracles/audible_price.rs` is shared with the plugin's replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_price.rs"]
mod oracle;

/// Largest input worth parsing; a real `price` object is about 300 bytes.
const MAX_INPUT_BYTES: usize = 8 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
