//! Coverage-guided fuzzing of the embedded tag reader
//! (`bookclerk-tags::TagReader`) over Matroska and WebM files, whose EBML
//! structure, index and chapter editions the general `tags_read` target
//! rarely reaches. The oracles in `fuzz/oracles/tags_read.rs` and
//! `fuzz/oracles/tags_matroska.rs` are shared with the crate's corpus
//! replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/tags_read.rs"]
mod read_oracle;

#[path = "../oracles/tags_matroska.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let file = oracle::file_for(data);
    read_oracle::check(&file);
    oracle::check(&file);
});
