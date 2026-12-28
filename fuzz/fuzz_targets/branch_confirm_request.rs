//! Coverage-guided checks of what a signed-in caller sends to let a branch
//! in (`bookclerk-node-proto::parse_node_invite`, `parse_branch_confirm` and
//! `parse_step_up`): the bodies of `POST /api/config/node-invites` and
//! `POST /api/config/branches/confirm`, and the second factor those and the
//! one of `POST /api/auth/branch-consent` carry. The oracle in
//! `fuzz/oracles/branch_confirm_request.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/branch_confirm_request.rs"]
mod oracle;

#[path = "../oracles/plain_object.rs"]
mod plain_object;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
