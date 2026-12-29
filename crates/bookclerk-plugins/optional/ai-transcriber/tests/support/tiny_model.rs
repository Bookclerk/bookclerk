//! A tiny speech model directory for tests of the transcriber plugin.
//!
//! Shared by this crate's tests and by the staged-plugin suite in
//! `bookclerk-plugin-e2e`, which includes this file by path. The graphs
//! are `tests/fixtures/tiny-encoder.onnx` and `tiny-decoder.onnx` (see
//! `make_fixture.py` beside them). Their weights are a formula
//! ([`weight`]), so a test can work out the frames the encoder must give
//! ([`encode`]) and the tokens the decoder must give for them ([`decode`])
//! without running any of the plugin's code.

// Each test binary uses its own part of this file.
#![allow(dead_code)]
// Test support: a failed write or a missing fixture is the test failing,
// and the casts are over the fixture's own small, known numbers.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::path::{Path, PathBuf};

use bookclerk_model_pack::{
    FeatureSpec, LanguageTag, ModelKind, PackFile, PackFileName, SpeechArchitecture,
    SpeechManifest, TdtDecoderSpec, TdtEncoderSpec, MANIFEST_FILE, SPEECH_FORMAT,
};

/// The test encoder.
pub const ENCODER: &[u8] = include_bytes!("../fixtures/tiny-encoder.onnx");
/// The test decoder and joint.
pub const DECODER: &[u8] = include_bytes!("../fixtures/tiny-decoder.onnx");

/// Mel bands the encoder takes.
pub const MEL_BINS: usize = 4;
/// Numbers per encoder frame.
pub const WIDTH: usize = 3;
/// Feature frames per encoder frame.
pub const STRIDE: usize = 2;
/// Pieces in the vocabulary; the blank is token 5.
pub const PIECES: usize = 5;
/// Encoder frames each duration logit stands for.
pub const DURATIONS: [usize; 3] = [0, 1, 2];
/// Numbers of decoder state per tensor.
pub const STATE: usize = 2;
/// Most tokens for one frame.
pub const MAX_SYMBOLS: usize = 3;
/// The vocabulary.
pub const VOCABULARY: [&str; PIECES] = ["▁he", "llo", "▁wor", "ld", "."];
/// Milliseconds per encoder frame: 2 feature frames of 160 samples at 16 kHz.
pub const MS_PER_FRAME: u32 = 20;

/// Weight `[row, column]` of table number `table`, as `make_fixture.py`
/// writes it.
pub fn weight(table: usize, row: usize, column: usize) -> f64 {
    (((table * 5 + row * 7 + column * 3) % 21) as f64 - 10.0) / 8.0
}

/// The frames the encoder must give for features laid out
/// `[MEL_BINS, frames]`: every second feature frame, projected.
pub fn encode(features: &[f32], frames: usize) -> Vec<[f64; WIDTH]> {
    (0..frames)
        .step_by(STRIDE)
        .map(|frame| {
            let mut out = [0f64; WIDTH];
            for (row, slot) in out.iter_mut().enumerate() {
                *slot = (0..MEL_BINS)
                    .map(|bin| weight(0, row, bin) * f64::from(features[bin * frames + frame]))
                    .sum();
            }
            out
        })
        .collect()
}

/// One token the decoder must give.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Expected {
    /// Vocabulary piece.
    pub piece: usize,
    /// Encoder frame it is given at.
    pub frame: usize,
    /// Frames the duration head says it lasts.
    pub frames: usize,
    /// Its softmax share among the pieces and the blank.
    pub probability: f64,
}

/// What a reference decode did, to show a test covered every branch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Walk {
    /// Steps that gave the blank.
    pub blanks: usize,
    /// Steps whose duration moved on by more than one frame.
    pub long_jumps: usize,
    /// Tokens given with a duration of zero.
    pub stayed: usize,
    /// Frames left because [`MAX_SYMBOLS`] tokens were given for them.
    pub capped: usize,
}

/// Index of the largest number, the first of equals.
fn argmax(values: &[f64]) -> usize {
    let mut best = 0;
    for (index, value) in values.iter().enumerate() {
        if *value > values[best] {
            best = index;
        }
    }
    best
}

/// The tokens the decoder must give for the encoder's frames, by the
/// greedy rule of a token-and-duration transducer.
pub fn decode(frames: &[[f64; WIDTH]]) -> (Vec<Expected>, Walk) {
    let logits = PIECES + 1 + DURATIONS.len();
    let mut first = [0f64; STATE];
    let mut second = [0f64; STATE];
    let mut last = PIECES;
    let mut tokens = Vec::new();
    let mut walk = Walk::default();
    let mut frame = 0;
    let mut given_here = 0;
    while frame < frames.len() {
        let scores: Vec<f64> = (0..logits)
            .map(|column| {
                let from_frame: f64 = (0..WIDTH)
                    .map(|row| frames[frame][row] * weight(1, row, column))
                    .sum();
                let from_first: f64 = (0..STATE).map(|s| first[s] * weight(3, s, column)).sum();
                let from_second: f64 = (0..STATE).map(|s| second[s] * weight(4, s, column)).sum();
                from_frame + weight(2, last, column) + from_first + from_second
            })
            .collect();
        let (pieces, durations) = scores.split_at(PIECES + 1);
        let piece = argmax(pieces);
        let jump = DURATIONS[argmax(durations)];
        if piece == PIECES {
            walk.blanks += 1;
        } else {
            let top = pieces.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let total: f64 = pieces.iter().map(|score| (score - top).exp()).sum();
            tokens.push(Expected {
                piece,
                frame,
                frames: jump,
                probability: (pieces[piece] - top).exp() / total,
            });
            for (s, slot) in first.iter_mut().enumerate() {
                *slot = *slot * 0.5 + weight(5, last, s);
            }
            for slot in &mut second {
                *slot += 0.25;
            }
            last = piece;
            given_here += 1;
            if jump == 0 {
                walk.stayed += 1;
            }
        }
        if jump > 0 {
            if jump > 1 {
                walk.long_jumps += 1;
            }
            frame += jump;
            given_here = 0;
        } else if piece == PIECES || given_here >= MAX_SYMBOLS {
            if piece != PIECES {
                walk.capped += 1;
            }
            frame += 1;
            given_here = 0;
        }
    }
    (tokens, walk)
}

/// The text of tokens: their pieces joined, a `▁` read as a space.
pub fn text(tokens: &[Expected]) -> String {
    let joined: String = tokens.iter().map(|token| VOCABULARY[token.piece]).collect();
    joined.replace('▁', " ").trim().to_owned()
}

/// A pack file name.
fn name(text: &str) -> PackFileName {
    PackFileName::try_from(text.to_owned()).unwrap()
}

/// The feature settings of the tiny model: 4 bands from a 256-sample FFT.
pub fn features() -> FeatureSpec {
    FeatureSpec {
        mel_bins: MEL_BINS as u32,
        fft_samples: 256,
        window_samples: 200,
        hop_samples: 160,
        preemphasis_milli: 970,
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
        features: Some(features()),
        architecture: SpeechArchitecture::Tdt {
            encoder: TdtEncoderSpec {
                model: PackFile::describe(name("encoder.onnx"), ENCODER),
                features_input: "audio_signal".into(),
                length_input: "length".into(),
                output: "outputs".into(),
                width: WIDTH as u32,
                stride: STRIDE as u32,
            },
            decoder: TdtDecoderSpec {
                model: PackFile::describe(name("decoder.onnx"), DECODER),
                frame_input: "encoder_outputs".into(),
                token_input: "targets".into(),
                token_length_input: "target_length".into(),
                state_inputs: ["input_states_1".into(), "input_states_2".into()],
                output: "outputs".into(),
                state_outputs: ["output_states_1".into(), "output_states_2".into()],
                state_layers: 1,
                state_width: STATE as u32,
                durations: DURATIONS.iter().map(|frames| *frames as u32).collect(),
                max_symbols_per_frame: MAX_SYMBOLS as u32,
            },
        },
        vocabulary: VOCABULARY.iter().map(|piece| (*piece).to_owned()).collect(),
    }
}

/// Writes a model directory under `models_dir` and gives its path.
pub fn write_model(models_dir: &Path, model_id: &str, word_times: bool) -> PathBuf {
    let dir = models_dir.join(model_id);
    std::fs::create_dir_all(&dir).unwrap();
    let description = manifest(model_id, word_times).to_json().unwrap();
    std::fs::write(dir.join(MANIFEST_FILE), description).unwrap();
    std::fs::write(dir.join("encoder.onnx"), ENCODER).unwrap();
    std::fs::write(dir.join("decoder.onnx"), DECODER).unwrap();
    dir
}

/// Test audio: `seconds` of two tones whose loudness and pitch change four
/// times a second, so the features differ from frame to frame.
pub fn audio(seconds: usize, seed: usize) -> Vec<i16> {
    (0..seconds * 16_000)
        .map(|index| {
            let step = index / 4_000 + seed;
            let low = 180.0 + (step * 97 % 400) as f64;
            let high = 1_500.0 + (step * 331 % 3_000) as f64;
            let loud = 2_000.0 + (step * 53 % 9) as f64 * 1_500.0;
            let t = index as f64 / 16_000.0;
            let wave = (std::f64::consts::TAU * low * t).sin()
                + 0.6 * (std::f64::consts::TAU * high * t).sin();
            (wave * loud * 0.5) as i16
        })
        .collect()
}
