//! Replays the checked-in `fingerprint_segment` fuzz corpus in PR CI (no
//! libFuzzer required), with the same oracle as the target, so an input
//! that once broke the segment decoder stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used)]

use std::path::{Path, PathBuf};

use bookclerk_fingerprint::segment::{self, SegmentError};

/// The oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/fingerprint_segment.rs"]
mod oracle;

/// `fuzz/corpus/fingerprint_segment`.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/fingerprint_segment")
}

/// Regular files directly under the corpus directory, canonicalized and
/// confined to it.
fn corpus_files() -> Vec<PathBuf> {
    let dir = corpus_dir().canonicalize().expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus");
    files
}

/// Writes (with `UPDATE_FUZZ_SEEDS`) or checks one generated seed.
fn seed(name: &str, bytes: &[u8]) {
    let path = corpus_dir().join(name);
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::write(&path, bytes).expect("write seed");
    }
    assert_eq!(
        std::fs::read(&path).expect("read seed"),
        bytes,
        "{name} is stale: run with UPDATE_FUZZ_SEEDS=1"
    );
}

/// `count` hashes that differ from their neighbours in a few bits, as a
/// real print's do.
fn drifting(count: usize) -> Vec<u32> {
    let mut hash = 0x9e37_79b9_u32;
    (0..count)
        .map(|n| {
            hash ^= 1 << (n * 7 % 32);
            if n % 5 == 0 {
                hash = hash.rotate_left(3) ^ 0x0101_0000;
            }
            hash
        })
        .collect()
}

#[test]
fn fuzz_corpus_fingerprint_segment_replays() {
    let full = segment::encode(&drifting(segment::MAX_HASHES));
    let short = segment::encode(&drifting(64));
    seed("empty", &segment::encode(&[]));
    // Too short to hold a header, or one raw hash.
    seed("nothing", &[]);
    seed("three-bytes", &[1, 0, 0]);
    seed("short", &short);
    seed("full", &full);
    // Every set bit far from the last: the escape code on each.
    seed(
        "wide",
        &segment::encode(&[0x8000_0001, 0x0001_8000, 0, u32::MAX]),
    );
    seed("truncated", &short[..short.len() / 2]);
    let mut other = short.clone();
    other[0] = 2;
    seed("other-algorithm", &other);
    let mut trailing = short.clone();
    trailing.push(0);
    seed("trailing", &trailing);
    let mut overlong = short.clone();
    overlong[1..4].copy_from_slice(&[0x00, 0x08, 0x01]);
    seed("too-many", &overlong);

    for path in corpus_files() {
        oracle::check(&std::fs::read(&path).expect("read"));
    }
    assert_eq!(segment::decode(&short).expect("decodes"), drifting(64));
    assert_eq!(
        segment::decode(&full).expect("decodes").len(),
        segment::MAX_HASHES
    );
    assert!(matches!(
        segment::decode(&other),
        Err(SegmentError::Algorithm(2))
    ));
    assert!(matches!(
        segment::decode(&overlong),
        Err(SegmentError::TooManyHashes)
    ));
    assert!(segment::decode(&trailing).is_err());
    assert!(segment::decode(&short[..short.len() / 2]).is_err());
}
