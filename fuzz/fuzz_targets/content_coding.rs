//! Coverage-guided checks of the compressed answers the Rust plugin SDK's
//! socket-proxy client decodes (`bookclerk-plugin-sdk::http::content_coding`):
//! the coding and body an origin picks, split into chunks as the network
//! delivers them. The oracle in `fuzz/oracles/content_coding.rs` is shared
//! with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/content_coding.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
