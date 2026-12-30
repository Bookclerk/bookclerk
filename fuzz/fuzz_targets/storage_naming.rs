//! Coverage-guided checks of the storage names spelled from a store's metadata
//! (`bookclerk-acquire::storage_key_with_contexts` and `ChapterNaming`).
//! The oracle in `fuzz/oracles/storage_naming.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/storage_naming.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
