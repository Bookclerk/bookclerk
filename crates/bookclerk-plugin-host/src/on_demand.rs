//! On-demand activation for integrations whose work arrives as triggers.
//!
//! An [`OnDemandIntegration`] stands in the integration registry for one
//! deployed plugin instance whether or not its guest is running. The event,
//! queue and cron workers find it the way they find a resident integration;
//! the first call that needs the guest starts it (spawn, jail, `describe`,
//! `open`), and a sweep stops it again once it has had no call in flight for
//! the idle timeout. Subscriptions, schedules and leases are owned by the
//! deployment (see `docs/adr/event-delivery-model.md`), so nothing about the
//! plugin's catalog changes while it sleeps.
//!
//! Only plugins that [`activates_on_demand`] accepts are wrapped: plugins
//! whose only family is integration. A native or JavaScript guest starts in
//! tens of milliseconds and a Python guest, from its stored snapshot, in
//! about a second (see the `cold_start` measurement in
//! `bookclerk-plugin-e2e`). A remote library's new-user poll is scheduled
//! by the proxy and wakes the guest (see [`crate::user_poll`]); a sign-in
//! (`oidc`) call wakes it like any other call. Storefronts and storage have
//! proxies of their own.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_integrations::{
    Brand, EventSubscription, ExternalUser, FetchedMedia, Integration, IntegrationContext,
    IntegrationError, IntegrationHealth, ProvidedOidcClient, QueueSubscription,
    ScheduledInvocation,
};
use bookclerk_plugin_abi::{
    DomainEvent, EventResult, MetadataChapters, MetadataChaptersParams, MetadataEditions,
    MetadataEditionsParams, MetadataLookupParams, MetadataPassages, MetadataPassagesParams,
    MetadataPerson, MetadataPersonParams, MetadataRecord, MetadataSearchParams, QueueBatch,
    QueueResult,
};
use bookclerk_plugin_manifest::CronSchedule;

use crate::activation::{Activation, Busy, Guest, GuestStarter, OnDemandStatus, WakeError};
use crate::user_poll::PollGeneration;
use crate::{PluginFamily, PluginManifest, SocketEvent, SocketSink};
use bookclerk_plugin_abi::SocketMessageOk;

/// The answer to a store call whose caller stopped waiting, waking the
/// store included.
fn store_past_deadline() -> bookclerk_plugin_abi::PluginError {
    bookclerk_plugin_abi::PluginError::deadline_exceeded(
        "waking the store and asking it took longer than the caller waits",
    )
}

/// How long a trigger-driven guest stays up after its last call returns.
///
/// One minute matches the event delivery lease, so a burst of deliveries
/// reuses one process while a quiet plugin is gone within a minute.
pub const TRIGGER_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// True when a deployment of `manifest` may sleep while idle and start on
/// the next call.
///
/// The plugin must belong only to the integration family. A Python guest
/// sleeps too: it starts from its stored start-up snapshot in about a
/// second. Every integration entrypoint works through a wake: a
/// `remoteLibrary` guest keeps what must outlive a sleep in its plugin
/// database, and its new-user poll is scheduled by the host; a sign-in
/// (`oidc`) call starts the guest the way a lookup does. A `cli`
/// entrypoint is fine: the CLI starts its own session for each command.
///
/// # Arguments
///
/// * `manifest` - the installed manifest the deployment spawns.
#[must_use]
pub fn activates_on_demand(manifest: &PluginManifest) -> bool {
    manifest.families() == [PluginFamily::Integration]
}

/// True when a deployment that [`activates_on_demand`] accepts keeps what
/// it must remember across a sleep.
///
/// A `remoteLibrary` guest remembers what it already reported to the host
/// (for Audiobookshelf, the users it has seen) in its plugin database, so
/// it sleeps only when it declares at least one `[[databases]]` binding and
/// the grant holds every one of them. Without them it stays resident and
/// keeps that memory in its process. Other integrations keep nothing across
/// calls.
///
/// # Arguments
///
/// * `manifest` - the installed manifest the deployment spawns.
/// * `grant` - the instance's approved grant.
#[must_use]
pub(crate) fn state_survives_sleep(manifest: &PluginManifest, grant: &crate::PluginGrant) -> bool {
    // A local observability store keeps its hot window in memory, so it
    // stays resident like a storage guest with a live watch.
    if manifest
        .observability
        .as_ref()
        .is_some_and(|table| table.store)
    {
        return false;
    }
    if !manifest.has_entrypoint(crate::Entrypoint::RemoteLibrary) {
        return true;
    }
    let granted = crate::granted_database_bindings(grant);
    !manifest.databases.is_empty()
        && manifest
            .databases
            .iter()
            .all(|database| granted.contains(&database.binding))
}

/// The host-only calls a proxy makes on a running guest, beyond
/// [`Integration`].
#[async_trait]
pub(crate) trait ExternalUserPoll: Send + Sync {
    /// The users queued since the last poll.
    ///
    /// # Errors
    ///
    /// Returns the guest's `poll_events` failure.
    async fn poll_external_users(&self) -> bookclerk_integrations::Result<Vec<ExternalUser>>;

    /// Acknowledges users a poll handed over.
    ///
    /// # Errors
    ///
    /// Returns the guest's `ackEvents` failure.
    async fn ack_external_users(
        &self,
        external_user_ids: Vec<String>,
    ) -> bookclerk_integrations::Result<()>;

    /// The guest's relying-party templates, with a failed RPC as an error.
    ///
    /// # Errors
    ///
    /// Returns the guest's `oidcClients` failure.
    async fn fetch_oidc_clients(&self) -> bookclerk_integrations::Result<Vec<ProvidedOidcClient>>;

    /// Whether the guest exports `oidc`; one that does not has no
    /// relying-party templates to ask for.
    fn exports_oidc(&self) -> bool;
}

#[async_trait]
impl ExternalUserPoll for crate::ExternalIntegration {
    async fn poll_external_users(&self) -> bookclerk_integrations::Result<Vec<ExternalUser>> {
        crate::ExternalIntegration::poll_external_users(self).await
    }

    async fn ack_external_users(
        &self,
        external_user_ids: Vec<String>,
    ) -> bookclerk_integrations::Result<()> {
        crate::ExternalIntegration::ack_external_users(self, external_user_ids).await
    }

    async fn fetch_oidc_clients(&self) -> bookclerk_integrations::Result<Vec<ProvidedOidcClient>> {
        crate::ExternalIntegration::fetch_oidc_clients(self).await
    }

    fn exports_oidc(&self) -> bool {
        self.session().has_entrypoint(crate::Entrypoint::Oidc)
    }
}

/// A running integration guest the proxy forwards to.
pub(crate) trait AwakeGuest: Integration + Guest + SocketSink + ExternalUserPoll {}

impl<T: Integration + Guest + SocketSink + ExternalUserPoll> AwakeGuest for T {}

#[async_trait]
impl SocketSink for crate::ExternalIntegration {
    async fn deliver_socket_event(
        &self,
        event: SocketEvent,
    ) -> std::result::Result<SocketMessageOk, String> {
        let reply = self
            .session()
            .deliver_socket_event(event)
            .await
            .map_err(|err| err.to_string())?;
        if reply.poll_events {
            // A resident guest's own loop; under a proxy no loop runs here
            // and the proxy polls instead.
            self.poll_users_now();
        }
        Ok(reply)
    }
}

#[async_trait]
impl Guest for crate::ExternalIntegration {
    fn guest_running(&self) -> bool {
        self.session().guest_running()
    }

    fn guest_pid(&self) -> Option<u32> {
        self.session().guest_pid()
    }

    async fn stop_guest(&self) -> std::result::Result<(), String> {
        Integration::stop(self).await.map_err(|err| err.to_string())
    }

    async fn respond_webhook(
        &self,
        request: bookclerk_plugin_abi::WebhookRequest,
    ) -> crate::Result<bookclerk_plugin_abi::WebhookResponse> {
        self.session().respond_webhook(request).await
    }
}

/// Lifecycle context shared between a proxy and its starter, so a guest
/// started on demand gets the context the daemon last gave `start`.
pub(crate) type SharedContext = Arc<std::sync::Mutex<IntegrationContext>>;

/// The values a sleeping proxy answers without waking its guest.
///
/// Captured from the guest the deployment first started, so they match what
/// a resident integration would report.
#[derive(Clone)]
struct Identity {
    /// Display alias (`Integration::id`).
    id: String,
    /// Provenance-qualified plugin key.
    plugin_key: String,
    /// Deployment instance id.
    plugin_instance_id: String,
    /// Operator-facing name from `describe`.
    display_name: String,
    /// `[[events.consumers]]` rows.
    event_subscriptions: Vec<EventSubscription>,
    /// `[[queues.consumers]]` rows.
    queue_subscriptions: Vec<QueueSubscription>,
    /// Granted `[triggers] crons`.
    cron_schedules: Vec<CronSchedule>,
    /// Whether the guest exports `metadata`.
    supports_metadata: bool,
    /// Whether the guest exports `covers`.
    supports_media_download: bool,
    /// Whether the guest exports `ai`.
    supports_ai: bool,
    /// Whether the guest exports `notifier`.
    supports_notifier: bool,
    /// Keys of the notifier's address fields that are not secrets.
    plain_address_fields: Vec<String>,
    /// The granted `[observability]` table of a destination.
    observability: Option<bookclerk_plugin_manifest::ObservabilityManifest>,
    /// Whether the guest exports `oidc`.
    exports_oidc: bool,
    /// Whether the guest offers credential login.
    supports_credential_login: bool,
    /// Whether the guest scans a remote library.
    supports_library_scan: bool,
    /// Whether the guest syncs listening progress.
    supports_listening_sync: bool,
    /// Portal brand from `describe`.
    portal_brand: Option<Brand>,
}

impl Identity {
    /// Reads every sleep-time answer from a running guest.
    fn of(guest: &dyn AwakeGuest, plugin_instance_id: &str) -> Self {
        Self {
            id: guest.id().to_string(),
            plugin_key: guest.plugin_key().to_string(),
            plugin_instance_id: plugin_instance_id.to_string(),
            display_name: guest.display_name().to_string(),
            event_subscriptions: guest.event_subscriptions(),
            queue_subscriptions: guest.queue_subscriptions(),
            cron_schedules: guest.cron_schedules(),
            supports_metadata: guest.supports_metadata(),
            supports_media_download: guest.supports_media_download(),
            supports_ai: guest.supports_ai(),
            supports_notifier: guest.supports_notifier(),
            plain_address_fields: guest.plain_address_fields(),
            observability: guest.observability_destination(),
            exports_oidc: guest.exports_oidc(),
            supports_credential_login: guest.supports_credential_login(),
            supports_library_scan: guest.supports_library_scan(),
            supports_listening_sync: guest.supports_listening_sync(),
            portal_brand: guest.portal_brand(),
        }
    }

    /// Works out every sleep-time answer without a guest, from what the
    /// guest described the last time it ran; the same values
    /// [`crate::ExternalIntegration`] gives while it runs.
    fn described(
        plugin: &crate::DiscoveredPlugin,
        describe: &bookclerk_plugin_abi::PluginDescribe,
        grant: &crate::PluginGrant,
        allow_credential_login: bool,
        plugin_instance_id: &str,
    ) -> Self {
        let facts =
            crate::host::integration::IntegrationFacts::derive(&plugin.manifest, describe, grant);
        let exports_oidc = describe.has_entrypoint(crate::Entrypoint::Oidc);
        let remote_library = describe.has_entrypoint(crate::Entrypoint::RemoteLibrary);
        Self {
            id: plugin.alias().to_string(),
            plugin_key: plugin.plugin_key().canonical().to_string(),
            plugin_instance_id: plugin_instance_id.to_string(),
            display_name: facts.display_name,
            event_subscriptions: facts.event_subscriptions,
            queue_subscriptions: facts.queue_subscriptions,
            cron_schedules: facts.cron_schedules,
            supports_metadata: describe.has_entrypoint(crate::Entrypoint::Metadata),
            supports_media_download: describe.has_entrypoint(crate::Entrypoint::MediaDownload),
            supports_ai: describe.has_entrypoint(crate::Entrypoint::Ai),
            supports_notifier: describe.has_entrypoint(crate::Entrypoint::Notifier),
            plain_address_fields: facts.plain_address_fields,
            observability: facts.observability,
            exports_oidc,
            supports_credential_login: allow_credential_login && exports_oidc,
            supports_library_scan: remote_library,
            supports_listening_sync: remote_library,
            portal_brand: facts.brand,
        }
    }
}

/// Integration registry entry that starts its guest on the first call and
/// stops it after the idle timeout without calls.
pub struct OnDemandIntegration {
    /// Answers given while the guest sleeps.
    identity: Identity,
    /// The running guest, started on a call and stopped when idle.
    activation: Arc<Activation<dyn AwakeGuest>>,
    /// Lifecycle context passed to each guest's `start`; shared with the
    /// starter. It never carries the new-user hook: the proxy owns that
    /// poll.
    context: SharedContext,
    /// This proxy, for the poll loop, which must not keep it alive.
    me: Weak<Self>,
    /// Generation of the new-user poll; each start and stop ends the loop
    /// before it.
    user_poll: PollGeneration,
    /// Time between new-user polls of a remote library.
    poll_interval: Duration,
    /// The guest's `oidcClients` answer, read once: it comes from the
    /// installed package, and a changed package or config replaces the
    /// proxy.
    oidc_clients: tokio::sync::OnceCell<Vec<ProvidedOidcClient>>,
}

impl OnDemandIntegration {
    /// Wraps `guest`, already started by the deployment, and begins the
    /// idle sweep.
    ///
    /// # Arguments
    ///
    /// * `guest` - the running guest; its answers become the sleep-time identity.
    /// * `plugin_instance_id` - deployment instance the guest serves.
    /// * `starter` - spawns a replacement guest on each wake, reading `context`.
    /// * `context` - lifecycle context, shared with `starter`.
    /// * `idle_timeout` - idle time before the guest is stopped.
    /// * `poll_interval` - time between new-user polls of a remote library.
    ///
    /// # Returns
    ///
    /// The shared proxy to register in place of the guest.
    pub(crate) fn wrap(
        guest: Arc<dyn AwakeGuest>,
        plugin_instance_id: &str,
        starter: Box<dyn GuestStarter<dyn AwakeGuest>>,
        context: SharedContext,
        idle_timeout: Duration,
        poll_interval: Duration,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            identity: Identity::of(guest.as_ref(), plugin_instance_id),
            activation: Activation::start(guest, plugin_instance_id, starter, idle_timeout),
            context,
            me: me.clone(),
            user_poll: PollGeneration::default(),
            poll_interval,
            oidc_clients: tokio::sync::OnceCell::new(),
        })
    }

    /// A proxy that starts out asleep: `describe` answers for the guest
    /// until the first call or trigger starts it.
    ///
    /// # Arguments
    ///
    /// * `described` - the plugin, its last `describe` answer and its grant.
    /// * `allow_credential_login` - whether the guest may run credential login.
    /// * `plugin_instance_id` - deployment instance the guest serves.
    /// * `starter` - spawns the guest on each wake, reading `context`.
    /// * `context` - lifecycle context, shared with `starter`.
    /// * `idle_timeout` - idle time before the guest is stopped.
    pub(crate) fn asleep(
        described: (
            &crate::DiscoveredPlugin,
            &bookclerk_plugin_abi::PluginDescribe,
            &crate::PluginGrant,
        ),
        allow_credential_login: bool,
        plugin_instance_id: &str,
        starter: Box<dyn GuestStarter<dyn AwakeGuest>>,
        context: SharedContext,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        let (plugin, describe, grant) = described;
        Arc::new_cyclic(|me| Self {
            identity: Identity::described(
                plugin,
                describe,
                grant,
                allow_credential_login,
                plugin_instance_id,
            ),
            activation: Activation::asleep(plugin_instance_id, starter, idle_timeout),
            context,
            me: me.clone(),
            user_poll: PollGeneration::default(),
            poll_interval: crate::ON_DEMAND_USER_POLL_INTERVAL,
            oidc_clients: tokio::sync::OnceCell::new(),
        })
    }

    /// Wakes the guest for one new-user poll.
    ///
    /// # Errors
    ///
    /// Returns the wake failure or the guest's `poll_events` failure.
    async fn poll_external_users(&self) -> bookclerk_integrations::Result<Vec<ExternalUser>> {
        let (guest, _busy) = self.awake().await?;
        guest.poll_external_users().await
    }

    /// Wakes the guest to acknowledge users a poll handed over.
    ///
    /// # Errors
    ///
    /// Returns the wake failure or the guest's `ackEvents` failure.
    async fn ack_external_users(
        &self,
        external_user_ids: Vec<String>,
    ) -> bookclerk_integrations::Result<()> {
        let (guest, _busy) = self.awake().await?;
        guest.ack_external_users(external_user_ids).await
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
    /// Returns [`IntegrationError::Unavailable`] when the proxy is retired or
    /// the guest cannot start: nothing was asked of the guest.
    async fn awake(&self) -> bookclerk_integrations::Result<(Arc<dyn AwakeGuest>, Busy)> {
        self.activation.awake().await.map_err(|err| match err {
            WakeError::Retired => IntegrationError::Unavailable(format!(
                "integration `{}` was stopped",
                self.identity.id
            )),
            WakeError::Start(detail) => IntegrationError::Unavailable(format!(
                "integration `{}` did not start on demand: {detail}",
                self.identity.id
            )),
        })
    }
}

/// A socket message wakes a sleeping guest the way a trigger does; the
/// broker held the socket while it slept.
#[async_trait]
impl SocketSink for OnDemandIntegration {
    async fn deliver_socket_event(
        &self,
        event: SocketEvent,
    ) -> std::result::Result<SocketMessageOk, String> {
        let (guest, _busy) = self.awake().await.map_err(|err| err.to_string())?;
        let reply = guest.deliver_socket_event(event).await?;
        if reply.poll_events {
            // The guest is awake now, so the poll costs no extra start.
            self.user_poll.poll_now();
        }
        Ok(reply)
    }
}

#[async_trait]
impl OnDemandStatus for OnDemandIntegration {
    fn is_retired(&self) -> bool {
        self.activation.is_retired()
    }

    async fn retire(&self) {
        self.user_poll.end();
        if let Err(err) = self.activation.retire().await {
            tracing::warn!(
                integration = %self.identity.id,
                error = %err,
                "retired on-demand guest stop failed"
            );
        }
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
impl Integration for OnDemandIntegration {
    fn id(&self) -> &str {
        &self.identity.id
    }

    fn plugin_key(&self) -> &str {
        &self.identity.plugin_key
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        Some(&self.identity.plugin_instance_id)
    }

    fn display_name(&self) -> &str {
        &self.identity.display_name
    }

    /// Stores `ctx` for later wakes and starts a running guest with it.
    ///
    /// The new-user hook stays with the proxy: a remote library is polled
    /// on the proxy's schedule, through a wake, and its guests get a context
    /// without the hook. Starting a stopped proxy revives it: a deployment
    /// whose replacement failed to start registers the previous proxy
    /// again, and its next call wakes a fresh guest.
    async fn start(&self, mut ctx: IntegrationContext) -> bookclerk_integrations::Result<()> {
        self.activation.revive();
        let on_user = ctx.on_external_user.take();
        match on_user {
            Some(on_user) if self.identity.supports_library_scan => {
                let me = self.me.clone();
                crate::user_poll::spawn(
                    &self.user_poll,
                    self.poll_interval,
                    self.identity.id.clone(),
                    on_user,
                    {
                        let me = me.clone();
                        move || {
                            let me = me.clone();
                            async move {
                                let proxy = me.upgrade().filter(|proxy| !proxy.is_retired())?;
                                Some(proxy.poll_external_users().await)
                            }
                        }
                    },
                    move |ids| {
                        let me = me.clone();
                        async move {
                            match me.upgrade().filter(|proxy| !proxy.is_retired()) {
                                Some(proxy) => proxy.ack_external_users(ids).await,
                                None => Ok(()),
                            }
                        }
                    },
                );
            }
            _ => self.user_poll.end(),
        }
        *self
            .context
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ctx.clone();
        match self.activation.running().await {
            Some(guest) => guest.start(ctx).await,
            None => Ok(()),
        }
    }

    async fn stop(&self) -> bookclerk_integrations::Result<()> {
        self.user_poll.end();
        self.activation
            .retire()
            .await
            .map_err(IntegrationError::message)
    }

    async fn deliver_domain_event(
        &self,
        event: DomainEvent,
    ) -> bookclerk_integrations::Result<EventResult> {
        let (guest, _busy) = self.awake().await?;
        guest.deliver_domain_event(event).await
    }

    async fn deliver_domain_event_cancelable(
        &self,
        event: DomainEvent,
        cancel: Arc<AtomicBool>,
    ) -> bookclerk_integrations::Result<EventResult> {
        let (guest, _busy) = self.awake().await?;
        guest.deliver_domain_event_cancelable(event, cancel).await
    }

    fn event_subscriptions(&self) -> Vec<EventSubscription> {
        self.identity.event_subscriptions.clone()
    }

    fn queue_subscriptions(&self) -> Vec<QueueSubscription> {
        self.identity.queue_subscriptions.clone()
    }

    fn cron_schedules(&self) -> Vec<CronSchedule> {
        self.identity.cron_schedules.clone()
    }

    async fn run_scheduled_cancelable(
        &self,
        invocation: ScheduledInvocation,
        cancel: Arc<AtomicBool>,
    ) -> bookclerk_integrations::Result<()> {
        let (guest, _busy) = self.awake().await?;
        guest.run_scheduled_cancelable(invocation, cancel).await
    }

    async fn deliver_queue_batch_cancelable(
        &self,
        batch: QueueBatch,
        cancel: Arc<AtomicBool>,
    ) -> bookclerk_integrations::Result<Vec<QueueResult>> {
        let (guest, _busy) = self.awake().await?;
        guest.deliver_queue_batch_cancelable(batch, cancel).await
    }

    /// Health of the running guest; a sleeping guest is reported healthy
    /// without being woken, since it passed health when it last started and
    /// the next call starts and checks it again.
    async fn health(&self) -> bookclerk_integrations::Result<IntegrationHealth> {
        match self.activation.running().await {
            Some(guest) => guest.health().await,
            None => Ok(IntegrationHealth {
                id: self.identity.id.clone(),
                enabled: true,
                ok: true,
                detail: Some("asleep; starts on its next call".into()),
            }),
        }
    }

    fn supports_credential_login(&self) -> bool {
        self.identity.supports_credential_login
    }

    async fn authenticate_user(
        &self,
        username: &str,
        password: &str,
    ) -> bookclerk_integrations::Result<ExternalUser> {
        let (guest, _busy) = self.awake().await?;
        guest.authenticate_user(username, password).await
    }

    fn supports_library_scan(&self) -> bool {
        self.identity.supports_library_scan
    }

    async fn scan_library(&self, force: bool) -> bookclerk_integrations::Result<()> {
        let (guest, _busy) = self.awake().await?;
        guest.scan_library(force).await
    }

    fn supports_listening_sync(&self) -> bool {
        self.identity.supports_listening_sync
    }

    async fn sync_listening_progress(
        &self,
        library: &bookclerk_library::LibraryStore,
    ) -> bookclerk_integrations::Result<usize> {
        let (guest, _busy) = self.awake().await?;
        guest.sync_listening_progress(library).await
    }

    fn supports_metadata(&self) -> bool {
        self.identity.supports_metadata
    }

    async fn metadata_lookup(
        &self,
        params: MetadataLookupParams,
    ) -> bookclerk_integrations::Result<Vec<MetadataRecord>> {
        let (guest, _busy) = self.awake().await?;
        guest.metadata_lookup(params).await
    }

    async fn metadata_search(
        &self,
        params: MetadataSearchParams,
    ) -> bookclerk_integrations::Result<Vec<MetadataRecord>> {
        let (guest, _busy) = self.awake().await?;
        guest.metadata_search(params).await
    }

    async fn metadata_chapters(
        &self,
        params: MetadataChaptersParams,
    ) -> bookclerk_integrations::Result<MetadataChapters> {
        let (guest, _busy) = self.awake().await?;
        guest.metadata_chapters(params).await
    }

    async fn metadata_editions(
        &self,
        params: MetadataEditionsParams,
    ) -> bookclerk_integrations::Result<Option<MetadataEditions>> {
        let (guest, _busy) = self.awake().await?;
        guest.metadata_editions(params).await
    }

    async fn metadata_passages(
        &self,
        params: MetadataPassagesParams,
    ) -> bookclerk_integrations::Result<Option<MetadataPassages>> {
        let (guest, _busy) = self.awake().await?;
        guest.metadata_passages(params).await
    }

    async fn metadata_person(
        &self,
        params: MetadataPersonParams,
    ) -> bookclerk_integrations::Result<Option<MetadataPerson>> {
        let (guest, _busy) = self.awake().await?;
        guest.metadata_person(params).await
    }

    fn supports_media_download(&self) -> bool {
        self.identity.supports_media_download
    }

    async fn download_media(
        &self,
        params: bookclerk_plugin_abi::MediaDownloadParams,
    ) -> bookclerk_integrations::Result<Vec<FetchedMedia>> {
        let (guest, _busy) = self.awake().await?;
        guest.download_media(params).await
    }

    async fn stream_media(
        &self,
        params: bookclerk_plugin_abi::MediaDownloadParams,
        body: tokio::sync::mpsc::Sender<bookclerk_integrations::MediaBodyEvent>,
    ) -> bookclerk_integrations::Result<Vec<FetchedMedia>> {
        let (guest, _busy) = self.awake().await?;
        guest.stream_media(params, body).await
    }

    fn supports_ai(&self) -> bool {
        self.identity.supports_ai
    }

    async fn ai_models(
        &self,
    ) -> std::result::Result<bookclerk_plugin_abi::AiModelList, bookclerk_plugin_abi::PluginError>
    {
        let (guest, _busy) = self.awake().await.map_err(wake_failure)?;
        guest.ai_models().await
    }

    async fn ai_run(
        &self,
        params: bookclerk_plugin_abi::AiRunParams,
    ) -> std::result::Result<bookclerk_plugin_abi::AiRunOk, bookclerk_plugin_abi::PluginError> {
        let (guest, _busy) = self.awake().await.map_err(wake_failure)?;
        guest.ai_run(params).await
    }

    fn supports_notifier(&self) -> bool {
        self.identity.supports_notifier
    }

    fn plain_address_fields(&self) -> Vec<String> {
        self.identity.plain_address_fields.clone()
    }

    fn observability_destination(
        &self,
    ) -> Option<bookclerk_plugin_manifest::ObservabilityManifest> {
        self.identity.observability.clone()
    }

    fn is_asleep(&self) -> bool {
        !self.activation.is_awake()
    }

    async fn observability_send(
        &self,
        batch: bookclerk_plugin_abi::ObservabilityBatch,
    ) -> bookclerk_integrations::Result<
        Result<bookclerk_plugin_abi::ObservabilityOutcome, bookclerk_plugin_abi::PluginError>,
    > {
        let (guest, _busy) = self.awake().await?;
        guest.observability_send(batch).await
    }

    async fn observability_query(
        &self,
        request: bookclerk_plugin_abi::ObservabilityQuery,
        until: tokio::time::Instant,
    ) -> bookclerk_integrations::Result<
        Result<
            bookclerk_plugin_abi::observability::CheckedQueryRows,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        let call = async {
            let (guest, _busy) = self.awake().await?;
            guest.observability_query(request, until).await
        };
        tokio::time::timeout_at(until, call)
            .await
            .unwrap_or_else(|_| Ok(Err(store_past_deadline())))
    }

    async fn observability_hot_rows(
        &self,
        request: bookclerk_plugin_abi::ObservabilityHotRequest,
        until: tokio::time::Instant,
    ) -> bookclerk_integrations::Result<
        Result<
            bookclerk_plugin_abi::observability::CheckedHotRows,
            bookclerk_plugin_abi::PluginError,
        >,
    > {
        // Waking counts against the same deadline as the call: the node
        // that asked stops waiting after a few seconds, and this answer
        // holds one of its node-queue delivery workers until it ends.
        let call = async {
            let (guest, _busy) = self.awake().await?;
            guest.observability_hot_rows(request, until).await
        };
        tokio::time::timeout_at(until, call)
            .await
            .unwrap_or_else(|_| Ok(Err(store_past_deadline())))
    }

    async fn notify_send(
        &self,
        params: bookclerk_plugin_abi::NotifySendParams,
    ) -> bookclerk_integrations::Result<
        Result<bookclerk_plugin_abi::NotifySent, bookclerk_plugin_abi::PluginError>,
    > {
        let (guest, _busy) = self.awake().await?;
        guest.notify_send(params).await
    }

    async fn notify_validate_destination(
        &self,
        params: bookclerk_plugin_abi::NotifyValidateParams,
    ) -> bookclerk_integrations::Result<
        Result<bookclerk_plugin_abi::NotifyValidated, bookclerk_plugin_abi::PluginError>,
    > {
        let (guest, _busy) = self.awake().await?;
        guest.notify_validate_destination(params).await
    }

    async fn notify_check_deliverability(
        &self,
        params: bookclerk_plugin_abi::NotifyDeliverabilityParams,
    ) -> bookclerk_integrations::Result<
        Result<bookclerk_plugin_abi::NotifyDeliverabilityReport, bookclerk_plugin_abi::PluginError>,
    > {
        let (guest, _busy) = self.awake().await?;
        guest.notify_check_deliverability(params).await
    }

    async fn diagnose(&self) -> bookclerk_integrations::Result<Vec<String>> {
        let (guest, _busy) = self.awake().await?;
        guest.diagnose().await
    }

    fn portal_brand(&self) -> Option<Brand> {
        self.identity.portal_brand
    }

    /// The guest's relying-party templates, read from the guest once.
    ///
    /// The daemon asks every integration at launch and on each config sync. A
    /// guest that exports no `oidc` is never woken for it, and any other only
    /// by the first successful ask. A failed wake or RPC is not kept: like a resident
    /// integration, the proxy answers it with no clients (the daemon then
    /// relies on `plugin.toml`), and the next sync asks the guest again.
    async fn provided_oidc_clients(
        &self,
    ) -> bookclerk_integrations::Result<Vec<ProvidedOidcClient>> {
        if !self.identity.exports_oidc {
            return Ok(Vec::new());
        }
        let read = self
            .oidc_clients
            .get_or_try_init(|| async {
                let (guest, _busy) = self.awake().await?;
                guest.fetch_oidc_clients().await
            })
            .await;
        match read {
            Ok(clients) => Ok(clients.clone()),
            Err(err) => {
                tracing::debug!(
                    integration = %self.identity.id,
                    %err,
                    "oidcClients unavailable; falling back to plugin.toml"
                );
                Ok(Vec::new())
            }
        }
    }
}

/// What a model caller is answered when the sleeping model plugin cannot be
/// started.
fn wake_failure(
    err: bookclerk_integrations::IntegrationError,
) -> bookclerk_plugin_abi::PluginError {
    bookclerk_plugin_abi::PluginError::unavailable(format!("model plugin did not start: {err}"))
}

#[cfg(test)]
#[path = "on_demand_tests.rs"]
mod tests;
