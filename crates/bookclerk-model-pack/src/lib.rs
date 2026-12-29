//! Layout of an embedding model on disk.
//!
//! A text-embedding model has a vocabulary table with one row per token,
//! and that table is most of the download: 98 MB of bekko-a8m's 130 MB.
//! A library uses a handful of languages, so the table is shipped in
//! parts. One model directory holds:
//!
//! | File | What it is |
//! | --- | --- |
//! | `model.json` | The [`PackManifest`]: what the model is and the size and SHA-256 of every other file. |
//! | graph (`core.onnx`) | The ONNX graph with its token tables turned into graph inputs and its layers' weights rounded to 8 bits. |
//! | tokenizer (`tokenizer.spm.fb`) | The whole vocabulary as a SentencePiece Lite model. |
//! | base rows (`base.rows`) | Table rows every text needs: special tokens, single characters, bytes. |
//! | language rows (`<tag>.rows`) | The other rows the texts of one language use. |
//!
//! The model plugin tokenizes with the whole vocabulary, looks each token's
//! row up in the row packs it has, reads and checks only the blocks those
//! rows are in and passes the rows to the graph. Token ids for a text are
//! therefore the published model's own ids whichever packs are present.
//!
//! Everything here is sans-IO: functions take bytes and return validated
//! values, so the plugin, the pack builder's tests and the fuzzers run the
//! same code. See `docs/internals/model-packs.md`.

mod manifest;
mod rows;
mod speech;
mod whisper;

pub use manifest::{
    file_matches, reader_matches, Element, GraphSpec, LanguageTag, PackFile, PackFileName,
    PackManifest, Pooling, RowPackSpec, Sha256Hex, TableSpec, TokenizerSpec, MANIFEST_FILE,
    MAX_LANGUAGES, MAX_LITERAL_PIECES, MAX_MANIFEST_BYTES, MAX_TABLES, PACK_FORMAT,
};
pub use rows::{
    encode_rows, RowIndex, RowPlace, BLOCK_BYTES, MAX_ROWS, MAX_ROW_BYTES, ROWS_HEADER_BYTES,
    ROWS_MAGIC,
};
pub use speech::{
    FeatureSpec, ModelKind, SpeechArchitecture, SpeechManifest, TdtDecoderSpec, TdtEncoderSpec,
    MAX_DURATIONS, MAX_DURATION_FRAMES, MAX_ENCODER_STRIDE, MAX_FFT_SAMPLES, MAX_MEL_BINS,
    MAX_PIECE_BYTES, MAX_SPEECH_AUDIO_MS, MAX_SPEECH_LANGUAGES, MAX_STATE_LAYERS,
    MAX_SYMBOLS_PER_FRAME, MAX_VOCABULARY_PIECES, MAX_WIDTH, SPEECH_FORMAT,
};
pub use whisper::{
    TokenTable, WhisperSpec, MAX_ALIGNMENT_HEADS, MAX_SUPPRESSED_TOKENS, MAX_TOKENS,
    MAX_TOKEN_BYTES, MAX_WHISPER_CONTEXT, MAX_WHISPER_LAYERS, TOKENS_HEADER_BYTES, TOKENS_MAGIC,
    WHISPER_WINDOW_MS,
};

/// A `model.json` of either kind: what the host needs to know to download
/// a model, whichever plugin runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDescription {
    /// A text-embedding model.
    Embedding(Box<PackManifest>),
    /// A speech-to-text model.
    Speech(Box<SpeechManifest>),
}

/// The field that tells the two kinds of description apart.
#[derive(serde::Deserialize)]
struct KindProbe {
    /// `kind` of the description; absent for an embedding model.
    #[serde(default)]
    kind: Option<ModelKind>,
}

impl ModelDescription {
    /// Reads and checks a `model.json` of either kind.
    ///
    /// A description with `"kind": "speech"` is read as a
    /// [`SpeechManifest`], one without the field as a [`PackManifest`].
    ///
    /// # Arguments
    ///
    /// * `bytes` - The file's content.
    ///
    /// # Errors
    ///
    /// What the reader of that kind reports.
    pub fn parse(bytes: &[u8]) -> Result<Self, PackError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(PackError::ManifestTooLarge);
        }
        let probe: KindProbe = serde_json::from_slice(bytes)
            .map_err(|err| PackError::ManifestSyntax(err.to_string()))?;
        match probe.kind {
            Some(ModelKind::Speech) => {
                SpeechManifest::parse(bytes).map(|manifest| Self::Speech(Box::new(manifest)))
            }
            None => PackManifest::parse(bytes).map(|manifest| Self::Embedding(Box::new(manifest))),
        }
    }

    /// The model id the description gives.
    #[must_use]
    pub fn model_id(&self) -> &str {
        match self {
            Self::Embedding(manifest) => &manifest.model_id,
            Self::Speech(manifest) => &manifest.model_id,
        }
    }

    /// Every file the description lists, each name once.
    #[must_use]
    pub fn files(&self) -> Vec<&PackFile> {
        match self {
            Self::Embedding(manifest) => manifest.files().collect(),
            Self::Speech(manifest) => manifest.files().collect(),
        }
    }
}

/// Why a model directory's file was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    /// `model.json` is longer than [`MAX_MANIFEST_BYTES`].
    #[error("model description is larger than {MAX_MANIFEST_BYTES} bytes")]
    ManifestTooLarge,
    /// `model.json` is not the JSON document this crate reads.
    #[error("model description is not valid: {0}")]
    ManifestSyntax(String),
    /// `model.json` was written for another layout version.
    #[error("model layout version {0} is not supported (this build reads {PACK_FORMAT})")]
    UnsupportedFormat(u32),
    /// A field of `model.json` breaks a rule; the text names the field.
    #[error("model description field `{field}` is not valid: {reason}")]
    ManifestField {
        /// Dotted path of the field (`graph.output`).
        field: &'static str,
        /// The rule it breaks.
        reason: &'static str,
    },
    /// A file's length or SHA-256 differs from what `model.json` lists.
    #[error("file `{0}` does not match the model description")]
    FileMismatch(String),
    /// A row pack is shorter than its header.
    #[error("row pack is truncated")]
    RowsTruncated,
    /// A row pack does not start with [`ROWS_MAGIC`].
    #[error("row pack has the wrong signature")]
    RowsMagic,
    /// A row pack's rows are not the length the model's tables give.
    #[error("row pack has {found}-byte rows, the model needs {expected}")]
    RowsWidth {
        /// Row length the model's tables add up to.
        expected: usize,
        /// Row length the pack's header states.
        found: usize,
    },
    /// A row pack's row count or row length is over the limits.
    #[error("row pack is larger than the limits allow")]
    RowsTooLarge,
    /// A row pack's length differs from what its header implies.
    #[error("row pack length does not match its header")]
    RowsLength,
    /// A row pack's head is not the one the model description lists.
    #[error("the head of row pack `{0}` does not match the model description")]
    RowsHead(String),
    /// The numbered block of a row pack is not what the pack's head lists.
    #[error("block {0} of the row pack does not match its digest")]
    RowsBlock(usize),
    /// A row pack's token ids are not strictly ascending.
    #[error("row pack token ids are not in ascending order")]
    RowsOrder,
    /// A token table is not the layout [`TokenTable`] reads; the text
    /// says which rule it breaks.
    #[error("token table is not valid: {0}")]
    Tokens(&'static str),
}

/// The revision of a loaded model: a digest of its description, which
/// lists the digest of every file, and of the languages loaded.
///
/// Two outputs are comparable only when their revisions match, so the
/// revision changes when the weights, the tokenizer or the set of loaded
/// language packs change.
///
/// # Arguments
///
/// * `manifest_bytes` - The bytes of `model.json`.
/// * `languages` - Tags of the language packs loaded, in any order.
///
/// # Returns
///
/// 32 lowercase hexadecimal characters.
#[must_use]
pub fn revision(manifest_bytes: &[u8], languages: &[LanguageTag]) -> String {
    use sha2::Digest;
    let mut tags: Vec<&str> = languages.iter().map(LanguageTag::as_str).collect();
    tags.sort_unstable();
    tags.dedup();
    let mut hasher = sha2::Sha256::new();
    hasher.update(sha2::Sha256::digest(manifest_bytes));
    for tag in tags {
        hasher.update([0u8]);
        hasher.update(tag.as_bytes());
    }
    let mut text = hex::encode(hasher.finalize());
    text.truncate(32);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tag for tests.
    fn tag(text: &str) -> LanguageTag {
        LanguageTag::try_from(text.to_owned()).expect("tag")
    }

    #[test]
    fn a_description_is_read_as_the_kind_it_names() {
        let speech = include_bytes!("../../../fuzz/corpus/model_pack/speech.json");
        let embedding = include_bytes!("../../../fuzz/corpus/model_pack/description.json");
        // The seeds start with the fuzz target's selector byte.
        let (speech, embedding) = (&speech[1..], &embedding[1..]);

        let ModelDescription::Speech(read) = ModelDescription::parse(speech).expect("reads") else {
            panic!("a speech model read as another kind");
        };
        assert_eq!(*read, SpeechManifest::parse(speech).expect("reads"));
        let description = ModelDescription::Speech(read);
        assert_eq!(description.model_id(), "parakeet-tdt-v3");
        let names: Vec<&str> = description
            .files()
            .iter()
            .map(|file| file.file.as_str())
            .collect();
        assert_eq!(names, ["encoder.onnx", "decoder.onnx"]);

        let description = ModelDescription::parse(embedding).expect("reads");
        assert!(matches!(description, ModelDescription::Embedding(_)));
        assert_eq!(description.model_id(), "bekko-a8m");
        assert_eq!(description.files().len(), 4);

        // Neither reader takes the other kind, and a kind this build does
        // not know is not read as an embedding model.
        assert!(PackManifest::parse(speech).is_err());
        assert!(SpeechManifest::parse(embedding).is_err());
        let text = std::str::from_utf8(speech).expect("utf-8");
        let unknown = text.replace("\"speech\"", "\"vision\"");
        assert!(matches!(
            ModelDescription::parse(unknown.as_bytes()),
            Err(PackError::ManifestSyntax(_))
        ));
        assert_eq!(
            ModelDescription::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]),
            Err(PackError::ManifestTooLarge)
        );
    }

    #[test]
    fn revision_depends_on_the_description_and_the_language_set_only() {
        let a = revision(b"{}", &[tag("en"), tag("de")]);
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(a, revision(b"{}", &[tag("de"), tag("en"), tag("en")]));
        assert_ne!(a, revision(b"{}", &[tag("en")]));
        assert_ne!(a, revision(b"{} ", &[tag("en"), tag("de")]));
        // A tag boundary cannot be moved: ["ab", "c"] differs from ["a", "bc"].
        assert_ne!(
            revision(b"", &[tag("ab"), tag("c")]),
            revision(b"", &[tag("a"), tag("bc")])
        );
    }
}
