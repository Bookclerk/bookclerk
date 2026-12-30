//! On-demand activation for storefronts.
//!
//! An [`OnDemandSource`] stands in the source registry for one deployed
//! storefront instance whether or not its guest is running. Scans, fetches,
//! sign-ins and catalog calls start the guest; the shared
//! [`Activation`](crate::activation) core stops it after
//! [`STOREFRONT_IDLE_TIMEOUT`] without a call. Every storefront call returns
//! only after its work is done (a fetch hands back files on disk), so a
//! call in flight is all that has to keep the guest up. Credentials a guest
//! refreshes in memory are written back to the host as they change, so a
//! fresh guest starts from the stored ones.
//!
//! Account listing reads the library only and never wakes the guest.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_library::SourceScope;
use bookclerk_source::{
    CatalogHit, CatalogSearchOpts, ContentSource, ExpandSeed, FetchOptions,
    ImportCredentialsOptions, LoginOptions, OAuthProgress, PortalAuthMode, PricedAnswer,
    PurchaseHintOpts, ScanOptions, ScanSummary, SignInHttpRequest, SignInHttpResponse,
    SourceAccount, SourceBrand, SourceConfigOption, SourceError, SourceFetch, SourcePurchaseHint,
};

use crate::activation::{Activation, Busy, Guest, GuestStarter, OnDemandStatus, WakeError};
use crate::{PluginFamily, PluginManifest};

/// How long a storefront stays up after its last call returns.
///
/// Storefront work comes in bursts (a scan pages through a library, an
/// acquire fetches several parts, Discover asks for a page of hints), so
/// the timeout is longer than for trigger-driven plugins.
pub const STOREFRONT_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// True when a storefront deployment of `manifest` may sleep while idle.
///
/// The plugin must belong only to the source family. Python storefronts
/// sleep too, since they start from a stored snapshot.
///
/// # Arguments
///
/// * `manifest` - the installed manifest the deployment spawns.
#[must_use]
pub fn storefront_activates_on_demand(manifest: &PluginManifest) -> bool {
    manifest.families() == [PluginFamily::Source]
}

/// A running storefront guest the proxy forwards to.
pub(crate) trait AwakeSource: ContentSource + Guest {}

impl<T: ContentSource + Guest> AwakeSource for T {}

/// The values a sleeping proxy answers without waking its guest, captured
/// from the guest the deployment first started.
struct Identity {
    /// Storefront id (the session alias).
    id: String,
    /// Provenance-qualified plugin key.
    plugin_key: String,
    /// Deployment instance id.
    plugin_instance_id: String,
    /// Operator-facing name from `describe`.
    display_name: String,
    /// Extra storefront ids from `describe`.
    aliases: &'static [&'static str],
    /// `oauth` or password sign-in.
    portal_auth_mode: PortalAuthMode,
    /// UI brand from `describe`.
    portal_brand: SourceBrand,
    /// Registry sort order.
    sort_key: u32,
    /// Static config options the storefront advertises.
    config_options: &'static [SourceConfigOption],
    /// Whether catalog detail answers ISBN lookups.
    answers_catalog_detail_by_isbn: bool,
    /// The guest resolves an ASIN to a full catalog record.
    answers_catalog_detail_by_asin: bool,
    /// The guest lists what its customers wrote about a book.
    answers_customer_reviews: bool,
    /// Whether catalog detail answers the store's own product ids.
    answers_catalog_detail_by_product_id: bool,
    /// Whether purchase hints price by exact ISBN.
    answers_price_by_isbn: bool,
    /// Whether purchase hints price by exact ASIN.
    answers_price_by_asin: bool,
    /// Whether the store answers quality offers.
    answers_quality_offers: bool,
    /// Whether the store lists series by its own series ids.
    answers_series_listing: bool,
    /// Whether the store lists contributors by its own ids for them.
    answers_contributor_listing: bool,
    /// Whether the store answers a product's related list.
    answers_related_listing: bool,
    /// Whether the store's titles are free to download with no sign-in.
    offers_open_titles: bool,
    /// Whether the store hands back its records of a title without the audio.
    answers_store_records: bool,
    /// Whether the store publishes ranked feeds.
    answers_feeds: bool,
    /// Which parts of an account holder's own state the store reads and writes.
    personal_state: bookclerk_source::PersonalStateSupport,
    /// The declared `[acquire]` pace.
    acquire_pace: bookclerk_library::pacing::AcquirePace,
    /// The declared `[[account_permissions]]`.
    account_permissions: Vec<bookclerk_source::DeclaredAccountPermission>,
}

impl Identity {
    /// Reads every sleep-time answer from a running guest.
    fn of(guest: &dyn AwakeSource, plugin_instance_id: &str) -> Self {
        Self {
            id: guest.id().to_string(),
            plugin_key: guest.plugin_key().to_string(),
            plugin_instance_id: plugin_instance_id.to_string(),
            display_name: guest.display_name().to_string(),
            aliases: guest.aliases(),
            portal_auth_mode: guest.portal_auth_mode(),
            portal_brand: guest.portal_brand(),
            sort_key: guest.sort_key(),
            config_options: guest.config_options(),
            answers_catalog_detail_by_isbn: guest.answers_catalog_detail_by_isbn(),
            answers_catalog_detail_by_asin: guest.answers_catalog_detail_by_asin(),
            answers_customer_reviews: guest.answers_customer_reviews(),
            answers_catalog_detail_by_product_id: guest.answers_catalog_detail_by_product_id(),
            answers_price_by_isbn: guest.answers_price_by_isbn(),
            answers_price_by_asin: guest.answers_price_by_asin(),
            answers_quality_offers: guest.answers_quality_offers(),
            answers_series_listing: guest
                .answers_entity_listing(bookclerk_source::EntityKind::Series),
            answers_contributor_listing: guest
                .answers_entity_listing(bookclerk_source::EntityKind::Contributor),
            answers_related_listing: guest.answers_related_listing(),
            offers_open_titles: guest.offers_open_titles(),
            answers_store_records: guest.answers_store_records(),
            answers_feeds: guest.answers_feeds(),
            personal_state: guest.personal_state_support(),
            acquire_pace: guest.acquire_pace(),
            account_permissions: guest.account_permissions().to_vec(),
        }
    }

    /// Works out every sleep-time answer without a guest, from what the
    /// guest described the last time it ran; the same values
    /// [`crate::ExternalSource`] gives while it runs.
    fn described(
        plugin: &crate::DiscoveredPlugin,
        describe: &bookclerk_plugin_abi::PluginDescribe,
        plugin_instance_id: &str,
    ) -> Self {
        let facts = crate::host::source::SourceFacts::derive(&plugin.manifest, describe);
        Self {
            id: plugin.alias().to_string(),
            plugin_key: plugin.plugin_key().canonical().to_string(),
            plugin_instance_id: plugin_instance_id.to_string(),
            display_name: facts.display_name,
            aliases: facts.aliases,
            portal_auth_mode: facts.auth_mode,
            portal_brand: facts.brand,
            sort_key: facts.sort_key,
            config_options: &[],
            answers_catalog_detail_by_isbn: facts.detail_by_isbn,
            answers_catalog_detail_by_asin: facts.detail_by_asin,
            answers_customer_reviews: facts.customer_reviews,
            answers_catalog_detail_by_product_id: facts.detail_by_product_id,
            answers_price_by_isbn: facts.price_by_isbn,
            answers_price_by_asin: facts.price_by_asin,
            answers_quality_offers: facts.quality_offers,
            answers_series_listing: facts.series_listing,
            answers_contributor_listing: facts.contributor_listing,
            answers_related_listing: facts.related_listing,
            offers_open_titles: facts.open_titles,
            answers_store_records: facts.store_records,
            answers_feeds: facts.feeds,
            personal_state: facts.personal_state,
            acquire_pace: facts.acquire_pace,
            account_permissions: facts.account_permissions,
        }
    }
}

/// Source registry entry that starts its storefront guest on the first call
/// and stops it after the idle timeout without calls.
pub struct OnDemandSource {
    /// Answers given while the guest sleeps.
    identity: Identity,
    /// The running guest, started on a call and stopped when idle.
    activation: Arc<Activation<dyn AwakeSource>>,
}

impl OnDemandSource {
    /// Wraps `guest`, already started by the deployment, and begins the
    /// idle sweep.
    ///
    /// # Arguments
    ///
    /// * `guest` - the running storefront; its answers become the sleep-time identity.
    /// * `plugin_instance_id` - deployment instance the guest serves.
    /// * `starter` - spawns a replacement guest on each wake.
    /// * `idle_timeout` - idle time before the guest is stopped.
    ///
    /// # Returns
    ///
    /// The shared proxy to register in place of the guest.
    pub(crate) fn wrap(
        guest: Arc<dyn AwakeSource>,
        plugin_instance_id: &str,
        starter: Box<dyn GuestStarter<dyn AwakeSource>>,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            identity: Identity::of(guest.as_ref(), plugin_instance_id),
            activation: Activation::start(guest, plugin_instance_id, starter, idle_timeout),
        })
    }

    /// A proxy that starts out asleep: `describe` answers for the guest
    /// until the first call starts it.
    ///
    /// # Arguments
    ///
    /// * `plugin` - the installed storefront.
    /// * `describe` - what its guest answered the last time it ran.
    /// * `plugin_instance_id` - deployment instance the guest serves.
    /// * `starter` - spawns the guest on each wake.
    /// * `idle_timeout` - idle time before the guest is stopped.
    pub(crate) fn asleep(
        plugin: &crate::DiscoveredPlugin,
        describe: &bookclerk_plugin_abi::PluginDescribe,
        plugin_instance_id: &str,
        starter: Box<dyn GuestStarter<dyn AwakeSource>>,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            identity: Identity::described(plugin, describe, plugin_instance_id),
            activation: Activation::asleep(plugin_instance_id, starter, idle_timeout),
        })
    }

    /// Stops the guest now if it has been idle for the timeout.
    ///
    /// # Returns
    ///
    /// True when a running guest was stopped.
    pub async fn sleep_if_idle(&self) -> bool {
        self.activation.sleep_if_idle().await
    }

    /// Marks a call in flight and returns the running guest, starting one
    /// when asleep.
    ///
    /// # Errors
    ///
    /// Returns an error when the proxy is retired or the guest cannot start.
    async fn awake(&self) -> bookclerk_source::Result<(Arc<dyn AwakeSource>, Busy)> {
        self.activation.awake().await.map_err(|err| match err {
            WakeError::Retired => {
                SourceError::api(format!("storefront `{}` was stopped", self.identity.id))
            }
            WakeError::Start(detail) => SourceError::api(format!(
                "storefront `{}` did not start on demand: {detail}",
                self.identity.id
            )),
        })
    }
}

#[async_trait]
impl OnDemandStatus for OnDemandSource {
    fn is_retired(&self) -> bool {
        self.activation.is_retired()
    }

    async fn retire(&self) {
        // A storefront has no stop RPC; dropping the session ends it, so
        // the stop cannot fail.
        let _ = self.activation.retire().await;
    }

    fn is_awake(&self) -> bool {
        self.activation.is_awake()
    }

    fn guest_pid(&self) -> Option<u32> {
        self.activation.guest_pid()
    }

    fn wakes(&self) -> u64 {
        self.activation.wakes()
    }

    fn idle_timeout(&self) -> Duration {
        self.activation.idle_timeout()
    }

    async fn respond_webhook(
        &self,
        request: bookclerk_plugin_abi::WebhookRequest,
    ) -> crate::Result<bookclerk_plugin_abi::WebhookResponse> {
        self.activation.respond_webhook(request).await
    }
}

#[async_trait]
impl ContentSource for OnDemandSource {
    fn id(&self) -> &str {
        &self.identity.id
    }

    fn plugin_key(&self) -> &str {
        &self.identity.plugin_key
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        Some(&self.identity.plugin_instance_id)
    }

    fn guest_pid(&self) -> Option<u32> {
        self.activation.guest_pid()
    }

    fn display_name(&self) -> &str {
        &self.identity.display_name
    }

    fn aliases(&self) -> &'static [&'static str] {
        self.identity.aliases
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        self.identity.portal_auth_mode
    }

    fn portal_brand(&self) -> SourceBrand {
        self.identity.portal_brand
    }

    fn sort_key(&self) -> u32 {
        self.identity.sort_key
    }

    async fn login(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        let (guest, _busy) = self.awake().await?;
        guest.login(scope, opts).await
    }

    async fn login_with_oauth_progress(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> bookclerk_source::Result<SourceAccount> {
        let (guest, _busy) = self.awake().await?;
        guest
            .login_with_oauth_progress(scope, opts, on_progress)
            .await
    }

    async fn sign_in_request(
        &self,
        session_id: &str,
        request: SignInHttpRequest,
    ) -> bookclerk_source::Result<SignInHttpResponse> {
        // The login that started this sign-in holds the guest awake, so this
        // reaches the process that keeps the session.
        let (guest, _busy) = self.awake().await?;
        guest.sign_in_request(session_id, request).await
    }

    async fn import_credentials(
        &self,
        scope: &SourceScope,
        path: &Path,
        opts: ImportCredentialsOptions,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        let (guest, _busy) = self.awake().await?;
        guest.import_credentials(scope, path, opts).await
    }

    async fn revoke_credentials(
        &self,
        scope: &SourceScope,
        account_id: &str,
    ) -> bookclerk_source::Result<()> {
        // Revoking must remove the stored credentials even when no guest can
        // start, as the resident source does after a failed sign-out.
        let (guest, _busy) = match self.awake().await {
            Ok(awake) => awake,
            Err(err) => {
                tracing::warn!(
                    account = %account_id,
                    error = %err,
                    "storefront unavailable for sign-out; deleting stored credentials anyway"
                );
                return bookclerk_source::revoke_credentials_default(scope, account_id).await;
            }
        };
        guest.revoke_credentials(scope, account_id).await
    }

    /// Reads the library's account rows without waking the guest.
    async fn list_accounts(
        &self,
        scope: &SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        crate::host::list_scope_accounts(scope).await
    }

    async fn scan(
        &self,
        scope: &SourceScope,
        opts: ScanOptions,
    ) -> bookclerk_source::Result<ScanSummary> {
        let (guest, _busy) = self.awake().await?;
        guest.scan(scope, opts).await
    }

    async fn fetch_title(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<SourceFetch> {
        let (guest, _busy) = self.awake().await?;
        guest.fetch_title(scope, account_id, title_id, opts).await
    }

    fn answers_store_records(&self) -> bool {
        self.identity.answers_store_records
    }

    async fn fetch_store_records(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::StoreRecords> {
        let (guest, _busy) = self.awake().await?;
        guest
            .fetch_store_records(scope, account_id, title_id, opts)
            .await
    }

    fn config_options(&self) -> &'static [SourceConfigOption] {
        self.identity.config_options
    }

    async fn search_catalog(
        &self,
        opts: &CatalogSearchOpts,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.search_catalog(opts).await
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.catalog_detail(product_id).await
    }

    fn answers_catalog_detail_by_isbn(&self) -> bool {
        self.identity.answers_catalog_detail_by_isbn
    }

    fn answers_catalog_detail_by_asin(&self) -> bool {
        self.identity.answers_catalog_detail_by_asin
    }

    async fn catalog_detail_by_asin(
        &self,
        asin: &str,
        region: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.catalog_detail_by_asin(asin, region).await
    }

    fn answers_customer_reviews(&self) -> bool {
        self.identity.answers_customer_reviews
    }

    async fn customer_reviews(
        &self,
        query: &bookclerk_plugin_abi::ListReviewsParams,
    ) -> bookclerk_source::Result<bookclerk_plugin_abi::CustomerReviews> {
        let (guest, _busy) = self.awake().await?;
        guest.customer_reviews(query).await
    }

    fn answers_catalog_detail_by_product_id(&self) -> bool {
        self.identity.answers_catalog_detail_by_product_id
    }

    fn answers_price_by_isbn(&self) -> bool {
        self.identity.answers_price_by_isbn
    }

    fn answers_price_by_asin(&self) -> bool {
        self.identity.answers_price_by_asin
    }

    fn acquire_pace(&self) -> bookclerk_library::pacing::AcquirePace {
        self.identity.acquire_pace
    }

    fn account_permissions(&self) -> &[bookclerk_source::DeclaredAccountPermission] {
        &self.identity.account_permissions
    }

    fn answers_quality_offers(&self) -> bool {
        self.identity.answers_quality_offers
    }

    fn answers_entity_listing(&self, kind: bookclerk_source::EntityKind) -> bool {
        match kind {
            bookclerk_source::EntityKind::Series => self.identity.answers_series_listing,
            bookclerk_source::EntityKind::Contributor => self.identity.answers_contributor_listing,
        }
    }

    fn answers_related_listing(&self) -> bool {
        self.identity.answers_related_listing
    }

    fn offers_open_titles(&self) -> bool {
        self.identity.offers_open_titles
    }

    async fn list_entity(
        &self,
        query: &bookclerk_source::EntityQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_source::EntityPage>> {
        if !self.answers_entity_listing(query.kind) {
            return Ok(None);
        }
        let (guest, _busy) = self.awake().await?;
        guest.list_entity(query).await
    }

    fn answers_feeds(&self) -> bool {
        self.identity.answers_feeds
    }

    async fn list_feeds(
        &self,
    ) -> bookclerk_source::Result<Vec<bookclerk_plugin_abi::FeedDescriptor>> {
        if !self.identity.answers_feeds {
            return Ok(Vec::new());
        }
        let (guest, _busy) = self.awake().await?;
        guest.list_feeds().await
    }

    async fn read_feed(
        &self,
        query: &bookclerk_source::FeedQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_source::FeedHits>> {
        if !self.identity.answers_feeds {
            return Ok(None);
        }
        let (guest, _busy) = self.awake().await?;
        guest.read_feed(query).await
    }

    fn personal_state_support(&self) -> bookclerk_source::PersonalStateSupport {
        self.identity.personal_state.clone()
    }

    async fn read_personal_state(
        &self,
        scope: &SourceScope,
        account_id: &str,
        query: &bookclerk_source::PersonalStateQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_plugin_abi::ReadPersonalStateResult>> {
        if !self.identity.personal_state.any() {
            return Ok(None);
        }
        let (guest, _busy) = self.awake().await?;
        guest.read_personal_state(scope, account_id, query).await
    }

    async fn write_personal_state(
        &self,
        scope: &SourceScope,
        account_id: &str,
        changes: &[bookclerk_plugin_abi::PersonalStateChange],
    ) -> bookclerk_source::Result<bookclerk_source::PersonalWriteReply> {
        if !self.identity.personal_state.any() {
            return Ok(bookclerk_source::PersonalWriteReply::default());
        }
        let (guest, _busy) = self.awake().await?;
        guest.write_personal_state(scope, account_id, changes).await
    }

    async fn list_wanted_titles(
        &self,
        scope: &SourceScope,
        account_id: &str,
        cursor: &str,
    ) -> bookclerk_source::Result<Option<bookclerk_plugin_abi::WantedTitles>> {
        if !self.identity.personal_state.wanted_titles {
            return Ok(None);
        }
        let (guest, _busy) = self.awake().await?;
        guest.list_wanted_titles(scope, account_id, cursor).await
    }

    async fn quality_offers(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_ids: &[String],
        download: &bookclerk_source::DownloadOptions,
    ) -> bookclerk_source::Result<Vec<Option<bookclerk_library::quality::StreamQuality>>> {
        let (guest, _busy) = self.awake().await?;
        guest
            .quality_offers(scope, account_id, title_ids, download)
            .await
    }

    async fn refresh_credentials(
        &self,
        scope: &SourceScope,
        account_id: &str,
        within: Duration,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CredentialRefresh>> {
        // The caller holds the account's lease, which must outlast this wait.
        let (guest, _busy) = tokio::time::timeout(crate::host::WAKE_LIMIT, self.awake())
            .await
            .map_err(|_| {
                SourceError::api(format!(
                    "storefront `{}` took too long to start for a sign-in refresh",
                    self.identity.id
                ))
            })??;
        guest.refresh_credentials(scope, account_id, within).await
    }

    async fn catalog_detail_by_isbn(
        &self,
        isbn: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.catalog_detail_by_isbn(isbn).await
    }

    async fn expand_candidates(
        &self,
        seed: &ExpandSeed,
        limit: usize,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.expand_candidates(seed, limit).await
    }

    async fn related_listing(
        &self,
        seed: &ExpandSeed,
        limit: usize,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.related_listing(seed, limit).await
    }

    async fn purchase_hint(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
        let (guest, _busy) = self.awake().await?;
        guest.purchase_hint(opts).await
    }

    async fn purchase_hints(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_source::Result<Vec<Option<SourcePurchaseHint>>> {
        let (guest, _busy) = self.awake().await?;
        guest.purchase_hints(opts).await
    }

    async fn purchase_hint_answers(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_source::Result<Vec<PricedAnswer>> {
        let (guest, _busy) = self.awake().await?;
        guest.purchase_hint_answers(opts).await
    }

    async fn list_deals(&self, limit: usize) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let (guest, _busy) = self.awake().await?;
        guest.list_deals(limit).await
    }
}

#[cfg(test)]
#[path = "on_demand_source_tests.rs"]
mod tests;
