//! Replays the checked-in `model_pack` fuzz corpus in PR CI (no libFuzzer
//! required), so a model description or a row pack that once broke the
//! readers stays fixed (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bookclerk_model_pack::{
    encode_rows, Element, FeatureSpec, GraphSpec, LanguageTag, ModelDescription, ModelKind,
    PackFile, PackFileName, PackManifest, Pooling, RowPackSpec, SpeechArchitecture, SpeechManifest,
    TableSpec, TdtDecoderSpec, TdtEncoderSpec, TokenTable, TokenizerSpec, WhisperSpec, PACK_FORMAT,
    SPEECH_FORMAT,
};

#[path = "../../../fuzz/oracles/model_pack.rs"]
mod oracle;

/// `fuzz/corpus/model_pack`.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/model_pack")
}

/// Regular files directly under the corpus directory, canonicalized and
/// confined to it.
fn corpus_files() -> Vec<PathBuf> {
    let dir = corpus_dir().canonicalize().expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus");
    files
}

/// A file entry named `name`.
fn file(name: &str) -> PackFile {
    PackFile::describe(
        PackFileName::try_from(name.to_owned()).expect("name"),
        name.as_bytes(),
    )
}

/// A row pack entry named `name`: an empty pack of 388-byte rows.
fn rows(name: &str) -> RowPackSpec {
    RowPackSpec::describe(
        PackFileName::try_from(name.to_owned()).expect("name"),
        &encode_rows(388, &[]).expect("pack"),
        388,
    )
    .expect("describes")
}

/// A description shaped like bekko-a8m's.
fn description() -> PackManifest {
    PackManifest {
        format: PACK_FORMAT,
        model_id: "bekko-a8m".into(),
        dimensions: 384,
        max_tokens: 512,
        graph: GraphSpec {
            model: file("core.onnx"),
            ids_input: "input_ids".into(),
            mask_input: "attention_mask".into(),
            output: "last_hidden_state".into(),
            pooling: Pooling::Mean,
        },
        tokenizer: TokenizerSpec {
            model: file("tokenizer.spm.fb"),
            literal_pieces: vec!["\n".into(), "\n\n".into()],
            prefix_pieces: vec!["<bos>".into()],
            suffix_pieces: vec!["<eos>".into()],
            document_prefix: String::new(),
            query_prefix: "Query: ".into(),
        },
        tables: vec![
            TableSpec {
                input: "embeddings.tok_embeddings.weight".into(),
                element: Element::I8,
                width: 384,
            },
            TableSpec {
                input: "static_small_embeddings.rowwise_scale".into(),
                element: Element::F32,
                width: 1,
            },
        ],
        base_rows: rows("base.rows"),
        languages: BTreeMap::from([(
            LanguageTag::try_from("en".to_owned()).expect("tag"),
            rows("en.rows"),
        )]),
    }
}

/// A speech model description shaped like Parakeet TDT's, with a short
/// vocabulary.
fn speech_description() -> SpeechManifest {
    SpeechManifest {
        format: SPEECH_FORMAT,
        kind: ModelKind::Speech,
        model_id: "parakeet-tdt-v3".into(),
        languages: ["de", "en", "pt-br"]
            .into_iter()
            .map(|tag| LanguageTag::try_from(tag.to_owned()).expect("tag"))
            .collect(),
        max_audio_ms: 60_000,
        word_times: true,
        features: Some(FeatureSpec {
            mel_bins: 128,
            fft_samples: 512,
            window_samples: 400,
            hop_samples: 160,
            preemphasis_milli: 970,
        }),
        architecture: SpeechArchitecture::Tdt {
            encoder: TdtEncoderSpec {
                model: file("encoder.onnx"),
                features_input: "audio_signal".into(),
                length_input: "length".into(),
                output: "outputs".into(),
                width: 1024,
                stride: 8,
            },
            decoder: TdtDecoderSpec {
                model: file("decoder.onnx"),
                frame_input: "encoder_outputs".into(),
                token_input: "targets".into(),
                token_length_input: "target_length".into(),
                state_inputs: ["input_states_1".into(), "input_states_2".into()],
                output: "outputs".into(),
                state_outputs: ["output_states_1".into(), "output_states_2".into()],
                state_layers: 2,
                state_width: 640,
                durations: vec![0, 1, 2, 3, 4],
                max_symbols_per_frame: 10,
            },
        },
        vocabulary: ["<unk>", "\u{2581}the", "s", ".", "\u{2581}Stra\u{df}e"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    }
}

/// A speech model description shaped like Whisper's, with a short
/// vocabulary: text tokens 0 to 9, control tokens 10 to 19, time marks
/// from 20.
fn whisper_description() -> SpeechManifest {
    SpeechManifest {
        format: SPEECH_FORMAT,
        kind: ModelKind::Speech,
        model_id: "whisper-large-v3-turbo".into(),
        languages: ["de", "en"]
            .into_iter()
            .map(|tag| LanguageTag::try_from(tag.to_owned()).expect("tag"))
            .collect(),
        max_audio_ms: 30_000,
        word_times: true,
        features: None,
        architecture: SpeechArchitecture::Whisper(WhisperSpec {
            encoder: file("encoder.onnx"),
            decoder: file("decoder.onnx"),
            decoder_with_past: file("decoder-with-past.onnx"),
            tokens: file("tokens.bin"),
            mel_bins: 128,
            width: 1280,
            layers: 4,
            vocabulary: 30,
            max_tokens: 448,
            alignment_heads: 6,
            end_of_text: 10,
            start_of_transcript: 11,
            transcribe: 14,
            start_of_previous: 15,
            no_timestamps: 19,
            first_timestamp: 20,
            language_tokens: vec![12, 13],
            suppress: vec![1, 2, 16],
            begin_suppress: vec![3, 10],
        }),
        vocabulary: Vec::new(),
    }
}

/// A seed read as a token table listing `count` tokens.
fn as_tokens(count: u16, table: &[u8]) -> Vec<u8> {
    let mut seed = vec![oracle::TOKENS_SELECTOR];
    seed.extend_from_slice(&count.to_le_bytes());
    seed.extend_from_slice(table);
    seed
}

/// A seed read as a description: the selector byte, then the JSON.
fn as_description(json: &[u8]) -> Vec<u8> {
    let mut seed = vec![0u8];
    seed.extend_from_slice(json);
    seed
}

/// A seed read as a pack of `row_bytes`-byte rows.
fn as_rows(row_bytes: u8, pack: &[u8]) -> Vec<u8> {
    let mut seed = vec![row_bytes];
    seed.extend_from_slice(pack);
    seed
}

/// The generated seeds: a description and a row pack whole, and each with
/// one rule of its layout broken.
fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let json = description().to_json().expect("json");
    let text = String::from_utf8(json.clone()).expect("utf-8");
    let pack = encode_rows(3, &[(2, b"abc"), (7, b"def"), (4_000_000_000, b"ghi")]).expect("pack");
    let mut unordered = pack.clone();
    unordered[16..20].copy_from_slice(&9u32.to_le_bytes());
    let mut huge_count = pack.clone();
    huge_count[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut bad_magic = pack.clone();
    bad_magic[6] = b'1';
    let mut bad_digest = pack.clone();
    bad_digest[28] ^= 1;
    let mut bad_row = pack.clone();
    if let Some(last) = bad_row.last_mut() {
        *last ^= 1;
    }
    let speech = String::from_utf8(speech_description().to_json().expect("json")).expect("utf-8");
    let speech_seed = |text: String| as_description(text.as_bytes());
    let whisper = String::from_utf8(whisper_description().to_json().expect("json")).expect("utf-8");
    let pieces: [&[u8]; 4] = [b"the", b" Stra", &[0xC3], &[0x9F, b'e']];
    let table = TokenTable::encode(&pieces).expect("table");
    let mut long_token = table.clone();
    long_token[12] = 129;
    let mut other_magic = table.clone();
    other_magic[6] = b'2';
    let mut trailing = table.clone();
    trailing.push(0);
    let row = [7u8; 200];
    let several: Vec<(u32, &[u8])> = (0..45).map(|id| (id * 3, &row[..])).collect();
    let blocks = encode_rows(200, &several).expect("pack");
    vec![
        ("description.json", as_description(&json)),
        (
            "description_parent_path.json",
            as_description(text.replace("core.onnx", "../core.onnx").as_bytes()),
        ),
        (
            "description_own_name.json",
            as_description(text.replace("en.rows", "model.json").as_bytes()),
        ),
        (
            "description_file_twice.json",
            as_description(text.replace("en.rows", "base.rows").as_bytes()),
        ),
        (
            "description_unknown_field.json",
            as_description(text.replacen('{', "{\"extra\": 1,", 1).as_bytes()),
        ),
        (
            "description_format_1.json",
            as_description(text.replace("\"format\": 2", "\"format\": 1").as_bytes()),
        ),
        (
            "description_cut.json",
            as_description(&json[..json.len() / 2]),
        ),
        ("speech.json", speech_seed(speech.clone())),
        (
            "speech_parent_path.json",
            speech_seed(speech.replace("encoder.onnx", "../encoder.onnx")),
        ),
        (
            "speech_file_twice.json",
            speech_seed(speech.replace("decoder.onnx", "encoder.onnx")),
        ),
        (
            "speech_own_name.json",
            speech_seed(speech.replace("decoder.onnx", "model.json")),
        ),
        (
            "speech_unknown_kind.json",
            speech_seed(speech.replace("\"speech\"", "\"vision\"")),
        ),
        (
            "speech_format_2.json",
            speech_seed(speech.replace("\"format\": 1", "\"format\": 2")),
        ),
        (
            "speech_languages_unordered.json",
            speech_seed(speech.replace("\"de\"", "\"zz\"")),
        ),
        (
            "speech_window_over_fft.json",
            speech_seed(speech.replace("\"window_samples\": 400", "\"window_samples\": 513")),
        ),
        (
            "speech_fft_not_power.json",
            speech_seed(speech.replace("\"fft_samples\": 512", "\"fft_samples\": 500")),
        ),
        (
            "speech_state_named_twice.json",
            speech_seed(speech.replace("input_states_2", "input_states_1")),
        ),
        (
            "speech_control_piece.json",
            speech_seed(speech.replace("\"s\"", "\"s\\n\"")),
        ),
        (
            "speech_no_durations.json",
            speech_seed(speech.replace(
                "0,\n        1,\n        2,\n        3,\n        4\n      ",
                "",
            )),
        ),
        (
            "speech_architecture_unknown.json",
            speech_seed(speech.replace("\"tdt\"", "\"ctc\"")),
        ),
        (
            "speech_cut.json",
            as_description(&speech.as_bytes()[..speech.len() / 2]),
        ),
        ("whisper.json", speech_seed(whisper.clone())),
        (
            "whisper_with_features.json",
            speech_seed(whisper.replacen(
                "\"architecture\"",
                "\"features\": {\"mel_bins\": 128, \"fft_samples\": 512, \"window_samples\": 400, \"hop_samples\": 160, \"preemphasis_milli\": 970}, \"architecture\"",
                1,
            )),
        ),
        (
            "whisper_long_audio.json",
            speech_seed(whisper.replace("\"max_audio_ms\": 30000", "\"max_audio_ms\": 30001")),
        ),
        (
            "whisper_language_token_twice.json",
            speech_seed(whisper.replace("12,\n      13", "12,\n      12")),
        ),
        (
            "whisper_language_is_control.json",
            speech_seed(whisper.replace("12,\n      13", "12,\n      14")),
        ),
        (
            "whisper_control_in_text.json",
            speech_seed(whisper.replace("\"start_of_previous\": 15", "\"start_of_previous\": 5")),
        ),
        (
            "whisper_time_marks_past_vocabulary.json",
            speech_seed(whisper.replace("\"vocabulary\": 30", "\"vocabulary\": 19")),
        ),
        (
            "whisper_suppress_unordered.json",
            speech_seed(whisper.replace("1,\n      2,\n      16", "2,\n      1,\n      16")),
        ),
        (
            "whisper_no_heads.json",
            speech_seed(whisper.replace("\"alignment_heads\": 6", "\"alignment_heads\": 0")),
        ),
        (
            "whisper_file_twice.json",
            speech_seed(whisper.replace("tokens.bin", "encoder.onnx")),
        ),
        (
            "whisper_unknown_field.json",
            speech_seed(whisper.replace("\"mel_bins\"", "\"mel\"")),
        ),
        ("tokens.bin", as_tokens(4, &table)),
        (
            "tokens_empty.bin",
            as_tokens(0, &TokenTable::encode(&[]).expect("table")),
        ),
        ("tokens_other_count.bin", as_tokens(5, &table)),
        ("tokens_long_token.bin", as_tokens(4, &long_token)),
        ("tokens_bad_magic.bin", as_tokens(4, &other_magic)),
        ("tokens_trailing.bin", as_tokens(4, &trailing)),
        ("tokens_cut.bin", as_tokens(4, &table[..table.len() - 1])),
        ("tokens_header_only.bin", as_tokens(4, &table[..12])),
        ("rows.bin", as_rows(3, &pack)),
        (
            "rows_empty.bin",
            as_rows(5, &encode_rows(5, &[]).expect("pack")),
        ),
        ("rows_other_width.bin", as_rows(4, &pack)),
        ("rows_unordered.bin", as_rows(3, &unordered)),
        ("rows_huge_count.bin", as_rows(3, &huge_count)),
        ("rows_bad_magic.bin", as_rows(3, &bad_magic)),
        ("rows_blocks.bin", as_rows(200, &blocks)),
        ("rows_bad_digest.bin", as_rows(3, &bad_digest)),
        ("rows_bad_row.bin", as_rows(3, &bad_row)),
        ("rows_cut.bin", as_rows(3, &pack[..pack.len() - 1])),
        ("rows_header_only.bin", as_rows(3, &pack[..12])),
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
fn fuzz_corpus_model_pack_holds_invariants() {
    let (mut descriptions, mut speech, mut packs, mut tables) = (0, 0, 0, 0);
    for path in corpus_files() {
        let data = std::fs::read(&path).expect("read");
        oracle::check(&data);
        let Some((kind, rest)) = data.split_first() else {
            continue;
        };
        if *kind == 0 {
            match ModelDescription::parse(rest) {
                Ok(ModelDescription::Embedding(_)) => descriptions += 1,
                Ok(ModelDescription::Speech(_)) => speech += 1,
                Err(_) => {}
            }
        } else if *kind == oracle::TOKENS_SELECTOR {
            tables += usize::from(oracle::tokens(rest).is_ok());
        } else {
            packs += usize::from(oracle::index(rest, usize::from(*kind)).is_ok());
        }
    }
    // The whole files in the corpus exercise the success invariants.
    assert!(
        descriptions >= 1 && speech >= 2 && packs >= 2 && tables >= 2,
        "{descriptions} descriptions, {speech} speech descriptions, {packs} packs, {tables} token tables read"
    );
    // Each broken seed is refused, so the corpus holds exactly the whole
    // descriptions (a transducer's and a Whisper model's) and token tables.
    assert_eq!((descriptions, speech, tables), (1, 2, 2));
}
