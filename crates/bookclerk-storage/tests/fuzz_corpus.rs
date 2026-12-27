//! Replays the checked-in `sized_body` fuzz corpus in PR CI (no libFuzzer
//! required), so an input that once broke the bounded object read stays
//! fixed (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};

/// The `sized_body` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/sized_body.rs"]
mod sized_body_oracle;

/// `fuzz/corpus/sized_body`.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/sized_body")
}

/// One input: the oracle's header, then `body` bytes.
fn input(flags: u8, piece: u8, limit: u16, size: u64, body: usize) -> Vec<u8> {
    let mut out = vec![flags, piece];
    out.extend(limit.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((0..=250u8).cycle().take(body));
    out
}

/// Seeds: each answer the read can give, at its edges.
#[test]
fn sized_body_seeds_are_current() {
    let seeds = [
        ("whole.bin", input(0, 6, 64, 40, 40)),
        ("whole_at_limit.bin", input(2, 255, 64, 64, 64)),
        ("empty.bin", input(0, 0, 64, 0, 0)),
        ("zero_limit.bin", input(0, 0, 0, 0, 1)),
        ("shorter_than_size.bin", input(0, 6, 64, 41, 40)),
        ("longer_than_size.bin", input(0, 6, 64, 39, 40)),
        ("size_over_limit.bin", input(0, 6, 64, 65, 65)),
        ("size_huge.bin", input(0, 6, 64, u64::MAX, 4)),
        ("body_over_limit.bin", input(0, 255, 64, 64, 65)),
        ("body_far_over_limit.bin", input(2, 255, 64, 64, 1024)),
        ("breaks_off.bin", input(1, 6, 64, 40, 20)),
        ("breaks_off_when_whole.bin", input(3, 6, 64, 40, 40)),
        ("largest_limit.bin", input(4, 6, 0, 1, 1)),
        ("largest_limit_and_size.bin", input(4, 6, 0, u64::MAX, 1)),
    ];
    for (name, bytes) in seeds {
        let path = corpus_dir().join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(corpus_dir()).expect("corpus dir");
            std::fs::write(&path, &bytes).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            bytes,
            "{name} is stale; rerun with UPDATE_FUZZ_SEEDS=1"
        );
    }
}

/// Mirrors `fuzz/fuzz_targets/sized_body.rs` with the shared oracle.
#[test]
fn fuzz_corpus_sized_body_holds_invariants() {
    let mut checked = 0;
    for entry in std::fs::read_dir(corpus_dir()).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            sized_body_oracle::check(&std::fs::read(&path).expect("read"));
            checked += 1;
        }
    }
    assert!(checked > 0, "no sized_body seed");
}

/// Every small combination of numbers, so the rules hold without a fuzzer.
#[test]
fn every_small_body_size_and_limit_holds_the_invariants() {
    for flags in 0..8 {
        for limit in 0..5 {
            for size in 0..7 {
                for body in 0..7 {
                    for piece in 0..3 {
                        sized_body_oracle::check(&input(flags, piece, limit, size, body));
                    }
                }
            }
        }
    }
    // Longer than one read, around a buffer's length.
    for body in [8191, 8192, 8193, 20_000] {
        for limit in [8191, 8192, 8193] {
            sized_body_oracle::check(&input(0, 255, limit, u64::from(limit), body));
        }
    }
}
