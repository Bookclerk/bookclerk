//! Coverage-guided checks of who may open a page of a store sign-in the
//! host serves (`bookclerk-plugin-abi::sign_in`): the page cookie, the
//! fields that tell a page from its parts, and the answers kept for forms
//! that came without the cookie. The oracle in
//! `fuzz/oracles/sign_in_visit.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/sign_in_visit.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
