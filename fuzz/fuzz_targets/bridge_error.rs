//! Coverage-guided parsing of bridge error bodies
//! (`bookclerk-workerd::bridge_http::envelope_error` and
//! `stream_failure_reply`): the isolate's error when a fetched file fails to
//! open, or fails after sending bytes, which the launcher hands the host.
//! The oracle in `fuzz/oracles/bridge_error.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/bridge_error.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
