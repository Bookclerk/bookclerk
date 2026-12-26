//! Replays the checked-in `observability_settings`,
//! `observability_query_tables` and `exponential_histogram` fuzz corpora
//! through their shared oracles, so ordinary CI checks every seed
//! (`docs/adr/untrusted-input-fuzzing.md`).

use std::path::PathBuf;

/// The `observability_settings` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/observability_settings.rs"]
mod observability_settings_oracle;

/// Mirrors `fuzz/fuzz_targets/observability_settings.rs` with the shared
/// oracle.
// Test code: an unreadable corpus is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_observability_settings_holds_invariants() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/observability_settings");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no observability_settings seed");
    for path in files {
        observability_settings_oracle::check(&std::fs::read(&path).expect("read"));
    }
}

/// The `observability_query_tables` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/observability_query_tables.rs"]
mod observability_query_tables_oracle;

/// Mirrors `fuzz/fuzz_targets/observability_query_tables.rs` with the
/// shared oracle.
// Test code: an unreadable corpus is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_observability_query_tables_holds_invariants() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/observability_query_tables");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no observability_query_tables seed");
    for path in files {
        observability_query_tables_oracle::check(&std::fs::read(&path).expect("read"));
    }
}

/// The `exponential_histogram` oracle, shared with the fuzz target.
// Test code: a point the model does not have is the test failing.
#[allow(clippy::expect_used)]
#[path = "../../../fuzz/oracles/exponential_histogram.rs"]
mod exponential_histogram_oracle;

/// Mirrors `fuzz/fuzz_targets/exponential_histogram.rs` with the
/// shared oracle.
// Test code: an unreadable corpus is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_exponential_histogram_holds_invariants() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/exponential_histogram");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no exponential_histogram seed");
    for path in files {
        exponential_histogram_oracle::check(&std::fs::read(&path).expect("read"));
    }
}
