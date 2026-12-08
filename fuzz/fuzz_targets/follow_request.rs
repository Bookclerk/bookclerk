//! Coverage-guided checks of what a patron sends the follow routes
//! (`bookclerk-library::parse_follow_request`,
//! `parse_series_wish_request`, `FollowEntityId::parse`): the bodies of
//! `PUT /api/follows/{kind}/{id}` and `POST /api/series/{id}/wish`, and
//! the id in their paths. The oracle in `fuzz/oracles/follow_request.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/follow_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
