//! Coverage-guided checks of the files a local observability store reads
//! back from its `FILES` bucket (`bookclerk-plugin-observability-store`'s
//! `files::read_parquet`): bytes that storage hands the guest and DataFusion
//! then queries. The oracle in `fuzz/oracles/observability_store_file.rs` is
//! shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_store_file.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
