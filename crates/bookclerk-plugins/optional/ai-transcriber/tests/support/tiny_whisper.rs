//! A tiny Whisper model directory for tests of the transcriber plugin.
//!
//! The graphs are `tests/fixtures/tiny-whisper-encoder.onnx`,
//! `tiny-whisper-decoder.onnx` and `tiny-whisper-decoder-with-past.onnx`
//! (see `make_fixture.py` beside them). What they give follows a few
//! rules restated here ([`logits`], [`write`]), so a test can work out the
//! text the model must write without running any of the plugin's code.

// Each test binary uses its own part of this file.
#![allow(dead_code)]
// Test support: a failed write or a missing fixture is the test failing,
// and the casts are over the fixture's own small, known numbers.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::path::{Path, PathBuf};

use bookclerk_model_pack::{
    LanguageTag, ModelKind, PackFile, PackFileName, SpeechArchitecture, SpeechManifest, TokenTable,
    WhisperSpec, MANIFEST_FILE, SPEECH_FORMAT,
};

/// The test encoder.
pub const ENCODER: &[u8] = include_bytes!("../fixtures/tiny-whisper-encoder.onnx");
/// The test decoder for the first step.
pub const DECODER: &[u8] = include_bytes!("../fixtures/tiny-whisper-decoder.onnx");
/// The test decoder for later steps.
pub const DECODER_WITH_PAST: &[u8] =
    include_bytes!("../fixtures/tiny-whisper-decoder-with-past.onnx");

/// The text of each token: eight of text, then the control tokens.
pub const TOKENS: [&[u8]; 16] = [
    b" ",
    b"a",
    b"b",
    b" a",
    &[0xC3],
    &[0xA0],
    b"ab",
    b",",
    b"<|endoftext|>",
    b"<|startoftranscript|>",
    b"<|de|>",
    b"<|en|>",
    b"<|transcribe|>",
    b"<|startofprev|>",
    b"<|notimestamps|>",
    b"<|0.00|>",
];
/// The end mark.
pub const END: usize = 8;
/// The last token of every prompt.
pub const NO_TIMESTAMPS: usize = 14;
/// Position from which the end mark wins.
pub const END_POSITION: usize = 8;
/// Milliseconds between the times of two tokens written one after the
/// other: 25 frames of attention.
pub const TOKEN_MS: u32 = 500;

/// The logits of the text tokens and the end mark after reading token
/// `read` at `position`, as `make_fixture.py` writes them.
pub fn logits(read: usize, position: usize) -> [f64; END + 1] {
    let mut logits = [0.0; END + 1];
    for (from, to, logit) in [
        (NO_TIMESTAMPS, 3, 5.0),
        (NO_TIMESTAMPS, 6, 4.0),
        (3, 4, 5.0),
        (4, 5, 5.0),
        (5, 2, 5.0),
        (2, 3, 5.0),
        (6, 2, 5.0),
    ] {
        if from == read {
            logits[to] = logit;
        }
    }
    if position >= END_POSITION {
        logits[END] += 20.0;
    }
    logits
}

/// What the model must write after a prompt.
#[derive(Debug, Clone, PartialEq)]
pub struct Expected {
    /// The text tokens.
    pub tokens: Vec<usize>,
    /// Mean share of the tokens picked, the end mark included.
    pub mean_share: f64,
}

/// The tokens the model must write after a prompt of `prompt` tokens that
/// ends with [`NO_TIMESTAMPS`].
///
/// # Arguments
///
/// * `prompt` - Tokens in the prompt.
/// * `never` - Text tokens the model may never write.
/// * `never_first` - Tokens it may not write first.
/// * `limit` - Most tokens to write.
pub fn write(prompt: usize, never: &[usize], never_first: &[usize], limit: usize) -> Expected {
    let (mut tokens, mut shares, mut steps) = (Vec::new(), 0.0, 0);
    let mut read = NO_TIMESTAMPS;
    loop {
        let logits = logits(read, prompt - 1 + tokens.len());
        let allowed = |token: &usize| {
            !never.contains(token) && (!tokens.is_empty() || !never_first.contains(token))
        };
        let mut best = None;
        for token in (0..=END).filter(allowed) {
            if best.is_none_or(|top: usize| logits[token] > logits[top]) {
                best = Some(token);
            }
        }
        let best = best.expect("a token is allowed");
        let total: f64 = (0..=END)
            .filter(allowed)
            .map(|token| (logits[token] - logits[best]).exp())
            .sum();
        shares += 1.0 / total;
        steps += 1;
        if best == END {
            break;
        }
        tokens.push(best);
        if tokens.len() >= limit {
            break;
        }
        read = best;
    }
    Expected {
        tokens,
        mean_share: shares / f64::from(steps),
    }
}

/// The text of tokens, as the plugin lists it: words joined by one space,
/// bytes that are no character replaced.
pub fn text(tokens: &[usize]) -> String {
    let bytes: Vec<u8> = tokens
        .iter()
        .flat_map(|token| TOKENS[*token])
        .copied()
        .collect();
    String::from_utf8_lossy(&bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A pack file name.
fn name(text: &str) -> PackFileName {
    PackFileName::try_from(text.to_owned()).unwrap()
}

/// The token table of the tiny model.
pub fn tokens_file() -> Vec<u8> {
    TokenTable::encode(&TOKENS).unwrap()
}

/// The Whisper part of the tiny model's description.
pub fn spec(word_times: bool) -> WhisperSpec {
    WhisperSpec {
        encoder: PackFile::describe(name("encoder.onnx"), ENCODER),
        decoder: PackFile::describe(name("decoder.onnx"), DECODER),
        decoder_with_past: PackFile::describe(name("decoder-with-past.onnx"), DECODER_WITH_PAST),
        tokens: PackFile::describe(name("tokens.bin"), &tokens_file()),
        mel_bins: 2,
        width: 2,
        layers: 1,
        vocabulary: 16,
        max_tokens: 64,
        alignment_heads: if word_times { 2 } else { 0 },
        end_of_text: 8,
        start_of_transcript: 9,
        transcribe: 12,
        start_of_previous: 13,
        no_timestamps: 14,
        first_timestamp: 15,
        language_tokens: vec![10, 11],
        suppress: vec![7],
        begin_suppress: vec![0, 8],
    }
}

/// The description of the tiny model.
pub fn manifest(model_id: &str, word_times: bool) -> SpeechManifest {
    SpeechManifest {
        format: SPEECH_FORMAT,
        kind: ModelKind::Speech,
        model_id: model_id.to_owned(),
        languages: ["de", "en"]
            .into_iter()
            .map(|tag| LanguageTag::try_from(tag.to_owned()).unwrap())
            .collect(),
        max_audio_ms: 30_000,
        word_times,
        features: None,
        architecture: SpeechArchitecture::Whisper(spec(word_times)),
        vocabulary: Vec::new(),
    }
}

/// Writes a model directory for `manifest` under `models_dir` and gives
/// its path.
pub fn write_manifest(models_dir: &Path, manifest: &SpeechManifest) -> PathBuf {
    let dir = models_dir.join(&manifest.model_id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(MANIFEST_FILE), manifest.to_json().unwrap()).unwrap();
    std::fs::write(dir.join("encoder.onnx"), ENCODER).unwrap();
    std::fs::write(dir.join("decoder.onnx"), DECODER).unwrap();
    std::fs::write(dir.join("decoder-with-past.onnx"), DECODER_WITH_PAST).unwrap();
    std::fs::write(dir.join("tokens.bin"), tokens_file()).unwrap();
    dir
}

/// Writes the tiny model's directory under `models_dir`.
pub fn write_model(models_dir: &Path, model_id: &str, word_times: bool) -> PathBuf {
    write_manifest(models_dir, &manifest(model_id, word_times))
}

/// Test audio: a tone of `hertz` that is loud for 0.4 seconds and a tenth
/// as loud for 0.1, over and over. A tone under about 1 kHz fills the
/// lower of the model's two mel bands, which the model hears as its first
/// language; a higher one the upper band and the second language.
pub fn audio(milliseconds: usize, hertz: f64) -> Vec<i16> {
    (0..milliseconds * 16)
        .map(|index| {
            let loud = if index / 16 % 500 < 400 {
                8_000.0
            } else {
                800.0
            };
            let t = index as f64 / 16_000.0;
            ((std::f64::consts::TAU * hertz * t).sin() * loud) as i16
        })
        .collect()
}
