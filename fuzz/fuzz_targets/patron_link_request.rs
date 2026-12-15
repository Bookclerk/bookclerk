//! Coverage-guided checks of what a patron's browser sends a branch's
//! patron link routes (`bookclerk-node-proto::parse_patron_link_library`
//! and `parse_patron_link_callback`): the bodies of
//! `POST /api/me/linked-libraries/start`, `/callback` and `/unlink`. The
//! oracle in `fuzz/oracles/patron_link_request.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/patron_link_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
