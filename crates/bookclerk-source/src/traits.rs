//! [`ContentSource`] trait — the host-facing contract for storefront plugins.
//!
//! # Audience
//!
//! Source plugin authors and host registration / job code.

use std::path::Path;

use async_trait::async_trait;
use bookclerk_library::{LibraryStore, SourceScope};

use crate::SourceBrand;
use crate::{
    CatalogHit, CatalogSearchOpts, EntityKind, EntityPage, EntityQuery, ExpandSeed, FeedHits,
    FeedQuery, FetchOptions, ImportCredentialsOptions, LoginOptions, OAuthProgress, PricedAnswer,
    PurchaseHintOpts, ScanOptions, ScanSummary, SignInHttpRequest, SignInHttpResponse,
    SourceAccount, SourceConfigOption, SourceFetch, SourcePurchaseHint, StoreRecords,
};
use crate::{Result, SourceError};

/// One outside service a storefront may ask an account's owner to allow, in
/// the plugin's own words (`[[account_permissions]]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredAccountPermission {
    /// Key the guest names in its errors and the owner's answer is kept
    /// under.
    pub key: bookclerk_plugin_abi::PermissionKey,
    /// What the service is for, as a heading.
    pub title: String,
    /// What the service would be sent, for the account's owner.
    pub description: String,
}

/// How the connect portal authenticates this source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalAuthMode {
    /// Browser / QR OAuth (Audible).
    Oauth,
    /// Username + password form.
    Password,
    /// No sign-in at all: a catalog-only storefront (feeds, search) that
    /// patrons never connect an account to.
    None,
}

impl PortalAuthMode {
    /// Wire / portal id (`oauth`, `password` or `none`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oauth => "oauth",
            Self::Password => "password",
            Self::None => "none",
        }
    }

    /// Whether patrons can connect an account to the storefront at all.
    #[must_use]
    pub fn connects_accounts(self) -> bool {
        match self {
            Self::Oauth | Self::Password => true,
            Self::None => false,
        }
    }
}

/// Pluggable audiobook storefront (auth, scan, fetch, catalog).
///
/// Plugins own their id, brand, auth mode, and config parsing. Hosts register
/// concrete crates at startup and talk only through this trait.
///
/// All credential and library mutations go through [`SourceScope`], which
/// forces `source` / `provider` to this plugin's id. First-party in-repo
/// adapters and third-party JSON-RPC plugins share the same scope rules.
#[async_trait]
pub trait ContentSource: Send + Sync {
    /// Display / CLI alias (`audible`, `libro`, …). Globally unique within one
    /// installation; durable identity is [`Self::plugin_key`].
    fn id(&self) -> &str;

    /// Provenance-qualified PluginKey when this adapter is an external guest.
    ///
    /// Defaults to [`Self::id`] for in-crate test doubles.
    fn plugin_key(&self) -> &str {
        self.id()
    }

    /// Plugin instance that owns this deployed source.
    ///
    /// `None` for transitional startup and in-crate adapters, which stay
    /// addressable by [`Self::plugin_key`] and [`Self::id`]. Two deployed
    /// instances of one key each return their own id.
    fn plugin_instance_id(&self) -> Option<&str> {
        None
    }

    /// Native guest pid when this process spawned the source.
    ///
    /// `None` for in-process adapters and sources that have not recorded a pid.
    fn guest_pid(&self) -> Option<u32> {
        None
    }

    /// Human-facing store name for UI / logs.
    fn display_name(&self) -> &str {
        self.id()
    }

    /// Alternate ids accepted by CLI / config (`libro.fm`, `ga`, …).
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    /// Connect-portal auth mode.
    fn portal_auth_mode(&self) -> PortalAuthMode;

    /// Portal button brand (colors + favicon).
    fn portal_brand(&self) -> SourceBrand;

    /// Stable sort key for registry listing (lower first).
    fn sort_key(&self) -> u32 {
        100
    }

    /// Authenticate and persist credentials via [`SourceScope`].
    async fn login(&self, scope: &SourceScope, opts: LoginOptions) -> Result<SourceAccount>;

    /// Interactive OAuth login with progress (URL / waiting).
    ///
    /// Default: ignores progress and calls [`Self::login`]. OAuth sources
    /// (Audible, external guests with `login.start`) override this.
    async fn login_with_oauth_progress(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> Result<SourceAccount> {
        let _ = on_progress;
        self.login(scope, opts).await
    }

    /// Answers one browser request of a sign-in this source serves on the
    /// library's origin, for the `session_id` a
    /// [`OAuthProgress::LoginUrl`] named.
    ///
    /// # Errors
    ///
    /// The default answers that the source serves no browser sign-in.
    async fn sign_in_request(
        &self,
        session_id: &str,
        request: SignInHttpRequest,
    ) -> Result<SignInHttpResponse> {
        let _ = (session_id, request);
        Err(SourceError::api(format!(
            "source `{}` serves no browser sign-in",
            self.id()
        )))
    }

    /// Import credentials from a file (auth JSON, Libation export, …).
    ///
    /// Default: unsupported. Audible implements auth-file / Libation / mkb79.
    async fn import_credentials(
        &self,
        scope: &SourceScope,
        path: &Path,
        opts: ImportCredentialsOptions,
    ) -> Result<Vec<SourceAccount>> {
        let _ = (scope, path, opts);
        Err(SourceError::api(format!(
            "credential import is not supported for source `{}`",
            self.id()
        )))
    }

    /// Delete stored credentials for `account_id` (books / account rows kept).
    ///
    /// Default: removes `{account}.plugin.auth`, any other `source_auth` secrets
    /// for the account, and common legacy name patterns.
    async fn revoke_credentials(&self, scope: &SourceScope, account_id: &str) -> Result<()> {
        revoke_credentials_default(scope, account_id).await
    }

    /// List accounts for this plugin (scope filters by source id).
    async fn list_accounts(&self, scope: &SourceScope) -> Result<Vec<SourceAccount>>;

    /// Sync library rows using scoped credentials / upserts.
    async fn scan(&self, scope: &SourceScope, opts: ScanOptions) -> Result<ScanSummary>;

    /// Fetch everything needed to acquire one title (no storage writes).
    ///
    /// `title_id` is the source-native product id (Audible ASIN or Libro ISBN).
    /// Auth is loaded through `scope`.
    async fn fetch_title(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> Result<SourceFetch>;

    /// Whether [`Self::fetch_store_records`] answers: the store hands back
    /// its own records of a title without the audio (the guest's declared
    /// `CatalogCapabilities.storeRecords`).
    ///
    /// Default: `false`, so a title whose records only the store has is
    /// downloaded whole.
    fn answers_store_records(&self) -> bool {
        false
    }

    /// Fetches only the store's own records of a title: its catalog record
    /// when `opts.download.save_metadata_json`, and the account's clips and
    /// bookmarks when `opts.download.download_clips_bookmarks`.
    ///
    /// The audio comes from somewhere else (a copy the library holds), so
    /// none is downloaded. The files lie in a folder under
    /// `opts.cache_dir`, which the caller removes.
    ///
    /// # Returns
    ///
    /// The records' files; one the store does not have is `None`, and so is
    /// one that failed while the other arrived.
    ///
    /// # Errors
    ///
    /// Returns the source's error when no record arrived because the store
    /// did not answer, and [`SourceError::RateLimited`] whenever it asked
    /// to slow down. The
    /// default answers that the source has no such fetch.
    async fn fetch_store_records(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> Result<StoreRecords> {
        let _ = (scope, account_id, title_id, opts);
        Err(SourceError::api(format!(
            "source `{}` does not hand back store records without the audio",
            self.id()
        )))
    }

    /// Source-native `[sources.<id>]` knobs for config / UI discovery.
    fn config_options(&self) -> &'static [SourceConfigOption] {
        &[]
    }

    /// Public catalog typeahead / search (no account required).
    ///
    /// Default: empty. Discover aggregates hits across registered sources.
    async fn search_catalog(&self, opts: &CatalogSearchOpts) -> Result<Vec<CatalogHit>> {
        let _ = opts;
        Ok(Vec::new())
    }

    /// Fetch rich bibliographic metadata for one catalog product (no account).
    ///
    /// Default: none. Used when search/expand hits are lean (e.g. HTML scrape)
    /// and a title detail dialog needs narrator, runtime, description, etc.
    ///
    /// # Errors
    ///
    /// Returns the source's error when it could not answer (an external
    /// guest's failed call included); `Ok(None)` means the store answered
    /// with no record this host accepts (none listed, or one whose media
    /// the guest did not declare).
    async fn catalog_detail(&self, product_id: &str) -> Result<Option<CatalogHit>> {
        let _ = product_id;
        Ok(None)
    }

    /// Whether [`Self::catalog_detail`] resolves this source's own product ids
    /// (the ids its search, expand and deals hits carry) to a full record:
    /// the guest's declared `CatalogCapabilities.detailByProductId`.
    ///
    /// Catalog search and title dialogs ask a source for an edition it listed
    /// only when this is `true`, so a source without a detail lookup is never
    /// woken for one. Default: `false`.
    fn answers_catalog_detail_by_product_id(&self) -> bool {
        false
    }

    /// Whether [`Self::catalog_detail_by_isbn`] resolves any audiobook ISBN to
    /// a full record (the guest's declared `CatalogCapabilities.detailByIsbn`).
    ///
    /// Catalog search asks every source that returns `true` to fill lean
    /// result rows from other stores, instead of naming one storefront.
    /// Default: `false`.
    fn answers_catalog_detail_by_isbn(&self) -> bool {
        false
    }

    /// Full catalog record for an ISBN, from a source that declares
    /// [`Self::answers_catalog_detail_by_isbn`].
    ///
    /// Default: [`Self::catalog_detail`] with the ISBN as the product id.
    ///
    /// # Errors
    ///
    /// Returns the source's error, including an external guest's failed
    /// call, so a caller can tell a store that did not answer from one
    /// that answered with no accepted record; callers that only gap-fill
    /// soft-fail on it themselves.
    async fn catalog_detail_by_isbn(&self, isbn: &str) -> Result<Option<CatalogHit>> {
        self.catalog_detail(isbn).await
    }

    /// Whether this store knows its books by Amazon ASIN (the guest's
    /// declared `CatalogCapabilities.detailByAsin`):
    /// [`Self::catalog_detail_by_asin`] resolves any of them, and the hits
    /// of [`Self::search_catalog`] name theirs.
    ///
    /// The host then asks this store, beside the metadata providers, for
    /// the ASIN of a book another store sold, and for its readers' rating of
    /// a book known by ASIN. Default: `false`.
    fn answers_catalog_detail_by_asin(&self) -> bool {
        false
    }

    /// Full catalog record for an ASIN in one marketplace, from a source
    /// that declares [`Self::answers_catalog_detail_by_asin`].
    ///
    /// # Arguments
    ///
    /// * `asin` - The Amazon ASIN.
    /// * `region` - Marketplace code (`us`, `uk`, …).
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the call fails. The default answers
    /// `Ok(None)`.
    async fn catalog_detail_by_asin(&self, asin: &str, region: &str) -> Result<Option<CatalogHit>> {
        let _ = (asin, region);
        Ok(None)
    }

    /// Whether [`Self::customer_reviews`] answers what the store's customers
    /// wrote about a book (the guest's declared
    /// `CatalogCapabilities.customerReviews`).
    ///
    /// Default: `false`, so the store is never asked.
    fn answers_customer_reviews(&self) -> bool {
        false
    }

    /// One page of what the store's customers wrote about a book.
    ///
    /// # Arguments
    ///
    /// * `query` - The book, marketplace, page and order.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the call or its reply fails. The default
    /// answers an empty page.
    async fn customer_reviews(
        &self,
        query: &bookclerk_plugin_abi::ListReviewsParams,
    ) -> Result<bookclerk_plugin_abi::CustomerReviews> {
        let _ = query;
        Ok(bookclerk_plugin_abi::CustomerReviews::default())
    }

    /// Expand related / series / author candidates from a taste seed.
    ///
    /// Default: empty. `limit` caps returned hits (sources may also budget HTTP).
    async fn expand_candidates(&self, seed: &ExpandSeed, limit: usize) -> Result<Vec<CatalogHit>> {
        let _ = (seed, limit);
        Ok(Vec::new())
    }

    /// The related list of one of this store's own products: what
    /// [`Self::expand_candidates`] answers a seed that names only
    /// `seed.product_id`, with a failed call kept as an error (the store's
    /// "slow down" as [`crate::SourceError::RateLimited`]) instead of an
    /// empty answer, so a caller can tell a failure from an empty list.
    ///
    /// Default: [`Self::expand_candidates`].
    ///
    /// # Errors
    ///
    /// Returns the call's failure.
    async fn related_listing(&self, seed: &ExpandSeed, limit: usize) -> Result<Vec<CatalogHit>> {
        self.expand_candidates(seed, limit).await
    }

    /// Resolve a purchase / catalog URL (optionally with live price).
    ///
    /// Default: none.
    async fn purchase_hint(&self, opts: &PurchaseHintOpts) -> Result<Option<SourcePurchaseHint>> {
        let _ = opts;
        Ok(None)
    }

    /// Resolve purchase hints for several titles in one call, one answer
    /// per query in order.
    ///
    /// Default: [`Self::purchase_hint`] for each query, stopping at the
    /// first error. A store whose catalog prices many products per request
    /// overrides this to make one request. A [`SourceError::RateLimited`]
    /// error applies to the whole batch.
    ///
    /// # Errors
    ///
    /// Returns the first query's error.
    async fn purchase_hints(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> Result<Vec<Option<SourcePurchaseHint>>> {
        let mut out = Vec::with_capacity(opts.len());
        for query in opts {
            out.push(self.purchase_hint(query).await?);
        }
        Ok(out)
    }

    /// Whether [`Self::purchase_hint_answers`] prices a query with
    /// `lookup = PriceLookup::Isbn` by that exact ISBN (the guest's
    /// declared `CatalogCapabilities.priceByIsbn`).
    ///
    /// Default: `false`, so the host never sends ISBN lookups.
    fn answers_price_by_isbn(&self) -> bool {
        false
    }

    /// Whether [`Self::purchase_hint_answers`] prices a query with
    /// `lookup = PriceLookup::Asin` by that exact ASIN (the guest's
    /// declared `CatalogCapabilities.priceByAsin`).
    ///
    /// Default: `false`, so the host never sends ASIN lookups.
    fn answers_price_by_asin(&self) -> bool {
        false
    }

    /// How fast the host may download from one store account of this
    /// storefront when it starts the downloads itself (the manifest's
    /// `[acquire]` table; see `bookclerk_library::pacing`).
    ///
    /// Default: no budget, no gap, the host's default cool-down.
    fn acquire_pace(&self) -> bookclerk_library::pacing::AcquirePace {
        bookclerk_library::pacing::AcquirePace::default()
    }

    /// The outside services this storefront may ask an account's owner to
    /// allow (the manifest's `[[account_permissions]]`).
    ///
    /// Default: none.
    fn account_permissions(&self) -> &[DeclaredAccountPermission] {
        &[]
    }

    /// [`Self::purchase_hints`] with each query's title-search records
    /// ([`PricedAnswer::records`]) and whether the store finished looking it
    /// up ([`PricedAnswer::incomplete`]), one answer per query in order.
    ///
    /// Default: [`Self::purchase_hints`] with no records, so a caller falls
    /// back to the store's own pick. External guests override this to pass
    /// the records a `PriceLookup::Title` query returned.
    ///
    /// # Errors
    ///
    /// As [`Self::purchase_hints`].
    async fn purchase_hint_answers(&self, opts: &[PurchaseHintOpts]) -> Result<Vec<PricedAnswer>> {
        Ok(self
            .purchase_hints(opts)
            .await?
            .into_iter()
            .map(PricedAnswer::from)
            .collect())
    }

    /// Whether [`Self::list_entity`] answers `kind` by this store's own ids
    /// (the guest's declared `CatalogCapabilities.seriesListing` /
    /// `contributorListing`).
    ///
    /// Default: `false`, so the catalog fill never asks the store.
    fn answers_entity_listing(&self, kind: EntityKind) -> bool {
        let _ = kind;
        false
    }

    /// Whether [`Self::expand_candidates`], sent a seed that names only one
    /// of this store's own product ids, answers that product's related list
    /// and nothing else (the guest's declared
    /// `CatalogCapabilities.relatedListing`).
    ///
    /// Default: `false`, so the catalog fill never asks the store for a
    /// related list.
    fn answers_related_listing(&self) -> bool {
        false
    }

    /// Whether every title the store lists is free to download with no
    /// sign-in, so a patron adds one straight from its catalog record (the
    /// guest's declared `CatalogCapabilities.openTitles`).
    ///
    /// Default: `false`.
    fn offers_open_titles(&self) -> bool {
        false
    }

    /// Whether the library can get books from this store: patrons connect
    /// an account to it, or its titles are open
    /// ([`Self::offers_open_titles`]). A store that does neither only
    /// publishes lists.
    fn sells_titles(&self) -> bool {
        self.portal_auth_mode().connects_accounts() || self.offers_open_titles()
    }

    /// One page of the books the store lists for a series or contributor,
    /// by the store's own id (`listSeries` / `listContributor`).
    ///
    /// Default: `Ok(None)` (the store lists no entities).
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the call or its reply fails.
    async fn list_entity(&self, query: &EntityQuery) -> Result<Option<EntityPage>> {
        let _ = query;
        Ok(None)
    }

    /// Whether [`Self::quality_offers`] answers which stream an account
    /// would download today (the guest's declared
    /// `CatalogCapabilities.qualityOffers`).
    ///
    /// Default: `false`, so the quality-upgrade check skips the store.
    fn answers_quality_offers(&self) -> bool {
        false
    }

    /// The stream `account_id` would download for each of `title_ids` (the
    /// store's product ids) today with `download`'s fetch options, one
    /// answer per id in order; `None` where the store could not say.
    /// Nothing is licensed or downloaded.
    ///
    /// Default: no answers.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the credentials cannot be read or the
    /// call or its reply fails; either applies to the whole batch.
    async fn quality_offers(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_ids: &[String],
        download: &crate::DownloadOptions,
    ) -> Result<Vec<Option<bookclerk_library::quality::StreamQuality>>> {
        let _ = (scope, account_id, download);
        Ok(vec![None; title_ids.len()])
    }

    /// Refreshes `account_id`'s stored sign-in now when its access token
    /// expires within `within`, storing what the store handed back
    /// (`ContentSource.refreshCredentials`).
    ///
    /// The caller holds the account's refresh lease
    /// (`bookclerk_plugin_host::RefreshLease`), which keeps two refreshes
    /// from presenting one rotating refresh token twice.
    ///
    /// Default: `Ok(None)` (the storefront cannot refresh on request).
    ///
    /// # Returns
    ///
    /// `None` when the storefront does not refresh on request or no
    /// credentials are stored; otherwise what the refresh did.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::Auth`] when the store refused the sign-in, or
    /// another error when the credentials cannot be read or stored or the
    /// call fails.
    async fn refresh_credentials(
        &self,
        scope: &SourceScope,
        account_id: &str,
        within: std::time::Duration,
    ) -> Result<Option<crate::CredentialRefresh>> {
        let _ = (scope, account_id, within);
        Ok(None)
    }

    /// Whether the storefront publishes ranked feeds (the guest's declared
    /// `CatalogCapabilities.feeds`).
    ///
    /// Default: `false`, so the feed refresh never asks the store.
    fn answers_feeds(&self) -> bool {
        false
    }

    /// The feeds the storefront publishes (`listFeeds`), validated.
    ///
    /// Default: no feeds.
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the call fails or its reply breaks the
    /// feed limits.
    async fn list_feeds(&self) -> Result<Vec<bookclerk_plugin_abi::FeedDescriptor>> {
        Ok(Vec::new())
    }

    /// One page of a feed (`readFeed`), validated: ranks never go down,
    /// the cursor moves, and every hit is inside the declared media.
    ///
    /// Default: `Ok(None)` (the store publishes no feeds).
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the call fails or its reply breaks the
    /// feed limits.
    async fn read_feed(&self, query: &FeedQuery) -> Result<Option<FeedHits>> {
        let _ = query;
        Ok(None)
    }

    /// Which parts of an account holder's own state the store reads and
    /// writes.
    ///
    /// Default: none, so the personal-state sync never asks the store.
    fn personal_state_support(&self) -> crate::PersonalStateSupport {
        crate::PersonalStateSupport::default()
    }

    /// `account_id`'s holder's own state on the store
    /// (`readPersonalState`), validated against the request.
    ///
    /// Default: `Ok(None)` (the store reads no personal state).
    ///
    /// # Errors
    ///
    /// Returns [`SourceError::RateLimited`] when the store asked to slow
    /// down, and another error when the credentials cannot be read, the
    /// call fails, or its reply breaks the personal-state limits.
    async fn read_personal_state(
        &self,
        scope: &SourceScope,
        account_id: &str,
        query: &crate::PersonalStateQuery,
    ) -> Result<Option<bookclerk_plugin_abi::ReadPersonalStateResult>> {
        let _ = (scope, account_id, query);
        Ok(None)
    }

    /// Saves `changes` as `account_id`'s holder's own state on the store
    /// (`writePersonalState`): one outcome per change, validated, and why
    /// the store stopped when it stopped part-way.
    ///
    /// Default: no outcomes (the store writes no personal state).
    ///
    /// # Errors
    ///
    /// As [`Self::read_personal_state`]; an error applies to the whole
    /// batch, so the store saved none of it.
    async fn write_personal_state(
        &self,
        scope: &SourceScope,
        account_id: &str,
        changes: &[bookclerk_plugin_abi::PersonalStateChange],
    ) -> Result<crate::PersonalWriteReply> {
        let _ = (scope, account_id, changes);
        Ok(crate::PersonalWriteReply::default())
    }

    /// One page of the titles `account_id`'s holder wants to read
    /// (`listWantedTitles`), validated.
    ///
    /// # Arguments
    ///
    /// * `scope` - The storefront's scope over the library.
    /// * `account_id` - The store account.
    /// * `cursor` - Cursor from the previous page; empty for the first.
    ///
    /// # Returns
    ///
    /// The page, or `None` when the store lists none or the account has no
    /// sign-in here. Default: `None`.
    ///
    /// # Errors
    ///
    /// As [`Self::read_personal_state`].
    async fn list_wanted_titles(
        &self,
        scope: &SourceScope,
        account_id: &str,
        cursor: &str,
    ) -> Result<Option<bookclerk_plugin_abi::WantedTitles>> {
        let _ = (scope, account_id, cursor);
        Ok(None)
    }

    /// Current deals / promos for discovery shelves.
    ///
    /// Default: empty.
    async fn list_deals(&self, limit: usize) -> Result<Vec<CatalogHit>> {
        let _ = limit;
        Ok(Vec::new())
    }
}

/// Opens the [`SourceScope`] for `source`: rows are isolated by its
/// [`ContentSource::plugin_key`] and labelled with its [`ContentSource::id`].
///
/// Every instance of one plugin shares this scope; accounts are not tied
/// to a plugin instance.
#[must_use]
pub fn source_scope(library: &LibraryStore, source: &dyn ContentSource) -> SourceScope {
    library.scope(source.plugin_key(), source.id())
}

/// Shared revoke path for plugins that seal as `.plugin.auth` (and legacy names).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn revoke_credentials_default(scope: &SourceScope, account_id: &str) -> Result<()> {
    let plugin_name = format!("{account_id}.plugin.auth");
    let _ = scope.delete_source_auth(account_id, &plugin_name).await;

    for suffix in [
        ".libro.auth",
        ".chirp.auth",
        ".graphicaudio.auth",
        ".plugin.auth",
    ] {
        let name = format!("{account_id}{suffix}");
        let _ = scope.delete_source_auth(account_id, &name).await;
    }

    if let Ok(secrets) = scope.list_source_auth().await {
        for secret in secrets {
            if secret.account_id.as_deref() == Some(account_id) {
                let _ = scope.delete_source_auth(account_id, &secret.name).await;
            }
        }
    }

    Ok(())
}
