//! Coverage-guided checks of the rows one shared node's observability
//! store hands another for a query (`bookclerk-plugin-abi::observability`):
//! a `hotRows` answer as it travels between nodes, checked before the
//! asking store reads it. The oracle in
//! `fuzz/oracles/observability_hot_rows.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_hot_rows.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
