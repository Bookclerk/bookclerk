//! Replays the checked-in `audible_decrypt` fuzz corpus in PR CI (no
//! libFuzzer required), through the same oracle as the fuzz target.

// Test code: a broken invariant panics.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

#[path = "../../../../../fuzz/oracles/audible_decrypt.rs"]
mod oracle;

#[test]
fn fuzz_corpus_audible_decrypt_holds_its_invariants() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fuzz/corpus/audible_decrypt")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let out_dir = tempfile::tempdir().expect("tempdir");
    let output = out_dir.path().join("out.m4b");
    let mut replayed = 0usize;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let Ok(path) = entry.expect("entry").path().canonicalize() else {
            continue;
        };
        if !path.starts_with(&dir) || !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).expect("read");
        if bytes.len() > oracle::MAX_INPUT_BYTES {
            continue;
        }
        oracle::check(&path, &output, &bytes);
        replayed += 1;
    }
    assert!(replayed > 0, "no corpus files under {}", dir.display());
}
