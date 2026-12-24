//! Coverage-guided checks of the `filters` a signed-in caller sends
//! `GET /api/library/works` (`bookclerk-library::parse_works_filters`),
//! and of the taste's part of a store search (`ByTaste::parse`).
//! The oracle in `fuzz/oracles/works_filters_request.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/works_filters_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
