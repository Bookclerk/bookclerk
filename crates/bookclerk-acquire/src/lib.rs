//! Acquire orchestration: license → download → decrypt → metadata → storage.
//!
//! Host-facing pipeline for fetching a storefront title, packaging audio, and
//! writing it to one or more output destinations. DRM decrypt happens inside
//! content-source plugins; this crate never sees license keys. See
//! `docs/server/media.md` for encode/remux details.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod chapter_claims;
mod cue;
mod destinations;
/// Acquire-pipeline error types (`AcquireError`) returned to host callers.
mod error;
pub mod file_evidence;
/// Host keys translated by the destination that stores them.
mod keys;
mod languages;
mod library_copies;
mod match_storage;
mod naming;
mod own_copies;
mod pipeline;
mod realign;
mod reconcile;
mod record;
mod scratch;
mod split;

mod storage_scan;
pub use destinations::{AcquireDestination, AcquireDestinations, StoreAccess};
pub use error::{AcquireError, Result};
pub use keys::DestinationKeys;
pub use library_copies::{
    from_store, LibraryCopies, LibraryCopy, LibraryCopyError, LibraryCopyFile, LibraryCopyListing,
    LibraryCopySource,
};
pub use match_storage::{
    match_storage_to_library, match_storage_using_index, prepare_acquire_index,
    MatchStorageOptions, MatchStorageSummary,
};
#[doc(hidden)] // For the fuzz target and its replay test.
pub use naming::ChapterNaming;
pub use naming::{
    audio_basename, chapter_storage_key, chapter_storage_key_with_folder, default_storage_key,
    resolve_templates, sidecar_key, storage_key, storage_key_with_contexts, storage_key_with_rules,
    swap_audio_extension, NamingContext,
};
pub use pipeline::{
    acquire_book, acquire_book_indexed, acquire_pdf_only, acquire_work_dir, call_number_of,
    clear_acquire_scratch, convert_copy, is_resume_dir, planned_storage_key,
    planned_storage_key_for, planned_storage_key_with_rules, planned_title_folders,
    share_acquired_sibling, AcquireMetadata, AcquireRequest, AcquireResult, CopyOutcome,
    CopyResult, CoverImages, Filling, StoreSlowDown,
};
pub use realign::{realign_copy, CopyAudio, PreparedAlignment, RealignOutcome, RealignTarget};
pub use reconcile::{
    extract_asins_from_key, find_existing_for_request, find_existing_for_title, reconcile_library,
    ReconcileOptions, ReconcileSummary, StorageIndex,
};
pub use scratch::{move_scratch, release_scratch, reserve_offer_scratch, reserve_scratch};
pub use storage_scan::{scan_storage, ScanCheckpoint};
