//! Replays the checked-in `sql_parse` fuzz corpus in PR CI (no libFuzzer
//! required), so an input that once crashed the SQL-v1 lexer, packer or
//! grammar stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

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
fn fuzz_corpus_sql_parse_does_not_panic() {
    for path in corpus_files("sql_parse") {
        let sql = std::fs::read_to_string(&path).expect("read");
        let _ = bookclerk_plugin_abi_sql::sql_v1_pack_statements(&sql);
        let _ = bookclerk_plugin_abi_sql::validate_sql_v1_grammar(&sql, false);
        let _ = bookclerk_plugin_abi_sql::validate_sql_v1_grammar(&sql, true);
        let _ = bookclerk_plugin_abi_sql::require_portable_text(&sql);
        let _ = bookclerk_plugin_abi_sql::desugar_canonical_sql(&sql);
        let _ = bookclerk_plugin_abi_sql::like_pattern_sources(&sql);
        let _ = bookclerk_plugin_abi_sql::require_like_patterns_within(
            &sql,
            &[],
            bookclerk_plugin_abi_sql::HOST_MIN_PATTERN_BYTES,
        );
        let _ = bookclerk_plugin_abi_sql::require_function_args_within(&sql, 32);
    }
}
