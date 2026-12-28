//! Coverage-guided fuzzing of the reader of Libation's
//! `LibationContext.db` (`bookclerk-migrate::read_libation_db`). The oracle in
//! `fuzz/oracles/libation_db.rs` is shared with the crate's corpus replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/libation_db.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _books = oracle::check(data);
});
