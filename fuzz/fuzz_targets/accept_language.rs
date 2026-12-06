//! Coverage-guided reading of a browser's `Accept-Language`
//! (`bookclerk-audible-catalog::marketplace_for_languages`), which
//! preselects the store on the Audible sign-in page the library serves to
//! whoever opens it. The oracle in `fuzz/oracles/accept_language.rs` is
//! shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/accept_language.rs"]
mod oracle;

/// Largest header worth reading; browsers send well under a kilobyte.
const MAX_INPUT_BYTES: usize = 8 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    oracle::check(data);
});
