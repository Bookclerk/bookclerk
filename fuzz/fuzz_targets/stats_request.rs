//! Coverage-guided checks of what a caller sends the stats routes
//! (`bookclerk-library::parse_stats_settings_request`,
//! `parse_shared_goal_request`, `parse_stats_query`): the bodies of
//! `PATCH /api/stats/settings` and `PUT /api/stats/goal`, and the `period`
//! and `tz` of the stats pages. The oracle in
//! `fuzz/oracles/stats_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/stats_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
