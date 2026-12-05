//! Replays the checked-in `d1_export_dump` fuzz corpus in PR CI (no
//! libFuzzer required), so an export script that once got past the loader's
//! authorizer stays refused
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

#[path = "../../../../../fuzz/oracles/d1_export_dump.rs"]
mod d1_export_dump_oracle;

/// Regular files directly under `fuzz/corpus/d1_export_dump/`,
/// canonicalized and confined to that directory.
fn corpus_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/d1_export_dump")
        .canonicalize()
        .expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus for d1_export_dump");
    files
}

#[test]
fn fuzz_corpus_d1_export_dump_holds_the_oracle() {
    for path in corpus_files() {
        let data = std::fs::read(&path).expect("read");
        d1_export_dump_oracle::check(&data);
    }
}

#[test]
fn d1_export_dump_seeds_mean_what_they_say() {
    use bookclerk_plugin_database_d1::dump::{load_dump, DumpError};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../fuzz/corpus/d1_export_dump");
    let verdict = |name: &str| {
        let script = std::fs::read_to_string(dir.join(name)).expect("read seed");
        let mut conn = rusqlite::Connection::open_in_memory().expect("memory");
        load_dump(&mut conn, &script)
    };
    for name in [
        "export_ok",
        "export_own_transaction",
        "ordinary_table_says_virtual",
    ] {
        assert_eq!(verdict(name), Ok(()), "{name} loads");
    }
    for name in [
        "refused_trigger",
        "refused_attach",
        "refused_view",
        "refused_virtual",
        "refused_temp",
        "refused_writable_schema",
    ] {
        assert!(
            matches!(verdict(name), Err(DumpError::Refused(_))),
            "{name} is refused"
        );
    }
    assert!(matches!(verdict("broken"), Err(DumpError::Sql(_))));
}
