//! Coverage-guided check of what an approved plugin receives of an event:
//! `bookclerk-plugin-manifest::event_access` over approved scope names, and
//! `bookclerk-library`'s `payload_without_identity` over a payload another
//! plugin wrote. The oracle in `fuzz/oracles/event_consent.rs` is shared with
//! the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/event_consent.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
