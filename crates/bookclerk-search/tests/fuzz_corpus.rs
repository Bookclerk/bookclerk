//! Replays the checked-in fuzz corpus of the Library's search text in PR CI
//! (no libFuzzer required), with the oracle its fuzz target runs
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::Path;

/// The `library_search_query` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/library_search_query.rs"]
mod library_search_query_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_library_search_query_replays() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/library_search_query")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let path = entry
            .expect("entry")
            .path()
            .canonicalize()
            .expect("canonicalize seed");
        // Inline canonicalize then starts_with at the sink (CodeQL two-state barrier).
        if path.starts_with(&dir) && path.is_file() {
            library_search_query_oracle::check(&std::fs::read(&path).expect("read seed"));
            replayed += 1;
        }
    }
    assert!(replayed > 0, "empty corpus");
}

/// A cheap walk over texts built from the characters the grammar gives a
/// meaning to, beside the seeds: the same sequence every run.
#[test]
fn texts_made_of_syntax_and_names_hold_the_oracle() {
    const PARTS: [&str; 24] = [
        "dune",
        "small",
        "gods",
        "the",
        "it",
        "-",
        "\"",
        ":",
        "author:",
        "title:",
        "isbn:",
        "OR",
        "NOT",
        "AND",
        "(",
        ")",
        "'",
        "J.",
        "K",
        "é",
        "\u{301}",
        "9780441172719",
        "三体",
        "herbrt",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(below).unwrap_or(1)).unwrap_or(0)
    };
    for _ in 0..2_000 {
        let mut text = String::new();
        for _ in 0..=next(9) {
            text.push_str(PARTS[next(PARTS.len())]);
            if next(3) > 0 {
                text.push(' ');
            }
        }
        library_search_query_oracle::check(text.as_bytes());
    }
}
