//! Replays the checked-in `storage_naming` fuzz corpus in PR CI (no libFuzzer
//! required), so a title that once named a file badly stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

/// The `storage_naming` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/storage_naming.rs"]
mod oracle;

/// Every file in `fuzz/corpus/<target>/`, with its name, sorted.
fn corpus(target: &str) -> Vec<(String, Vec<u8>)> {
    let dir = corpus_dir(target);
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            (name.to_owned(), std::fs::read(&path).expect("read seed"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty {target} corpus");
    files
}

/// `fuzz/corpus/<target>`.
fn corpus_dir(target: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
}

#[test]
fn fuzz_corpus_storage_naming_holds_invariants() {
    let mut named = 0;
    for (name, bytes) in corpus("storage_naming") {
        println!("{name}");
        named += usize::from(oracle::check(&bytes));
    }
    assert!(named > 0, "no seed has a title");
}
