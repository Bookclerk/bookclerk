//! Text to a Whisper model's tokens and back.
//!
//! Whisper's vocabulary is a byte-pair encoding: every token is a run of
//! bytes, and a text is cut into the longest runs the vocabulary learned
//! to join. Writing text ([`Vocabulary::encode`]) is needed for hints
//! only; the transcript itself is read from tokens
//! ([`Vocabulary::text`]).
//!
//! Encoding follows the two steps of the published tokenizer:
//!
//! 1. the text is split into words with the space before them, runs of
//!    digits, runs of other signs and English contractions;
//! 2. inside each part, starting from single bytes, the two neighbours
//!    whose joined bytes are the token with the lowest id are joined,
//!    until no two neighbours form a token.

use std::collections::HashMap;

use bookclerk_model_pack::TokenTable;

/// The endings the tokenizer splits off a word as English contractions.
const CONTRACTIONS: [&str; 7] = ["'s", "'t", "'re", "'ve", "'m", "'ll", "'d"];

/// What a character counts as when text is split into parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// A letter.
    Letter,
    /// A digit or another number sign.
    Number,
    /// White space.
    Space,
    /// Anything else: punctuation and symbols.
    Other,
}

/// The class of one character.
fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphabetic() {
        Class::Letter
    } else if c.is_numeric() {
        Class::Number
    } else {
        Class::Other
    }
}

/// Bytes of the run of characters of one class at the start of `text`.
fn run(text: &str, of: Class) -> usize {
    text.char_indices()
        .find(|(_, c)| class(*c) != of)
        .map_or(text.len(), |(at, _)| at)
}

/// Bytes of the first part of `text`, which is not empty.
fn part(text: &str) -> usize {
    if let Some(ending) = CONTRACTIONS
        .iter()
        .find(|ending| text.starts_with(**ending))
    {
        return ending.len();
    }
    let space = usize::from(text.starts_with(' '));
    let rest = text.get(space..).unwrap_or_default();
    let first = rest.chars().next().map(class);
    match first {
        // One space, if there is one, goes with the run after it.
        Some(of @ (Class::Letter | Class::Number | Class::Other)) => space + run(rest, of),
        Some(Class::Space) | None => {
            // White space: all of it at the end of the text; before more
            // text the last character is left to go with what follows.
            let all = run(text, Class::Space);
            if all == text.len() {
                return all;
            }
            let last = text
                .get(..all)
                .and_then(|spaces| spaces.chars().next_back())
                .map_or(0, char::len_utf8);
            if all > last {
                all - last
            } else {
                all
            }
        }
    }
}

/// A model's tokens.
#[derive(Debug)]
pub struct Vocabulary {
    /// The text of every token.
    table: TokenTable,
    /// The token of each text, for tokens that are text. Where two tokens
    /// have the same text the lower id is kept.
    ids: HashMap<Vec<u8>, u32>,
    /// Tokens below this id are text; the rest are control tokens.
    text_tokens: u32,
}

impl Vocabulary {
    /// Prepares a token table for reading and writing.
    ///
    /// # Arguments
    ///
    /// * `table` - The model's token table.
    /// * `text_tokens` - The first id that is not text (the model's
    ///   end-of-text token).
    #[must_use]
    pub fn new(table: TokenTable, text_tokens: u32) -> Self {
        let mut ids = HashMap::new();
        for id in 0..text_tokens {
            let piece = usize::try_from(id)
                .ok()
                .and_then(|index| table.piece(index));
            if let Some(piece) = piece.filter(|piece| !piece.is_empty()) {
                ids.entry(piece.to_vec()).or_insert(id);
            }
        }
        Self {
            table,
            ids,
            text_tokens,
        }
    }

    /// Tokens in the table.
    #[must_use]
    pub fn len(&self) -> usize {
        self.table.len()
    }

    /// Whether the table lists no token.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    /// The tokens of one part of a text.
    fn merge(&self, bytes: &[u8], out: &mut Vec<u32>) {
        // Each piece as its end in `bytes`; piece `n` starts where piece
        // `n - 1` ends.
        let mut ends: Vec<usize> = (1..=bytes.len()).collect();
        loop {
            let mut best: Option<(u32, usize)> = None;
            let mut start = 0;
            for (index, pair) in ends.windows(2).enumerate() {
                let joined = bytes.get(start..pair[1]).unwrap_or_default();
                if let Some(id) = self.ids.get(joined) {
                    if best.is_none_or(|(lowest, _)| *id < lowest) {
                        best = Some((*id, index));
                    }
                }
                start = pair[0];
            }
            let Some((_, index)) = best else {
                break;
            };
            ends.remove(index);
        }
        let mut start = 0;
        for end in ends {
            // A byte the vocabulary has no token for is left out.
            if let Some(id) = bytes.get(start..end).and_then(|piece| self.ids.get(piece)) {
                out.push(*id);
            }
            start = end;
        }
    }

    /// The tokens of a text.
    ///
    /// # Arguments
    ///
    /// * `text` - The text. Nothing in it becomes a control token.
    /// * `limit` - Most tokens to give; the text is cut at a part's end.
    ///
    /// # Returns
    ///
    /// The tokens, at most `limit`.
    #[must_use]
    pub fn encode(&self, text: &str, limit: usize) -> Vec<u32> {
        let mut tokens = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            let bytes = part(rest).clamp(1, rest.len());
            // `part` ends at a character boundary; a cut inside one would
            // give `None` and end the loop.
            let Some((now, after)) = rest.split_at_checked(bytes) else {
                break;
            };
            let before = tokens.len();
            self.merge(now.as_bytes(), &mut tokens);
            if tokens.len() > limit {
                tokens.truncate(before);
                break;
            }
            rest = after;
        }
        tokens
    }

    /// The bytes of text tokens, one after the other.
    ///
    /// # Arguments
    ///
    /// * `tokens` - Token ids; control tokens and unknown ids add nothing.
    ///
    /// # Returns
    ///
    /// The bytes, and for each token the length of the bytes up to and
    /// including its own.
    #[must_use]
    pub fn text(&self, tokens: &[u32]) -> (Vec<u8>, Vec<usize>) {
        let mut bytes = Vec::new();
        let mut ends = Vec::with_capacity(tokens.len());
        for token in tokens {
            let piece = Some(*token)
                .filter(|id| *id < self.text_tokens)
                .and_then(|id| usize::try_from(id).ok())
                .and_then(|index| self.table.piece(index));
            bytes.extend_from_slice(piece.unwrap_or_default());
            ends.push(bytes.len());
        }
        (bytes, ends)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vocabulary of the given pieces; the last `controls` are control
    /// tokens.
    fn vocabulary(pieces: &[&[u8]], controls: usize) -> Vocabulary {
        let bytes = TokenTable::encode(pieces).expect("table");
        let table = TokenTable::parse(&bytes, pieces.len()).expect("reads");
        Vocabulary::new(table, u32::try_from(pieces.len() - controls).expect("fits"))
    }

    /// The parts a text is split into.
    fn parts(mut text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        while !text.is_empty() {
            let (now, after) = text.split_at(part(text));
            out.push(now);
            text = after;
        }
        out
    }

    #[test]
    fn text_is_split_as_the_published_tokenizer_splits_it() {
        assert_eq!(parts(" Jane Eyre"), [" Jane", " Eyre"]);
        assert_eq!(
            parts("it's 1984, no?"),
            ["it", "'s", " 1984", ",", " no", "?"]
        );
        assert_eq!(parts("we'll they've"), ["we", "'ll", " they", "'ve"]);
        assert_eq!(parts("a  b"), ["a", " ", " b"]);
        assert_eq!(parts("a \n b  "), ["a", " \n", " b", "  "]);
        assert_eq!(parts("a\nb"), ["a", "\n", "b"]);
        assert_eq!(
            parts("«Zoë» d'Urberville"),
            ["«", "Zoë", "»", " d", "'", "Urberville"]
        );
        assert_eq!(parts(" ..."), [" ..."]);
        assert_eq!(parts(""), Vec::<&str>::new());
    }

    #[test]
    fn neighbours_join_by_the_lowest_token_first() {
        // "ab" (id 3) is learned before "bc" (id 4), so "abc" is "ab" "c"
        // and never "a" "bc"; "abc" as one token does not exist.
        let v = vocabulary(
            &[b"a", b"b", b"c", b"ab", b"bc", b" a", b" ab", b"<|end|>"],
            1,
        );
        assert_eq!(v.len(), 8);
        assert!(!v.is_empty());
        assert_eq!(v.encode("abc", 10), [3, 2]);
        assert_eq!(v.encode("bc", 10), [4]);
        // A byte without a token is left out, here the space before "bc".
        assert_eq!(v.encode(" abc bc", 10), [6, 2, 4]);
        assert_eq!(v.encode("cab", 10), [2, 3]);
        // Nothing in a text is a control token.
        assert_eq!(v.encode("<|end|>", 10), Vec::<u32>::new());
        assert_eq!(v.encode("", 10), Vec::<u32>::new());
    }

    #[test]
    fn a_limit_cuts_at_a_parts_end() {
        let v = vocabulary(&[b"a", b"b", b" ", b" a", b"ab"], 0);
        assert_eq!(v.encode("ab ab ab", 3), [4, 3, 1]);
        assert_eq!(v.encode("ab ab ab", 4), [4, 3, 1]);
        assert_eq!(v.encode("ab ab ab", 5), [4, 3, 1, 3, 1]);
        assert_eq!(v.encode("ab", 0), Vec::<u32>::new());
    }

    #[test]
    fn tokens_read_back_as_bytes_with_each_tokens_end() {
        // "é" split over two tokens, as a vocabulary of bytes may.
        let v = vocabulary(&[b" caf", &[0xC3], &[0xA9], b"!", b"<|end|>"], 1);
        let (bytes, ends) = v.text(&[0, 1, 2, 4, 3, 99]);
        assert_eq!(bytes, " café!".as_bytes());
        assert_eq!(ends, [4, 5, 6, 6, 7, 7]);
    }

    #[test]
    fn where_two_tokens_share_a_text_the_lower_id_is_used() {
        let v = vocabulary(&[b"a", b"a", b""], 0);
        assert_eq!(v.encode("a", 10), [0]);
    }
}
