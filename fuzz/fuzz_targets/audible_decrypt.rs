//! Coverage-guided progressive decrypt of untrusted Audible downloads.
//!
//! A download reaches the plugin's decrypt passes byte for byte: its `tenc`
//! boxes, auxiliary IV tables (`saiz`/`saio`) and every audio track's sample
//! tables. The passes take filesystem paths, so each input is written to a
//! per-process scratch file first. The oracle in
//! `fuzz/oracles/audible_decrypt.rs` is shared with the plugin's replay test.

#![no_main]

use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/audible_decrypt.rs"]
mod oracle;

/// Scratch input and output paths, unique to this fuzzing process.
fn scratch_paths() -> &'static (PathBuf, PathBuf) {
    static PATHS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    PATHS.get_or_init(|| {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        (
            dir.join(format!("bookclerk-audible-decrypt-fuzz-{pid}.mp4")),
            dir.join(format!("bookclerk-audible-decrypt-fuzz-{pid}-out.m4b")),
        )
    })
}

fuzz_target!(|data: &[u8]| {
    if data.len() > oracle::MAX_INPUT_BYTES {
        return;
    }
    let (input, output) = scratch_paths();
    if std::fs::write(input, data).is_err() {
        return;
    }
    oracle::check(input, output, data);
});
