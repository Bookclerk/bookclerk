//! Running a cut graph with [`rten`], an ONNX runtime written in Rust.
//!
//! A [`Graph`] is one loaded model; [`Graph::run`] takes the table rows of
//! one text's tokens and gives the graph's output numbers.

use std::sync::Arc;

use bookclerk_model_pack::{Element, GraphSpec, Pooling, TableSpec};
use rten::{Model, ModelOptions, NodeId, RunOptions, ThreadPool, ValueOrView};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

/// Why a graph could not be loaded or not run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    /// The graph file is not a graph the runtime accepts.
    #[error("the model graph could not be loaded: {0}")]
    Graph(String),
    /// The graph lacks an input or output the model description names.
    #[error("the model graph has no {kind} named `{name}`")]
    MissingName {
        /// `input` or `output`.
        kind: &'static str,
        /// The name the description gives.
        name: String,
    },
    /// The rows passed do not fit the tables.
    #[error("the rows passed do not fit the model's tables")]
    Rows,
    /// The runtime failed while running the graph.
    #[error("the model run failed: {0}")]
    Run(String),
    /// The output is not the shape the model description promises.
    #[error("the model gave {found} numbers where {expected} were expected")]
    OutputShape {
        /// Numbers the description promises for this text.
        expected: usize,
        /// Numbers the graph gave.
        found: usize,
    },
}

/// One model's graph, ready to run.
pub struct Graph {
    /// The graph, its weights already arranged for this processor.
    model: Model,
    /// The threads a run uses: one. A text is tens of milliseconds, a
    /// library shares its machine with playback and downloads, and Wasm has
    /// no more than one.
    threads: Arc<ThreadPool>,
    /// The token-position input.
    ids_input: NodeId,
    /// The attention-mask input.
    mask_input: NodeId,
    /// The output read.
    output: NodeId,
    /// How the output becomes one vector.
    pooling: Pooling,
    /// The tables and the input each fills, in row order.
    tables: Vec<(TableSpec, NodeId)>,
    /// Numbers per vector.
    dimensions: usize,
}

impl std::fmt::Debug for Graph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Graph")
            .field("tables", &self.tables.len())
            .field("dimensions", &self.dimensions)
            .finish_non_exhaustive()
    }
}

impl Graph {
    /// Loads a graph.
    ///
    /// # Arguments
    ///
    /// * `bytes` - The graph file, already checked against the model
    ///   description.
    /// * `spec` - The graph part of the model description.
    /// * `tables` - The model's tables.
    /// * `dimensions` - Numbers per vector.
    ///
    /// # Errors
    ///
    /// [`EngineError::Graph`] when the runtime refuses the file, and
    /// [`EngineError::MissingName`] when it lacks a named input or output.
    pub fn load(
        bytes: Vec<u8>,
        spec: &GraphSpec,
        tables: &[TableSpec],
        dimensions: u32,
    ) -> Result<Self, EngineError> {
        let mut options = ModelOptions::with_all_ops();
        // Arranging the weights once, here, halves the time of a run.
        options.prepack_weights(true);
        let model = options
            .load(bytes)
            .map_err(|err| EngineError::Graph(err.to_string()))?;
        let named = |ids: &[NodeId], kind, name: &str| {
            model
                .find_node(name)
                .filter(|id| ids.contains(id))
                .ok_or_else(|| EngineError::MissingName {
                    kind,
                    name: name.to_owned(),
                })
        };
        let input = |name: &str| named(model.input_ids(), "input", name);
        Ok(Self {
            ids_input: input(&spec.ids_input)?,
            mask_input: input(&spec.mask_input)?,
            tables: tables
                .iter()
                .map(|table| Ok((table.clone(), input(&table.input)?)))
                .collect::<Result<_, EngineError>>()?,
            output: named(model.output_ids(), "output", &spec.output)?,
            model,
            threads: Arc::new(ThreadPool::with_num_threads(1)),
            pooling: spec.pooling,
            dimensions: usize::try_from(dimensions).unwrap_or(usize::MAX),
        })
    }

    /// Runs the graph on one text.
    ///
    /// # Arguments
    ///
    /// * `rows` - One row-pack row per token of the text, in order: every
    ///   table's row concatenated, as a row pack stores it.
    ///
    /// # Returns
    ///
    /// The text's vector before normalising: the graph's output, averaged
    /// over the tokens when the model pools by mean.
    ///
    /// # Errors
    ///
    /// [`EngineError::Rows`] for no rows or rows of the wrong length,
    /// [`EngineError::Run`] when the runtime fails, and
    /// [`EngineError::OutputShape`] when the output is not what the model
    /// description promises.
    pub fn run(&self, rows: &[&[u8]]) -> Result<Vec<f32>, EngineError> {
        let tokens = rows.len();
        let positions = 0..i32::try_from(tokens).map_err(|_| EngineError::Rows)?;
        if tokens == 0 {
            return Err(EngineError::Rows);
        }
        let mut inputs: Vec<(NodeId, ValueOrView<'_>)> = vec![
            (
                self.ids_input,
                NdTensor::from_data([1, tokens], positions.collect::<Vec<_>>()).into(),
            ),
            (
                self.mask_input,
                NdTensor::from_data([1, tokens], vec![1i32; tokens]).into(),
            ),
        ];
        let mut offset = 0usize;
        for (table, input) in &self.tables {
            let width = usize::try_from(table.width).map_err(|_| EngineError::Rows)?;
            let bytes = table.row_bytes().ok_or(EngineError::Rows)?;
            let end = offset.checked_add(bytes).ok_or(EngineError::Rows)?;
            let mut column = Vec::with_capacity(tokens.saturating_mul(bytes));
            for row in rows {
                column.extend_from_slice(row.get(offset..end).ok_or(EngineError::Rows)?);
            }
            offset = end;
            let shape = [tokens, width];
            let value: ValueOrView<'_> = match table.element {
                Element::U8 => NdTensor::from_data(shape, column).into(),
                Element::I8 => {
                    let signed: Vec<i8> = column
                        .into_iter()
                        .map(|byte| i8::from_le_bytes([byte]))
                        .collect();
                    NdTensor::from_data(shape, signed).into()
                }
                Element::F32 => {
                    let floats: Vec<f32> = column
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|chunk| f32::from_le_bytes(*chunk))
                        .collect();
                    NdTensor::from_data(shape, floats).into()
                }
            };
            inputs.push((*input, value));
        }
        if rows.iter().any(|row| row.len() != offset) {
            return Err(EngineError::Rows);
        }

        let options = RunOptions::default().with_thread_pool(Some(Arc::clone(&self.threads)));
        let [output] = self
            .model
            .run_n(inputs, [self.output], Some(options))
            .map_err(|err| EngineError::Run(err.to_string()))?;
        let output: Tensor<f32> = output
            .try_into()
            .map_err(|_| EngineError::Run("its output is not of 32-bit floats".to_owned()))?;
        let numbers = output.to_vec();
        match self.pooling {
            Pooling::None => {
                if numbers.len() != self.dimensions {
                    return Err(EngineError::OutputShape {
                        expected: self.dimensions,
                        found: numbers.len(),
                    });
                }
                Ok(numbers)
            }
            Pooling::Mean => {
                let expected = self.dimensions.saturating_mul(tokens);
                if numbers.len() != expected {
                    return Err(EngineError::OutputShape {
                        expected,
                        found: numbers.len(),
                    });
                }
                let mut sums = vec![0f64; self.dimensions];
                for token in numbers.chunks_exact(self.dimensions) {
                    for (sum, number) in sums.iter_mut().zip(token) {
                        *sum += f64::from(*number);
                    }
                }
                // `tokens` is at most the model's token limit, far inside
                // the integers an f64 holds exactly.
                #[allow(clippy::cast_precision_loss)]
                let count = tokens as f64;
                // Narrowing the mean back to the graph's own precision.
                #[allow(clippy::cast_possible_truncation)]
                let mean = sums.into_iter().map(|sum| (sum / count) as f32).collect();
                Ok(mean)
            }
        }
    }
}
