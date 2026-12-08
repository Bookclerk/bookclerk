//! Coverage-guided checks of what an observability destination hands back to the host
//! (`bookclerk-plugin-abi::observability`): a jailed guest's `logs`,
//! `traces` or `metrics` reply, which decides whether a batch is retried,
//! dropped or counted as partly refused. The oracle in `fuzz/oracles/observability_reply.rs`
//! is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_reply.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
