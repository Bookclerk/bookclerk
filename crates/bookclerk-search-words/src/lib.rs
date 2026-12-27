//! Turns search words into a model's vector, without input or output.
//!
//! The search-words Worker (`tools/search-words`) loads this crate as a Wasm
//! module. It runs the same code as the `embedder` plugin
//! (`bookclerk-text-model`), so a search over the catalog's vectors gets the
//! vector a library would compute for the same words.
//!
//! The Worker owns every read. It hands the model's files over once, asks
//! which blocks of the token table a text needs, reads them from its bucket
//! and gets the vector back:
//!
//! 1. [`model::Loading`] takes the description, the tokenizer, the graph and
//!    the head of the base rows, and checks each against its SHA-256.
//! 2. [`model::SearchModel::plan`] names the blocks for a text.
//! 3. [`model::SearchModel::vector`] checks those blocks and runs the graph.
//!
//! [`exports`] is the same thing as plain Wasm functions over one shared
//! buffer.

pub mod exports;
pub mod model;
