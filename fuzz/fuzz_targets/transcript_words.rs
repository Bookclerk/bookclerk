//! Coverage-guided reading of one stored segment of a transcript's words
//! (`bookclerk-transcript::words`), as the database plugin hands it back.
//! The oracle in `fuzz/oracles/transcript_words.rs` is shared with the
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/transcript_words.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
