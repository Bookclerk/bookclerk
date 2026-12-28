//! Coverage-guided checks of the ID token claims that confirm an Owner's
//! operator access (`bookclerk-library::signed_in_since`), from the callback
//! of `GET /api/auth/oidc/elevate`. The oracle in
//! `fuzz/oracles/provider_sign_in.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/provider_sign_in.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
