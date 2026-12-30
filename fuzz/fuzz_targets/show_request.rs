//! Coverage-guided checks of the bodies that add and follow a show
//! (`bookclerk-control-plane::parse_add_show` and `parse_show_follow`,
//! `POST /api/shows` and `PUT /api/shows/{id}/follow`). The oracle in
//! `fuzz/oracles/show_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/show_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
