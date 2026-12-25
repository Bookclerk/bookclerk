//! Coverage-guided checks of what a patron's browser sends the connected
//! services routes (`bookclerk-library::parse_patron_link_body` and
//! `parse_patron_link_removal`): the bodies of
//! `POST /api/me/connected-services/pending`, `/confirm` and `/remove`. The
//! oracle in `fuzz/oracles/connected_services_request.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/connected_services_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
