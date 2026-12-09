//! Coverage-guided checks of the object keys a local observability store's
//! `FILES` bucket lists back (`bookclerk-plugin-observability-store`'s
//! `files::parse_key`): the table, row range, writer and sequence the store
//! trusts for query admission, retention and deduplication. The oracle in
//! `fuzz/oracles/observability_store_key.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/observability_store_key.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
