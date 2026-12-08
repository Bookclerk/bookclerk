//! Coverage-guided checks of the library's observability settings as an
//! operator sends them (`bookclerk-observability::settings::parse_settings`
//! and `check_destinations`): the `settings` of
//! `PUT /api/config/domains/core.observability` and the stored
//! `core.observability` document. The oracle in
//! `fuzz/oracles/observability_settings.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_settings.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
