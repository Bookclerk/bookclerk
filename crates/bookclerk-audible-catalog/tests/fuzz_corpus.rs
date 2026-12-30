//! Replays the checked-in `audible_catalog` and `accept_language` fuzz
//! corpora in PR CI (no
//! libFuzzer required), through the same oracle the target uses, so a
//! catalog answer that once broke a parsing invariant stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

/// The `audible_catalog` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/audible_catalog.rs"]
mod oracle;

/// The `accept_language` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/accept_language.rs"]
mod accept_language;

/// Regular files directly under `fuzz/corpus/<target>/`,
/// canonicalized and confined to that directory.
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
    assert!(!files.is_empty(), "empty {target} corpus");
    files
}

#[test]
#[allow(clippy::expect_used)]
fn audible_catalog_corpus_keeps_every_invariant() {
    let mut genres = 0usize;
    for path in corpus_files("audible_catalog") {
        let data = std::fs::read(&path).expect("read corpus file");
        oracle::check(&data);
        if let Some((&selector, body)) = data.split_first() {
            let list = if selector % 2 == 0 {
                bookclerk_audible_catalog::CatalogList::Products
            } else {
                bookclerk_audible_catalog::CatalogList::SimilarProducts
            };
            genres += bookclerk_audible_catalog::parse_catalog_products(body, list)
                .map_or(0, |titles| {
                    titles.iter().filter(|t| t.categories.is_some()).count()
                });
        }
    }
    // The seeds include real answers, so the per-title genre checks run.
    assert!(genres > 0, "no corpus input yielded a title with genres");
}

/// The author ASIN seed keeps only named authors with a valid ASIN, in
/// order, trimmed and upper-cased.
#[test]
#[allow(clippy::expect_used)]
fn the_author_asin_seed_keeps_named_valid_authors() {
    let data = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/corpus/audible_catalog/products_author_asins"),
    )
    .expect("seed");
    let titles = bookclerk_audible_catalog::parse_catalog_products(
        &data[1..],
        bookclerk_audible_catalog::CatalogList::Products,
    )
    .expect("parse");
    assert_eq!(
        titles[0].author_asins,
        [
            ("James S. A. Corey".to_owned(), "B0AUTHOR01".to_owned()),
            ("Daniel Abraham".to_owned(), "B0AUTHOR04".to_owned()),
        ]
    );
}

#[test]
#[allow(clippy::expect_used)]
fn accept_language_corpus_keeps_every_invariant() {
    let mut picked = 0usize;
    for path in corpus_files("accept_language") {
        let data = std::fs::read(&path).expect("read corpus file");
        accept_language::check(&data);
        picked += usize::from(
            std::str::from_utf8(&data)
                .ok()
                .and_then(bookclerk_audible_catalog::marketplace_for_languages)
                .is_some(),
        );
    }
    // The seeds include real browser headers, so the matching paths run.
    assert!(picked > 0, "no seed picked a marketplace");
}

#[test]
#[allow(clippy::expect_used)]
fn merchandising_flags_never_become_genres() {
    let body = br#"{"products":[{"asin":"B002UP1LXS","title":"The Great Hunt",
        "thesaurus_subject_keywords":["AI_edition_inclusion","la_confidential"]}]}"#;
    let titles = bookclerk_audible_catalog::parse_catalog_products(
        body,
        bookclerk_audible_catalog::CatalogList::Products,
    )
    .expect("parse");
    assert_eq!(titles.len(), 1);
    assert_eq!(titles[0].categories, None);
}

/// The `audible_series` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/audible_series.rs"]
mod series_oracle;

/// Replays every seed of `fuzz/corpus/audible_series/` through the series
/// oracle; the seeds include ordered, odd-sorted and empty series.
#[test]
#[allow(clippy::expect_used)]
fn audible_series_corpus_keeps_every_invariant() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/audible_series")
        .canonicalize()
        .expect("canonicalize series corpus");
    let mut books = 0usize;
    let mut seeds = 0usize;
    for path in std::fs::read_dir(&dir)
        .expect("series corpus")
        .map(|entry| entry.expect("entry").path())
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
    {
        let data = std::fs::read(&path).expect("read corpus file");
        series_oracle::check(&data);
        seeds += 1;
        books += serde_json::from_slice::<serde_json::Value>(&data)
            .ok()
            .and_then(|reply| {
                reply
                    .get("product")
                    .and_then(bookclerk_audible_catalog::parse_series_listing)
            })
            .map_or(0, |series| series.books.len());
    }
    assert!(seeds > 0, "empty audible_series corpus");
    // The seeds include real series, so the book checks run.
    assert!(books > 0, "no corpus input yielded a series with books");
}

/// The `audible_contributor` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/audible_contributor.rs"]
mod contributor_oracle;

/// Replays every seed of `fuzz/corpus/audible_contributor/` through the
/// contributor oracle; the seeds include a full profile, odd line breaks and
/// wrong types.
#[test]
#[allow(clippy::expect_used)]
fn audible_contributor_corpus_keeps_every_invariant() {
    let mut biographies = 0usize;
    for path in corpus_files("audible_contributor") {
        let data = std::fs::read(&path).expect("read corpus file");
        contributor_oracle::check(&data);
        biographies += serde_json::from_slice::<serde_json::Value>(&data)
            .ok()
            .and_then(|reply| {
                reply
                    .get("contributor")
                    .and_then(|c| bookclerk_audible_catalog::parse_contributor(c).biography)
            })
            .map_or(0, |_| 1);
    }
    // The seeds include real profiles, so the text checks run.
    assert!(biographies > 0, "no corpus input yielded a biography");
}

/// The `audible_personal` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/audible_personal.rs"]
mod personal_oracle;

/// Replays every seed of `fuzz/corpus/audible_personal/` through the
/// personal-state oracle; the seeds include positions, paged finished
/// marks, reviews, wishlist cursors and non-JSON bodies.
#[test]
fn audible_personal_corpus_keeps_every_invariant() {
    let files = corpus_files("audible_personal");
    assert!(!files.is_empty(), "empty audible_personal corpus");
    let mut read_something = false;
    for path in files {
        #[allow(clippy::expect_used)]
        let data = std::fs::read(&path).expect("read corpus file");
        personal_oracle::check(&data);
        read_something |= bookclerk_audible_catalog::personal::parse_last_positions(&data)
            .is_ok_and(|p| !p.is_empty())
            || bookclerk_audible_catalog::personal::parse_user_review(&data)
                .is_ok_and(|r| r.is_some());
    }
    // The seeds include real answers, so the value checks run.
    assert!(
        read_something,
        "no corpus input yielded a position or a review"
    );
}
