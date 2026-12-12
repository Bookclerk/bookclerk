//! Coverage-guided checks of the SQL an operator sends to a local
//! observability store through `POST /api/observability/query`
//! (`bookclerk-plugin-observability-store`'s `query::referenced_tables` and
//! `query::run`): table admission, the read-only refusal and the answer's
//! shape. The oracle in `fuzz/oracles/observability_store_query.rs` is
//! shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_store_query.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
