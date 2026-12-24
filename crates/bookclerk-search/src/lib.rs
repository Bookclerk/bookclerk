//! Tantivy full-text search over the library's works.
//!
//! # Audience
//!
//! Host library / GUI code that builds and queries the on-disk search index.
//! Guest plugins do not depend on this crate.
//!
//! Style: `docs/contributing/code-documentation.md`.

mod blend;
mod index_dir;
mod matching;
mod query;
mod text;
mod works;

pub use blend::{blend, MeaningMatch, WordMatch, WordRanking};
pub use query::{
    Alternative, SearchField, SearchTerm, SearchText, MAX_ALTERNATIVES, MAX_QUERY_WORDS,
};
pub use works::{WorkHit, WorkMatchWindow, WorkMatches, WorkSearchIndex};

use thiserror::Error;

/// Result alias for search index and query helpers in this crate.
pub type Result<T> = std::result::Result<T, SearchError>;

/// Errors from opening, writing, or querying the Tantivy index.
#[derive(Debug, Error)]
pub enum SearchError {
    /// Index open / writer / commit failure (operator-facing detail).
    #[error("search index error: {0}")]
    Index(String),

    /// Another writer (a rebuild, an event refresh, or the CLI) holds the
    /// index lock; the write can be retried shortly.
    #[error("search index is busy with another writer")]
    Busy,

    /// The index has not been built under the current layout yet; the
    /// daemon's rebuild job is building it.
    #[error("search index is not built yet")]
    NotReady,

    /// Failure loading library rows while rebuilding the index.
    #[error("library error: {0}")]
    Library(#[from] bookclerk_library::LibraryError),
}

/// A saved filter expression (Bookclerk quick-filter parity).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedFilter {
    /// Operator-facing display name for this saved filter.
    pub name: String,
    /// Search text, as typed into the Library's search ([`SearchText`]).
    pub query: String,
}
