//! Shared oracle for the `model_pack` fuzz target and the
//! `bookclerk-model-pack` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The files of a model directory are downloaded, so the model plugins and
//! the host's download read them as untrusted bytes. The first input byte
//! picks what the rest is read as:
//!
//! - `0`: a model description (`model.json`) of either kind. An accepted
//!   description names only files that stay inside the model directory by
//!   a rule written apart from the crate's, each once and none the
//!   description's own name, and it writes back to JSON that reads as the
//!   same description. An embedding model's limits hold (rows of 1 to
//!   [`MAX_ROW_BYTES`] bytes, room for text after the framing pieces). A
//!   speech model's limits hold by rules restated here (languages, audio
//!   length and, for a transducer, feature sizes, vocabulary pieces,
//!   durations and graph names; for a Whisper model its sizes, its
//!   control, language and suppressed tokens), and it is read as one
//!   exactly when the input has `"kind": "speech"`.
//! - `255`: a token table (`tokens.bin` of a Whisper model). The next two
//!   bytes are the token count the description lists, little-endian. The
//!   verdict equals a layout check written apart from the crate's; an
//!   accepted table gives each token exactly the bytes the layout states
//!   and nothing past the last, and re-encodes to exactly its own bytes.
//! - any other byte: a row pack whose rows have that many bytes. The
//!   verdict equals a layout check written apart from the crate's; an
//!   accepted pack places every listed token's row in exactly the block and
//!   at the place the layout states, gives nothing for a token it does not
//!   list, and accepts a block only when its SHA-256 is the one the pack
//!   lists; it re-encodes to exactly its own bytes when all of them are.

use std::collections::BTreeSet;

use bookclerk_model_pack::{
    encode_rows, ModelDescription, PackError, PackFile, PackManifest, RowIndex, RowPlace,
    SpeechArchitecture, SpeechManifest, TdtDecoderSpec, TdtEncoderSpec, TokenTable, WhisperSpec,
    MANIFEST_FILE, MAX_ROWS, MAX_ROW_BYTES,
};
use sha2::Digest;

/// First byte of an input read as a token table.
pub const TOKENS_SELECTOR: u8 = 255;

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Whether `name`, joined to a model directory, stays a file directly in
/// it on every platform the plugin runs on.
fn stays_inside(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':' | '\0') || c.is_control())
}

/// Checks an accepted description.
fn check_manifest(manifest: &PackManifest, source: &[u8]) {
    let mut files: Vec<&PackFile> = vec![
        &manifest.graph.model,
        &manifest.tokenizer.model,
        &manifest.base_rows.pack,
    ];
    files.extend(manifest.languages.values().map(|rows| &rows.pack));
    let mut names = BTreeSet::new();
    for file in files {
        let name = file.file.as_str();
        assert!(
            stays_inside(name),
            "file name {name:?} leaves the directory"
        );
        assert_ne!(name, MANIFEST_FILE, "a file takes the description's name");
        assert!(names.insert(name), "file {name:?} listed twice");
    }
    assert!(
        (1..=MAX_ROW_BYTES).contains(&manifest.row_bytes()),
        "row of {} bytes",
        manifest.row_bytes()
    );
    assert!(manifest.dimensions > 0, "no dimensions");
    let framing = manifest.tokenizer.prefix_pieces.len() + manifest.tokenizer.suffix_pieces.len();
    assert!(
        u64::try_from(framing).expect("fits") < u64::from(manifest.max_tokens),
        "no room for text"
    );
    let written = manifest.to_json().expect("accepted description writes");
    let again = PackManifest::parse(&written).expect("written description reads");
    assert_eq!(&again, manifest, "description changed in a round trip");
    assert!(
        std::str::from_utf8(source).is_ok(),
        "accepted description is not UTF-8"
    );
}

/// Whether every name is 1 to 1024 bytes without a NUL and none repeats.
fn distinct(names: &[&String]) -> bool {
    let mut seen = BTreeSet::new();
    names.iter().all(|name| {
        !name.is_empty() && name.len() <= 1024 && !name.contains('\0') && seen.insert(name.as_str())
    })
}

/// Checks an accepted speech model description.
fn check_speech(manifest: &SpeechManifest, source: &[u8]) {
    let listed: Vec<&PackFile> = match &manifest.architecture {
        SpeechArchitecture::Tdt { encoder, decoder } => vec![&encoder.model, &decoder.model],
        SpeechArchitecture::Whisper(whisper) => vec![
            &whisper.encoder,
            &whisper.decoder,
            &whisper.decoder_with_past,
            &whisper.tokens,
        ],
    };
    let mut names = BTreeSet::new();
    for file in &listed {
        let name = file.file.as_str();
        assert!(
            stays_inside(name),
            "file name {name:?} leaves the directory"
        );
        assert_ne!(name, MANIFEST_FILE, "a file takes the description's name");
        assert!(names.insert(name), "file {name:?} listed twice");
    }
    assert_eq!(manifest.files().count(), listed.len(), "an unlisted file");

    let languages: Vec<&str> = manifest.languages.iter().map(|tag| tag.as_str()).collect();
    assert!((1..=128).contains(&languages.len()), "language count");
    assert!(
        languages.windows(2).all(|pair| pair[0] < pair[1]),
        "languages out of order"
    );
    assert!(
        (1..=60_000).contains(&manifest.max_audio_ms),
        "audio length"
    );

    match &manifest.architecture {
        SpeechArchitecture::Tdt { encoder, decoder } => check_tdt(manifest, encoder, decoder),
        SpeechArchitecture::Whisper(whisper) => check_whisper(manifest, whisper),
    }

    let written = manifest.to_json().expect("accepted description writes");
    let again = SpeechManifest::parse(&written).expect("written description reads");
    assert_eq!(&again, manifest, "description changed in a round trip");
    // Read as a speech model exactly when the input says it is one.
    let value: serde_json::Value = serde_json::from_slice(source).expect("accepted JSON");
    assert_eq!(
        value.get("kind").and_then(serde_json::Value::as_str),
        Some("speech"),
        "a description without the kind was read as a speech model"
    );
}

/// Checks the Whisper part of an accepted description.
fn check_whisper(manifest: &SpeechManifest, whisper: &WhisperSpec) {
    assert!(
        manifest.features.is_none() && manifest.vocabulary.is_empty(),
        "a transducer's part in a Whisper model"
    );
    assert!(manifest.max_audio_ms <= 30_000, "audio over the window");
    assert!((1..=256).contains(&whisper.mel_bins), "mel bands");
    assert!((1..=8192).contains(&whisper.width), "width");
    assert!((1..=32).contains(&whisper.layers), "layers");
    assert!((1..=65_536).contains(&whisper.vocabulary), "vocabulary");
    assert!((16..=4096).contains(&whisper.max_tokens), "context");
    assert!(whisper.alignment_heads <= 64, "alignment heads");
    assert!(
        !manifest.word_times || whisper.alignment_heads > 0,
        "word times without alignment heads"
    );
    // Every control token is its own, after the text and before the time
    // marks, and the time marks are tokens.
    let mut control = vec![
        whisper.end_of_text,
        whisper.start_of_transcript,
        whisper.transcribe,
        whisper.start_of_previous,
        whisper.no_timestamps,
    ];
    control.extend(&whisper.language_tokens);
    assert_eq!(
        whisper.language_tokens.len(),
        manifest.languages.len(),
        "not one token for each language"
    );
    let low = whisper.end_of_text;
    for (index, token) in control.iter().enumerate() {
        assert!(
            *token >= low && *token < whisper.first_timestamp,
            "control token {token} is text or a time mark"
        );
        assert!(!control[..index].contains(token), "token {token} twice");
    }
    assert!(whisper.first_timestamp <= whisper.vocabulary, "time marks");
    for list in [&whisper.suppress, &whisper.begin_suppress] {
        assert!(list.len() <= 1024, "suppressed tokens");
        let mut before = None;
        for token in list {
            assert!(before < Some(*token), "suppressed tokens out of order");
            assert!(*token < whisper.vocabulary, "suppressed token unknown");
            before = Some(*token);
        }
    }
}

/// Checks the transducer part of an accepted description.
fn check_tdt(manifest: &SpeechManifest, encoder: &TdtEncoderSpec, decoder: &TdtDecoderSpec) {
    let features = manifest
        .features
        .as_ref()
        .expect("a transducer without features");
    assert!((1..=256).contains(&features.mel_bins), "mel bands");
    assert!(
        (2..=4096).contains(&features.fft_samples) && features.fft_samples.count_ones() == 1,
        "FFT size"
    );
    assert!(
        features.hop_samples >= 1
            && features.hop_samples <= features.window_samples
            && features.window_samples <= features.fft_samples,
        "window and hop"
    );
    assert!(features.preemphasis_milli < 1000, "pre-emphasis");

    assert!(
        (1..=16_384).contains(&manifest.vocabulary.len()),
        "vocabulary size"
    );
    for piece in &manifest.vocabulary {
        assert!((1..=64).contains(&piece.len()), "piece length");
        assert!(!piece.chars().any(char::is_control), "control character");
    }
    assert_eq!(manifest.blank_token(), manifest.vocabulary.len());

    assert!(
        distinct(&[&encoder.features_input, &encoder.length_input]),
        "encoder inputs"
    );
    assert!(distinct(&[&encoder.output]), "encoder output");
    assert!((1..=8192).contains(&encoder.width), "encoder width");
    assert!((1..=64).contains(&encoder.stride), "encoder stride");
    assert!(
        distinct(&[
            &decoder.frame_input,
            &decoder.token_input,
            &decoder.token_length_input,
            &decoder.state_inputs[0],
            &decoder.state_inputs[1],
        ]),
        "decoder inputs"
    );
    assert!(
        distinct(&[
            &decoder.output,
            &decoder.state_outputs[0],
            &decoder.state_outputs[1],
        ]),
        "decoder outputs"
    );
    assert!(
        (1..=8).contains(&decoder.state_layers) && (1..=8192).contains(&decoder.state_width),
        "decoder state"
    );
    assert!(
        (1..=16).contains(&decoder.durations.len())
            && decoder.durations.iter().all(|frames| *frames <= 64),
        "durations"
    );
    assert!(
        (1..=32).contains(&decoder.max_symbols_per_frame),
        "symbols per frame"
    );
}

/// A token table's pieces by a layout check written apart from the
/// crate's, or `None` when `bytes` is not a table of `tokens` tokens.
fn token_layout(bytes: &[u8], tokens: usize) -> Option<Vec<&[u8]>> {
    if bytes.get(..8)? != b"BCTOKS1\0" {
        return None;
    }
    let count = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?);
    if usize::try_from(count).ok()? != tokens || tokens > 65_536 {
        return None;
    }
    let mut at = 12;
    let mut pieces = Vec::new();
    while pieces.len() < tokens {
        let length = usize::from(*bytes.get(at)?);
        if length > 128 {
            return None;
        }
        pieces.push(bytes.get(at + 1..at + 1 + length)?);
        at += 1 + length;
    }
    (at == bytes.len()).then_some(pieces)
}

/// Reads the rest of a token table seed: the listed count, then the table.
///
/// # Errors
///
/// What [`TokenTable`] refuses the table for. A seed without the two
/// count bytes is read as an empty file listing no token.
pub fn tokens(rest: &[u8]) -> Result<TokenTable, PackError> {
    let (count, table) = token_seed(rest);
    TokenTable::parse(table, count)
}

/// Splits a token table seed into the listed count and the table.
fn token_seed(rest: &[u8]) -> (usize, &[u8]) {
    match rest {
        [low, high, table @ ..] => (usize::from(u16::from_le_bytes([*low, *high])), table),
        _ => (0, &[]),
    }
}

/// Checks the token table reader on the rest of a seed.
fn check_tokens(rest: &[u8]) {
    let (count, bytes) = token_seed(rest);
    let expected = token_layout(bytes, count);
    let Ok(table) = TokenTable::parse(bytes, count) else {
        assert!(expected.is_none(), "a well-formed token table was refused");
        return;
    };
    let pieces = expected.expect("a malformed token table was accepted");
    assert_eq!(table.len(), pieces.len());
    assert_eq!(table.is_empty(), pieces.is_empty());
    for (token, piece) in pieces.iter().enumerate() {
        assert_eq!(table.piece(token), Some(*piece), "wrong text for {token}");
    }
    assert_eq!(table.piece(pieces.len()), None, "text past the last token");
    assert_eq!(
        TokenTable::encode(&pieces).expect("accepted table re-encodes"),
        bytes,
        "a table changed in a round trip"
    );
}

/// A row pack's layout, restated.
struct Layout {
    /// The token ids, ascending.
    ids: Vec<u32>,
    /// Rows in every block but the last.
    per_block: usize,
    /// Where the block digests start.
    digests_at: usize,
    /// Where the rows start.
    rows_at: usize,
}

/// Reads the layout, or gives `None` when `bytes` is not a pack of
/// `row_bytes`-byte rows.
fn layout(bytes: &[u8], row_bytes: usize) -> Option<Layout> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if bytes.get(..8)? != b"BCROWS2\0" {
        return None;
    }
    let count = usize::try_from(word(8)?).ok()?;
    let width = usize::try_from(word(12)?).ok()?;
    if count > MAX_ROWS || width == 0 || width > MAX_ROW_BYTES || width != row_bytes {
        return None;
    }
    let mut per_block = 1;
    while (per_block + 1) * width <= 4096 {
        per_block += 1;
    }
    let mut blocks = count / per_block;
    if blocks * per_block < count {
        blocks += 1;
    }
    let digests_at = 16 + count * 4;
    let rows_at = digests_at + blocks * 32;
    if bytes.len() != rows_at.checked_add(count.checked_mul(width)?)? {
        return None;
    }
    let ids: Vec<u32> = (0..count)
        .map(|i| word(16 + i * 4))
        .collect::<Option<_>>()?;
    ids.windows(2)
        .all(|pair| pair[0] < pair[1])
        .then_some(Layout {
            ids,
            per_block,
            digests_at,
            rows_at,
        })
}

/// Reads `bytes` as a row pack the way the plugin reads a file: as much as
/// the header asks for, then the index over it.
///
/// # Errors
///
/// What [`RowIndex`] refuses the pack for.
pub fn index(bytes: &[u8], row_bytes: usize) -> Result<RowIndex, PackError> {
    let file_bytes = u64::try_from(bytes.len()).expect("fits");
    let head = RowIndex::head_bytes(bytes, file_bytes, row_bytes)?;
    assert!(
        head <= bytes.len(),
        "a header asks for {head} bytes of {file_bytes}"
    );
    RowIndex::parse(&bytes[..head], file_bytes, row_bytes)
}

/// Checks the row-pack reader on `bytes` for rows of `row_bytes` bytes.
fn check_rows(bytes: &[u8], row_bytes: usize) {
    let expected = layout(bytes, row_bytes);
    let Ok(rows) = index(bytes, row_bytes) else {
        assert!(expected.is_none(), "a well-formed pack was refused");
        return;
    };
    let layout = expected.expect("a malformed pack was accepted");
    let ids = &layout.ids;
    assert_eq!(rows.len(), ids.len());
    assert_eq!(rows.is_empty(), ids.is_empty());
    assert_eq!(rows.row_bytes(), row_bytes);
    assert_eq!(rows.ids(), ids);
    let mut listed = Vec::with_capacity(ids.len());
    let mut intact = true;
    for (index, id) in ids.iter().enumerate() {
        let block = index / layout.per_block;
        let first = block * layout.per_block;
        let last = ids.len().min(first + layout.per_block);
        let block_at = layout.rows_at + first * row_bytes;
        assert_eq!(
            rows.locate(*id),
            Some(RowPlace {
                block,
                offset: u64::try_from(block_at).expect("fits"),
                bytes: (last - first) * row_bytes,
                row_start: (index - first) * row_bytes,
            }),
            "wrong place for {id}"
        );
        if index == first {
            let content = &bytes[block_at..layout.rows_at + last * row_bytes];
            let digest_at = layout.digests_at + block * 32;
            let same = sha2::Sha256::digest(content)[..] == bytes[digest_at..digest_at + 32];
            assert_eq!(
                rows.check_block(block, content).is_ok(),
                same,
                "wrong verdict on block {block}"
            );
            intact &= same;
        }
        let start = layout.rows_at + index * row_bytes;
        listed.push((*id, &bytes[start..start + row_bytes]));
        for other in [id.wrapping_sub(1), id.wrapping_add(1)] {
            assert_eq!(
                rows.locate(other).is_some(),
                ids.binary_search(&other).is_ok(),
                "row for unlisted token {other}"
            );
        }
    }
    assert_eq!(
        encode_rows(row_bytes, &listed).expect("accepted pack re-encodes") == bytes,
        intact,
        "a pack must survive a round trip exactly when its blocks match"
    );
}

/// Runs the oracle on one input.
///
/// # Panics
///
/// When the reader breaks one of the rules in the module documentation.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((kind, rest)) = data.split_first() else {
        return;
    };
    if *kind == 0 {
        match ModelDescription::parse(rest) {
            Ok(ModelDescription::Embedding(manifest)) => {
                check_manifest(&manifest, rest);
                assert_eq!(
                    PackManifest::parse(rest).as_ref(),
                    Ok(&*manifest),
                    "the two readers disagree on an embedding model"
                );
            }
            Ok(ModelDescription::Speech(manifest)) => {
                check_speech(&manifest, rest);
                assert_eq!(
                    SpeechManifest::parse(rest).as_ref(),
                    Ok(&*manifest),
                    "the two readers disagree on a speech model"
                );
                assert!(
                    PackManifest::parse(rest).is_err(),
                    "a speech model read as an embedding model"
                );
            }
            Err(_) => {
                // Refused as either kind: the embedding reader alone must
                // not take what the shared reader refused.
                if let Ok(manifest) = PackManifest::parse(rest) {
                    panic!("only the embedding reader accepted {}", manifest.model_id);
                }
            }
        }
    } else if *kind == TOKENS_SELECTOR {
        check_tokens(rest);
    } else {
        check_rows(rest, usize::from(*kind));
    }
}
