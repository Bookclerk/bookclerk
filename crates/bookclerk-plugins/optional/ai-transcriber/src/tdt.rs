//! Running a token-and-duration transducer (NVIDIA Parakeet TDT) with
//! [`rten`], an ONNX runtime written in Rust.
//!
//! The encoder runs once over the features of a piece of audio and gives
//! one frame of numbers per `stride` feature frames. The decoder then
//! walks those frames greedily: for the frame it is at and the last token
//! it gave, the joint network scores every vocabulary piece, the blank and
//! every duration. A piece is given and remembered; the duration says how
//! many frames to move on. A blank, or `max_symbols_per_frame` pieces for
//! one frame, moves on by at least one frame, so decoding always ends.

use std::sync::Arc;

use bookclerk_model_pack::{TdtDecoderSpec, TdtEncoderSpec};
use rten::{Model, ModelOptions, NodeId, RunOptions, ThreadPool, ValueOrView};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

use crate::features::Features;
use crate::words::Token;

/// Why a model's graphs could not be loaded or not run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    /// A graph file is not a graph the runtime accepts.
    #[error("the {graph} graph could not be loaded: {reason}")]
    Graph {
        /// `encoder` or `decoder`.
        graph: &'static str,
        /// The runtime's reason.
        reason: String,
    },
    /// A graph lacks an input or output the model description names.
    #[error("the {graph} graph has no {kind} named `{name}`")]
    MissingName {
        /// `encoder` or `decoder`.
        graph: &'static str,
        /// `input` or `output`.
        kind: &'static str,
        /// The name the description gives.
        name: String,
    },
    /// The runtime failed while running a graph.
    #[error("the {graph} run failed: {reason}")]
    Run {
        /// `encoder` or `decoder`.
        graph: &'static str,
        /// The runtime's reason.
        reason: String,
    },
    /// An output is not the shape the model description promises.
    #[error("the {graph} gave {found} numbers where {expected} were expected")]
    OutputShape {
        /// `encoder` or `decoder`.
        graph: &'static str,
        /// Numbers the description promises.
        expected: usize,
        /// Numbers the graph gave.
        found: usize,
    },
    /// The audio is longer than the runtime's tensors can index.
    #[error("the audio is too long for one run")]
    TooLong,
}

/// A count from a model description as an index.
fn size(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The frames an encoder gave for one piece of audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Encoded {
    /// Numbers per frame.
    width: usize,
    /// Frames.
    frames: usize,
    /// The numbers as the encoder lays them out: `[width, frames]`.
    values: Vec<f32>,
}

impl Encoded {
    /// Frames the encoder gave.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The numbers of one frame.
    fn frame(&self, frame: usize) -> Vec<f32> {
        if frame >= self.frames {
            return Vec::new();
        }
        (0..self.width)
            .filter_map(|row| self.values.get(row * self.frames + frame).copied())
            .collect()
    }
}

/// Index of the largest number; the first of equals, `None` for none.
fn argmax(values: &[f32]) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (index, value) in values.iter().enumerate() {
        if best.is_none_or(|(_, top)| *value > top) {
            best = Some((index, *value));
        }
    }
    best.map(|(index, _)| index)
}

/// The share of `values[picked]` after a softmax over `values`, 0 to 1.
fn probability(values: &[f32], picked: usize) -> f32 {
    let top = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let total: f64 = values
        .iter()
        .map(|value| f64::from(*value - top).exp())
        .sum();
    let own = values
        .get(picked)
        .map_or(0.0, |value| f64::from(*value - top).exp());
    if total.is_finite() && total > 0.0 {
        // A share of a positive total is within 0..=1.
        #[allow(clippy::cast_possible_truncation)]
        let share = (own / total) as f32;
        share
    } else {
        0.0
    }
}

/// The encoder and the decoder of one model, ready to run.
pub struct Transducer {
    /// The encoder graph.
    encoder: Model,
    /// The decoder and joint graph.
    decoder: Model,
    /// The threads a run uses.
    threads: Arc<ThreadPool>,
    /// Encoder input: the features.
    features_input: NodeId,
    /// Encoder input: the number of feature frames.
    length_input: NodeId,
    /// Encoder output: the frames.
    encoder_output: NodeId,
    /// Numbers per encoder frame.
    width: usize,
    /// Decoder input: one encoder frame.
    frame_input: NodeId,
    /// Decoder input: the last token given.
    token_input: NodeId,
    /// Decoder input: the number of tokens passed.
    token_length_input: NodeId,
    /// Decoder inputs: the state.
    state_inputs: [NodeId; 2],
    /// Decoder output: the logits.
    decoder_output: NodeId,
    /// Decoder outputs: the next state.
    state_outputs: [NodeId; 2],
    /// Shape of each state tensor: `[layers, 1, width]`.
    state_shape: [usize; 3],
    /// Encoder frames each duration logit stands for.
    durations: Vec<usize>,
    /// Most tokens given for one frame.
    max_symbols: usize,
    /// Pieces in the vocabulary; the blank is the token after them.
    pieces: usize,
}

impl std::fmt::Debug for Transducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transducer")
            .field("width", &self.width)
            .field("pieces", &self.pieces)
            .finish_non_exhaustive()
    }
}

/// Loads one graph, its weights arranged for this processor.
fn load_graph(bytes: Vec<u8>, graph: &'static str) -> Result<Model, EngineError> {
    let mut options = ModelOptions::with_all_ops();
    options.prepack_weights(true);
    options.load(bytes).map_err(|err| EngineError::Graph {
        graph,
        reason: err.to_string(),
    })
}

/// Finds a named input or output of a graph.
fn named(
    model: &Model,
    graph: &'static str,
    kind: &'static str,
    name: &str,
) -> Result<NodeId, EngineError> {
    let ids = if kind == "input" {
        model.input_ids()
    } else {
        model.output_ids()
    };
    model
        .find_node(name)
        .filter(|id| ids.contains(id))
        .ok_or_else(|| EngineError::MissingName {
            graph,
            kind,
            name: name.to_owned(),
        })
}

impl Transducer {
    /// Loads a model's two graphs.
    ///
    /// # Arguments
    ///
    /// * `encoder_bytes` - The encoder file, already checked against the
    ///   model description.
    /// * `decoder_bytes` - The decoder file, checked likewise.
    /// * `encoder` - The encoder part of the description.
    /// * `decoder` - The decoder part of the description.
    /// * `pieces` - Pieces in the model's vocabulary.
    /// * `threads` - Threads a run may use, at least one.
    ///
    /// # Errors
    ///
    /// [`EngineError::Graph`] when the runtime refuses a file, and
    /// [`EngineError::MissingName`] when a graph lacks a named input or
    /// output.
    pub fn load(
        encoder_bytes: Vec<u8>,
        decoder_bytes: Vec<u8>,
        encoder: &TdtEncoderSpec,
        decoder: &TdtDecoderSpec,
        pieces: usize,
        threads: usize,
    ) -> Result<Self, EngineError> {
        let encoder_model = load_graph(encoder_bytes, "encoder")?;
        let decoder_model = load_graph(decoder_bytes, "decoder")?;
        let enc = |kind, name: &str| named(&encoder_model, "encoder", kind, name);
        let dec = |kind, name: &str| named(&decoder_model, "decoder", kind, name);
        Ok(Self {
            features_input: enc("input", &encoder.features_input)?,
            length_input: enc("input", &encoder.length_input)?,
            encoder_output: enc("output", &encoder.output)?,
            width: size(encoder.width),
            frame_input: dec("input", &decoder.frame_input)?,
            token_input: dec("input", &decoder.token_input)?,
            token_length_input: dec("input", &decoder.token_length_input)?,
            state_inputs: [
                dec("input", &decoder.state_inputs[0])?,
                dec("input", &decoder.state_inputs[1])?,
            ],
            decoder_output: dec("output", &decoder.output)?,
            state_outputs: [
                dec("output", &decoder.state_outputs[0])?,
                dec("output", &decoder.state_outputs[1])?,
            ],
            state_shape: [size(decoder.state_layers), 1, size(decoder.state_width)],
            durations: decoder
                .durations
                .iter()
                .map(|frames| size(*frames))
                .collect(),
            max_symbols: size(decoder.max_symbols_per_frame).max(1),
            pieces,
            encoder: encoder_model,
            decoder: decoder_model,
            threads: Arc::new(ThreadPool::with_num_threads(threads.max(1))),
        })
    }

    /// Options of one run: this model's threads.
    fn options(&self) -> RunOptions {
        RunOptions::default().with_thread_pool(Some(Arc::clone(&self.threads)))
    }

    /// Runs the encoder over the features of one piece of audio.
    ///
    /// # Arguments
    ///
    /// * `features` - At least one frame of features.
    ///
    /// # Errors
    ///
    /// [`EngineError::Run`] when the runtime fails,
    /// [`EngineError::OutputShape`] when the output is not whole frames of
    /// the listed width, and [`EngineError::TooLong`] for more frames than
    /// a tensor indexes.
    pub fn encode(&self, features: &Features) -> Result<Encoded, EngineError> {
        let frames = i32::try_from(features.frames).map_err(|_| EngineError::TooLong)?;
        let inputs: Vec<(NodeId, ValueOrView<'_>)> = vec![
            (
                self.features_input,
                NdTensor::from_data(
                    [1, features.mel_bins, features.frames],
                    features.values.clone(),
                )
                .into(),
            ),
            (
                self.length_input,
                NdTensor::from_data([1], vec![frames]).into(),
            ),
        ];
        let [output] = self
            .encoder
            .run_n(inputs, [self.encoder_output], Some(self.options()))
            .map_err(|err| EngineError::Run {
                graph: "encoder",
                reason: err.to_string(),
            })?;
        let output: Tensor<f32> = output.try_into().map_err(|_| EngineError::Run {
            graph: "encoder",
            reason: "its output is not of 32-bit floats".to_owned(),
        })?;
        let values = output.to_vec();
        if self.width == 0 || !values.len().is_multiple_of(self.width) {
            return Err(EngineError::OutputShape {
                graph: "encoder",
                expected: self.width,
                found: values.len(),
            });
        }
        Ok(Encoded {
            width: self.width,
            frames: values.len() / self.width,
            values,
        })
    }

    /// One step of the decoder: the logits for a frame after a token, and
    /// the state the decoder would move to.
    fn step(
        &self,
        frame: Vec<f32>,
        token: i32,
        state: &[Vec<f32>; 2],
    ) -> Result<(Vec<f32>, [Vec<f32>; 2]), EngineError> {
        let inputs: Vec<(NodeId, ValueOrView<'_>)> = vec![
            (
                self.frame_input,
                NdTensor::from_data([1, self.width, 1], frame).into(),
            ),
            (
                self.token_input,
                NdTensor::from_data([1, 1], vec![token]).into(),
            ),
            (
                self.token_length_input,
                NdTensor::from_data([1], vec![1i32]).into(),
            ),
            (
                self.state_inputs[0],
                NdTensor::from_data(self.state_shape, state[0].clone()).into(),
            ),
            (
                self.state_inputs[1],
                NdTensor::from_data(self.state_shape, state[1].clone()).into(),
            ),
        ];
        let wanted = [
            self.decoder_output,
            self.state_outputs[0],
            self.state_outputs[1],
        ];
        let failed = |reason: String| EngineError::Run {
            graph: "decoder",
            reason,
        };
        let [logits, first, second] = self
            .decoder
            .run_n(inputs, wanted, Some(self.options()))
            .map_err(|err| failed(err.to_string()))?;
        let floats = |value: rten::Value| -> Result<Vec<f32>, EngineError> {
            let tensor: Tensor<f32> = value
                .try_into()
                .map_err(|_| failed("an output is not of 32-bit floats".to_owned()))?;
            Ok(tensor.to_vec())
        };
        let logits = floats(logits)?;
        let expected = self.pieces + 1 + self.durations.len();
        if logits.len() != expected {
            return Err(EngineError::OutputShape {
                graph: "decoder",
                expected,
                found: logits.len(),
            });
        }
        let next = [floats(first)?, floats(second)?];
        let state_len = self.state_shape.iter().product::<usize>();
        if let Some(wrong) = next.iter().find(|state| state.len() != state_len) {
            return Err(EngineError::OutputShape {
                graph: "decoder",
                expected: state_len,
                found: wrong.len(),
            });
        }
        Ok((logits, next))
    }

    /// Decodes the encoder's frames greedily.
    ///
    /// # Arguments
    ///
    /// * `encoded` - What [`Transducer::encode`] gave.
    ///
    /// # Returns
    ///
    /// The tokens in order, each with the frame it was given at.
    ///
    /// # Errors
    ///
    /// [`EngineError::Run`] or [`EngineError::OutputShape`] when a decoder
    /// step fails.
    pub fn decode(&self, encoded: &Encoded) -> Result<Vec<Token>, EngineError> {
        let blank = self.pieces;
        let state_len = self.state_shape.iter().product::<usize>();
        let mut state = [vec![0f32; state_len], vec![0f32; state_len]];
        let mut last = i32::try_from(blank).map_err(|_| EngineError::TooLong)?;
        let mut tokens = Vec::new();
        let mut frame = 0usize;
        let mut given_here = 0usize;
        while frame < encoded.frames {
            let (logits, next) = self.step(encoded.frame(frame), last, &state)?;
            let (pieces, durations) = logits.split_at((blank + 1).min(logits.len()));
            let piece = argmax(pieces).unwrap_or(blank);
            let jump = argmax(durations)
                .and_then(|index| self.durations.get(index).copied())
                .unwrap_or(0);
            if piece != blank {
                tokens.push(Token {
                    piece,
                    frame,
                    frames: jump,
                    probability: probability(pieces, piece),
                });
                last = i32::try_from(piece).map_err(|_| EngineError::TooLong)?;
                state = next;
                given_here += 1;
            }
            if jump > 0 {
                frame = frame.saturating_add(jump);
                given_here = 0;
            } else if piece == blank || given_here >= self.max_symbols {
                frame += 1;
                given_here = 0;
            }
        }
        Ok(tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argmax_takes_the_first_of_equals() {
        assert_eq!(argmax(&[]), None);
        assert_eq!(argmax(&[0.5]), Some(0));
        assert_eq!(argmax(&[0.1, 0.9, 0.9, -1.0]), Some(1));
        assert_eq!(argmax(&[f32::NAN, 1.0]), Some(0));
    }

    #[test]
    fn probability_is_the_softmax_share() {
        let even = probability(&[1.0, 1.0, 1.0, 1.0], 2);
        assert!((even - 0.25).abs() < 1e-6);
        let sure = probability(&[100.0, 0.0], 0);
        assert!(sure > 0.999);
        let two = probability(&[0.0, (3.0f32).ln()], 1);
        assert!((two - 0.75).abs() < 1e-6);
        assert!(probability(&[1.0], 5).abs() < f32::EPSILON);
        assert!(probability(&[], 0).abs() < f32::EPSILON);
        assert!(probability(&[f32::NAN, 1.0], 1).abs() < f32::EPSILON);
    }

    #[test]
    fn a_frame_is_a_column_of_the_encoder_output() {
        let encoded = Encoded {
            width: 2,
            frames: 3,
            values: vec![1.0, 2.0, 3.0, 10.0, 20.0, 30.0],
        };
        assert_eq!(encoded.frames(), 3);
        assert_eq!(encoded.frame(1), vec![2.0, 20.0]);
        assert_eq!(encoded.frame(3), Vec::<f32>::new());
    }
}
