//! Text-embedding model plugin.
//!
//! The platform `embedder` guest serves text-embedding models on the `ai`
//! entrypoint (`docs/adr/ai-models.md`). It has no network access and no
//! settings: it serves every model directory it finds under `models/` in
//! its data directory, with the language packs present there. The host
//! puts verified model files in that directory and removes them.
//!
//! A run goes through three modules, the first and last shared with the
//! search-words Worker:
//!
//! 1. [`bookclerk_text_model::text`] turns a text into the model's token ids with the whole
//!    vocabulary (`bookclerk-sentencepiece`).
//! 2. [`model`] reads each token's table rows from the row packs on disk
//!    ([`rows`], `bookclerk-model-pack`) and spells a token whose row is missing with
//!    smaller pieces.
//! 3. [`bookclerk_text_model::engine`] runs the cut ONNX graph on those rows with `rten`.
//!
//! The layout of a model directory is described in
//! `docs/internals/model-packs.md`.

pub mod model;
pub mod plugin;
pub mod rows;

/// Plugin id advertised in `describe()`; models are named `@embedder/<model id>`.
pub const ID: &str = "embedder";

/// Directory under the plugin's data directory that holds one directory
/// per model.
pub const MODELS_DIR: &str = "models";
