//! Replays the checked-in `transcript_file` fuzz corpus in PR CI (no
//! libFuzzer required), so a transcript file that once broke the reader
//! stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_transcript::file::Transcript;

#[path = "../../../fuzz/oracles/transcript_file.rs"]
mod oracle;

/// Every file in `fuzz/corpus/transcript_file`, sorted.
fn corpus_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/transcript_file");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no seeds in {}", dir.display());
    files
}

#[test]
fn fuzz_corpus_transcript_file_replays() {
    for path in corpus_files() {
        let bytes = std::fs::read(&path).expect("read seed");
        oracle::check(&bytes);
    }
}

/// The seeds meant as readable are read, so the oracle's checks of an
/// accepted file run; the rest are refused.
#[test]
fn the_corpus_holds_accepted_and_refused_files() {
    let accepted: Vec<String> = corpus_files()
        .into_iter()
        .filter(|path| Transcript::parse(&std::fs::read(path).expect("read seed")).is_ok())
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        accepted,
        [
            "full-without-word-times",
            "nothing-heard",
            "sample-with-word-times"
        ]
    );
}
