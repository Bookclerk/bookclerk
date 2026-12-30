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
mod episodes;
mod fetch;
mod options;
mod personal_sync;
mod registry;
mod traits;

pub use bookclerk_storefront::money::money_label;
pub use bookclerk_storefront::{
    audio_extension, default_preferred_language, extension_from_bytes, extension_from_content_type,
    extension_from_url, language_rank, listing, normalize_language, records, AccountMatch,
    CatalogHit, CatalogSearchField, CatalogSearchOpts, CatalogSearchSort, CatalogSortDir,
    ChapterKind, ConfigOptionValue, CreditSale, EntityKind, EntityPage, EntityQuery, ExpandSeed,
    FeedHit, FeedHits, FeedQuery, FetchedPdf, ImportCredentialsOptions, LoginOptions,
    OAuthProgress, OfferTerms, PlainAudioPart, PlainFetch, PriceLookup, PricedAnswer,
    PricedListing, PurchaseHintOpts, Result, ScanOptions, ScanSummary, SignInHttpRequest,
    SignInHttpResponse, SignInRoute, SourceAccount, SourceBrand, SourceConfigOption, SourceError,
    SourceFetch, SourcePurchaseHint, StoreRecords, TimelineCut,
};
pub use episodes::{EpisodeListError, EpisodeQuery, EpisodeShow, ShowAddress, ShowSupport};
pub use fetch::{FetchOptions, FixedScratch, ScratchBudget, ScratchDenied, RESUME_MANIFEST};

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
/// Which parts of an account holder's own state a store reads and writes
/// (the guest's declared `CatalogCapabilities.personalReads` and
/// `personalWrites`). See `docs/adr/store-personal-state.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalStateSupport {
    /// Fields `readPersonalState` answers.
    pub reads: bookclerk_plugin_abi::PersonalFields,
    /// Fields `writePersonalState` saves.
    pub writes: bookclerk_plugin_abi::PersonalFields,
    /// How the store names titles: by product id or by identifiers.
    pub matching: bookclerk_plugin_abi::PersonalMatch,
    /// The scale the store rates on.
    pub rating_scale: bookclerk_plugin_abi::RatingScale,
    /// Whether the store lists the titles the account holder wants to read
    /// (`CatalogCapabilities.wantedTitles`).
    pub wanted_titles: bool,
}

impl PersonalStateSupport {
    /// Whether the store syncs anything at all: it reads or writes a field,
    /// or lists the titles the account holder wants.
    #[must_use]
    pub fn any(&self) -> bool {
        bookclerk_plugin_abi::any_personal_field(&self.reads)
            || bookclerk_plugin_abi::any_personal_field(&self.writes)
            || self.wanted_titles
    }
}

/// One [`ContentSource::read_personal_state`] request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalStateQuery {
    /// Store product ids to read, at most
    /// [`bookclerk_plugin_abi::MAX_PERSONAL_STATE_BATCH`]; empty reads every
    /// title that changed since `sync_token`.
    pub product_ids: Vec<String>,
    /// Token from the previous delta read; empty for a full read.
    pub sync_token: String,
    /// Cursor from the previous page; empty for the first page.
    pub cursor: String,
    /// The fields the host wants.
    pub fields: bookclerk_plugin_abi::PersonalFields,
    /// For a store matched by identifiers: the titles in `product_ids`, in
    /// the same order, with their identifiers. Empty otherwise.
    pub titles: Vec<bookclerk_plugin_abi::PersonalTitleRef>,
}

/// What a store did with one batch of personal-state changes.
#[derive(Debug, Default)]
pub struct PersonalWriteReply {
    /// What happened to each change; a change left out was not answered.
    pub outcomes: Vec<bookclerk_plugin_abi::PersonalWriteOutcome>,
    /// Why the store took no more changes part-way, such as
    /// [`SourceError::RateLimited`] with its wait or a refused sign-in;
    /// `None` when it tried every change. The outcomes still count.
    pub stop: Option<SourceError>,
}

pub use options::DownloadOptions;
pub use personal_sync::{
    sync_first_wanted_titles, sync_personal_state, sync_personal_state_before_play,
    PersonalSyncSummary,
};
pub use registry::SourceRegistry;

/// Each account's refresh lock, by (plugin key, account id).
type RefreshLocks = std::sync::Mutex<
    std::collections::HashMap<(String, String), std::sync::Arc<tokio::sync::Mutex<()>>>,
>;

/// One lock per account (plugin key, account id), process wide.
static ACCOUNT_REFRESH_LOCKS: std::sync::LazyLock<RefreshLocks> =
    std::sync::LazyLock::new(RefreshLocks::default);

/// The lock every caller of [`ContentSource::refresh_credentials`] holds
/// for one account (plugin key, account id) while it refreshes.
///
/// Two refreshes of one account at once both read the same old sign-in;
/// the second result no longer matches the stored one and is thrown away,
/// and a store whose refresh tokens are single-use may revoke the sign-in
/// when the old one is presented twice. A branch keeping an account for two
/// libraries, a metadata provider looking up as the account, and the scans
/// and downloads of this process share this lock, so they take turns. It is
/// the process half of `bookclerk_plugin_host::RefreshLease`; a library
/// lease is the half other nodes see.
#[must_use]
pub fn account_refresh_lock(
    plugin_key: &str,
    account_id: &str,
) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    match ACCOUNT_REFRESH_LOCKS.lock() {
        Ok(mut locks) => std::sync::Arc::clone(
            locks
                .entry((plugin_key.to_string(), account_id.to_string()))
                .or_default(),
        ),
        // A poisoned map only loses the guard; the refresh itself still runs.
        Err(_) => std::sync::Arc::new(tokio::sync::Mutex::new(())),
    }
}
pub use traits::{revoke_credentials_default, source_scope, ContentSource, PortalAuthMode};
