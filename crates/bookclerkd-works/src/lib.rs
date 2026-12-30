//! `bookclerkd-works`: the library's works, Discover and taste.
//!
//! What belongs here: library pages and works, entity pages, follows,
//! collections and tags, the library's search index and meaning search,
//! edition lookup, wish intake and catalog fill, Discover's jobs and
//! events, the taste radar, My Taste, embeddings and search reranking.
//! It registers its own routes (`routes::route_groups`); the daemon
//! composes them into its router.
//!
//! It may depend on `bookclerkd-core` and `bookclerkd-auth` (the daemon
//! crates before it in the order `docs/internals/architecture.md` gives
//! under *Daemon crates*), never on a crate after it.

// Axum `Response` as handler `Err` exceeds Clippy's 128-byte `result_large_err` cap.
#![allow(clippy::result_large_err)]
// Pre-existing sites moved from `bookclerkd`, grandfathered until fixed:
// https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

pub mod book_pages;
pub mod catalog_fill;
pub mod collections;
pub mod discover_events;
pub mod discover_jobs;
pub mod edition_lookup;
pub mod embedding;
pub mod engagement_api;
pub mod engagement_events;
pub mod entity_pages;
pub mod follows;
pub mod free_titles;
mod index_changes;
pub mod library_index;
pub mod library_meaning;
pub mod library_overrides;
pub mod library_works;
mod listing_vectors;
pub mod my_taste;
pub mod new_books;
pub mod passage_lookup;
pub mod person_lookup;
pub mod routes;
pub mod search_index;
pub mod search_rerank;
pub mod similar_entities;
pub mod taste_match;
pub mod taste_radar;
pub mod wish_intake;
pub mod wished_works;
pub mod work_copies;
pub mod work_tags;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

// The daemon modules these files name through `crate::`, now in
// `bookclerkd-core`.
#[allow(unused_imports)]
pub(crate) use bookclerkd_core::*;

/// `notify_jobs` belongs to `bookclerkd-auth`; the send-queue limits
/// `follows` routes its notifications under live in core.
pub(crate) mod notify_jobs {
    pub(crate) use bookclerkd_core::jobs::notify_queue_limits;
}

/// Test fixtures the moved tests name under their daemon paths.
#[cfg(test)]
pub(crate) mod node_api {
    /// See [`bookclerkd_core::test_support`].
    pub(crate) mod tests {
        pub(crate) use bookclerkd_core::test_support::{test_state, test_state_with};
    }
}
