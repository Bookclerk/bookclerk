//! SentencePiece tokenizer for models in the SentencePiece Lite format.
//!
//! A tokenizer turns text into the token ids a transformer model was
//! trained on. This crate reads the `.spm.fb` file upstream's `spm_to_fb`
//! writes (a FlatBuffer with the vocabulary and a few lookup tables made
//! ahead of time) and gives the ids SentencePiece gives.
//!
//! It is a Rust port of the part of [SentencePiece Lite](https://github.com/google/sentencepiece/tree/master/lite)
//! (Copyright 2026 Google LLC, Apache-2.0, commit
//! `b85b750589487f545a752e0dd51df497ade6f4fc`) that the embedding models
//! need: byte-pair encoding, with or without byte fallback, for models that
//! change nothing in the text but its spaces. Any other model is refused
//! with [`TokenizerError::Unsupported`].
//!
//! The model bytes stay as they are in the file: loading checks where each
//! part is and copies nothing, and every read is checked against the end
//! of the file. A damaged model can give wrong ids but cannot make the
//! tokenizer panic, loop or give an id outside the vocabulary.
//!
//! | Module | What it does |
//! | --- | --- |
//! | `flatbuffer` | Finds fields and vectors in the file |
//! | `model` | Checks the file and answers questions about pieces |
//! | `trie` | Looks strings up in the file's double-array tries |
//! | `bpe` | Merges characters into pieces |
//!
//! ```no_run
//! use bookclerk_sentencepiece::Tokenizer;
//!
//! let model = std::fs::read("tokenizer.spm.fb")?;
//! let tokenizer = Tokenizer::from_bytes(model)?;
//! let ids = tokenizer.encode("A detective in Victorian London", 512);
//! assert!(ids.len() <= 512);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

mod bpe;
mod flatbuffer;
mod model;
mod trie;

use std::borrow::Cow;

use model::Model;

/// The mark SentencePiece writes in place of a space, U+2581.
pub const WORD_BOUNDARY: &str = "\u{2581}";

/// Why a model could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenizerError {
    /// The bytes are not a SentencePiece Lite model, or its parts disagree.
    #[error("not a valid SentencePiece Lite model: {0}")]
    InvalidModel(&'static str),
    /// The model needs something this tokenizer does not do.
    #[error("unsupported SentencePiece model: {0}")]
    Unsupported(&'static str),
}

/// A loaded SentencePiece model.
///
/// Encoding only reads it, so one tokenizer can serve many threads.
pub struct Tokenizer {
    /// The checked model file.
    model: Model,
}

impl std::fmt::Debug for Tokenizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokenizer")
            .field("vocab_size", &self.vocab_size())
            .finish_non_exhaustive()
    }
}

impl Tokenizer {
    /// Loads a model from the bytes of a `.spm.fb` file.
    ///
    /// # Arguments
    ///
    /// * `model` - The whole file, kept for as long as the tokenizer lives.
    ///
    /// # Errors
    ///
    /// [`TokenizerError::InvalidModel`] when the bytes are not a model, and
    /// [`TokenizerError::Unsupported`] when the model is of a kind this
    /// crate does not implement.
    pub fn from_bytes(model: Vec<u8>) -> Result<Self, TokenizerError> {
        Ok(Self {
            model: Model::new(model)?,
        })
    }

    /// Number of pieces in the model; every id is below it.
    #[must_use]
    pub fn vocab_size(&self) -> usize {
        self.model.vocab_size()
    }

    /// The id that stands in for text no piece covers, or `None` when the
    /// model has none.
    #[must_use]
    pub fn unknown_id(&self) -> Option<u32> {
        self.model.unknown_id()
    }

    /// The id of the piece whose text is exactly `piece`, or `None` when
    /// the model has no such piece.
    ///
    /// A piece's text is what the model stores: a word-initial piece starts
    /// with [`WORD_BOUNDARY`] and a byte piece reads `<0x41>`.
    #[must_use]
    pub fn piece_to_id(&self, piece: &str) -> Option<u32> {
        self.model.piece_to_id(piece)
    }

    /// The text of piece `id`, or `None` when `id` is not below
    /// [`Tokenizer::vocab_size`] or the model stores text that is not
    /// UTF-8.
    #[must_use]
    pub fn id_to_piece(&self, id: u32) -> Option<&str> {
        self.model.id_to_piece(id)
    }

    /// Encodes `text` into token ids, keeping the first `limit` of them.
    ///
    /// The ids are the model's own: no beginning or end marker is added.
    /// The text past the limit is not looked at where the model allows it,
    /// so a long text costs little more than its first part.
    ///
    /// # Arguments
    ///
    /// * `text` - The text to encode.
    /// * `limit` - The most ids to return.
    ///
    /// # Returns
    ///
    /// At most `limit` ids in text order, each below
    /// [`Tokenizer::vocab_size`].
    #[must_use]
    pub fn encode(&self, text: &str, limit: usize) -> Vec<u32> {
        let mut ids = bpe::encode(&self.model, &self.normalize(text), limit);
        ids.truncate(limit);
        ids
    }

    /// The text as the pieces spell it: spaces trimmed, joined, marked and
    /// put before the first word as the model asks.
    fn normalize<'t>(&self, text: &'t str) -> Cow<'t, str> {
        let spaces = self.model.spaces();
        let text = if spaces.trim {
            text.trim_start_matches(' ')
        } else {
            text
        };
        if text.is_empty() {
            return Cow::Borrowed(text);
        }
        let mark = if spaces.mark { WORD_BOUNDARY } else { " " };
        if !spaces.trim && !spaces.lead && !(spaces.mark && text.contains(' ')) {
            return Cow::Borrowed(text);
        }
        // Room for one mark, three bytes, in place of every other space.
        let mut out = String::with_capacity(text.len() + text.len() / 2 + mark.len());
        if spaces.lead {
            out.push_str(mark);
        }
        let mut words = text.split(' ');
        if let Some(first) = words.next() {
            out.push_str(first);
        }
        let mut after_space = false;
        for word in words {
            if !(spaces.trim && after_space) {
                out.push_str(mark);
            }
            out.push_str(word);
            after_space = word.is_empty();
        }
        if spaces.trim {
            // Also takes marks the text itself ends with, as SentencePiece
            // does.
            let kept = out.trim_end_matches(mark).len();
            out.truncate(kept);
        }
        Cow::Owned(out)
    }
}
