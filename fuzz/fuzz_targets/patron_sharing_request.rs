//! Coverage-guided checks of a patron sharing body
//! (`bookclerk-control-plane::parse_patron_sharing_patch`): the body of
//! `PATCH /api/sharing/library` and `PATCH /api/sharing/me`. The oracle in
//! `fuzz/oracles/patron_sharing_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/patron_sharing_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
