//! Coverage-guided checks of a written biography's body
//! (`bookclerk-library::parse_biography_request`): the body of
//! `PUT /api/contributors/{id}/biography`. The oracle in
//! `fuzz/oracles/biography_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/biography_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
