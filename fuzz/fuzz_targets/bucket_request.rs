//! Coverage-guided checks of what a plugin sends on a `[[buckets]]` binding
//! (`bookclerk-workerd::granted_bucket` and
//! `bookclerk-plugin-abi::bucket`): the `/bucket/*` bodies and queries, and
//! the operator prefix the host joins keys to. The oracle in
//! `fuzz/oracles/bucket_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/bucket_request.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
