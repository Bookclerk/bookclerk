//! Coverage-guided checks of the media worker's tag writers
//! (`bookclerk-codecs::fixup_audiobook_sync`) over untrusted MP4, MP3, FLAC
//! and Ogg files.
//! The oracle in `fuzz/oracles/tag_fixup.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/mp4_audio.rs"]
mod mp4_audio;

#[path = "../oracles/tag_fixup.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    let _ = oracle::check(data);
});
