//! Coverage-guided checks of the body a signed-in caller sends
//! `PATCH /api/preferences` (`bookclerk-library::parse_preferences_patch`).
//! The oracle in `fuzz/oracles/preferences_request.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/preferences_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
