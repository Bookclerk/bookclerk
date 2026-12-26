//! Coverage-guided checks of the proof a local program asks the daemon for
//! before it sends the operator token (`bookclerk-secrets::local_identity`):
//! the challenge in `POST /api/local/identity` and the answer to it. The
//! oracle in `fuzz/oracles/local_identity.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/local_identity.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
