//! Coverage-guided checks of the refresh token an app presents
//! (`bookclerk-library::OidcRefreshToken::parse`), from `POST /oidc/token`
//! and `POST /oidc/revoke`. The oracle in
//! `fuzz/oracles/oidc_refresh_token.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/oidc_refresh_token.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
