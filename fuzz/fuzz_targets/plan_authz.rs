//! Coverage-guided checks of the scan, acquire and fill planners
//! (`bookclerk-control-plane::plan_scan` / `plan_acquire` / `plan_fill`):
//! every job planned for a Member reaches only store accounts linked to that
//! Member, and a fill copies exactly the titles it names. The
//! oracle in `fuzz/oracles/plan_authz.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/plan_authz.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
