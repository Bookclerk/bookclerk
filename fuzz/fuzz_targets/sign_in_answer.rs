//! Coverage-guided checks of the browser sign-in the host serves on the
//! library's own origin (`bookclerk-plugin-abi::sign_in`): request targets,
//! the URLs a guest sends the browser to, the guest's `SignInResponse` and
//! the browser headers the guest may see. The oracle in
//! `fuzz/oracles/sign_in_answer.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/sign_in_answer.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
