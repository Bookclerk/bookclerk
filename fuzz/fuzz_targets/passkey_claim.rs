//! Coverage-guided checks of the account and passkey a sign-in with no
//! username claims (`bookclerk-library::claimed_passkey`), from
//! `POST /api/auth/passkeys/login/finish`. The oracle in
//! `fuzz/oracles/passkey_claim.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/passkey_claim.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
