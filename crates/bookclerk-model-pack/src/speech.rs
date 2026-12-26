//! `model.json` of a speech model: what its directory holds and how audio
//! becomes text with it.
//!
//! A speech model directory holds the description and the graphs it
//! lists. The vocabulary is part of the description, so a directory has
//! no file that needs a parser of its own. See
//! `docs/internals/speech-model-packs.md`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::manifest::{is_model_id, is_name, LanguageTag, PackFile, MAX_MANIFEST_BYTES};
use crate::PackError;

/// Layout version of a speech model description (`format` in `model.json`).
pub const SPEECH_FORMAT: u32 = 1;

/// Most languages one speech model lists.
pub const MAX_SPEECH_LANGUAGES: usize = 128;

/// Longest audio one run may take, in milliseconds: the plugin ABI's own
/// cap for the speech-to-text task.
pub const MAX_SPEECH_AUDIO_MS: u32 = 60_000;

/// Most pieces a vocabulary lists.
pub const MAX_VOCABULARY_PIECES: usize = 16_384;

/// Most bytes of one vocabulary piece.
pub const MAX_PIECE_BYTES: usize = 64;

/// Most mel bands a feature description asks for.
pub const MAX_MEL_BINS: u32 = 256;

/// Largest FFT size a feature description asks for, in samples.
pub const MAX_FFT_SAMPLES: u32 = 4096;

/// Most durations a duration head predicts.
pub const MAX_DURATIONS: usize = 16;

/// Longest jump one duration stands for, in encoder frames.
pub const MAX_DURATION_FRAMES: u32 = 64;

/// Most tokens the decoder may give for one encoder frame.
pub const MAX_SYMBOLS_PER_FRAME: u32 = 32;

/// Most audio frames one encoder frame stands for.
pub const MAX_ENCODER_STRIDE: u32 = 64;

/// Largest width of an encoder frame or of a decoder state.
pub const MAX_WIDTH: u32 = 8192;

/// Most layers of decoder state.
pub const MAX_STATE_LAYERS: u32 = 8;

/// Shorthand for a refused field.
fn field(field: &'static str, reason: &'static str) -> PackError {
    PackError::ManifestField { field, reason }
}

/// What a `model.json` with a `kind` describes. A description without the
/// field is an embedding model's ([`crate::PackManifest`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    /// A speech-to-text model ([`SpeechManifest`]).
    Speech,
}

/// How audio samples become the encoder's input: log-mel features as NeMo
/// computes them, normalised per band over the audio passed.
///
/// The sample rate is not listed: the speech-to-text task fixes it at
/// 16 kHz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureSpec {
    /// Mel bands per frame, 1 to [`MAX_MEL_BINS`].
    pub mel_bins: u32,
    /// FFT size in samples: a power of two up to [`MAX_FFT_SAMPLES`].
    pub fft_samples: u32,
    /// Samples the Hann window covers, at most `fft_samples`.
    pub window_samples: u32,
    /// Samples between the starts of two frames, 1 to `window_samples`.
    pub hop_samples: u32,
    /// Pre-emphasis coefficient in thousandths (970 is 0.97), below 1000.
    pub preemphasis_milli: u32,
}

/// The encoder graph of a transducer model and the names it uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TdtEncoderSpec {
    /// The graph file.
    pub model: PackFile,
    /// Input that takes the features: 32-bit floats `[1, mel_bins, frames]`.
    pub features_input: String,
    /// Input that takes the number of frames: one 64-bit integer.
    pub length_input: String,
    /// Output read: 32-bit floats `[1, width, encoder frames]`.
    pub output: String,
    /// Numbers per encoder frame.
    pub width: u32,
    /// Feature frames one encoder frame stands for (8 for Parakeet).
    pub stride: u32,
}

/// The decoder and joint graph of a transducer with a duration head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TdtDecoderSpec {
    /// The graph file.
    pub model: PackFile,
    /// Input that takes one encoder frame: 32-bit floats `[1, width, 1]`.
    pub frame_input: String,
    /// Input that takes the last token given: 32-bit integers `[1, 1]`.
    pub token_input: String,
    /// Input that takes the number of tokens passed: one 32-bit integer, 1.
    pub token_length_input: String,
    /// The two inputs that take the decoder's state, each 32-bit floats
    /// `[state_layers, 1, state_width]`.
    pub state_inputs: [String; 2],
    /// Output read: the logit of every vocabulary piece, then of the
    /// blank, then of each duration.
    pub output: String,
    /// The two outputs that give the next state, in the order of
    /// `state_inputs`.
    pub state_outputs: [String; 2],
    /// Layers of decoder state.
    pub state_layers: u32,
    /// Numbers per layer of decoder state.
    pub state_width: u32,
    /// Encoder frames each duration logit stands for, in the order of the
    /// logits (`[0, 1, 2, 3, 4]` for Parakeet).
    pub durations: Vec<u32>,
    /// Most tokens given for one encoder frame before decoding moves on.
    pub max_symbols_per_frame: u32,
}

/// How a speech model is built, with its graphs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum SpeechArchitecture {
    /// A token-and-duration transducer (NVIDIA Parakeet TDT): an encoder
    /// run once per audio and a decoder run once per token.
    Tdt {
        /// The encoder.
        encoder: TdtEncoderSpec,
        /// The decoder and joint.
        decoder: TdtDecoderSpec,
    },
}

/// The one field read before the rest, to tell an unknown layout version
/// from a malformed description.
#[derive(Deserialize)]
struct FormatProbe {
    /// `format` of the description.
    format: u32,
}

/// `model.json` of one speech model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechManifest {
    /// Layout version; [`SPEECH_FORMAT`].
    pub format: u32,
    /// What the description is of; [`ModelKind::Speech`].
    pub kind: ModelKind,
    /// Model id within the plugin (`parakeet-tdt-v3`).
    pub model_id: String,
    /// Languages the model transcribes, ascending and each once.
    pub languages: Vec<LanguageTag>,
    /// Longest audio one run takes, in milliseconds.
    pub max_audio_ms: u32,
    /// Whether the model gives a time for every word.
    pub word_times: bool,
    /// How samples become the encoder's input.
    pub features: FeatureSpec,
    /// The graphs and how they are run.
    pub architecture: SpeechArchitecture,
    /// The vocabulary: piece `n` is the text of token `n`. A piece that
    /// starts with `▁` (U+2581) starts a word. The blank is the token
    /// after the last piece.
    pub vocabulary: Vec<String>,
}

impl SpeechManifest {
    /// Reads and checks a speech model's `model.json`.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The file's content.
    ///
    /// # Errors
    ///
    /// [`PackError::ManifestTooLarge`], [`PackError::ManifestSyntax`],
    /// [`PackError::UnsupportedFormat`] or the first
    /// [`PackError::ManifestField`] rule broken.
    pub fn parse(bytes: &[u8]) -> Result<Self, PackError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(PackError::ManifestTooLarge);
        }
        let probe: FormatProbe = serde_json::from_slice(bytes)
            .map_err(|err| PackError::ManifestSyntax(err.to_string()))?;
        if probe.format != SPEECH_FORMAT {
            return Err(PackError::UnsupportedFormat(probe.format));
        }
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|err| PackError::ManifestSyntax(err.to_string()))?;
        manifest.check()?;
        Ok(manifest)
    }

    /// Writes the description as JSON that [`SpeechManifest::parse`] reads.
    ///
    /// # Errors
    ///
    /// The first rule the description breaks, as [`SpeechManifest::parse`]
    /// would report it.
    pub fn to_json(&self) -> Result<Vec<u8>, PackError> {
        self.check()?;
        let mut bytes = serde_json::to_vec_pretty(self)
            .map_err(|err| PackError::ManifestSyntax(err.to_string()))?;
        bytes.push(b'\n');
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(PackError::ManifestTooLarge);
        }
        Ok(bytes)
    }

    /// Every file the description lists, each name once for a checked
    /// description.
    pub fn files(&self) -> impl Iterator<Item = &PackFile> {
        match &self.architecture {
            SpeechArchitecture::Tdt { encoder, decoder } => {
                [&encoder.model, &decoder.model].into_iter()
            }
        }
    }

    /// The token id of the blank: one past the last vocabulary piece.
    #[must_use]
    pub fn blank_token(&self) -> usize {
        self.vocabulary.len()
    }

    /// Checks every rule a description must keep.
    fn check(&self) -> Result<(), PackError> {
        if self.format != SPEECH_FORMAT {
            return Err(PackError::UnsupportedFormat(self.format));
        }
        if !is_model_id(&self.model_id) {
            return Err(field("model_id", "not a model id"));
        }
        if self.languages.is_empty() || self.languages.len() > MAX_SPEECH_LANGUAGES {
            return Err(field("languages", "needs 1 to 128 languages"));
        }
        if !self.languages.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(field("languages", "not ascending or listed twice"));
        }
        if !(1..=MAX_SPEECH_AUDIO_MS).contains(&self.max_audio_ms) {
            return Err(field("max_audio_ms", "out of range"));
        }
        self.check_features()?;
        self.check_vocabulary()?;
        match &self.architecture {
            SpeechArchitecture::Tdt { encoder, decoder } => {
                Self::check_tdt(encoder, decoder)?;
            }
        }
        let mut files = BTreeSet::new();
        for file in self.files() {
            if !files.insert(file.file.as_str()) {
                return Err(field("file", "listed twice"));
            }
        }
        Ok(())
    }

    /// Checks the feature description.
    fn check_features(&self) -> Result<(), PackError> {
        let features = &self.features;
        if !(1..=MAX_MEL_BINS).contains(&features.mel_bins) {
            return Err(field("features.mel_bins", "out of range"));
        }
        if !features.fft_samples.is_power_of_two()
            || !(2..=MAX_FFT_SAMPLES).contains(&features.fft_samples)
        {
            return Err(field("features.fft_samples", "not a power of two in range"));
        }
        if !(1..=features.fft_samples).contains(&features.window_samples) {
            return Err(field("features.window_samples", "out of range"));
        }
        if !(1..=features.window_samples).contains(&features.hop_samples) {
            return Err(field("features.hop_samples", "out of range"));
        }
        if features.preemphasis_milli >= 1000 {
            return Err(field("features.preemphasis_milli", "out of range"));
        }
        Ok(())
    }

    /// Checks the vocabulary's pieces.
    fn check_vocabulary(&self) -> Result<(), PackError> {
        if !(1..=MAX_VOCABULARY_PIECES).contains(&self.vocabulary.len()) {
            return Err(field("vocabulary", "needs 1 to 16384 pieces"));
        }
        let piece_ok = |piece: &String| {
            (1..=MAX_PIECE_BYTES).contains(&piece.len()) && !piece.chars().any(char::is_control)
        };
        if !self.vocabulary.iter().all(piece_ok) {
            return Err(field(
                "vocabulary",
                "a piece is empty, too long or has a control character",
            ));
        }
        Ok(())
    }

    /// Checks a transducer's graphs.
    fn check_tdt(encoder: &TdtEncoderSpec, decoder: &TdtDecoderSpec) -> Result<(), PackError> {
        let encoder_inputs = [&encoder.features_input, &encoder.length_input];
        if !distinct_names(encoder_inputs) || !is_name(&encoder.output) {
            return Err(field(
                "architecture.encoder",
                "a name is empty, too long or used twice",
            ));
        }
        if !(1..=MAX_WIDTH).contains(&encoder.width) {
            return Err(field("architecture.encoder.width", "out of range"));
        }
        if !(1..=MAX_ENCODER_STRIDE).contains(&encoder.stride) {
            return Err(field("architecture.encoder.stride", "out of range"));
        }
        let decoder_inputs = [
            &decoder.frame_input,
            &decoder.token_input,
            &decoder.token_length_input,
            &decoder.state_inputs[0],
            &decoder.state_inputs[1],
        ];
        let decoder_outputs = [
            &decoder.output,
            &decoder.state_outputs[0],
            &decoder.state_outputs[1],
        ];
        if !distinct_names(decoder_inputs) || !distinct_names(decoder_outputs) {
            return Err(field(
                "architecture.decoder",
                "a name is empty, too long or used twice",
            ));
        }
        if !(1..=MAX_STATE_LAYERS).contains(&decoder.state_layers)
            || !(1..=MAX_WIDTH).contains(&decoder.state_width)
        {
            return Err(field("architecture.decoder state", "out of range"));
        }
        if !(1..=MAX_DURATIONS).contains(&decoder.durations.len())
            || decoder
                .durations
                .iter()
                .any(|frames| *frames > MAX_DURATION_FRAMES)
        {
            return Err(field("architecture.decoder.durations", "out of range"));
        }
        if !(1..=MAX_SYMBOLS_PER_FRAME).contains(&decoder.max_symbols_per_frame) {
            return Err(field(
                "architecture.decoder.max_symbols_per_frame",
                "out of range",
            ));
        }
        Ok(())
    }
}

/// Whether every name can name a graph input or output and none is used
/// twice.
fn distinct_names<const N: usize>(names: [&String; N]) -> bool {
    let mut seen = BTreeSet::new();
    names
        .into_iter()
        .all(|name| is_name(name) && seen.insert(name.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::PackFileName;

    /// A file entry named `name`.
    fn file(name: &str) -> PackFile {
        PackFile::describe(
            PackFileName::try_from(name.to_owned()).expect("name"),
            name.as_bytes(),
        )
    }

    /// A description shaped like Parakeet TDT's, with a short vocabulary.
    fn manifest() -> SpeechManifest {
        SpeechManifest {
            format: SPEECH_FORMAT,
            kind: ModelKind::Speech,
            model_id: "parakeet-tdt-v3".into(),
            languages: ["de", "en"]
                .into_iter()
                .map(|tag| LanguageTag::try_from(tag.to_owned()).expect("tag"))
                .collect(),
            max_audio_ms: 60_000,
            word_times: true,
            features: FeatureSpec {
                mel_bins: 128,
                fft_samples: 512,
                window_samples: 400,
                hop_samples: 160,
                preemphasis_milli: 970,
            },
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
            vocabulary: vec!["<unk>".into(), "\u{2581}the".into(), ".".into()],
        }
    }

    /// The field a changed description is refused for.
    fn refused(change: impl FnOnce(&mut SpeechManifest)) -> &'static str {
        let mut changed = manifest();
        change(&mut changed);
        match changed.to_json() {
            Err(PackError::ManifestField { field, .. }) => field,
            other => panic!("expected a refused field, got {other:?}"),
        }
    }

    /// The encoder and decoder of a description, to change.
    fn graphs(manifest: &mut SpeechManifest) -> (&mut TdtEncoderSpec, &mut TdtDecoderSpec) {
        let SpeechArchitecture::Tdt { encoder, decoder } = &mut manifest.architecture;
        (encoder, decoder)
    }

    #[test]
    fn a_description_round_trips_and_lists_its_files() {
        let manifest = manifest();
        let json = manifest.to_json().expect("writes");
        assert_eq!(SpeechManifest::parse(&json).expect("reads"), manifest);
        let files: Vec<&str> = manifest.files().map(|file| file.file.as_str()).collect();
        assert_eq!(files, ["encoder.onnx", "decoder.onnx"]);
        assert_eq!(manifest.blank_token(), 3);
        let text = String::from_utf8(json).expect("utf-8");
        assert!(text.contains("\"kind\": \"speech\""));
        assert!(text.contains("\"type\": \"tdt\""));
    }

    #[test]
    fn syntax_size_and_version_are_refused_first() {
        let json = String::from_utf8(manifest().to_json().expect("writes")).expect("utf-8");
        assert!(matches!(
            SpeechManifest::parse(b"[]"),
            Err(PackError::ManifestSyntax(_))
        ));
        assert!(matches!(
            SpeechManifest::parse(json.replacen('{', "{\"extra\": 1,", 1).as_bytes()),
            Err(PackError::ManifestSyntax(_))
        ));
        assert_eq!(
            SpeechManifest::parse(json.replace("\"format\": 1", "\"format\": 7").as_bytes()),
            Err(PackError::UnsupportedFormat(7))
        );
        assert_eq!(
            SpeechManifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]),
            Err(PackError::ManifestTooLarge)
        );
        let mut other_format = manifest();
        other_format.format = 2;
        assert_eq!(other_format.to_json(), Err(PackError::UnsupportedFormat(2)));
        let mut huge = manifest();
        huge.vocabulary = vec!["x".repeat(MAX_PIECE_BYTES); MAX_VOCABULARY_PIECES];
        assert_eq!(huge.to_json(), Err(PackError::ManifestTooLarge));
    }

    #[test]
    fn every_rule_names_its_field() {
        assert_eq!(refused(|m| m.model_id = "Parakeet".into()), "model_id");
        assert_eq!(refused(|m| m.languages.clear()), "languages");
        assert_eq!(refused(|m| m.languages.reverse()), "languages");
        assert_eq!(
            refused(|m| m.languages.push(m.languages[1].clone())),
            "languages"
        );
        assert_eq!(refused(|m| m.max_audio_ms = 0), "max_audio_ms");
        assert_eq!(refused(|m| m.max_audio_ms = 60_001), "max_audio_ms");
        assert_eq!(refused(|m| m.features.mel_bins = 0), "features.mel_bins");
        assert_eq!(refused(|m| m.features.mel_bins = 257), "features.mel_bins");
        assert_eq!(
            refused(|m| m.features.fft_samples = 500),
            "features.fft_samples"
        );
        assert_eq!(
            refused(|m| m.features.fft_samples = 8192),
            "features.fft_samples"
        );
        assert_eq!(
            refused(|m| m.features.fft_samples = 1),
            "features.fft_samples"
        );
        assert_eq!(
            refused(|m| m.features.window_samples = 513),
            "features.window_samples"
        );
        assert_eq!(
            refused(|m| m.features.window_samples = 0),
            "features.window_samples"
        );
        assert_eq!(
            refused(|m| m.features.hop_samples = 401),
            "features.hop_samples"
        );
        assert_eq!(
            refused(|m| m.features.hop_samples = 0),
            "features.hop_samples"
        );
        assert_eq!(
            refused(|m| m.features.preemphasis_milli = 1000),
            "features.preemphasis_milli"
        );
        assert_eq!(refused(|m| m.vocabulary.clear()), "vocabulary");
        assert_eq!(refused(|m| m.vocabulary.push(String::new())), "vocabulary");
        assert_eq!(refused(|m| m.vocabulary.push("a\tb".into())), "vocabulary");
        assert_eq!(
            refused(|m| m.vocabulary.push("x".repeat(MAX_PIECE_BYTES + 1))),
            "vocabulary"
        );
        assert_eq!(
            refused(|m| m.vocabulary = vec![".".into(); MAX_VOCABULARY_PIECES + 1]),
            "vocabulary"
        );
    }

    #[test]
    fn graph_rules_name_their_field() {
        assert_eq!(
            refused(|m| graphs(m).0.length_input = "audio_signal".into()),
            "architecture.encoder"
        );
        assert_eq!(
            refused(|m| graphs(m).0.output = String::new()),
            "architecture.encoder"
        );
        assert_eq!(
            refused(|m| graphs(m).0.width = 0),
            "architecture.encoder.width"
        );
        assert_eq!(
            refused(|m| graphs(m).0.stride = 65),
            "architecture.encoder.stride"
        );
        assert_eq!(
            refused(|m| graphs(m).1.state_inputs[1] = "input_states_1".into()),
            "architecture.decoder"
        );
        assert_eq!(
            refused(|m| graphs(m).1.state_outputs[0] = "outputs".into()),
            "architecture.decoder"
        );
        assert_eq!(
            refused(|m| graphs(m).1.token_input = "a\0b".into()),
            "architecture.decoder"
        );
        assert_eq!(
            refused(|m| graphs(m).1.state_layers = 9),
            "architecture.decoder state"
        );
        assert_eq!(
            refused(|m| graphs(m).1.state_width = 0),
            "architecture.decoder state"
        );
        assert_eq!(
            refused(|m| graphs(m).1.durations.clear()),
            "architecture.decoder.durations"
        );
        assert_eq!(
            refused(|m| graphs(m).1.durations = vec![0; MAX_DURATIONS + 1]),
            "architecture.decoder.durations"
        );
        assert_eq!(
            refused(|m| graphs(m).1.durations.push(65)),
            "architecture.decoder.durations"
        );
        assert_eq!(
            refused(|m| graphs(m).1.max_symbols_per_frame = 0),
            "architecture.decoder.max_symbols_per_frame"
        );
        assert_eq!(
            refused(|m| graphs(m).1.model = file("encoder.onnx")),
            "file"
        );
        // The same name may be an input of one graph and an output of the
        // other, as the published export has it.
        let mut shared = manifest();
        graphs(&mut shared).0.output = "encoder_outputs".into();
        assert!(shared.to_json().is_ok());
    }
}
