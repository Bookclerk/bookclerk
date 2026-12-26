//! Coverage-guided transcript files (`bookclerk-transcript::file`): the
//! JSON lines stored beside an audio file, which a storage destination or
//! a linked library hands back. The oracle in
//! `fuzz/oracles/transcript_file.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/transcript_file.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
