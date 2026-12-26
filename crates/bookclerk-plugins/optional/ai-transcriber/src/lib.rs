//! Speech-to-text model plugin.
//!
//! The optional `transcriber` guest serves speech models on the `ai`
//! entrypoint (`docs/adr/transcripts.md`). It has no network access: it
//! serves every model directory it finds under `models/` in its data
//! directory. The host puts verified model files in that directory and
//! removes them.
//!
//! A run goes through four modules:
//!
//! 1. [`features`] turns the samples into the log-mel features the model
//!    was trained on.
//! 2. [`tdt`] runs the encoder over them and decodes its frames into
//!    tokens with `rten`.
//! 3. [`words`] joins the tokens' vocabulary pieces into words, each with
//!    its time.
//! 4. [`model`] holds a loaded model and ties the three together.
//!
//! The layout of a model directory is described in
//! `docs/internals/speech-model-packs.md`.

pub mod features;
pub mod model;
pub mod plugin;
pub mod tdt;
pub mod words;

/// Plugin id advertised in `describe()`; models are named
/// `@transcriber/<model id>`.
pub const ID: &str = "transcriber";

/// Directory under the plugin's data directory that holds one directory
/// per model.
pub const MODELS_DIR: &str = "models";
