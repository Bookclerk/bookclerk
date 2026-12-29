//! Sans-IO resolver for the library data model.
//!
//! Storefronts describe what they sell; the host decides identity. This
//! crate maps one store listing to an FRBR edition, expression and work
//! ([library data model ADR](https://github.com/Bookclerk/bookclerk/blob/main/docs/adr/library-data-model.md)):
//!
//! 1. [`Listing::from_draft`] validates and normalises what a plugin
//!    reported. It is the untrusted-input boundary.
//! 2. The caller reads a [`Snapshot`] of the stored rows that bear on the
//!    listing (the store from SQL, [`memory::MemoryCatalog`] from memory).
//! 3. [`resolve`] returns a [`Plan`]: the rows to insert, the identifiers to
//!    attach, the conflicts to record for an Administrator and the events
//!    to publish. The caller applies it as one atomic batch.
//!
//! Nothing here performs I/O, so the fuzz target (`library_resolve`), the
//! replay test and the store all drive the same code.

pub mod fuzzing;
pub mod identifiers;
pub mod kinds;
pub mod labels;
pub mod listing;
pub mod memory;
pub mod model;
pub mod names;
pub mod normalize;
mod resolve;
mod volume;

pub use bookclerk_language::normalize_language;
pub use identifiers::{
    is_source_label, normalize_identifier, IdentifierKey, RESERVED_SOURCE_LABELS,
};
pub use kinds::{
    Abridgement, CreditRole, Entitlement, ExpressionKind, HoldingAccess, IdentifierScheme, Level,
    MediaKind, Strength, WorkFormat, WorkKind,
};
pub use labels::{clean_series_name, series_key, strip_edition_marker};
pub use listing::{
    stored_marketplace, stored_product_id, work_match_key, Credit, DraftStoreId, Holder,
    HoldingDraft, Listing, ListingDraft, ListingError, ListingKey, Reporter, SeriesEntry,
    StoreEntityKind,
};
pub use model::{
    Conflict, CreditWrite, EditionIdentifierRow, EditionRow, Event, ExpressionRow, HoldingRow,
    LinkReason, ListingRow, Override, Plan, SeriesWrite, Snapshot, WorkConfirmation,
    WorkIdentifierRow, WorkMatchKey, WorkParent, WorkReason, WorkRow,
};
pub use resolve::{resolve, resolve_catalog, EntityKind, IdSource};
pub use volume::{title_with_subtitle, BookTitle, Place};
