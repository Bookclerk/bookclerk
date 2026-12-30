//! Coverage-guided fuzzing of the addresses from stores and metadata sources
//! that a plugin may be given (`bookclerk-library::is_public_url`). The
//! oracle in `fuzz/oracles/public_url.rs` is shared with the crate's corpus
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/public_url.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
