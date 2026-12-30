//! Coverage-guided checks of sign-in provider answers (`bookclerk-oidc`): ID tokens, the
//! keys they are verified with, and discovery documents.
//! The oracle in `fuzz/oracles/id_token.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/id_token.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
