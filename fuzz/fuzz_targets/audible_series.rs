//! Coverage-guided parsing of Audible's catalog reply for a series product
//! (`bookclerk-audible-catalog::parse_series_listing`). The store controls
//! these bytes, and the books they name (with their series positions) are
//! what the catalog fill pools for a series page. The oracle in
//! `fuzz/oracles/audible_series.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_series.rs"]
mod oracle;

/// Largest input worth parsing; a long series' reply is a few tens of KiB.
const MAX_INPUT_BYTES: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
