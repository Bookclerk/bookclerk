//! Coverage-guided checks of what a patron sends about their store sync,
//! ratings, reading and reviews (`bookclerk-library::parse_review_request`,
//! `parse_work_state_review`, `parse_work_state_ratings`,
//! `parse_work_state_reading` and `parse_personal_sync_request`): the
//! `review`, the rating fields and the reading fields of
//! `PUT /api/library/works/{id}/state` and the body of the
//! personal-sync route. The oracle in `fuzz/oracles/personal_request.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/personal_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
