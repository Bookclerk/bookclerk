//! Replays the checked-in `throttle_reason` and `offer_terms` fuzz corpora in
//! PR CI (no libFuzzer required), through the same oracles the targets use, so
//! an input that was once misread stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

/// The `throttle_reason` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/throttle_reason.rs"]
mod oracle;

/// The `offer_terms` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/offer_terms.rs"]
mod offer_terms;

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
fn throttle_reason_corpus_keeps_every_invariant() {
    let mut throttles = 0usize;
    let mut refusals = 0usize;
    for path in corpus_files("throttle_reason") {
        let data = std::fs::read(&path).expect("read corpus file");
        oracle::check(&data);
        if bookclerk_storefront::is_throttle_reason(&String::from_utf8_lossy(&data)) {
            throttles += 1;
        } else {
            refusals += 1;
        }
    }
    // The seeds hold both kinds, so both sides of each check run.
    assert!(throttles > 0, "no corpus input was a throttle");
    assert!(refusals > 0, "no corpus input was a plain refusal");
}

#[test]
#[allow(clippy::expect_used)]
fn offer_terms_corpus_keeps_every_invariant() {
    let (mut sales, mut plain, mut ends, mut credits) = (0usize, 0usize, 0usize, 0usize);
    for path in corpus_files("offer_terms") {
        let data = std::fs::read(&path).expect("read corpus file");
        let (hit, hint) = offer_terms::check(&data);
        for terms in [hit, hint] {
            if terms.regular_price_cents.is_some() {
                sales += 1;
            } else {
                plain += 1;
            }
            ends += usize::from(terms.sale_ends_at.is_some());
            credits += usize::from(terms.credit_price.is_some());
        }
    }
    // The seeds hold both kinds, so both sides of each check run.
    assert!(sales > 0 && plain > 0, "{sales} sales, {plain} without one");
    assert!(ends > 0, "no corpus input kept a sale end");
    assert!(credits > 0, "no corpus input kept a credit price");
}
