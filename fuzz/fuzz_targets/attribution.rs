//! Coverage-guided checks of what a campaign's link and open image hand back
//! to the library (`bookclerk-library::engagement`): the open image's token,
//! the attribution in a link's query, and the links it is written into. The
//! oracle in `fuzz/oracles/attribution.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/attribution.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
