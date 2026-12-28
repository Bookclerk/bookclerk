//! Pluggable outbound integration trait.
//!
//! Required methods cover identity, lifecycle, outbox event delivery, and
//! health. Optional
//! capabilities (credential login, library scan, listening sync, metadata) default off —
//! override only when the adapter can provide them. Ranking / discovery never
//! call adapter clients; they read the generic `listening_progress` table after
//! hosts sync via [`Integration::sync_listening_progress`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_library::LibraryStore;
use bookclerk_plugin_abi::{
    AiModelList, AiRunOk, AiRunParams, DomainEvent, EventResult, MetadataChapters,
    MetadataChaptersParams, MetadataEditions, MetadataEditionsParams, MetadataLookupParams,
    MetadataPassages, MetadataPassagesParams, MetadataPerson, MetadataPersonParams, MetadataRecord,
    MetadataSearchParams, QueueBatch, QueueResult,
};

use crate::brand::Brand;
use crate::error::{IntegrationError, Result};
use crate::types::{ExternalUser, FetchedMedia, IntegrationHealth};

/// Declared `[[queues.consumers]]` row (mirrors `plugin.toml`): the queue the
/// integration's `queue(batch)` trigger consumes and its redelivery policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueSubscription {
    /// Queue name.
    pub queue: String,
    /// Redeliveries before a message is dead-lettered.
    pub max_retries: u32,
    /// Queue that receives a copy once `max_retries` is exhausted.
    pub dead_letter_queue: Option<String>,
    /// Seconds a retried message waits when the consumer names no delay.
    pub retry_delay_secs: u32,
    /// Seconds a due message may wait unleased before the host expires it;
    /// `None` uses the host default.
    pub message_retention_secs: Option<u32>,
}

/// Declared durable `onEvent` subscription (mirrors `plugin.toml`).
#[derive(Debug, Clone, PartialEq)]
pub struct EventSubscription {
    /// Event type (`book_acquired`).
    pub event_type: String,
    /// Schema versions this guest can consume.
    pub schema_versions: Vec<u32>,
    /// Whether `EventResult::Suspended` is advertised for this type.
    pub supports_suspend: bool,
    /// Concurrency class copied onto deliveries (default `"network"`).
    pub resource_class: String,
    /// Optional host-owned payload object filter (top-level key equality).
    pub filter: Option<serde_json::Value>,
    /// Seconds a due delivery may wait unleased before the host expires it;
    /// `None` uses the host default.
    pub message_retention_secs: Option<u32>,
    /// Whether the integration may learn who an event is about; its filter
    /// is matched without that otherwise.
    pub identity: bool,
    /// Plugin keys whose events are accepted; empty accepts any publisher.
    pub from: Vec<String>,
}

impl EventSubscription {
    /// Type + schema subscription with the default `network` resource class.
    #[must_use]
    pub fn new(event_type: impl Into<String>, schema_versions: Vec<u32>) -> Self {
        Self {
            event_type: event_type.into(),
            schema_versions,
            supports_suspend: false,
            resource_class: "network".into(),
            filter: None,
            message_retention_secs: None,
            identity: false,
            from: Vec::new(),
        }
    }
}

/// One fire of a `[triggers] crons` schedule, as the host delivers it to
/// the `scheduled(controller)` trigger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledInvocation {
    /// The schedule that fired (normalized source is the handler's `cron`).
    pub cron: bookclerk_plugin_manifest::CronSchedule,
    /// Fire time in Unix milliseconds (a whole UTC minute): the handler's
    /// `scheduledTime`. Retries of one fire keep it.
    pub scheduled_time_ms: i64,
    /// Durable job id of this fire; stable across retries.
    pub job_id: String,
    /// Failure attempt, starting at 1.
    pub attempt: u32,
    /// Lease expiry hint in Unix milliseconds; the host fence is
    /// authoritative.
    pub deadline_unix_ms: u64,
}

/// Future an [`OnExternalUser`] hook returns: it resolves once the user is
/// durably accepted (its claim ticket minted), or with the failure.
pub type ExternalUserAccepted =
    std::pin::Pin<Box<dyn std::future::Future<Output = crate::Result<()>> + Send>>;

/// Daemon hook for an observed external user (claim minting).
///
/// A remote library poll acknowledges a user only after its hook resolved
/// `Ok`, so a user whose ticket could not be minted stays pending on the
/// guest and is handed over again on the next poll.
pub type OnExternalUser = Arc<dyn Fn(ExternalUser) -> ExternalUserAccepted + Send + Sync>;

/// Context passed when starting background watchers.
#[derive(Clone, Default)]
pub struct IntegrationContext {
    /// Optional callback when an external user is observed (claim minting).
    pub on_external_user: Option<OnExternalUser>,
}

/// Downstream consumer of acquired books / identity signals (e.g. Audiobookshelf).
#[async_trait]
pub trait Integration: Send + Sync {
    /// Display / CLI alias (`audiobookshelf`, …). Globally unique within one
    /// installation; durable identity is [`Self::plugin_key`].
    fn id(&self) -> &str;

    /// Provenance-qualified PluginKey when this adapter is an external guest.
    ///
    /// Defaults to [`Self::id`] for in-crate test doubles.
    fn plugin_key(&self) -> &str {
        self.id()
    }

    /// Plugin instance that owns this deployed integration.
    ///
    /// `None` for transitional startup and in-crate adapters. Two deployed
    /// instances of one key each return their own id. Reload keeps a session
    /// only when this id is a present deployment.
    fn plugin_instance_id(&self) -> Option<&str> {
        None
    }

    /// Human-facing name for portal / CLI (defaults to [`Self::id`]).
    fn display_name(&self) -> &str {
        self.id()
    }

    /// Start background tasks (user watchers, etc.).
    async fn start(&self, ctx: IntegrationContext) -> Result<()>;

    /// Stop background tasks started by [`Self::start`].
    ///
    /// Default: no-op. Implementations that spawn poll loops should cancel them
    /// idempotently so config reload can replace the registry safely.
    async fn stop(&self) -> Result<()> {
        Ok(())
    }

    /// Deliver one versioned outbox [`DomainEvent`] and return a durable
    /// [`EventResult`].
    ///
    /// Delivery is at-least-once: consume idempotently on
    /// [`DomainEvent::deduplication_key`]. Return `Reject` for event types or
    /// schema versions this integration does not understand, `Retry` for
    /// transient downstream failures, and `Ack` once the effect is durable.
    /// Returning `Err` is treated like a retryable transport failure.
    async fn deliver_domain_event(&self, event: DomainEvent) -> Result<EventResult>;

    /// Like [`Self::deliver_domain_event`], aborting when `cancel` is set (fence loss).
    ///
    /// # Errors
    ///
    /// Returns [`IntegrationError::Message`] `"fence lost"` when `cancel` is set,
    /// or whatever [`Self::deliver_domain_event`] returns.
    async fn deliver_domain_event_cancelable(
        &self,
        event: DomainEvent,
        cancel: Arc<AtomicBool>,
    ) -> Result<EventResult> {
        tokio::select! {
            biased;
            () = wait_cancel_flag(Arc::clone(&cancel)) => {
                Err(IntegrationError::message("fence lost"))
            }
            result = self.deliver_domain_event(event) => result,
        }
    }

    /// Durable outbox subscriptions. Empty means this integration is not a subscriber.
    fn event_subscriptions(&self) -> Vec<EventSubscription> {
        Vec::new()
    }

    /// Declared `[[queues.consumers]]` rows. Empty means this integration
    /// consumes no plugin-owned queue.
    fn queue_subscriptions(&self) -> Vec<QueueSubscription> {
        Vec::new()
    }

    /// Declared `[triggers] crons` schedules. Empty means this integration
    /// has no `scheduled(controller)` trigger.
    fn cron_schedules(&self) -> Vec<bookclerk_plugin_manifest::CronSchedule> {
        Vec::new()
    }

    /// Run one cron fire through the `scheduled(controller)` trigger,
    /// aborting when `cancel` is set (fence loss or operator cancel).
    ///
    /// # Errors
    ///
    /// Returns an error when the handler throws or the call fails; the host
    /// retries the fire with backoff. The default returns
    /// [`IntegrationError::Message`] because the integration declares no
    /// crons.
    async fn run_scheduled_cancelable(
        &self,
        invocation: ScheduledInvocation,
        _cancel: Arc<AtomicBool>,
    ) -> Result<()> {
        Err(IntegrationError::message(format!(
            "integration declares no cron `{}`",
            invocation.cron
        )))
    }

    /// Deliver one ordered [`QueueBatch`] to the `queue(batch)` trigger and
    /// return exactly one [`QueueResult`] per message, aborting when `cancel`
    /// is set (fence loss).
    ///
    /// Delivery is at-least-once: consume idempotently on
    /// [`bookclerk_plugin_abi::QueueMessage::id`]. Returning `Err` is treated
    /// like a retryable transport failure.
    ///
    /// # Errors
    ///
    /// The default returns [`IntegrationError::Message`] because the
    /// integration declares no queue consumers.
    async fn deliver_queue_batch_cancelable(
        &self,
        batch: QueueBatch,
        _cancel: Arc<AtomicBool>,
    ) -> Result<Vec<QueueResult>> {
        Err(IntegrationError::message(format!(
            "integration consumes no queues (queue `{}`)",
            batch.queue
        )))
    }

    /// Probes connectivity and configuration for this integration.
    ///
    /// # Returns
    ///
    /// A health snapshot suitable for CLI / SPA status views.
    ///
    /// # Errors
    ///
    /// Returns an error when the probe itself fails unexpectedly (transports);
    /// soft failures should usually set [`IntegrationHealth::ok`] to `false`.
    async fn health(&self) -> Result<IntegrationHealth>;

    /// Whether this integration may appear as a portal username/password login.
    ///
    /// Default: `false`. Integrations that implement credential login override
    /// this (typically gated by a config flag such as `allow_credential_login`).
    fn supports_credential_login(&self) -> bool {
        false
    }

    /// Validate end-user credentials (portal return visits / self-service).
    ///
    /// Default: returns an error. Only called when
    /// [`Self::supports_credential_login`] is `true`.
    async fn authenticate_user(&self, _username: &str, _password: &str) -> Result<ExternalUser> {
        Err(IntegrationError::message(format!(
            "integration `{}` does not support credential login",
            self.id()
        )))
    }

    /// Whether this integration can trigger a remote library scan.
    fn supports_library_scan(&self) -> bool {
        false
    }

    /// Trigger a remote library scan (optional force rescan).
    ///
    /// Default: unsupported. Hosts (CLI / daemon) call this via the registry
    /// instead of talking to a specific adapter client.
    async fn scan_library(&self, _force: bool) -> Result<()> {
        Err(IntegrationError::message(format!(
            "integration `{}` does not support library scan",
            self.id()
        )))
    }

    /// Whether this integration can sync listening / progress into the library DB.
    ///
    /// Default: `false`. Ranking treats listening as optional — when no
    /// integration syncs (or recommend filters exclude it), discovery still
    /// runs on owned-library taste alone.
    fn supports_listening_sync(&self) -> bool {
        false
    }

    /// Pull listening / progress rows into the generic `listening_progress` table.
    ///
    /// Implementations must tag rows with [`Self::id`] as `provider`. Hosts
    /// fan this out via [`crate::IntegrationRegistry::sync_listening_progress_all`]
    /// so one or more integrations can contribute.
    ///
    /// Default: unsupported.
    async fn sync_listening_progress(&self, _library: &LibraryStore) -> Result<usize> {
        Err(IntegrationError::message(format!(
            "integration `{}` does not support listening sync",
            self.id()
        )))
    }

    /// Whether this integration exports the `metadata` entrypoint
    /// (bibliographic lookups, searches and chapter layouts).
    ///
    /// Default: `false`.
    fn supports_metadata(&self) -> bool {
        false
    }

    /// Edition records for a set of identifiers (`MetadataProvider.lookup`).
    ///
    /// Default: unsupported.
    async fn metadata_lookup(&self, _params: MetadataLookupParams) -> Result<Vec<MetadataRecord>> {
        Err(self.metadata_unsupported())
    }

    /// Edition records matching a title and author (`MetadataProvider.search`).
    ///
    /// Default: unsupported.
    async fn metadata_search(&self, _params: MetadataSearchParams) -> Result<Vec<MetadataRecord>> {
        Err(self.metadata_unsupported())
    }

    /// Chapter layout of one edition (`MetadataProvider.chapters`).
    ///
    /// Default: unsupported.
    async fn metadata_chapters(&self, _params: MetadataChaptersParams) -> Result<MetadataChapters> {
        Err(self.metadata_unsupported())
    }

    /// The work each identifier belongs to and that work's other editions
    /// (`MetadataProvider.editions`), already checked against `params`.
    ///
    /// # Returns
    ///
    /// `None` when the provider does not answer the method (its plugin
    /// keeps the SDK's `unsupported` default), which is not a failure.
    ///
    /// Default: `None`.
    async fn metadata_editions(
        &self,
        _params: MetadataEditionsParams,
    ) -> Result<Option<MetadataEditions>> {
        Ok(None)
    }

    /// Free-licensed text about one work (`MetadataProvider.passages`),
    /// already checked against `params`.
    ///
    /// # Returns
    ///
    /// `None` when the provider does not answer the method (its plugin
    /// keeps the SDK's `unsupported` default), which is not a failure.
    ///
    /// Default: `None`.
    async fn metadata_passages(
        &self,
        _params: MetadataPassagesParams,
    ) -> Result<Option<MetadataPassages>> {
        Ok(None)
    }

    /// Biographies and pictures of one author or narrator
    /// (`MetadataProvider.person`), already checked against `params`.
    ///
    /// # Returns
    ///
    /// `None` when the provider does not answer the method (its plugin
    /// keeps the SDK's `unsupported` default), which is not a failure.
    ///
    /// Default: `None`.
    async fn metadata_person(
        &self,
        _params: MetadataPersonParams,
    ) -> Result<Option<MetadataPerson>> {
        Ok(None)
    }

    /// The error the default metadata methods return.
    fn metadata_unsupported(&self) -> IntegrationError {
        IntegrationError::message(format!(
            "integration `{}` does not provide metadata",
            self.id()
        ))
    }

    /// Whether this integration exports the `mediaDownload` entrypoint (downloads
    /// cover images on the host's behalf).
    ///
    /// Default: `false`.
    fn supports_media_download(&self) -> bool {
        false
    }

    /// Downloads `params.urls` through the `mediaDownload` entrypoint
    /// (`MediaDownloader.downloadMedia`), refusing any body over
    /// `params.max_bytes` and sending each URL's conditions, when it has
    /// any, as conditional request headers.
    ///
    /// Returns one [`FetchedMedia`] per URL, in request order; a URL that
    /// failed carries `error` instead of failing the call, and one the
    /// server answered `304 Not Modified` carries `not_modified`.
    ///
    /// Default: unsupported.
    async fn download_media(
        &self,
        _params: bookclerk_plugin_abi::MediaDownloadParams,
    ) -> Result<Vec<FetchedMedia>> {
        Err(IntegrationError::message(format!(
            "integration `{}` does not download media",
            self.id()
        )))
    }

    /// Downloads the single URL in `params` like [`Self::download_media`],
    /// but hands its body to `body` as it arrives instead of keeping it:
    /// a [`crate::MediaBodyEvent::Begin`] when the plugin starts storing it, then
    /// its bytes. The channel is bounded, so a slow reader slows the
    /// download. The body is still refused past `params.max_bytes`.
    ///
    /// Returns the one [`FetchedMedia`] answer once the plugin's call ends;
    /// its `body` is `None` (the bytes went to `body`), and a body that was
    /// cut off or refused carries `error`.
    ///
    /// Default: unsupported.
    async fn stream_media(
        &self,
        _params: bookclerk_plugin_abi::MediaDownloadParams,
        _body: tokio::sync::mpsc::Sender<crate::MediaBodyEvent>,
    ) -> Result<Vec<FetchedMedia>> {
        Err(IntegrationError::message(format!(
            "integration `{}` does not download media",
            self.id()
        )))
    }

    /// Whether this integration exports the `ai` entrypoint (serves models).
    ///
    /// Default: `false`.
    fn supports_ai(&self) -> bool {
        false
    }

    /// The models this integration serves now (`AiModels.models`), already
    /// checked and limited to the tasks its manifest declares.
    ///
    /// Errors keep the plugin's code, so the model router can tell a
    /// missing model from a plugin that is down.
    ///
    /// Default: unsupported.
    async fn ai_models(
        &self,
    ) -> std::result::Result<AiModelList, bookclerk_plugin_abi::PluginError> {
        Err(bookclerk_plugin_abi::PluginError::unsupported(format!(
            "integration `{}` does not serve models",
            self.id()
        )))
    }

    /// Runs one of this integration's models (`AiModels.run`);
    /// `params.model` is the plugin's own model id. The reply is as the
    /// plugin sent it: the model router checks it against the listing.
    ///
    /// Default: unsupported.
    async fn ai_run(
        &self,
        _params: AiRunParams,
    ) -> std::result::Result<AiRunOk, bookclerk_plugin_abi::PluginError> {
        Err(bookclerk_plugin_abi::PluginError::unsupported(format!(
            "integration `{}` does not serve models",
            self.id()
        )))
    }

    /// Whether this integration exports the `notifier` entrypoint (delivers
    /// notifications to destinations).
    ///
    /// Default: `false`.
    fn supports_notifier(&self) -> bool {
        false
    }

    /// Keys of a patron's address on this notifier that are not secrets.
    /// The value of any other key is scrubbed from logs and reasons.
    ///
    /// Default: none, so every field counts as a secret.
    fn plain_address_fields(&self) -> Vec<String> {
        Vec::new()
    }

    /// The `[observability]` table of an observability destination, cut to
    /// the signals its grant allows; `None` for any other integration.
    ///
    /// Default: `None`.
    fn observability_destination(
        &self,
    ) -> Option<bookclerk_plugin_manifest::ObservabilityManifest> {
        None
    }

    /// Whether the guest is asleep behind the on-demand proxy, so a call
    /// would start it. The observability pipeline holds batches for a
    /// sleeping destination until they are full or a minute old.
    ///
    /// Default: `false` (a resident guest).
    fn is_asleep(&self) -> bool {
        false
    }

    /// Hands one batch to the destination's handler for `batch.signal`
    /// (`ObservabilityDestination.logs`, `traces` or `metrics`).
    ///
    /// The guest's own error travels inside the successful result, as for
    /// [`Self::notify_send`], so the pipeline can classify it.
    ///
    /// # Errors
    ///
    /// Returns an error when the call cannot be made (the guest did not
    /// start or its session ended). The default returns
    /// [`IntegrationError::Message`]: not a destination.
    async fn observability_send(
        &self,
        _batch: bookclerk_plugin_abi::ObservabilityBatch,
    ) -> Result<
        std::result::Result<
            bookclerk_plugin_abi::ObservabilityOutcome,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        Err(IntegrationError::message(format!(
            "integration `{}` is not an observability destination",
            self.id()
        )))
    }

    /// Runs one read-only query on a local observability store
    /// (`[observability] store = true`) through
    /// `ObservabilityDestination.query`.
    ///
    /// The outer result is whether the call could be made; the inner one
    /// is the store's answer, already checked against the ABI's shape and
    /// size limits ([`bookclerk_plugin_abi::observability::checked_query_rows`]).
    ///
    /// # Arguments
    ///
    /// * `request` - The query.
    /// * `until` - When the caller stops waiting. The call to the store
    ///   ends then too (or at the ABI's own call deadline, when that is
    ///   sooner), so it does not hold the store's session for an answer
    ///   nobody reads.
    ///
    /// # Errors
    ///
    /// Returns an error when the call cannot be made (the guest did not
    /// start or its session ended). The default returns
    /// [`IntegrationError::Message`]: not a store.
    async fn observability_query(
        &self,
        _request: bookclerk_plugin_abi::ObservabilityQuery,
        _until: tokio::time::Instant,
    ) -> Result<
        std::result::Result<
            bookclerk_plugin_abi::observability::CheckedQueryRows,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        Err(IntegrationError::message(format!(
            "integration `{}` is not an observability store",
            self.id()
        )))
    }

    /// Asks a local observability store for the rows it holds in memory
    /// through `ObservabilityDestination.hotRows`, for a query another
    /// node's store runs.
    ///
    /// The outer result is whether the call could be made; the inner one
    /// is the store's answer, already checked
    /// ([`bookclerk_plugin_abi::observability::checked_hot_rows`]), or its
    /// error.
    ///
    /// # Arguments
    ///
    /// * `request` - The tables, the range and the byte cap.
    /// * `until` - When the caller stops waiting, as for
    ///   [`Self::observability_query`].
    ///
    /// # Errors
    ///
    /// Returns an error when the call cannot be made. The default returns
    /// [`IntegrationError::Message`]: not a store.
    async fn observability_hot_rows(
        &self,
        _request: bookclerk_plugin_abi::ObservabilityHotRequest,
        _until: tokio::time::Instant,
    ) -> Result<
        std::result::Result<
            bookclerk_plugin_abi::observability::CheckedHotRows,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        Err(IntegrationError::message(format!(
            "integration `{}` is not an observability store",
            self.id()
        )))
    }

    /// Delivers one checked notification through `Notifier.send`.
    ///
    /// # Returns
    ///
    /// The guest's own answer: a [`bookclerk_plugin_abi::NotifySent`] or
    /// the [`bookclerk_plugin_abi::PluginError`] it raised, which the send
    /// job classifies (`rate_limited` and `unavailable` are retried).
    ///
    /// # Errors
    ///
    /// An [`IntegrationError`] when the guest could not be reached, or by
    /// default (the integration is not a notifier).
    async fn notify_send(
        &self,
        _params: bookclerk_plugin_abi::NotifySendParams,
    ) -> Result<
        std::result::Result<bookclerk_plugin_abi::NotifySent, bookclerk_plugin_abi::PluginError>,
    > {
        Err(self.notifier_unsupported())
    }

    /// Normalises a patron's address document through
    /// `Notifier.validateDestination`.
    ///
    /// # Returns
    ///
    /// The guest's own answer: the normalised document or the error it
    /// raised (`invalid_params` for an address it refuses).
    ///
    /// # Errors
    ///
    /// An [`IntegrationError`] when the guest could not be reached, or by
    /// default.
    async fn notify_validate_destination(
        &self,
        _params: bookclerk_plugin_abi::NotifyValidateParams,
    ) -> Result<
        std::result::Result<
            bookclerk_plugin_abi::NotifyValidated,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        Err(self.notifier_unsupported())
    }

    /// Runs the operator's deliverability check through
    /// `Notifier.checkDeliverability`.
    ///
    /// # Returns
    ///
    /// The guest's own answer: the checked report, or the error it raised
    /// (`unsupported` when it has no check).
    ///
    /// # Errors
    ///
    /// An [`IntegrationError`] when the guest could not be reached, or by
    /// default.
    async fn notify_check_deliverability(
        &self,
        _params: bookclerk_plugin_abi::NotifyDeliverabilityParams,
    ) -> Result<
        std::result::Result<
            bookclerk_plugin_abi::NotifyDeliverabilityReport,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        Err(self.notifier_unsupported())
    }

    /// The error the default notifier methods return.
    fn notifier_unsupported(&self) -> IntegrationError {
        IntegrationError::message(format!(
            "integration `{}` does not deliver notifications",
            self.id()
        ))
    }

    /// Human-readable connectivity probe for CLI / ops (`integrations test`).
    ///
    /// Default: summarizes [`Self::health`].
    async fn diagnose(&self) -> Result<Vec<String>> {
        let h = self.health().await?;
        let mut lines = vec![format!("{} enabled={} ok={}", h.id, h.enabled, h.ok)];
        if let Some(detail) = h.detail {
            lines.push(detail);
        }
        Ok(lines)
    }

    /// Optional portal brand for credential-login / connection UI.
    ///
    /// Owned by the integration plugin; hosts must not hardcode provider colors.
    fn portal_brand(&self) -> Option<Brand> {
        None
    }

    /// Plugin-provided Bookclerk-as-IdP client templates (`oidcClients` RPC).
    ///
    /// Empty when the guest is not a relying party or the method is unsupported.
    async fn provided_oidc_clients(&self) -> Result<Vec<ProvidedOidcClient>> {
        Ok(Vec::new())
    }
}

/// Host-side copy of a guest `oidcClients` template (no ABI crate dependency).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvidedOidcClient {
    /// OAuth `client_id`.
    pub client_id: String,
    /// Operator-facing card title.
    pub display_name: String,
    /// Path appended to the plugin origin.
    pub callback_path: String,
    /// Public PKCE when true.
    pub public_client: bool,
    /// Scopes for first materialization.
    pub default_scopes: Vec<String>,
    /// Whether new rows may issue refresh tokens.
    pub issue_refresh_token: bool,
    /// Dotted config key for the player origin.
    pub origin_config_key: String,
}

/// Poll until `flag` is set so `select!` can abort an in-flight delivery.
async fn wait_cancel_flag(flag: Arc<AtomicBool>) {
    while !flag.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_docs_in_private_items)]
    use super::*;
    use crate::types::IntegrationHealth;
    use std::time::Instant;

    struct SlowAck;

    #[async_trait]
    impl Integration for SlowAck {
        fn id(&self) -> &str {
            "slow"
        }

        async fn start(&self, _ctx: IntegrationContext) -> Result<()> {
            Ok(())
        }

        async fn health(&self) -> Result<IntegrationHealth> {
            Ok(IntegrationHealth {
                id: "slow".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }

        async fn deliver_domain_event(&self, _event: DomainEvent) -> Result<EventResult> {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(EventResult::Ack)
        }
    }

    #[tokio::test]
    async fn cancelable_delivery_aborts_when_fence_is_lost() {
        let cancel = Arc::new(AtomicBool::new(false));
        let integ = SlowAck;
        let event = DomainEvent {
            event_type: "book_acquired".into(),
            delivery_attempt: 1,
            ..DomainEvent::default()
        };
        let handle = bookclerk_config::task::spawn({
            let cancel = Arc::clone(&cancel);
            async move { integ.deliver_domain_event_cancelable(event, cancel).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.store(true, Ordering::SeqCst);
        let started = Instant::now();
        let err = handle.await.expect("join").expect_err("fence lost");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "must abort the 2s handler, took {:?}",
            started.elapsed()
        );
        assert!(
            err.to_string().contains("fence lost"),
            "unexpected error: {err}"
        );
    }
}
