//! Coverage-guided validation of storefront personal-state replies
//! (`bookclerk-plugin-abi::validate_read_personal_state` /
//! `validate_write_personal_state` / `validate_wanted_titles`). A
//! personal-state reply is a jailed guest's
//! `ContentSource.readPersonalState`, `writePersonalState` or
//! `listWantedTitles` answer, and the host validates it before merging an
//! account holder's position, finished flag, ratings and review, or wishing
//! for the titles they want to read. The oracle in
//! `fuzz/oracles/personal_state_reply.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/personal_state_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
