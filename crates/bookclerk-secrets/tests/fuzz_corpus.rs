//! Replays the checked-in fuzz corpora of the boundaries this crate owns in PR
//! CI (no libFuzzer required), with the fuzz targets' oracles
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracles live in `fuzz/oracles/` and are included here with `#[path]`,
//! so a test and its fuzz target cannot drift apart: who is on this computer
//! and may take a recovery copy (`local_access`), and the local identity
//! challenge and its answer (`local_identity`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::Path;

/// The `local_access` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/local_access.rs"]
#[allow(clippy::expect_used)]
mod local_access_oracle;

/// The `local_identity` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/local_identity.rs"]
#[allow(clippy::expect_used)]
mod local_identity_oracle;

/// The names and contents of a target's seeds.
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn seeds(target: &str) -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut seeds = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        let path = entry.expect("entry").path().canonicalize().expect("seed");
        if !path.starts_with(&dir) || !path.is_file() {
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        seeds.push((name.into_owned(), std::fs::read(&path).expect("read")));
    }
    seeds
}

#[test]
fn fuzz_corpus_local_access_replays() {
    let seeds = seeds("local_access");
    assert!(!seeds.is_empty());
    for (name, data) in seeds {
        let allowed = local_access_oracle::check(&data);
        let here = name.starts_with("here") || name == "both";
        let password = name.starts_with("password") || name == "both";
        assert_eq!((allowed.here, allowed.password), (here, password), "{name}");
    }
}

#[test]
fn fuzz_corpus_local_identity_replays() {
    let seen: Vec<_> = seeds("local_identity")
        .iter()
        .map(|(_, data)| local_identity_oracle::check(data))
        .collect();
    // The seeds reach both sides of both readers.
    assert!(seen.iter().any(|accepted| accepted.challenge));
    assert!(seen.iter().any(|accepted| accepted.answer));
    assert!(seen
        .iter()
        .any(|accepted| !accepted.challenge && !accepted.answer));
}
