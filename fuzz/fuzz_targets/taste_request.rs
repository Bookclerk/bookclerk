//! Coverage-guided checks of what a patron sends the taste routes
//! (`bookclerk-library::parse_taste_radar_request`,
//! `parse_taste_matches_request`, `parse_taste_axis_request`, `parse_taste_settings_request`,
//! `TasteAxisId::parse`, `TasteWorkId::parse`): the bodies of
//! `POST /api/discover/taste/radar`, `POST /api/discover/taste/matches`,
//! `PATCH /api/discover/taste/axes/{axis_id}` and
//! `PATCH /api/discover/taste`, and the ids in their paths. The oracle in
//! `fuzz/oracles/taste_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/taste_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
