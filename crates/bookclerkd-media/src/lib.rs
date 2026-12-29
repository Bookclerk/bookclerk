//! `bookclerkd-media`: the daemon's playback, samples and uploads.
//!
//! What belongs here: the player and playback, book sample routes, uploads
//! and intake, chapter alignment, file probes and library chapters, and
//! the node's output destinations and the streaming of a stored file that
//! they and the node routes read through. It registers its own
//! routes (`routes::route_groups`); the daemon composes them into its router.
//!
//! It may depend on `bookclerkd-core`, `bookclerkd-auth` and
//! `bookclerkd-works` (the daemon crates before it in the order
//! `docs/internals/architecture.md` gives under *Daemon crates*), never on
//! a crate after it. Codecs run only in the confined media worker
//! (`bookclerk-media`); nothing here decodes audio in-process.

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

pub(crate) mod bookmark_places;
pub(crate) mod captions;
pub mod chapter_align;
pub mod destinations;
pub(crate) mod ebooks;
pub mod edition_match;
pub mod file_fingerprints;
pub mod file_probes;
pub mod intake;
pub mod library_chapters;
pub mod library_evidence;
pub mod library_transcripts;
pub mod patron_places;
pub mod playback;
pub mod playback_languages;
pub mod player;
pub mod routes;
pub mod samples;
pub mod stats;
pub mod stored_files;
pub mod stream_views;
pub mod transcribe;
pub(crate) mod transcript_vectors;
pub(crate) mod transcript_words;
pub mod up_next;
pub mod uploads;

// The daemon modules these files name through `crate::`, now in
// `bookclerkd-core`.
#[allow(unused_imports)]
pub(crate) use bookclerkd_core::*;

// The works modules these files name through `crate::`.
pub(crate) use bookclerkd_works::{library_works, taste_match, taste_radar};

/// The second-factor gate the player's sign-in checks, under the daemon
/// path (`totp`) these files name it by; it lives in core.
pub(crate) mod totp {
    pub(crate) use bookclerkd_core::second_factor::enrollment_blocks;
}

/// The node API paths these files name the destinations and file
/// streaming by; both live in this crate now.
pub(crate) mod node_api {
    /// See [`crate::destinations`].
    pub(crate) mod uploads {
        #[cfg(test)]
        pub(crate) use crate::destinations::set_test_destination;
        #[cfg(any(test, feature = "test-support"))]
        pub(crate) use crate::destinations::test_intake;
        pub(crate) use crate::destinations::{owner_destinations, OwnerDestination};
    }
    /// See [`crate::stored_files`].
    pub(crate) mod copies {
        pub(crate) use crate::stored_files::serve_file;
    }
    /// See [`bookclerkd_core::test_support`].
    #[cfg(test)]
    pub(crate) mod tests {
        pub(crate) use bookclerkd_core::test_support::test_state;
    }
}
