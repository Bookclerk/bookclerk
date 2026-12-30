//! Coverage-guided reading of the Audible sign-in
//! (`bookclerk-plugin-source-audible`): the form a browser submits with an
//! email and password, and the pages Amazon answers. Anyone who can reach
//! the library's sign-in page controls the first, Amazon the second. The
//! oracle in `fuzz/oracles/audible_sign_in.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_sign_in.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    if data.len() > oracle::MAX_INPUT_BYTES {
        return;
    }
    let _ = oracle::check(data);
});
