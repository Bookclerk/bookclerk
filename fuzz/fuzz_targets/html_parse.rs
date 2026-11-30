//! Coverage-guided checks of the plugin SDK's store-page HTML reader
//! (`bookclerk-plugin-sdk::html`): any page reads into a well-formed tree
//! that survives writing out and reading back, and selectors pick exactly
//! the elements an independent check does. The oracle in
//! `fuzz/oracles/html_parse.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/html_parse.rs"]
mod oracle;

/// Largest input worth checking: a store page fragment; whole pages are
/// covered by the seeds the replay test reads.
const MAX_INPUT_BYTES: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
