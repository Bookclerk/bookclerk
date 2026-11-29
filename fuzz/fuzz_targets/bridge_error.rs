//! Coverage-guided parsing of bridge error bodies
//! (`bookclerk-workerd::bridge_http::envelope_error`): the isolate's error
//! when a fetched file fails to open, which the launcher hands the host.
//! The oracle in `fuzz/oracles/bridge_error.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/bridge_error.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
