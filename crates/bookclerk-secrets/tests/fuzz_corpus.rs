//! Replays the checked-in fuzz corpus of the boundary this crate owns in PR
//! CI (no libFuzzer required), with the fuzz target's oracle
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracle lives in `fuzz/oracles/` and is included here with `#[path]`,
//! so the test and its fuzz target cannot drift apart: the local identity
//! challenge and its answer (`local_identity`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::Path;

/// The `local_identity` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/local_identity.rs"]
#[allow(clippy::expect_used)]
mod local_identity_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_local_identity_replays() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/local_identity")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut seen = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        let path = entry.expect("entry").path().canonicalize().expect("seed");
        if !path.starts_with(&dir) || !path.is_file() {
            continue;
        }
        seen.push(local_identity_oracle::check(
            &std::fs::read(&path).expect("read"),
        ));
    }
    // The seeds reach both sides of both readers.
    assert!(seen.iter().any(|accepted| accepted.challenge));
    assert!(seen.iter().any(|accepted| accepted.answer));
    assert!(seen
        .iter()
        .any(|accepted| !accepted.challenge && !accepted.answer));
}
