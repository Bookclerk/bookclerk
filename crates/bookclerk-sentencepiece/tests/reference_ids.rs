//! The tokenizer gives the ids upstream's SentencePiece gave for the fixture
//! models (`tests/fixtures/make_fixture.py` recorded them).
// Test code: a failed read or parse is the test failing.
#![allow(clippy::expect_used, clippy::missing_panics_doc)]

use bookclerk_sentencepiece::{Tokenizer, TokenizerError};

/// The fixture model: a 640-piece BPE model with byte fallback.
fn tiny() -> Tokenizer {
    Tokenizer::from_bytes(include_bytes!("fixtures/tiny.spm.fb").to_vec()).expect("fixture loads")
}

/// The ids the reference tokenizer recorded.
fn reference() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/tiny.ids.json")).expect("fixture json")
}

/// A JSON number as `u32`.
fn as_u32(value: &serde_json::Value) -> u32 {
    u32::try_from(value.as_u64().expect("number")).expect("fits u32")
}

/// Checks one fixture's recorded ids against this crate's.
fn assert_ids_match(model: &[u8], recorded: &str) {
    let tokenizer = Tokenizer::from_bytes(model.to_vec()).expect("fixture loads");
    let reference: serde_json::Value = serde_json::from_str(recorded).expect("fixture json");
    let texts = reference["texts"].as_array().expect("texts");
    assert!(texts.len() >= 10);
    for case in texts {
        let text = case["text"].as_str().expect("text");
        let want: Vec<u32> = case["ids"]
            .as_array()
            .expect("ids")
            .iter()
            .map(as_u32)
            .collect();
        let got = tokenizer.encode(text, 1024);
        assert_eq!(got, want, "ids differ for {text:?}");
    }
}

#[test]
fn ids_match_full_sentencepiece() {
    assert_ids_match(
        include_bytes!("fixtures/tiny.spm.fb"),
        include_str!("fixtures/tiny.ids.json"),
    );
}

#[test]
fn ids_match_for_a_model_without_a_leading_word_boundary() {
    assert_ids_match(
        include_bytes!("fixtures/plain.spm.fb"),
        include_str!("fixtures/plain.ids.json"),
    );
}

#[test]
fn the_limit_keeps_the_first_ids() {
    let tokenizer = tiny();
    let text = "Dragons guard a stolen ring, xxxxxxxxxx żółć. ".repeat(3);
    let whole = tokenizer.encode(&text, 1024);
    assert!(whole.len() > 50);
    for limit in 0..=whole.len() + 1 {
        assert_eq!(
            tokenizer.encode(&text, limit),
            whole[..limit.min(whole.len())],
            "{limit}"
        );
    }
}

#[test]
fn the_unknown_piece_and_the_size_match_the_model() {
    let tokenizer = tiny();
    let reference = reference();
    assert_eq!(
        tokenizer.vocab_size(),
        usize::try_from(as_u32(&reference["vocab_size"])).expect("fits")
    );
    assert_eq!(
        tokenizer.unknown_id(),
        Some(as_u32(&reference["special"]["unknown"]))
    );
}

#[test]
fn pieces_round_trip_by_text() {
    let tokenizer = tiny();
    let size = u32::try_from(tokenizer.vocab_size()).expect("fits");
    for id in 0..size {
        let piece = tokenizer.id_to_piece(id).expect("piece text");
        assert_eq!(tokenizer.piece_to_id(piece), Some(id), "{piece:?}");
    }
    assert_eq!(tokenizer.id_to_piece(size), None);
    assert_eq!(tokenizer.id_to_piece(u32::MAX), None);
    assert_eq!(tokenizer.piece_to_id("no such piece in the model"), None);
    // Byte fallback: every byte has a piece.
    assert!(tokenizer.piece_to_id("<0xE3>").is_some());
}

#[test]
fn bytes_that_are_not_a_model_are_refused() {
    let whole = include_bytes!("fixtures/tiny.spm.fb");
    for bytes in [
        Vec::new(),
        vec![0_u8; 64],
        b"not a flatbuffer".to_vec(),
        whole[..200].to_vec(),
    ] {
        assert!(matches!(
            Tokenizer::from_bytes(bytes),
            Err(TokenizerError::InvalidModel(_))
        ));
    }
    // Cut anywhere, a model is refused or still answers inside its
    // vocabulary.
    for len in (0..whole.len()).step_by(97) {
        if let Ok(tokenizer) = Tokenizer::from_bytes(whole[..len].to_vec()) {
            let size = tokenizer.vocab_size();
            for id in tokenizer.encode("Dragons and a stolen ring", 64) {
                assert!(usize::try_from(id).expect("fits") < size);
            }
        }
    }
}

#[test]
fn a_tokenizer_serves_several_threads_at_once() {
    let tokenizer = tiny();
    let here = tokenizer.encode("Dragons and a stolen ring", 64);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert_eq!(tokenizer.encode("Dragons and a stolen ring", 64), here);
            });
        }
    });
    assert!(format!("{tokenizer:?}").contains("vocab_size: 640"));
}
