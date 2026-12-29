//! Running a Whisper model's three graphs with [`rten`].
//!
//! The encoder turns one window of features into 1,500 frames. The
//! decoder then writes one token per run. Its first run reads the whole
//! prompt and gives, for every layer, the keys and values of its own
//! attention and of its attention to the encoder's frames. Every later
//! run reads one token and those keys and values, and gives back the
//! grown keys and values of its own attention; the encoder's never
//! change, so they are kept from the first run.

use std::sync::Arc;

use bookclerk_model_pack::WhisperSpec;
use rten::{Model, ModelOptions, NodeId, RunOptions, ThreadPool, Value, ValueOrView};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

use super::align::Attention;
use super::mel::WINDOW_FRAMES;
use crate::tdt::EngineError;

/// Frames the encoder gives for one window, and the width of the
/// attention over them.
pub const ENCODED_FRAMES: usize = WINDOW_FRAMES / 2;

/// Name of the encoder graph in errors.
const ENCODER: &str = "encoder";
/// Name of the first-step decoder graph in errors.
const DECODER: &str = "decoder";
/// Name of the later-step decoder graph in errors.
const LATER: &str = "decoder-with-past";

/// A count from a model description as an index.
fn size(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Loads one graph. Its weights are not rearranged for this processor at
/// load: for a model this size that costs over a gigabyte of memory and
/// buys no measurable speed.
fn load_graph(bytes: Vec<u8>, graph: &'static str) -> Result<Model, EngineError> {
    let mut options = ModelOptions::with_all_ops();
    options.prepack_weights(false);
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

/// The names of a layer's key and value on one side (`decoder` for the
/// decoder's own attention, `encoder` for its attention to the audio).
fn layer_names(prefix: &str, layer: usize, side: &str) -> [String; 2] {
    ["key", "value"].map(|part| format!("{prefix}.{layer}.{side}.{part}"))
}

/// A graph output as 32-bit floats.
fn floats(value: Value, graph: &'static str) -> Result<Vec<f32>, EngineError> {
    let tensor: Tensor<f32> = value.try_into().map_err(|_| EngineError::Run {
        graph,
        reason: "an output is not of 32-bit floats".to_owned(),
    })?;
    Ok(tensor.to_vec())
}

/// Token ids as the tensor a decoder graph takes.
fn ids_tensor(tokens: &[u32]) -> Result<NdTensor<i32, 2>, EngineError> {
    let ids: Vec<i32> = tokens
        .iter()
        .map(|token| i32::try_from(*token).map_err(|_| EngineError::TooLong))
        .collect::<Result<_, _>>()?;
    Ok(NdTensor::from_data([1, ids.len()], ids))
}

/// The three graphs of one model, ready to run.
pub struct Graphs {
    /// The encoder graph.
    encoder: Model,
    /// The decoder graph for the first step.
    first: Model,
    /// The decoder graph for later steps.
    later: Model,
    /// The threads a run uses.
    threads: Arc<ThreadPool>,
    /// Mel bands the encoder takes.
    mel_bins: usize,
    /// Logits per position.
    vocabulary: usize,
    /// Heads in the attention output; 0 without one.
    heads: usize,
    /// Encoder input: the features.
    features_input: NodeId,
    /// Encoder output: the frames.
    frames_output: NodeId,
    /// First step input: the prompt.
    first_ids: NodeId,
    /// First step input: the encoder's frames.
    first_frames: NodeId,
    /// First step output: the logits of every position.
    first_logits: NodeId,
    /// First step outputs: each layer's own key and value.
    first_own: Vec<NodeId>,
    /// First step outputs: each layer's key and value over the audio.
    first_cross: Vec<NodeId>,
    /// First step output: the alignment heads' attention.
    first_attention: Option<NodeId>,
    /// Later step input: the token read.
    later_ids: NodeId,
    /// Later step inputs: each layer's own key and value so far.
    later_own_inputs: Vec<NodeId>,
    /// Later step inputs: each layer's key and value over the audio.
    later_cross_inputs: Vec<NodeId>,
    /// Later step output: the logits.
    later_logits: NodeId,
    /// Later step outputs: each layer's own key and value, grown by one.
    later_own: Vec<NodeId>,
    /// Later step output: the alignment heads' attention.
    later_attention: Option<NodeId>,
}

impl std::fmt::Debug for Graphs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Graphs")
            .field("mel_bins", &self.mel_bins)
            .field("vocabulary", &self.vocabulary)
            .field("heads", &self.heads)
            .finish_non_exhaustive()
    }
}

/// What the decoder holds between the steps of one run.
pub struct Decoding {
    /// Each layer's own key and value so far.
    own: Vec<Value>,
    /// Each layer's key and value over the audio.
    cross: Vec<Value>,
    /// Rows of attention the first step gave.
    first_rows: usize,
    /// The first step's attention, `[heads, first_rows, frames]`.
    first_attention: Vec<f32>,
    /// Each later step's attention, `[heads, 1, frames]`.
    later_attention: Vec<Vec<f32>>,
}

impl std::fmt::Debug for Decoding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoding")
            .field("first_rows", &self.first_rows)
            .field("later_rows", &self.later_attention.len())
            .finish_non_exhaustive()
    }
}

impl Graphs {
    /// Loads a model's three graphs.
    ///
    /// # Arguments
    ///
    /// * `encoder` - The encoder file, already checked against the model
    ///   description.
    /// * `first` - The first-step decoder file, checked likewise.
    /// * `later` - The later-step decoder file, checked likewise.
    /// * `spec` - The Whisper part of the description.
    /// * `threads` - Threads a run may use, at least one.
    ///
    /// # Errors
    ///
    /// [`EngineError::Graph`] when the runtime refuses a file, and
    /// [`EngineError::MissingName`] when a graph lacks an input or output
    /// the layout names.
    pub fn load(
        encoder: Vec<u8>,
        first: Vec<u8>,
        later: Vec<u8>,
        spec: &WhisperSpec,
        threads: usize,
    ) -> Result<Self, EngineError> {
        let encoder = load_graph(encoder, ENCODER)?;
        let first = load_graph(first, DECODER)?;
        let later = load_graph(later, LATER)?;
        let layers = size(spec.layers);
        let all = |model: &Model, graph, kind, prefix: &str, side: &str| {
            (0..layers)
                .flat_map(|layer| layer_names(prefix, layer, side))
                .map(|name| named(model, graph, kind, &name))
                .collect::<Result<Vec<NodeId>, EngineError>>()
        };
        let attention = |model: &Model, graph| {
            (spec.alignment_heads > 0)
                .then(|| named(model, graph, "output", "alignment_attention"))
                .transpose()
        };
        Ok(Self {
            mel_bins: size(spec.mel_bins),
            vocabulary: size(spec.vocabulary),
            heads: size(spec.alignment_heads),
            features_input: named(&encoder, ENCODER, "input", "input_features")?,
            frames_output: named(&encoder, ENCODER, "output", "last_hidden_state")?,
            first_ids: named(&first, DECODER, "input", "input_ids")?,
            first_frames: named(&first, DECODER, "input", "encoder_hidden_states")?,
            first_logits: named(&first, DECODER, "output", "logits")?,
            first_own: all(&first, DECODER, "output", "present", "decoder")?,
            first_cross: all(&first, DECODER, "output", "present", "encoder")?,
            first_attention: attention(&first, DECODER)?,
            later_ids: named(&later, LATER, "input", "input_ids")?,
            later_own_inputs: all(&later, LATER, "input", "past_key_values", "decoder")?,
            later_cross_inputs: all(&later, LATER, "input", "past_key_values", "encoder")?,
            later_logits: named(&later, LATER, "output", "logits")?,
            later_own: all(&later, LATER, "output", "present", "decoder")?,
            later_attention: attention(&later, LATER)?,
            encoder,
            first,
            later,
            threads: Arc::new(ThreadPool::with_num_threads(threads.max(1))),
        })
    }

    /// Options of one run: this model's threads.
    fn options(&self) -> RunOptions {
        RunOptions::default().with_thread_pool(Some(Arc::clone(&self.threads)))
    }

    /// Runs the encoder over one window of features.
    ///
    /// # Arguments
    ///
    /// * `features` - `mel_bins * 3000` numbers, band by band.
    ///
    /// # Errors
    ///
    /// [`EngineError::OutputShape`] for another number of features, and
    /// [`EngineError::Run`] when the runtime fails.
    pub fn encode(&self, features: Vec<f32>) -> Result<Value, EngineError> {
        let expected = self.mel_bins.saturating_mul(WINDOW_FRAMES);
        if features.len() != expected {
            return Err(EngineError::OutputShape {
                graph: "feature extractor",
                expected,
                found: features.len(),
            });
        }
        let input = NdTensor::from_data([1, self.mel_bins, WINDOW_FRAMES], features);
        let [frames] = self
            .encoder
            .run_n(
                vec![(self.features_input, input.into())],
                [self.frames_output],
                Some(self.options()),
            )
            .map_err(|err| EngineError::Run {
                graph: ENCODER,
                reason: err.to_string(),
            })?;
        Ok(frames)
    }

    /// Checks a logits output and gives the logits of its last position.
    fn last_logits(
        &self,
        logits: Value,
        positions: usize,
        graph: &'static str,
    ) -> Result<Vec<f32>, EngineError> {
        let mut logits = floats(logits, graph)?;
        let expected = positions.saturating_mul(self.vocabulary);
        if logits.len() != expected || self.vocabulary == 0 {
            return Err(EngineError::OutputShape {
                graph,
                expected,
                found: logits.len(),
            });
        }
        Ok(logits.split_off(expected - self.vocabulary))
    }

    /// Checks an attention output of `rows` rows.
    fn attention_rows(
        &self,
        attention: Value,
        rows: usize,
        graph: &'static str,
    ) -> Result<Vec<f32>, EngineError> {
        let attention = floats(attention, graph)?;
        let expected = self
            .heads
            .saturating_mul(rows)
            .saturating_mul(ENCODED_FRAMES);
        if attention.len() != expected {
            return Err(EngineError::OutputShape {
                graph,
                expected,
                found: attention.len(),
            });
        }
        Ok(attention)
    }

    /// The first step of a run: reads the prompt.
    ///
    /// # Arguments
    ///
    /// * `frames` - What [`Graphs::encode`] gave.
    /// * `prompt` - The tokens before the transcript; at least one.
    /// * `listen_from` - Position in the prompt from which the alignment
    ///   heads' attention is kept; `None` to keep none during this run.
    ///
    /// # Returns
    ///
    /// The logits after the last prompt token, and what later steps need.
    ///
    /// # Errors
    ///
    /// [`EngineError::Run`] when the runtime fails,
    /// [`EngineError::OutputShape`] when an output is not the size the
    /// description promises, and [`EngineError::TooLong`] for an empty
    /// prompt or a token id over the tensor's range.
    pub fn start(
        &self,
        frames: &Value,
        prompt: &[u32],
        listen_from: Option<usize>,
    ) -> Result<(Vec<f32>, Decoding), EngineError> {
        if prompt.is_empty() {
            return Err(EngineError::TooLong);
        }
        let listen = listen_from
            .filter(|from| *from < prompt.len())
            .zip(self.first_attention);
        let inputs: Vec<(NodeId, ValueOrView<'_>)> = vec![
            (self.first_ids, ids_tensor(prompt)?.into()),
            (self.first_frames, frames.into()),
        ];
        let mut wanted = vec![self.first_logits];
        wanted.extend(&self.first_own);
        wanted.extend(&self.first_cross);
        wanted.extend(listen.map(|(_, output)| output));
        let mut outputs = self
            .first
            .run(inputs, &wanted, Some(self.options()))
            .map_err(|err| EngineError::Run {
                graph: DECODER,
                reason: err.to_string(),
            })?
            .into_iter();
        let short = || EngineError::OutputShape {
            graph: DECODER,
            expected: wanted.len(),
            found: 0,
        };
        let logits = self.last_logits(outputs.next().ok_or_else(short)?, prompt.len(), DECODER)?;
        let own: Vec<Value> = outputs.by_ref().take(self.first_own.len()).collect();
        let cross: Vec<Value> = outputs.by_ref().take(self.first_cross.len()).collect();
        if own.len() != self.first_own.len() || cross.len() != self.first_cross.len() {
            return Err(short());
        }
        let (first_rows, first_attention) = match listen {
            Some((from, _)) => {
                let all =
                    self.attention_rows(outputs.next().ok_or_else(short)?, prompt.len(), DECODER)?;
                // Keep each head's rows from `from` on.
                let kept = all
                    .chunks_exact(prompt.len() * ENCODED_FRAMES)
                    .flat_map(|head| head.get(from * ENCODED_FRAMES..).unwrap_or_default())
                    .copied()
                    .collect();
                (prompt.len() - from, kept)
            }
            None => (0, Vec::new()),
        };
        Ok((
            logits,
            Decoding {
                own,
                cross,
                first_rows,
                first_attention,
                later_attention: Vec::new(),
            },
        ))
    }

    /// A later step of a run: reads the token written last.
    ///
    /// # Arguments
    ///
    /// * `decoding` - The run so far; updated.
    /// * `token` - The token written last.
    ///
    /// # Returns
    ///
    /// The logits after `token`.
    ///
    /// # Errors
    ///
    /// As [`Graphs::start`].
    pub fn next(&self, decoding: &mut Decoding, token: u32) -> Result<Vec<f32>, EngineError> {
        let listen = self.later_attention.filter(|_| decoding.first_rows > 0);
        let mut inputs: Vec<(NodeId, ValueOrView<'_>)> =
            vec![(self.later_ids, ids_tensor(&[token])?.into())];
        let own = std::mem::take(&mut decoding.own);
        for (input, value) in self.later_own_inputs.iter().zip(own) {
            inputs.push((*input, value.into()));
        }
        for (input, value) in self.later_cross_inputs.iter().zip(&decoding.cross) {
            inputs.push((*input, value.into()));
        }
        let mut wanted = vec![self.later_logits];
        wanted.extend(&self.later_own);
        wanted.extend(listen);
        let mut outputs = self
            .later
            .run(inputs, &wanted, Some(self.options()))
            .map_err(|err| EngineError::Run {
                graph: LATER,
                reason: err.to_string(),
            })?
            .into_iter();
        let short = || EngineError::OutputShape {
            graph: LATER,
            expected: wanted.len(),
            found: 0,
        };
        let logits = self.last_logits(outputs.next().ok_or_else(short)?, 1, LATER)?;
        decoding.own = outputs.by_ref().take(self.later_own.len()).collect();
        if decoding.own.len() != self.later_own.len() {
            return Err(short());
        }
        if listen.is_some() {
            let row = self.attention_rows(outputs.next().ok_or_else(short)?, 1, LATER)?;
            decoding.later_attention.push(row);
        }
        Ok(logits)
    }

    /// The attention kept over a run, a row per step from the position
    /// [`Graphs::start`] was told to listen from.
    ///
    /// # Returns
    ///
    /// `None` when none was kept.
    #[must_use]
    pub fn attention(&self, decoding: Decoding) -> Option<Attention> {
        if decoding.first_rows == 0 || self.heads == 0 {
            return None;
        }
        let rows = decoding.first_rows + decoding.later_attention.len();
        let mut values = Vec::with_capacity(self.heads * rows * ENCODED_FRAMES);
        for head in 0..self.heads {
            let first = decoding.first_rows * ENCODED_FRAMES;
            values.extend_from_slice(
                decoding
                    .first_attention
                    .get(head * first..(head + 1) * first)
                    .unwrap_or_default(),
            );
            for step in &decoding.later_attention {
                values.extend_from_slice(
                    step.get(head * ENCODED_FRAMES..(head + 1) * ENCODED_FRAMES)
                        .unwrap_or_default(),
                );
            }
        }
        Some(Attention {
            heads: self.heads,
            rows,
            width: ENCODED_FRAMES,
            values,
        })
    }
}
