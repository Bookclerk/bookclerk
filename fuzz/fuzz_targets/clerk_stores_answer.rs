//! Coverage-guided checks of a library's answers to a clerk that connects
//! store accounts (`bookclerk-node-proto::parse_clerk_stores` and
//! `parse_clerk_sign_in_page`): the bodies the library sends back from
//! `/api/clerk/v1/stores` and `/api/clerk/v1/stores/sign-in`. The oracle in
//! `fuzz/oracles/clerk_stores_answer.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/clerk_stores_answer.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
