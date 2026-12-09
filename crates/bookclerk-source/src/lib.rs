//! Host-side content-source traits plus the storefront types guests share.
//!
//! # Audience
//!
//! Host registration code and the plugin host adapter implementing
//! [`ContentSource`]. The types a storefront guest also needs (DTOs, ABI
//! conversions, listing / record helpers) live in the slim
//! [`bookclerk_storefront`] crate and are re-exported here unchanged, so host
//! code keeps importing them from `bookclerk_source`. Guests depend on
//! `bookclerk-storefront` directly and never link this crate, which pulls in
//! the library store and host configuration.
//!
//! Product narrative: `docs/plugins/README.md`. Style: `docs/contributing/code-documentation.md`.

pub mod abi;
mod fetch;
mod options;
mod registry;
mod traits;

pub use bookclerk_storefront::{
    audio_extension, default_preferred_language, extension_from_bytes, extension_from_content_type,
    extension_from_url, language_rank, listing, normalize_language, records, AccountMatch,
    CatalogHit, CatalogSearchField, CatalogSearchOpts, CatalogSearchSort, CatalogSortDir,
    ChapterKind, ConfigOptionValue, EntityKind, EntityPage, EntityQuery, ExpandSeed, FeedHit,
    FeedHits, FeedQuery, ImportCredentialsOptions, LoginOptions, OAuthProgress, PlainAudioPart,
    PlainFetch, PriceLookup, PricedAnswer, PricedListing, PurchaseHintOpts, Result, ScanOptions,
    ScanSummary, SignInHttpRequest, SignInHttpResponse, SignInRoute, SourceAccount, SourceBrand,
    SourceConfigOption, SourceError, SourceFetch, SourcePurchaseHint, StoreRecords,
};
pub use fetch::{FetchOptions, RESUME_MANIFEST};

/// What [`ContentSource::refresh_credentials`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialRefresh {
    /// True when the store issued new credentials and they replaced the
    /// stored ones; false when nothing was renewed, or a newer sign-in
    /// landed meanwhile and was kept instead.
    pub refreshed: bool,
    /// When the access token of the stored sign-in expires, UTC Unix
    /// milliseconds; `None` when the store does not say. `Some(0)` (already
    /// lapsed) when a newer sign-in was kept over the refresh, whose expiry
    /// is unknown here, so the keeper checks it on its next pass.
    pub valid_until_unix_ms: Option<u64>,
}
pub use options::DownloadOptions;
pub use registry::SourceRegistry;
pub use traits::{revoke_credentials_default, source_scope, ContentSource, PortalAuthMode};
