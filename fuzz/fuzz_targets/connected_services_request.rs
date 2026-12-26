//! Coverage-guided checks of what a patron's browser sends the connected
//! services routes (`bookclerk-library::parse_patron_link_body`,
//! `parse_patron_link_removal` and `parse_link_code_request`): the bodies of
//! `POST /api/me/connected-services/pending`, `/confirm`, `/remove` and
//! `/code`, and of `POST /api/plugins/link-codes`. The oracle in `fuzz/oracles/connected_services_request.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/connected_services_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
