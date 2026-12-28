//! Replays the checked-in `transcript_file` and `transcript_words` fuzz
//! corpora in PR CI (no libFuzzer required), so an input that once broke
//! a reader stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_transcript::file::Transcript;
use bookclerk_transcript::words::SpokenWords;

#[path = "../../../fuzz/oracles/transcript_file.rs"]
mod oracle;

#[path = "../../../fuzz/oracles/transcript_words.rs"]
mod words_oracle;

/// Every file in `fuzz/corpus/<target>`, sorted.
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target);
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
    for path in corpus_files("transcript_file") {
        let bytes = std::fs::read(&path).expect("read seed");
        oracle::check(&bytes);
    }
}

/// The seeds meant as readable are read, so the oracle's checks of an
/// accepted file run; the rest are refused.
#[test]
fn the_corpus_holds_accepted_and_refused_files() {
    let accepted: Vec<String> = corpus_files("transcript_file")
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

#[test]
fn fuzz_corpus_transcript_words_replays() {
    let mut accepted = Vec::new();
    for path in corpus_files("transcript_words") {
        let bytes = std::fs::read(&path).expect("read seed");
        words_oracle::check(&bytes);
        if SpokenWords::default().read_segment(&bytes).is_ok() {
            accepted.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    assert_eq!(accepted, ["long-count", "nothing-said", "sentence"]);
}

/// A text with more different words than are kept: the oracle leaves out
/// the same ones, and still counts a kept word said again after them.
#[test]
fn the_words_oracle_keeps_as_many_words() {
    let most = bookclerk_transcript::words::MAX_WORDS;
    let mut text = String::new();
    for n in 0..most + 2 {
        text.push_str(&format!("w{n} "));
    }
    text.push_str("w0");
    words_oracle::check(text.as_bytes());
    let mut spoken = SpokenWords::default();
    spoken.add_text(&text);
    assert_eq!(spoken.iter().count(), most);
    assert!(spoken.iter().any(|word| word == ("w0", 2)));
}
