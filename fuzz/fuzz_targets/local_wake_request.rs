//! Coverage-guided checks of the daemon's local wake request body
//! (`bookclerk-library::commit_signal::parse_wake_request`): the body of
//! `POST /api/local/wake`. The oracle in
//! `fuzz/oracles/local_wake_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/local_wake_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
