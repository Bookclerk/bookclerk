//! Bookclerk's genre vocabulary and the matcher that maps store and metadata
//! genre labels onto it.
//!
//! Stores and metadata sources describe genres in their own words: Audible
//! sends category ladders ("Science Fiction & Fantasy > Fantasy > Epic"),
//! publishers send flat tags, ONIX feeds send BISAC or Thema codes. Plugins
//! hand those labels to the host unchanged, split into pieces; this crate
//! turns each ladder into concepts from one curated vocabulary in four facets
//! (genre, audience, form, theme), so the library and Discover can filter on
//! a short tree instead of every store's spelling.
//!
//! The vocabulary is `vocab/vocabulary.toml`, curated by pull request. The
//! Thema scheme and the BISAC-to-Thema mapping are EDItEUR's own files,
//! bundled unmodified in `vocab/editeur/` as its licence asks and read on
//! first use. Everything here is sans-IO: the bundled data is compiled in
//! and matching is a pure function over label text, so tests
//! and fuzzing drive the same code the host does. See
//! `docs/adr/genre-vocabulary.md`.

mod editeur;
mod matcher;
mod normalize;
mod record;
mod vocabulary;

pub use matcher::{LabelPiece, MatchKind, PathMatch, PieceOutcome};
pub use normalize::{label_key, similarity};
pub use vocabulary::{Concept, ConceptId, Facet, InvalidConceptId, Vocabulary, VocabularyError};
