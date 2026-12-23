//! Replays the checked-in `title_meta_fill`, `title_meta_cover`,
//! `shelf_request`, `embed_text` and `genre_ladders` fuzz
//! corpora in PR CI (no libFuzzer required) with each fuzz target's oracle:
//! a title-meta query is served exactly when it has the documented shape,
//! and the storefront lookups it plans follow the documented order and
//! caps; a See all request is accepted exactly when its shelf id and query
//! follow the documented rules; a book's embedded text holds its whole
//! description in pieces; a genre line splits into the documented ladders
//! and paths (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracles live in `fuzz/oracles/` and are included here with
//! `#[path]`, so these tests and the fuzz targets cannot drift apart.
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/title_meta_fill.rs"]
mod oracle;

/// The `title_meta_cover` oracle, shared with the fuzz target: a found
/// cover is kept only on the products the answer's own ASIN or ISBN names.
#[path = "../../../fuzz/oracles/title_meta_cover.rs"]
mod title_meta_cover_oracle;

/// The `shelf_request` oracle, shared with the fuzz target: a See all
/// request is accepted exactly when its shelf id and query follow the
/// documented rules, and reads to the documented page.
#[path = "../../../fuzz/oracles/shelf_request.rs"]
mod shelf_request_oracle;

/// The `embed_text` oracle, shared with the fuzz target: a book's text
/// holds its whole description in pieces, and no field can add a piece.
#[path = "../../../fuzz/oracles/embed_text.rs"]
mod embed_text_oracle;

/// The `genre_ladders` oracle, shared with the fuzz target: a genre line
/// splits into the documented ladders, paths and narrowest genres.
#[path = "../../../fuzz/oracles/genre_ladders.rs"]
mod genre_ladders_oracle;

/// Regular files directly under `fuzz/corpus/<target>/`, canonicalized and
/// confined to that directory.
// Test helper: a missing corpus is a failed test, not a handled error.
#[allow(clippy::expect_used)]
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty fuzz corpus for {target}");
    files
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_title_meta_fill_replays() {
    let (mut served, mut refused) = (0, 0);
    for path in corpus_files("title_meta_fill") {
        if oracle::check(&std::fs::read(&path).expect("read")) {
            served += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(served > 0, "no title_meta_fill seed was served");
    assert!(refused > 0, "every title_meta_fill seed was refused");
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_title_meta_cover_replays() {
    let (mut kept, mut refused) = (0, 0);
    for path in corpus_files("title_meta_cover") {
        if title_meta_cover_oracle::check(&std::fs::read(&path).expect("read")) {
            kept += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(kept > 0, "no title_meta_cover seed kept a cover");
    assert!(refused > 0, "every title_meta_cover seed kept a cover");
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_shelf_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("shelf_request") {
        if shelf_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no shelf_request seed was accepted");
    assert!(refused > 0, "no shelf_request seed was refused");
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_embed_text_replays() {
    let (mut pieces, mut whole) = (0, 0);
    for path in corpus_files("embed_text") {
        if embed_text_oracle::check(&std::fs::read(&path).expect("read")) {
            pieces += 1;
        } else {
            whole += 1;
        }
    }
    // The seeds reach both sides.
    assert!(pieces > 0, "no embed_text seed was cut into pieces");
    assert!(whole > 0, "every embed_text seed was cut into pieces");
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_genre_ladders_replays() {
    let (mut named, mut none) = (0, 0);
    for path in corpus_files("genre_ladders") {
        if genre_ladders_oracle::check(&std::fs::read(&path).expect("read")) {
            named += 1;
        } else {
            none += 1;
        }
    }
    // The seeds reach both sides.
    assert!(named > 0, "no genre_ladders seed named a genre");
    assert!(none > 0, "every genre_ladders seed named a genre");
}
