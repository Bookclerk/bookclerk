//! The model file: its parts, checked once at load, and its pieces.

use std::ops::Range;

use crate::flatbuffer::{follow, u32_at, vector, Table, MAX_BUFFER_BYTES};
use crate::trie::{Trie, ROOT};
use crate::TokenizerError;

/// Places of the fields read from the schema's `ModelProto` table.
mod proto {
    /// `pieces`: the text of every piece.
    pub(super) const PIECES: usize = 0;
    /// `int_scores`: the merge order of every piece.
    pub(super) const INT_SCORES: usize = 2;
    /// `types`: the kind of every piece.
    pub(super) const TYPES: usize = 3;
    /// `unk_id`: the unknown piece.
    pub(super) const UNK_ID: usize = 4;
    /// `model_type`: how the model splits text.
    pub(super) const MODEL_TYPE: usize = 6;
    /// `normalizer_spec`: what is done to a text first.
    pub(super) const NORMALIZER_SPEC: usize = 7;
    /// `pieces_trie_blob`: piece text to id.
    pub(super) const PIECES_TRIE: usize = 8;
    /// `prefix_matcher_trie_blob`: user-defined pieces to id.
    pub(super) const USER_TRIE: usize = 9;
    /// `char_bigram_trie_blob`: which characters may be merged.
    pub(super) const PAIR_TRIE: usize = 10;
    /// `has_direct_mappings`: whether a whole chunk may be looked up.
    pub(super) const HAS_DIRECT: usize = 11;
    /// `is_direct_mapping`: for which pieces, when not for all.
    pub(super) const DIRECT: usize = 12;
}

/// Places of the fields read from the schema's `NormalizerSpec` table.
mod normalizer {
    /// `precompiled_charsmap`: character replacements.
    pub(super) const CHARSMAP: usize = 1;
    /// `add_dummy_prefix`: a space goes before a text.
    pub(super) const LEAD: usize = 2;
    /// `remove_extra_whitespaces`: spaces are trimmed and joined.
    pub(super) const TRIM: usize = 3;
    /// `escape_whitespaces`: a space becomes a mark.
    pub(super) const MARK: usize = 4;
    /// `treat_whitespace_as_suffix`: a space belongs to the word before.
    pub(super) const SUFFIX: usize = 5;
}

/// `ModelType::BPE` in the schema.
const BPE: u8 = 2;

/// `ModelType::UNIGRAM`, the schema's default.
const UNIGRAM: u8 = 1;

/// `PieceType` values the tokenizer tells apart.
mod kind {
    /// An ordinary piece.
    pub(super) const NORMAL: u8 = 1;
    /// A piece matched before anything is merged.
    pub(super) const USER_DEFINED: u8 = 4;
    /// One byte of text no other piece covers.
    pub(super) const BYTE: u8 = 6;
}

/// Bytes of a table offset, an id or a score in the file.
const WORD_BYTES: usize = 4;

/// What a model does with the spaces of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spaces {
    /// Put one before the text.
    pub(crate) lead: bool,
    /// Drop them at both ends and keep one of several in a row.
    pub(crate) trim: bool,
    /// Write them as [`crate::WORD_BOUNDARY`].
    pub(crate) mark: bool,
}

/// Which chunks a whole-chunk lookup may answer.
enum Direct {
    /// None; every chunk is merged piece by piece.
    Never,
    /// Every chunk that is a piece.
    Always,
    /// The pieces whose byte in this part of the file is not zero.
    Listed(Range<usize>),
}

/// A checked model file.
///
/// The ranges are parts of `bytes`, each found inside it at load.
pub(crate) struct Model {
    /// The whole file.
    bytes: Vec<u8>,
    /// Offsets of the pieces' text, four bytes a piece.
    pieces: Range<usize>,
    /// Merge order of the pieces, four bytes a piece; greater goes first.
    scores: Range<usize>,
    /// Kinds of the pieces, one byte a piece.
    kinds: Range<usize>,
    /// The trie of every piece.
    piece_trie: Range<usize>,
    /// The trie of the user-defined pieces, when the model has any.
    user_trie: Option<Range<usize>>,
    /// The trie of character pairs that some piece contains, when the model
    /// has one; a text can be cut between any other two characters.
    pair_trie: Option<Range<usize>>,
    /// The node of each single byte in the pair trie.
    pair_roots: [Option<u32>; 256],
    /// Which chunks can be looked up whole.
    direct: Direct,
    /// The unknown piece.
    unknown: Option<u32>,
    /// The piece of byte 0; the other 255 follow it.
    first_byte: Option<u32>,
    /// What to do with spaces.
    spaces: Spaces,
}

impl Model {
    /// Checks a model file.
    ///
    /// # Errors
    ///
    /// See [`crate::Tokenizer::from_bytes`].
    pub(crate) fn new(bytes: Vec<u8>) -> Result<Self, TokenizerError> {
        use TokenizerError::{InvalidModel, Unsupported};
        if bytes.len() > MAX_BUFFER_BYTES {
            return Err(InvalidModel("too large"));
        }
        let root = Table::root(&bytes).ok_or(InvalidModel("no root table"))?;
        let pieces = root
            .vector(proto::PIECES, WORD_BYTES)
            .filter(|pieces| !pieces.is_empty())
            .ok_or(InvalidModel("no pieces"))?;
        let count = pieces.len() / WORD_BYTES;
        if root.byte(proto::MODEL_TYPE, UNIGRAM) != BPE {
            return Err(Unsupported("only byte-pair encoding models are read"));
        }
        let user_trie = optional_trie(&root, proto::USER_TRIE)?;
        let spaces = match root.table(proto::NORMALIZER_SPEC) {
            Some(spec) => {
                if spec
                    .vector(normalizer::CHARSMAP, 1)
                    .is_some_and(|map| !map.is_empty())
                {
                    return Err(Unsupported("the model replaces characters"));
                }
                if spec.flag(normalizer::SUFFIX, false) {
                    return Err(Unsupported("the model puts spaces after words"));
                }
                Spaces {
                    lead: spec.flag(normalizer::LEAD, true),
                    trim: spec.flag(normalizer::TRIM, true),
                    mark: spec.flag(normalizer::MARK, true),
                }
            }
            None => return Err(Unsupported("the model does not say how to treat spaces")),
        };
        if spaces.trim && user_trie.is_some() {
            return Err(Unsupported(
                "the model trims spaces and has user-defined pieces",
            ));
        }
        let scores = root
            .vector(proto::INT_SCORES, WORD_BYTES)
            .filter(|scores| scores.len() == pieces.len())
            .ok_or(InvalidModel("not one score a piece"))?;
        let kinds = root
            .vector(proto::TYPES, 1)
            .filter(|kinds| kinds.len() == count)
            .ok_or(InvalidModel("not one type a piece"))?;
        let direct = if !root.flag(proto::HAS_DIRECT, false) {
            Direct::Never
        } else if root.has(proto::DIRECT) {
            Direct::Listed(
                root.vector(proto::DIRECT, 1)
                    .filter(|direct| direct.len() == count)
                    .ok_or(InvalidModel("not one mapping flag a piece"))?,
            )
        } else {
            Direct::Always
        };
        let unknown = match root.int(proto::UNK_ID, 0) {
            -1 => None,
            id => Some(
                u32::try_from(id)
                    .ok()
                    .filter(|id| usize::try_from(*id).is_ok_and(|id| id < count))
                    .ok_or(InvalidModel("the unknown piece is not in the vocabulary"))?,
            ),
        };
        let piece_trie =
            optional_trie(&root, proto::PIECES_TRIE)?.ok_or(InvalidModel("no piece table"))?;
        let pair_trie = optional_trie(&root, proto::PAIR_TRIE)?;
        let mut model = Self {
            bytes,
            pieces,
            scores,
            kinds,
            piece_trie,
            user_trie,
            pair_trie,
            pair_roots: [None; 256],
            direct,
            unknown,
            first_byte: None,
            spaces,
        };
        model.first_byte = model.find_first_byte()?;
        if model.unknown.is_none() && model.first_byte.is_none() {
            return Err(InvalidModel("nothing stands in for unknown text"));
        }
        if let Some(pairs) = model.pair_trie() {
            let mut roots = [None; 256];
            for (byte, root) in (0..=u8::MAX).zip(&mut roots) {
                *root = pairs.walk(ROOT, &[byte]);
            }
            model.pair_roots = roots;
        }
        Ok(model)
    }

    /// The piece of byte 0, when the model has one piece for every byte.
    fn find_first_byte(&self) -> Result<Option<u32>, TokenizerError> {
        let is_byte = |id: &u32| self.kind(*id) == Some(kind::BYTE);
        let Some(first) = self.piece_to_id("<0x00>").filter(is_byte) else {
            return Ok(None);
        };
        for byte in 1..=u8::MAX {
            let id = self.piece_to_id(&format!("<0x{byte:02X}>")).filter(is_byte);
            if id.is_none() || id != first.checked_add(u32::from(byte)) {
                return Err(TokenizerError::InvalidModel(
                    "the byte pieces are not in a row",
                ));
            }
        }
        Ok(Some(first))
    }

    /// Number of pieces.
    pub(crate) fn vocab_size(&self) -> usize {
        self.kinds.len()
    }

    /// The unknown piece.
    pub(crate) fn unknown_id(&self) -> Option<u32> {
        self.unknown
    }

    /// The piece for one byte of text no other piece covers, or `None` when
    /// the model has no byte pieces.
    pub(crate) fn byte_id(&self, byte: u8) -> Option<u32> {
        self.first_byte?.checked_add(u32::from(byte))
    }

    /// What to do with spaces.
    pub(crate) fn spaces(&self) -> Spaces {
        self.spaces
    }

    /// One part of the file.
    fn part(&self, range: &Range<usize>) -> &[u8] {
        self.bytes.get(range.clone()).unwrap_or_default()
    }

    /// The trie of every piece.
    pub(crate) fn piece_trie(&self) -> Trie<'_> {
        Trie::new(self.part(&self.piece_trie))
    }

    /// The trie of the user-defined pieces.
    pub(crate) fn user_trie(&self) -> Option<Trie<'_>> {
        Some(Trie::new(self.part(self.user_trie.as_ref()?)))
    }

    /// The trie of character pairs that some piece contains. The value of a
    /// pair is the node of its second character.
    pub(crate) fn pair_trie(&self) -> Option<Trie<'_>> {
        Some(Trie::new(self.part(self.pair_trie.as_ref()?)))
    }

    /// The node of the single byte `byte` in the pair trie.
    #[inline]
    pub(crate) fn pair_root(&self, byte: u8) -> Option<u32> {
        self.pair_roots[usize::from(byte)]
    }

    /// The kind of piece `id`; `None` outside the vocabulary.
    #[inline]
    fn kind(&self, id: u32) -> Option<u8> {
        self.part(&self.kinds)
            .get(usize::try_from(id).ok()?)
            .copied()
    }

    /// Whether text can turn into piece `id`: an ordinary or user-defined
    /// piece of the vocabulary.
    #[inline]
    pub(crate) fn is_text(&self, id: u32) -> bool {
        matches!(self.kind(id), Some(kind::NORMAL | kind::USER_DEFINED))
    }

    /// Whether piece `id` is a user-defined one.
    pub(crate) fn is_user_defined(&self, id: u32) -> bool {
        self.kind(id) == Some(kind::USER_DEFINED)
    }

    /// The merge order of piece `id`: of two possible merges the one with
    /// the greater score is made first.
    #[inline]
    pub(crate) fn score(&self, id: u32) -> i32 {
        usize::try_from(id)
            .ok()
            .and_then(|id| u32_at(self.part(&self.scores), id.checked_mul(WORD_BYTES)?))
            .map_or(i32::MIN, u32::cast_signed)
    }

    /// Whether a chunk that is exactly piece `id` encodes to that piece
    /// alone.
    pub(crate) fn is_direct(&self, id: u32) -> bool {
        self.is_text(id)
            && match &self.direct {
                Direct::Never => false,
                Direct::Always => true,
                Direct::Listed(flags) => usize::try_from(id)
                    .ok()
                    .and_then(|id| self.part(flags).get(id))
                    .is_some_and(|flag| *flag != 0),
            }
    }

    /// See [`crate::Tokenizer::piece_to_id`].
    pub(crate) fn piece_to_id(&self, piece: &str) -> Option<u32> {
        let id = self.piece_trie().get(piece.as_bytes())?;
        (self.id_to_piece(id)? == piece).then_some(id)
    }

    /// See [`crate::Tokenizer::id_to_piece`].
    pub(crate) fn id_to_piece(&self, id: u32) -> Option<&str> {
        let id = usize::try_from(id)
            .ok()
            .filter(|id| *id < self.vocab_size())?;
        let entry = self.pieces.start.checked_add(id.checked_mul(WORD_BYTES)?)?;
        let text = vector(&self.bytes, follow(&self.bytes, entry)?, 1)?;
        std::str::from_utf8(self.part(&text)).ok()
    }
}

/// Finds a trie of the model; `None` when it has none or an empty one.
fn optional_trie(root: &Table<'_>, field: usize) -> Result<Option<Range<usize>>, TokenizerError> {
    if !root.has(field) {
        return Ok(None);
    }
    let units = root
        .vector(field, 1)
        .ok_or(TokenizerError::InvalidModel("a lookup table is cut off"))?;
    if units.len() % 1024 != 0 {
        return Err(TokenizerError::InvalidModel(
            "a lookup table has a wrong size",
        ));
    }
    Ok(Some(units).filter(|units| !units.is_empty()))
}
