//! Replays the checked-in `tray_menu` fuzz corpus in PR CI (no libFuzzer
//! required) with the fuzz target's oracle: the Linux tray's menu answers
//! requests from the session bus exactly as the oracle restates it
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracle lives in `fuzz/oracles/tray_menu.rs` and is included here with
//! `#[path]`, so this test and the fuzz target cannot drift apart.
#![cfg(target_os = "linux")]
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/tray_menu.rs"]
mod oracle;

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
    assert!(!files.is_empty(), "empty corpus for {target}");
    files
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_tray_menu_replays() {
    let (mut known, mut unknown) = (0, 0);
    for path in corpus_files("tray_menu") {
        if oracle::check(&std::fs::read(&path).expect("read")) {
            known += 1;
        } else {
            unknown += 1;
        }
    }
    // The seeds reach both sides.
    assert!(known > 0, "no tray_menu seed names an entry");
    assert!(unknown > 0, "every tray_menu seed names an entry");
}
