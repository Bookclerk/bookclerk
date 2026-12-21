//! Replays the checked-in `mp4_parse` fuzz corpus in PR CI (no libFuzzer
//! required), so an input that once crashed the parser stays fixed.

// Test code: a broken invariant panics.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use bookclerk_mp4::parse_mp4;

#[path = "../../../fuzz/oracles/mp4_remux.rs"]
mod oracle;

#[path = "../../../fuzz/oracles/mp4_stream_view.rs"]
mod view_oracle;

#[test]
fn fuzz_corpus_mp4_parse_does_not_panic() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/mp4_parse")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let out_dir = tempfile::tempdir().expect("tempdir");
    let output = out_dir.path().join("out.m4b");
    let mut replayed = 0usize;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let entry = entry.expect("entry");
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        let Ok(path) = entry.path().canonicalize() else {
            continue;
        };
        if !path.starts_with(&dir) || !path.is_file() {
            continue;
        }
        if let Ok(mp4) = parse_mp4(&path) {
            let _ = bookclerk_mp4::track_duration_ms(&mp4.audio);
            let _ = bookclerk_mp4::extract_mp4a_config(&mp4);
        }
        oracle::check(&path, &output);
        let data = std::fs::read(&path).expect("read corpus file");
        view_oracle::check(&data, &path, &output);
        replayed += 1;
    }
    assert!(replayed > 0, "no corpus files under {}", dir.display());
}
