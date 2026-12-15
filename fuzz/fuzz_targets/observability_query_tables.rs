//! Coverage-guided checks of which store tables the host asks other
//! replicas for before an observability query runs
//! (`bookclerk-observability::query_tables::store_tables_read`), against
//! the store's own reading of the same SQL. The oracle in
//! `fuzz/oracles/observability_query_tables.rs` is shared with the replay
//! test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_query_tables.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
