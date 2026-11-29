//! Replays the checked-in `genre_labels` fuzz corpus in PR CI (no libFuzzer
//! required), so a label path that once broke bounding, the stored text or
//! the matcher stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/genre_labels.rs"]
mod oracle;

/// Every file in `fuzz/corpus/genre_labels`, sorted.
fn corpus_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/genre_labels");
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
fn fuzz_corpus_genre_labels_replays() {
    for path in corpus_files() {
        let bytes = std::fs::read(&path).expect("read seed");
        oracle::check(&bytes);
    }
}
