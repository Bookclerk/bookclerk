//! Replays the checked-in `sentencepiece_model` fuzz corpus in PR CI (no
//! libFuzzer required), so a model file or a text that once broke the
//! tokenizer stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/sentencepiece_model.rs"]
mod oracle;

/// The fixture model the damaged seeds are made from.
const TINY: &[u8] = include_bytes!("fixtures/tiny.spm.fb");

/// `fuzz/corpus/sentencepiece_model`.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/sentencepiece_model")
}

/// A seed: the byte that picks the check, then what it reads.
fn seed(kind: u8, rest: &[u8]) -> Vec<u8> {
    [&[kind], rest].concat()
}

/// The generated seeds: a model whole, cut and damaged, and texts for both
/// fixtures.
fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let mut far_root = TINY.to_vec();
    far_root[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    // Every 512th byte turned over reaches each table of the file.
    let mut noisy = TINY.to_vec();
    for byte in noisy.iter_mut().skip(256).step_by(512) {
        *byte = !*byte;
    }
    vec![
        ("model.bin", seed(0, TINY)),
        ("model_cut.bin", seed(0, &TINY[..TINY.len() / 2])),
        ("model_far_root.bin", seed(0, &far_root)),
        ("model_noisy.bin", seed(0, &noisy)),
        (
            "tiny_words.bin",
            seed(1, b"A detective follows a trail of forged letters"),
        ),
        (
            "tiny_spaces.bin",
            seed(1, b"  leading and  double  spaces "),
        ),
        (
            "tiny_mark.bin",
            seed(1, "a\u{2581}\u{2581} \u{2581}".as_bytes()),
        ),
        (
            "tiny_scripts.bin",
            seed(1, "探偵 żółć 🙂 Schlüssel".as_bytes()),
        ),
        (
            "plain_words.bin",
            seed(2, b"Dragons guard the ring\nof the north"),
        ),
        ("plain_spaces.bin", seed(2, b"  leading and  double  ")),
        ("plain_repeats.bin", seed(2, &b"ererererstst".repeat(8))),
    ]
}

#[test]
fn generated_seeds_are_current() {
    for (name, bytes) in seeds() {
        let path = corpus_dir().join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &bytes).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            bytes,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[test]
fn fuzz_corpus_sentencepiece_model_holds_invariants() {
    let dir = corpus_dir().canonicalize().expect("canonicalize corpus");
    let files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    assert!(files.len() >= seeds().len(), "{} seeds", files.len());
    for path in files {
        oracle::check(&std::fs::read(&path).expect("read"));
    }
}

#[test]
fn damaged_models_and_random_texts_hold_the_invariants() {
    // A fixed sequence (xorshift), so a failure repeats.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(bound).expect("fits")).expect("fits")
    };
    for _ in 0..300 {
        let mut model = TINY.to_vec();
        for _ in 0..=below(8) {
            let at = below(model.len());
            model[at] = u8::try_from(below(256)).expect("a byte");
        }
        oracle::check(&seed(0, &model));
    }
    let parts = [
        " ", "  ", "a", "e", "er", "the", "ring", "sch", "ü", "é", "の", "🙂", "\u{2581}", "\n",
        "<0x41>", "</s>", "Z", "stolen", ".", "0",
    ];
    for _ in 0..600 {
        let text: String = (0..below(40)).map(|_| parts[below(parts.len())]).collect();
        oracle::check(&seed(1, text.as_bytes()));
        oracle::check(&seed(2, text.as_bytes()));
    }
}
