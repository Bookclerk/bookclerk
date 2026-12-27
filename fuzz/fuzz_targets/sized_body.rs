//! Coverage-guided fuzzing of the bounded object read
//! (`bookclerk-storage::read_sized_body`): a jailed storage guest gives an
//! object's size and streams its body, and the host serves the result. The
//! oracle in `fuzz/oracles/sized_body.rs` is shared with the crate's corpus
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/sized_body.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
