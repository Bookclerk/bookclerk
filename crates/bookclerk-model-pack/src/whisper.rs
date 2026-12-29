//! The Whisper part of a speech model description, and the token table a
//! Whisper pack ships beside its graphs.
//!
//! Whisper models differ in size, not in shape: every one hears 30 seconds
//! of audio as 3,000 frames of log-mel features and writes text one token
//! at a time. A description therefore lists only what differs between
//! them ([`WhisperSpec`]). The graphs are named as the Hugging Face export
//! names them, which [`WhisperSpec`] documents.
//!
//! The vocabulary has tens of thousands of pieces, some of them parts of
//! a UTF-8 character, so it is a file of its own ([`TokenTable`]) and not
//! a list in `model.json`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::manifest::PackFile;
use crate::PackError;

/// Longest audio one Whisper run hears, in milliseconds: the model's
/// window.
pub const WHISPER_WINDOW_MS: u32 = 30_000;

/// Most decoder layers a Whisper description lists (the largest published
/// model has 32).
pub const MAX_WHISPER_LAYERS: u32 = 32;

/// Most alignment heads a Whisper description lists.
pub const MAX_ALIGNMENT_HEADS: u32 = 64;

/// Most tokens the decoder reads and writes in one run.
pub const MAX_WHISPER_CONTEXT: u32 = 4096;

/// Most token ids a list of tokens the decoder may not write holds.
pub const MAX_SUPPRESSED_TOKENS: usize = 1024;

/// Most tokens a token table lists.
pub const MAX_TOKENS: usize = 65_536;

/// Most bytes of one token's text.
pub const MAX_TOKEN_BYTES: usize = 128;

/// First bytes of a token table.
pub const TOKENS_MAGIC: [u8; 8] = *b"BCTOKS1\0";

/// Bytes before the first token of a token table: the signature and the
/// token count.
pub const TOKENS_HEADER_BYTES: usize = 12;

/// Shorthand for a refused field.
fn field(field: &'static str, reason: &'static str) -> PackError {
    PackError::ManifestField { field, reason }
}

/// What differs between Whisper models, and the files of one.
///
/// The three graphs keep the names of the Hugging Face export:
///
/// - the encoder takes `input_features`, 32-bit floats
///   `[1, mel_bins, 3000]`, and gives `last_hidden_state`,
///   `[1, 1500, width]`;
/// - the first decoder step takes `input_ids` `[1, tokens]` and
///   `encoder_hidden_states`, and gives `logits`
///   `[1, tokens, vocabulary]` and, per layer `n`,
///   `present.<n>.decoder.key`, `present.<n>.decoder.value`,
///   `present.<n>.encoder.key` and `present.<n>.encoder.value`;
/// - every later step takes `input_ids` `[1, 1]` and the same values as
///   `past_key_values.<n>.…`, and gives `logits` and the decoder half of
///   `present.<n>.…`.
///
/// With `alignment_heads` above zero both decoder graphs also give
/// `alignment_attention`, `[1, alignment_heads, tokens, 1500]`: how much
/// each token listened to each 20 ms of the audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhisperSpec {
    /// The encoder graph.
    pub encoder: PackFile,
    /// The decoder graph for the first step, which reads the whole prompt.
    pub decoder: PackFile,
    /// The decoder graph for every later step, which reads one token and
    /// the values the step before gave.
    pub decoder_with_past: PackFile,
    /// The token table ([`TokenTable`]).
    pub tokens: PackFile,
    /// Mel bands per frame, 1 to [`crate::MAX_MEL_BINS`].
    pub mel_bins: u32,
    /// Numbers per encoder frame, 1 to [`crate::MAX_WIDTH`].
    pub width: u32,
    /// Decoder layers, 1 to [`MAX_WHISPER_LAYERS`].
    pub layers: u32,
    /// Tokens the model knows: logits per position, and tokens in the
    /// table. At most [`MAX_TOKENS`].
    pub vocabulary: u32,
    /// Most tokens one run reads and writes together, prompt included.
    pub max_tokens: u32,
    /// Heads in `alignment_attention`; 0 for graphs without it.
    pub alignment_heads: u32,
    /// The token that ends a transcript. Every token below it is text.
    pub end_of_text: u32,
    /// The token that starts a transcript.
    pub start_of_transcript: u32,
    /// The token that asks for a transcript in the spoken language.
    pub transcribe: u32,
    /// The token that starts text given as what was said before; hints
    /// follow it.
    pub start_of_previous: u32,
    /// The token that asks for text without time marks.
    pub no_timestamps: u32,
    /// The first time mark. It and every token after it is never written.
    pub first_timestamp: u32,
    /// The token of each language, in the order of the description's
    /// `languages`.
    pub language_tokens: Vec<u32>,
    /// Tokens never written, ascending.
    pub suppress: Vec<u32>,
    /// Tokens not written first, ascending.
    pub begin_suppress: Vec<u32>,
}

impl WhisperSpec {
    /// Every file of the model.
    pub fn files(&self) -> [&PackFile; 4] {
        [
            &self.encoder,
            &self.decoder,
            &self.decoder_with_past,
            &self.tokens,
        ]
    }

    /// The control tokens a prompt is built from.
    fn controls(&self) -> [u32; 5] {
        [
            self.end_of_text,
            self.start_of_transcript,
            self.transcribe,
            self.start_of_previous,
            self.no_timestamps,
        ]
    }

    /// Checks every rule of the Whisper part.
    ///
    /// # Arguments
    ///
    /// * `languages` - Languages the description lists.
    /// * `max_audio_ms` - Longest audio the description lists.
    /// * `word_times` - Whether the description promises word times.
    ///
    /// # Errors
    ///
    /// The first rule broken, as a [`PackError::ManifestField`].
    pub(crate) fn check(
        &self,
        languages: usize,
        max_audio_ms: u32,
        word_times: bool,
    ) -> Result<(), PackError> {
        if max_audio_ms > WHISPER_WINDOW_MS {
            return Err(field("max_audio_ms", "over the model's 30 seconds"));
        }
        if !(1..=crate::MAX_MEL_BINS).contains(&self.mel_bins) {
            return Err(field("architecture.mel_bins", "out of range"));
        }
        if !(1..=crate::MAX_WIDTH).contains(&self.width) {
            return Err(field("architecture.width", "out of range"));
        }
        if !(1..=MAX_WHISPER_LAYERS).contains(&self.layers) {
            return Err(field("architecture.layers", "out of range"));
        }
        let max_vocabulary = u32::try_from(MAX_TOKENS).unwrap_or(u32::MAX);
        if !(1..=max_vocabulary).contains(&self.vocabulary) {
            return Err(field("architecture.vocabulary", "out of range"));
        }
        if self.alignment_heads > MAX_ALIGNMENT_HEADS {
            return Err(field("architecture.alignment_heads", "out of range"));
        }
        if word_times && self.alignment_heads == 0 {
            return Err(field("word_times", "needs alignment heads"));
        }
        let controls = self.controls();
        let distinct: BTreeSet<u32> = controls.into_iter().collect();
        if distinct.len() != controls.len()
            || controls.iter().any(|id| *id < self.end_of_text)
            || controls.iter().any(|id| *id >= self.first_timestamp)
            || self.first_timestamp > self.vocabulary
        {
            return Err(field(
                "architecture control tokens",
                "repeated, among the text or among the time marks",
            ));
        }
        let languages_distinct: BTreeSet<u32> = self.language_tokens.iter().copied().collect();
        if self.language_tokens.len() != languages
            || languages_distinct.len() != languages
            || self.language_tokens.iter().any(|id| {
                distinct.contains(id) || !(self.end_of_text..self.first_timestamp).contains(id)
            })
        {
            return Err(field(
                "architecture.language_tokens",
                "not one control token for each language",
            ));
        }
        // A prompt is the hint mark, hints, then four control tokens; it
        // must leave room to write.
        if !(16..=MAX_WHISPER_CONTEXT).contains(&self.max_tokens) {
            return Err(field("architecture.max_tokens", "out of range"));
        }
        for (name, list) in [
            ("architecture.suppress", &self.suppress),
            ("architecture.begin_suppress", &self.begin_suppress),
        ] {
            if list.len() > MAX_SUPPRESSED_TOKENS
                || !list.windows(2).all(|pair| pair[0] < pair[1])
                || list.last().is_some_and(|last| *last >= self.vocabulary)
            {
                return Err(field(name, "too long, not ascending or not a token"));
            }
        }
        Ok(())
    }
}

/// The text of every token of a model, by token id.
///
/// The file is the signature [`TOKENS_MAGIC`], the token count as a
/// little-endian `u32`, then for each token one byte with its length and
/// that many bytes of text. A token's text need not be whole UTF-8
/// characters: a character may be split over tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenTable {
    /// Where each token's text ends in `text`; token `n` starts where
    /// token `n - 1` ends.
    ends: Vec<u32>,
    /// The texts, one after the other.
    text: Vec<u8>,
}

impl TokenTable {
    /// Reads a token table.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The whole file.
    /// * `tokens` - Tokens the model description says it lists.
    ///
    /// # Errors
    ///
    /// [`PackError::Tokens`] when the signature is wrong, the count is not
    /// `tokens` or over [`MAX_TOKENS`], a token is longer than
    /// [`MAX_TOKEN_BYTES`], or the file ends early or late.
    pub fn parse(bytes: &[u8], tokens: usize) -> Result<Self, PackError> {
        let refuse = |reason| Err(PackError::Tokens(reason));
        let Some((head, mut rest)) = bytes.split_at_checked(TOKENS_HEADER_BYTES) else {
            return refuse("cut short");
        };
        if head[..8] != TOKENS_MAGIC {
            return refuse("wrong signature");
        }
        let count = usize::try_from(u32::from_le_bytes([head[8], head[9], head[10], head[11]]))
            .unwrap_or(usize::MAX);
        if count != tokens || count > MAX_TOKENS {
            return refuse("not the listed number of tokens");
        }
        let mut ends = Vec::with_capacity(count);
        let mut text = Vec::with_capacity(rest.len().saturating_sub(count));
        for _ in 0..count {
            let Some((length, after)) = rest.split_first() else {
                return refuse("cut short");
            };
            let length = usize::from(*length);
            if length > MAX_TOKEN_BYTES {
                return refuse("a token is too long");
            }
            let Some((piece, after)) = after.split_at_checked(length) else {
                return refuse("cut short");
            };
            text.extend_from_slice(piece);
            // At most MAX_TOKENS * MAX_TOKEN_BYTES bytes, far below `u32::MAX`.
            ends.push(u32::try_from(text.len()).unwrap_or(u32::MAX));
            rest = after;
        }
        if !rest.is_empty() {
            return refuse("bytes after the last token");
        }
        Ok(Self { ends, text })
    }

    /// Writes a token table that [`TokenTable::parse`] reads.
    ///
    /// # Arguments
    ///
    /// * `pieces` - The text of each token, by token id.
    ///
    /// # Errors
    ///
    /// [`PackError::Tokens`] for more than [`MAX_TOKENS`] tokens or a
    /// token over [`MAX_TOKEN_BYTES`].
    pub fn encode(pieces: &[&[u8]]) -> Result<Vec<u8>, PackError> {
        let count = u32::try_from(pieces.len())
            .ok()
            .filter(|_| pieces.len() <= MAX_TOKENS)
            .ok_or(PackError::Tokens("too many tokens"))?;
        let mut bytes = TOKENS_MAGIC.to_vec();
        bytes.extend_from_slice(&count.to_le_bytes());
        for piece in pieces {
            let length = u8::try_from(piece.len())
                .ok()
                .filter(|_| piece.len() <= MAX_TOKEN_BYTES)
                .ok_or(PackError::Tokens("a token is too long"))?;
            bytes.push(length);
            bytes.extend_from_slice(piece);
        }
        Ok(bytes)
    }

    /// Tokens listed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether the table lists no token.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// The text of a token; `None` for an id the table does not list.
    #[must_use]
    pub fn piece(&self, token: usize) -> Option<&[u8]> {
        let end = usize::try_from(*self.ends.get(token)?).ok()?;
        let start = match token.checked_sub(1) {
            Some(before) => usize::try_from(*self.ends.get(before)?).ok()?,
            None => 0,
        };
        self.text.get(start..end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_round_trips_and_gives_each_piece() {
        let pieces: [&[u8]; 4] = [b"a", b"", b" the", &[0xE2, 0x82]];
        let bytes = TokenTable::encode(&pieces).expect("writes");
        let table = TokenTable::parse(&bytes, 4).expect("reads");
        assert_eq!(table.len(), 4);
        assert!(!table.is_empty());
        for (id, piece) in pieces.iter().enumerate() {
            assert_eq!(table.piece(id), Some(*piece));
        }
        assert_eq!(table.piece(4), None);
        let empty = TokenTable::parse(&TokenTable::encode(&[]).expect("writes"), 0).expect("reads");
        assert!(empty.is_empty());
        assert_eq!(empty.piece(0), None);
    }

    #[test]
    fn a_broken_table_is_refused() {
        let bytes = TokenTable::encode(&[b"ab", b"c"]).expect("writes");
        let refused = |bytes: &[u8], tokens| match TokenTable::parse(bytes, tokens) {
            Err(PackError::Tokens(reason)) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(refused(&bytes[..5], 2), "cut short");
        assert_eq!(refused(&bytes[..12], 2), "cut short");
        assert_eq!(refused(&bytes[..bytes.len() - 1], 2), "cut short");
        assert_eq!(refused(&bytes, 3), "not the listed number of tokens");
        let mut signature = bytes.clone();
        signature[6] = b'2';
        assert_eq!(refused(&signature, 2), "wrong signature");
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(refused(&longer, 2), "bytes after the last token");
        let mut long_piece = bytes.clone();
        long_piece[12] = 129;
        assert_eq!(refused(&long_piece, 2), "a token is too long");
        let mut many = TOKENS_MAGIC.to_vec();
        many.extend_from_slice(&65_537u32.to_le_bytes());
        assert_eq!(refused(&many, 65_537), "not the listed number of tokens");
        assert_eq!(
            TokenTable::encode(&[&[0u8; 129]]),
            Err(PackError::Tokens("a token is too long"))
        );
        let empty: &[u8] = b"";
        assert_eq!(
            TokenTable::encode(&vec![empty; MAX_TOKENS + 1]),
            Err(PackError::Tokens("too many tokens"))
        );
    }
}
