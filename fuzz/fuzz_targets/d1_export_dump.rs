//! Coverage-guided fuzzing of the D1 export loader the `d1` guest runs for a
//! consistent backup read (`bookclerk-plugin-database-d1::dump`). The oracle
//! in `fuzz/oracles/d1_export_dump.rs` is shared with the crate's corpus
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/d1_export_dump.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
