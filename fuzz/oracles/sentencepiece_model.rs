//! Shared oracle for the `sentencepiece_model` fuzz target and the
//! `bookclerk-sentencepiece` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The embedder plugin tokenizes book descriptions and search queries with
//! a downloaded model. The first input byte picks what the rest is:
//!
//! - `0`: a model file. Whatever it holds, loading and encoding end without
//!   a panic; every id is inside the vocabulary; and a limit keeps the
//!   first ids.
//! - `1` or `2`: a text for the `tiny` or `plain` fixture model. The ids
//!   equal those of a byte-pair encoder written apart from the crate's: it
//!   looks at the whole text again after every merge, and uses none of the
//!   model's tables but the pieces themselves.
//!
//! Other first bytes check nothing.

use std::collections::HashMap;

use bookclerk_sentencepiece::{Tokenizer, WORD_BOUNDARY};

/// Largest input worth checking: the fixture models are 26 KB.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Longest text given to the plain encoder, whose work grows with the
/// square of the length.
const MAX_TEXT_BYTES: usize = 512;

/// The fixture that trims spaces and puts one before the text.
const TINY: &[u8] =
    include_bytes!("../../crates/bookclerk-sentencepiece/tests/fixtures/tiny.spm.fb");

/// The fixture that keeps every space and adds none.
const PLAIN: &[u8] =
    include_bytes!("../../crates/bookclerk-sentencepiece/tests/fixtures/plain.spm.fb");

/// Texts a fuzzed model encodes: words, spaces, other scripts, characters
/// of every length.
const TEXTS: [&str; 5] = [
    "Dragons guard a stolen ring beneath the northern mountains.",
    "  two  spaces ",
    "Die Schwestern erben ein Geheimnis für später",
    "竜は北の山の下で盗まれた指輪を守っている。",
    "é🙂\u{0}\t\n<s><0x41>\u{2581}",
];

/// Encodes `text` with a fixture model from its pieces alone.
///
/// The fixtures' trainer numbered the pieces in merge order, so of two
/// merges the one that makes the lower id comes first, then the one further
/// left. Ids 0 to 3 are the control pieces and 4 to 259 the bytes.
fn encode_plainly(tokenizer: &Tokenizer, text: &str, trims: bool) -> Vec<u32> {
    let size = u32::try_from(tokenizer.vocab_size()).expect("fits");
    let pieces: HashMap<&str, u32> = (260..size)
        .map(|id| (tokenizer.id_to_piece(id).expect("a piece"), id))
        .collect();
    let mut spelled = if trims {
        let words: Vec<&str> = text.split(' ').filter(|word| !word.is_empty()).collect();
        if words.is_empty() {
            return Vec::new();
        }
        format!("{WORD_BOUNDARY}{}", words.join(WORD_BOUNDARY))
    } else {
        text.replace(' ', WORD_BOUNDARY)
    };
    while trims && spelled.ends_with(WORD_BOUNDARY) {
        spelled.truncate(spelled.len() - WORD_BOUNDARY.len());
    }
    let mut parts: Vec<String> = spelled.chars().map(String::from).collect();
    while let Some((_, at)) = parts
        .windows(2)
        .enumerate()
        .filter_map(|(at, pair)| Some((*pieces.get(pair.concat().as_str())?, at)))
        .min()
    {
        let right = parts.remove(at + 1);
        parts[at].push_str(&right);
    }
    parts
        .iter()
        .flat_map(|part| match pieces.get(part.as_str()) {
            Some(id) => vec![*id],
            None => part.bytes().map(|byte| 4 + u32::from(byte)).collect(),
        })
        .collect()
}

/// Checks that whatever `model` holds is refused or safe to use.
fn check_model(model: &[u8]) {
    let Ok(tokenizer) = Tokenizer::from_bytes(model.to_vec()) else {
        return;
    };
    let size = tokenizer.vocab_size();
    let inside = |id: u32| usize::try_from(id).is_ok_and(|id| id < size);
    assert!(tokenizer.unknown_id().is_none_or(inside));
    for text in TEXTS {
        let ids = tokenizer.encode(text, 4096);
        assert!(ids.iter().all(|id| inside(*id)), "id outside {size}");
        let first = tokenizer.encode(text, 3);
        assert_eq!(first, ids[..ids.len().min(3)], "the limit changed the ids");
        if let Some(id) = tokenizer.piece_to_id(text) {
            assert_eq!(tokenizer.id_to_piece(id), Some(text));
        }
    }
    for id in [0, 1, u32::try_from(size).unwrap_or(u32::MAX), u32::MAX] {
        assert!(tokenizer.id_to_piece(id).is_none() || inside(id));
    }
}

/// Runs the oracle on one input.
///
/// # Panics
///
/// When the tokenizer breaks one of the rules in the module documentation.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((kind, rest)) = data.split_first() else {
        return;
    };
    let (model, trims) = match kind {
        0 => return check_model(rest),
        1 => (TINY, true),
        2 => (PLAIN, false),
        _ => return,
    };
    let tokenizer = Tokenizer::from_bytes(model.to_vec()).expect("the fixture loads");
    let text = String::from_utf8_lossy(&rest[..rest.len().min(MAX_TEXT_BYTES)]);
    assert_eq!(
        tokenizer.encode(&text, usize::MAX),
        encode_plainly(&tokenizer, &text, trims),
        "ids differ for {text:?}"
    );
}
