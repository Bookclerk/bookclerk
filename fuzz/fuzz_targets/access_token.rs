//! Coverage-guided checks of the access tokens apps send to
//! `GET /oidc/userinfo` (`bookclerk-player-api::access_token`). The oracle in
//! `fuzz/oracles/access_token.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/access_token.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
