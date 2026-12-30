//! Coverage-guided fuzzing of the media worker's chapter writer
//! (`bookclerk-codecs::write_audiobook_chapters`) over untrusted M4B files.
//! The oracle in `fuzz/oracles/chapter_write.rs` is shared with the crate's
//! corpus replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/mp4_audio.rs"]
mod mp4_audio;

#[path = "../oracles/chapter_write.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _written = oracle::check(data);
});
