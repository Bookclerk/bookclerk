//! Coverage-guided checks of what a clerk sends its library to connect a
//! store account (`bookclerk-node-proto::parse_clerk_store_sign_in` and
//! `parse_clerk_store_password`): the bodies of
//! `POST /api/clerk/v1/stores/sign-in` and `/api/clerk/v1/stores/password`.
//! The oracle in `fuzz/oracles/clerk_store_request.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/clerk_store_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
