//! Coverage-guided fuzzing of the reader of `bookclerk import native`
//! backups (`bookclerk-archive::read_backup`). The oracle in
//! `fuzz/oracles/native_backup.rs` is shared with the crate's corpus replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/native_backup.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _files = oracle::check(data);
});
