//! Coverage-guided checks of who counts as being on this computer and who may
//! take a recovery copy of the library key (`bookclerk-secrets::local_access`).
//! The oracle in `fuzz/oracles/local_access.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/local_access.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
