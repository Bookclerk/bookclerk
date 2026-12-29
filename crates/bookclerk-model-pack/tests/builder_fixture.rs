//! The readers accept what the pack builder writes.
//!
//! `tests/fixtures/builder-model.json`, `builder-base.rows`,
//! `builder-speech-model.json`, `builder-whisper-model.json` and
//! `builder-tokens.bin` are written by `scripts/model_packs.py`;
//! `scripts/tests/test_model_packs.py` fails when the builder would write
//! other bytes. Here the same files go
//! through the readers the plugin uses.
// Test code: a failed assertion or a bad fixture is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use bookclerk_model_pack::{
    Element, ModelDescription, PackManifest, Pooling, RowIndex, SpeechArchitecture, SpeechManifest,
    TokenTable,
};

/// The model description the builder wrote.
const MODEL_JSON: &[u8] = include_bytes!("fixtures/builder-model.json");
/// The speech model description the builder wrote.
const SPEECH_MODEL_JSON: &[u8] = include_bytes!("fixtures/builder-speech-model.json");
/// The Whisper model description the builder wrote.
const WHISPER_MODEL_JSON: &[u8] = include_bytes!("fixtures/builder-whisper-model.json");
/// The token table the builder wrote: six text tokens and eight control
/// tokens.
const TOKENS: &[u8] = include_bytes!("fixtures/builder-tokens.bin");
/// The row pack the builder wrote: six rows of six bytes.
const BASE_ROWS: &[u8] = include_bytes!("fixtures/builder-base.rows");

#[test]
fn the_builders_model_description_parses_and_writes_back_unchanged() {
    let manifest = PackManifest::parse(MODEL_JSON).expect("the builder's model.json parses");
    assert_eq!(manifest.model_id, "tiny");
    assert_eq!((manifest.dimensions, manifest.max_tokens), (4, 16));
    assert_eq!(manifest.graph.pooling, Pooling::Mean);
    assert_eq!(manifest.tokenizer.literal_pieces, ["\n", "<br>"]);
    assert_eq!(manifest.tokenizer.query_prefix, "Query: ");
    assert_eq!(
        manifest
            .tables
            .iter()
            .map(|table| (table.element, table.width))
            .collect::<Vec<_>>(),
        [(Element::I8, 2), (Element::F32, 1)]
    );
    assert!(manifest.languages.is_empty());
    // The builder and this crate write the same bytes, so a digest of
    // `model.json` means the same whichever wrote it.
    assert_eq!(manifest.to_json().expect("writes"), MODEL_JSON);
}

#[test]
fn the_builders_row_pack_holds_the_rows_the_description_lists() {
    let manifest = PackManifest::parse(MODEL_JSON).expect("parses");
    manifest
        .base_rows
        .pack
        .verify(BASE_ROWS)
        .expect("the description lists this file");
    let row_bytes = manifest.row_bytes();
    let file_bytes = u64::try_from(BASE_ROWS.len()).expect("length");
    let head = RowIndex::head_bytes(BASE_ROWS, file_bytes, row_bytes).expect("the header reads");
    let rows = manifest
        .base_rows
        .index(&BASE_ROWS[..head], row_bytes)
        .expect("the description lists this head");
    let row = |id| {
        let place = rows.locate(id)?;
        let start = usize::try_from(place.offset).expect("offset");
        let block = &BASE_ROWS[start..start + place.bytes];
        rows.check_block(place.block, block).expect("block");
        block.get(place.row_start..place.row_start + row_bytes)
    };
    assert_eq!(rows.len(), 6);
    assert_eq!(rows.ids(), [0, 1, 2, 3, 4, 5]);
    assert_eq!(row(0), Some(&[0u8, 1, 2, 3, 4, 5][..]));
    assert_eq!(row(5), Some(&[30u8, 31, 32, 33, 34, 35][..]));
    assert_eq!(row(6), None);
}

#[test]
fn the_builders_speech_description_parses_and_writes_back_unchanged() {
    let manifest = SpeechManifest::parse(SPEECH_MODEL_JSON).expect("the builder's model.json");
    assert_eq!(manifest.model_id, "heard");
    assert_eq!(manifest.max_audio_ms, 60_000);
    assert!(manifest.word_times);
    assert_eq!(
        manifest
            .languages
            .iter()
            .map(|tag| tag.as_str())
            .collect::<Vec<_>>(),
        ["de", "en"]
    );
    // The blank piece the published list ends with is not in the pack.
    assert_eq!(manifest.vocabulary, ["<unk>", "▁a", "b", "▁c", "."]);
    assert_eq!(manifest.blank_token(), 5);
    let SpeechArchitecture::Tdt { encoder, decoder } = &manifest.architecture else {
        panic!("the fixture is a transducer");
    };
    assert_eq!((encoder.width, encoder.stride), (3, 2));
    assert_eq!(decoder.durations, [0, 1, 2]);
    assert_eq!(
        manifest
            .files()
            .map(|file| file.file.as_str())
            .collect::<Vec<_>>(),
        ["encoder.onnx", "decoder.onnx"]
    );
    // The builder and this crate write the same bytes.
    assert_eq!(manifest.to_json().expect("writes"), SPEECH_MODEL_JSON);
    // A reader that does not know the kind beforehand reads it as speech.
    assert!(matches!(
        ModelDescription::parse(SPEECH_MODEL_JSON),
        Ok(ModelDescription::Speech(_))
    ));
}

#[test]
fn the_builders_whisper_description_and_token_table_parse_and_write_back_unchanged() {
    let manifest = SpeechManifest::parse(WHISPER_MODEL_JSON).expect("the builder's model.json");
    assert_eq!(manifest.model_id, "whisp");
    assert_eq!(manifest.max_audio_ms, 30_000);
    assert!(manifest.word_times);
    assert!(manifest.features.is_none() && manifest.vocabulary.is_empty());
    let SpeechArchitecture::Whisper(whisper) = &manifest.architecture else {
        panic!("the fixture is a Whisper model");
    };
    assert_eq!((whisper.mel_bins, whisper.width, whisper.layers), (4, 8, 2));
    assert_eq!((whisper.vocabulary, whisper.first_timestamp), (14, 13));
    assert_eq!(whisper.language_tokens, [8, 9]);
    assert_eq!(whisper.suppress, [1, 5, 11]);
    assert_eq!(
        manifest
            .files()
            .map(|file| file.file.as_str())
            .collect::<Vec<_>>(),
        [
            "encoder.onnx",
            "decoder.onnx",
            "decoder-with-past.onnx",
            "tokens.bin"
        ]
    );
    // The builder and this crate write the same bytes.
    assert_eq!(manifest.to_json().expect("writes"), WHISPER_MODEL_JSON);
    assert!(matches!(
        ModelDescription::parse(WHISPER_MODEL_JSON),
        Ok(ModelDescription::Speech(_))
    ));

    // The description lists the token table the builder wrote, and the
    // reader gives each token the builder's bytes.
    whisper
        .tokens
        .verify(TOKENS)
        .expect("the description lists this file");
    let vocabulary = usize::try_from(whisper.vocabulary).expect("fits");
    let table = TokenTable::parse(TOKENS, vocabulary).expect("the builder's tokens.bin");
    assert_eq!(table.len(), 14);
    assert_eq!(table.piece(3), Some(&b" a"[..]));
    // One character split over two tokens.
    assert_eq!(
        [table.piece(4), table.piece(5)],
        [Some(&[0xC3][..]), Some(&[0xA0][..])]
    );
    assert_eq!(table.piece(6), Some(&b"<|endoftext|>"[..]));
    let pieces: Vec<&[u8]> = (0..table.len())
        .map(|token| table.piece(token).expect("listed"))
        .collect();
    assert_eq!(TokenTable::encode(&pieces).expect("writes"), TOKENS);
}
