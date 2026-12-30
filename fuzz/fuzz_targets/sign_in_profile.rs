//! Coverage-guided checks of who a sign-in provider says signed in
//! (`bookclerk-oidc::UpstreamProfile` and `collect_role_claims`): account id,
//! verified address, picture and roles.
//! The oracle in `fuzz/oracles/sign_in_profile.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/sign_in_profile.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
