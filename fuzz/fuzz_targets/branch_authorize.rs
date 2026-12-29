//! Coverage-guided checks of a joining branch's authorization request
//! (`bookclerk-node-proto::parse_branch_query` and `branch_request_problem`):
//! the query `/oidc/authorize` turns into the page that lets a branch join.
//! The oracle in `fuzz/oracles/branch_authorize.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/branch_authorize.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
