//! Bookclerk Cap'n Proto stdio adapter over the workerd HTTP bridge.
//!
//! Toward the host this process is a [`PluginWorker`]. The control plane
//! (`describe` / `open` / `shutdown`) is a JSON policy handshake with the
//! adapter isolate; every ABI *method* call on an exported entrypoint is one
//! `POST /invoke` carrying Cap'n Proto bytes ([`crate::invoke`]), so the typed
//! clients from `bookclerk-plugin-abi` (`ContentSourceClient`,
//! `EventConsumerClient`, `JobRunnerClient`, `DatabaseClient`, …) are reused
//! unchanged over the [`InvokeClient`] hook. Object bodies stream over the
//! dedicated `/destination/get` / `/destination/put` routes. The exported
//! [`Entrypoints`] follow the verified `plugin.toml` capabilities (the host
//! allowlist), never a guest-declared widening. See `docs/internals/workerd-bridge.md`.
//!
//! With a [`Backend::Native`] guest the isolate stays the control plane
//! (`describe` merge, `open` policy, `shutdown`) while every entrypoint
//! capability is the guest's own typed Cap'n Proto client, forwarded to the
//! host without entering JavaScript memory.

#![allow(clippy::missing_docs_in_private_items)]
#![allow(clippy::arc_with_non_send_sync)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_plugin_abi::{
    require_plugin_migration_registration, AiModels, AiModelsClient, GuestSqlPolicy, PluginError,
    Result as AbiResult,
};
use bookclerk_plugin_abi::{
    serve_plugin_stdio, Bindings, ByteRange, Cancellation, ContentSource, ContentSourceClient,
    CopyResult, Database, DatabaseClient, Destination, DestinationClient, DownloadResult,
    Entrypoint, Entrypoints, EventConsumer, EventConsumerClient, ExtensibleConfig, GuestDatabase,
    HealthOk, HostBindings, Ingress, IngressClient, Invocation, JobController, JobOutcome,
    JobRunner, JobRunnerClient, ListOptions, ListPage, MediaDownloadParams, MediaDownloader,
    MediaDownloaderClient, MetadataFiles, MetadataFilesClient, MetadataProvider,
    MetadataProviderClient, Notifier, NotifierClient, ObjectMetadata, ObservabilityDestination,
    ObservabilityDestinationClient, Oidc, OidcClient, OpenedEntrypoints, PluginCapabilities,
    PluginCli, PluginCliClient, PluginClient, PluginDescribe, PluginMigration, PluginWorker,
    Provisioning, ProvisioningClient, PutResult, QueueConsumer, QueueConsumerClient, ReadResult,
    RemoteLibrary, RemoteLibraryClient, ScheduledController, ScheduledHandler,
    ScheduledHandlerClient, SocketHandler, SocketHandlerClient, WebhookHandler,
    WebhookHandlerClient, WriteOptions, MAX_SCALAR_BYTES, MAX_STREAM_WINDOW_BYTES,
    PRODUCT_API_VERSION,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::AsyncRead;

use crate::bridge_http::BridgeHttp;
use crate::granted::{GrantedSlot, GrantedTable};
use crate::granted_activity::ActivityGrant;
use crate::granted_library::{BindingGrant, LibraryGrant};
use crate::invoke::{CapDescriptor, GrantCap, InvokeClient};

/// Data plane behind the workerd control plane.
pub enum Backend {
    /// Author isolate (`runtime = "workerd"`): every entrypoint call is a
    /// Cap'n Proto `POST /invoke` (or a streamed body route) on the bridge
    /// worker.
    Author {
        /// Name the `[sockets]` binding takes on the author's `env`
        /// (`binding = "..."`, default `SOCKETS`).
        sockets_binding: String,
    },
    /// Verified native guest (inherited `BOOKCLERK_GATEWAY_GUEST_RPC`): entrypoint calls
    /// are typed Cap'n Proto forwards to the guest's own capabilities. The
    /// client must have been created with `connect_plugin` on this `LocalSet`
    /// and its RPC future spawned locally.
    Native(PluginClient),
}

/// Serves Bookclerk capnp on stdio while talking HTTP/JSRPC to the isolate.
///
/// Must run inside a `LocalSet` (same thread as the granted HTTP server).
/// `capabilities` come from the verified install receipt and covering grant
/// and decide which [`Entrypoints`] `open` exports; `backend` selects the
/// data plane.
///
/// # Errors
///
/// Returns a plugin error when the vat fails.
pub async fn mediate_bridge_stdio(
    http: BridgeHttp,
    table: GrantedTable,
    capabilities: PluginCapabilities,
    backend: Backend,
) -> anyhow::Result<()> {
    let plugin = WorkerdRoot {
        http,
        table,
        capabilities,
        backend,
    };
    serve_plugin_stdio(Arc::new(plugin), MAX_STREAM_WINDOW_BYTES)
        .await
        .map_err(|err| anyhow::anyhow!("{err}"))
}

struct WorkerdRoot {
    http: BridgeHttp,
    table: GrantedTable,
    capabilities: PluginCapabilities,
    backend: Backend,
}

/// Wire name of the `[[events.consumers]]` trigger family on `/open`.
const FAMILY_EVENT_CONSUMER: &str = "eventConsumer";
/// Wire name of the `[[queues.consumers]]` trigger family on `/open`.
const FAMILY_QUEUE_CONSUMER: &str = "queueConsumer";
/// Wire name of the `[triggers] crons` trigger family on `/open`.
const FAMILY_SCHEDULED_HANDLER: &str = "scheduledHandler";
/// Wire name of the `[triggers] jobs` family on `/open`.
const FAMILY_JOB_RUNNER: &str = "jobRunner";
/// Wire name of the `[sockets]` push-handler family on `/open`.
const FAMILY_SOCKET_HANDLER: &str = "socketHandler";
/// Wire name of the `[[webhooks]]` wake-handler family on `/open`.
const FAMILY_WEBHOOK_HANDLER: &str = "webhookHandler";

impl WorkerdRoot {
    fn exports(&self, entrypoint: Entrypoint) -> bool {
        self.capabilities.entrypoints.contains(&entrypoint)
    }

    /// Storage guests run the host `stream_copy` job even without an explicit
    /// `[triggers] jobs` list.
    fn runs_jobs(&self) -> bool {
        !self.capabilities.jobs.is_empty() || self.exports(Entrypoint::Storage)
    }

    /// Entrypoint families the covering grant lets this plugin export; the
    /// adapter isolate filters the same list again against `PLUGIN_DESCRIBE`.
    fn manifest_families(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.capabilities.consumes.is_empty() {
            out.push(FAMILY_EVENT_CONSUMER);
        }
        if !self.capabilities.queue_consumers.is_empty() {
            out.push(FAMILY_QUEUE_CONSUMER);
        }
        if !self.capabilities.crons.is_empty() {
            out.push(FAMILY_SCHEDULED_HANDLER);
        }
        if self.runs_jobs() {
            out.push(FAMILY_JOB_RUNNER);
        }
        if self.capabilities.sockets {
            out.push(FAMILY_SOCKET_HANDLER);
        }
        if self.capabilities.webhooks {
            out.push(FAMILY_WEBHOOK_HANDLER);
        }
        for entrypoint in bookclerk_plugin_manifest::ALL_ENTRYPOINTS {
            if self.exports(entrypoint) {
                out.push(entrypoint.wire_name());
            }
        }
        out
    }

    /// Native `describe`: the guest's typed describe, merged by the adapter
    /// isolate against the manifest projection (`PLUGIN_DESCRIBE`).
    async fn describe_native(&self, client: &PluginClient) -> AbiResult<PluginDescribe> {
        let native = client.describe().await?;
        call(
            &self.http,
            "/describe",
            &serde_json::json!({ "native": to_bridge_json(&native)? }),
        )
        .await
    }

    /// Native `open`: the adapter isolate authorizes the invocation and the
    /// entrypoint families, then the guest's typed capabilities are forwarded
    /// as the exported [`Entrypoints`] (anything not authorized is nulled).
    async fn open_native(
        &self,
        client: &PluginClient,
        invocation: Invocation,
        bindings: Bindings,
    ) -> AbiResult<Entrypoints> {
        // The isolate only decides policy here; secrets stay on the typed
        // Cap'n path to the native guest.
        let ctx = BridgeContext {
            invocation: invocation.clone(),
            config: bindings.config.clone(),
            secrets: ExtensibleConfig::default(),
            events_token: None,
            databases: BTreeMap::new(),
            queues: BTreeMap::new(),
            kv: BTreeMap::new(),
            buckets: BTreeMap::new(),
            metrics_datasets: BTreeMap::new(),
            sockets: BTreeMap::new(),
            webhooks_token: None,
            network: bindings.network.clone(),
            notify_token: None,
            origin_token: None,
            ai_token: None,
            bindings_token: None,
            // Host values, like secrets, go only to the native guest.
            host_env: BTreeMap::new(),
            host_files: BTreeMap::new(),
            scopes: bindings.scopes.clone(),
        };
        let requested = self.manifest_families();
        let reply: OpenReply = call(
            &self.http,
            "/open",
            &OpenCall {
                context: &ctx,
                entrypoints: &requested,
            },
        )
        .await?;
        let allowed: Vec<&str> = reply
            .entrypoints
            .iter()
            .map(String::as_str)
            .filter(|name| requested.contains(name))
            .collect();
        let host_bindings = HostBindings {
            values: bindings.values(),
            events: bindings.events.map(Arc::from),
            databases: bindings
                .databases
                .into_iter()
                .map(|(name, database)| (name, Arc::from(database)))
                .collect(),
            cancel: Arc::from(bindings.cancel),
            storage: bindings.storage.map(Arc::from),
            queues: bindings
                .queues
                .into_iter()
                .map(|q| (q.name, q.queue, Arc::from(q.producer)))
                .collect(),
            kv: bindings
                .kv
                .into_iter()
                .map(|k| (k.name, k.namespace, Arc::from(k.kv)))
                .collect(),
            buckets: bindings
                .buckets
                .into_iter()
                .map(|b| (b.name, Arc::from(b.bucket)))
                .collect(),
            metrics_datasets: bindings
                .metrics_datasets
                .into_iter()
                .map(|d| (d.name, Arc::from(d.dataset)))
                .collect(),
            sockets: bindings
                .sockets
                .filter(|_| self.capabilities.sockets)
                .map(Arc::from),
            webhooks: bindings
                .webhooks
                .filter(|_| self.capabilities.webhooks)
                .map(Arc::from),
            notify: bindings.notify.map(Arc::from),
            origin: bindings
                .origin
                .filter(|_| self.exports(Entrypoint::Ingress))
                .map(Arc::from),
            ai: bindings.ai.map(Arc::from),
            library: bindings.library.map(Arc::from),
            activity: bindings.activity.map(Arc::from),
            discover: bindings.discover.map(Arc::from),
            patrons: bindings.patrons.map(Arc::from),
        };
        let opened = client.open(&invocation, host_bindings).await?;
        Ok(native_entrypoints(opened, &allowed))
    }

    /// Author `open`: mint the `EVENTS` grant, then export one typed client
    /// per manifest family over a shared [`InvokeClient`] carrying this
    /// invocation's bridge context.
    fn open_author(
        &self,
        invocation: Invocation,
        bindings: Bindings,
        sockets_binding: &str,
    ) -> AbiResult<Entrypoints> {
        // The host's `EVENTS` publisher becomes an events-only grant token the
        // adapter isolate exchanges on `/events/publish`; it is revoked when
        // the last exported entrypoint of this `open` drops.
        let (events_token, events_grant) = match bindings.events {
            Some(publisher) => {
                let token = format!("{:032x}", rand::random::<u128>());
                self.table.borrow_mut().insert(
                    token.clone(),
                    GrantedSlot::events_only(
                        Rc::from(publisher),
                        grant_expiry(invocation.deadline_unix_ms),
                    ),
                );
                (
                    Some(token.clone()),
                    Some(Rc::new(RevokeGrant {
                        table: Rc::clone(&self.table),
                        grant: token,
                    })),
                )
            }
            None => (None, None),
        };
        // One database-only grant token per named `[[databases]]` binding:
        // the adapter isolate reaches each isolated plugin database over
        // `/db/execute` with its binding token and installs a D1-shaped
        // binding on the author's `env` for every invocation of this `open`.
        let mut databases = BTreeMap::new();
        let mut database_grants = Vec::with_capacity(bindings.databases.len());
        for (name, database) in bindings.databases {
            let token = format!("{:032x}", rand::random::<u128>());
            self.table.borrow_mut().insert(
                token.clone(),
                GrantedSlot::database_only(
                    Rc::from(database),
                    grant_expiry(invocation.deadline_unix_ms),
                ),
            );
            database_grants.push(RevokeGrant {
                table: Rc::clone(&self.table),
                grant: token.clone(),
            });
            databases.insert(name, token);
        }
        // One queue-only grant token per `[[queues.producers]]` binding: the
        // adapter isolate sends through `/queues/send` with that token and
        // installs a Workers `Queue`-shaped binding on the author's `env`.
        let mut queues = BTreeMap::new();
        let mut queue_grants = Vec::with_capacity(bindings.queues.len());
        for named in bindings.queues {
            let token = format!("{:032x}", rand::random::<u128>());
            self.table.borrow_mut().insert(
                token.clone(),
                GrantedSlot::queue_only(
                    Rc::from(named.producer),
                    grant_expiry(invocation.deadline_unix_ms),
                ),
            );
            queue_grants.push(RevokeGrant {
                table: Rc::clone(&self.table),
                grant: token.clone(),
            });
            queues.insert(named.name, token);
        }
        // One kv-only grant token per `[[kv_namespaces]]` binding: the adapter
        // isolate reaches the namespace over `/kv/*` with that token and
        // installs a Workers `KVNamespace`-shaped binding on the author's `env`.
        let mut kv = BTreeMap::new();
        let mut kv_grants = Vec::with_capacity(bindings.kv.len());
        for named in bindings.kv {
            let token = format!("{:032x}", rand::random::<u128>());
            self.table.borrow_mut().insert(
                token.clone(),
                GrantedSlot::kv_only(
                    Rc::from(named.kv),
                    grant_expiry(invocation.deadline_unix_ms),
                ),
            );
            kv_grants.push(RevokeGrant {
                table: Rc::clone(&self.table),
                grant: token.clone(),
            });
            kv.insert(named.name, token);
        }
        // One bucket-only grant token per `[[buckets]]` binding: the adapter
        // isolate reaches the operator's folder over `/bucket/*` with that
        // token and installs an R2-shaped binding on the author's `env`.
        let mut buckets = BTreeMap::new();
        let mut bucket_grants = Vec::with_capacity(bindings.buckets.len());
        for named in bindings.buckets {
            let token = format!("{:032x}", rand::random::<u128>());
            self.table.borrow_mut().insert(
                token.clone(),
                GrantedSlot::bucket_only(
                    Rc::from(named.bucket),
                    grant_expiry(invocation.deadline_unix_ms),
                ),
            );
            bucket_grants.push(RevokeGrant {
                table: Rc::clone(&self.table),
                grant: token.clone(),
            });
            buckets.insert(named.name, token);
        }
        // One dataset-only grant token per `[[metrics.datasets]]` binding:
        // the adapter isolate writes data points over `/metrics/write` with
        // that token and installs a `writeDataPoint` binding on the author's
        // `env`.
        let mut metrics_datasets = BTreeMap::new();
        let mut dataset_grants = Vec::with_capacity(bindings.metrics_datasets.len());
        for named in bindings.metrics_datasets {
            let token = format!("{:032x}", rand::random::<u128>());
            self.table.borrow_mut().insert(
                token.clone(),
                GrantedSlot::metrics_only(
                    Rc::from(named.dataset),
                    grant_expiry(invocation.deadline_unix_ms),
                ),
            );
            dataset_grants.push(RevokeGrant {
                table: Rc::clone(&self.table),
                grant: token.clone(),
            });
            metrics_datasets.insert(named.name, token);
        }
        // One sockets-only grant token for the instance's broker: the adapter
        // isolate reaches it over `/sockets/*` and installs the `[sockets]`
        // binding on the author's `env`.
        // The sockets themselves belong to the instance, not this token, so
        // revoking the token when the open ends leaves them open.
        let (sockets, sockets_grant) = match bindings.sockets.filter(|_| self.capabilities.sockets)
        {
            Some(sockets) => {
                let token = format!("{:032x}", rand::random::<u128>());
                self.table.borrow_mut().insert(
                    token.clone(),
                    GrantedSlot::sockets_only(
                        Rc::from(sockets),
                        grant_expiry(invocation.deadline_unix_ms),
                    ),
                );
                (
                    BTreeMap::from([(sockets_binding.to_string(), token.clone())]),
                    Some(RevokeGrant {
                        table: Rc::clone(&self.table),
                        grant: token,
                    }),
                )
            }
            None => (BTreeMap::new(), None),
        };
        // A webhooks-only grant token for the `WEBHOOKS` binding: the adapter
        // isolate reaches the instance's delivery store over `/webhooks/*`
        // and installs `env.WEBHOOKS` on the author's `env`. Deliveries
        // belong to the instance, so revoking the token leaves them stored.
        let (webhooks_token, webhooks_grant) =
            match bindings.webhooks.filter(|_| self.capabilities.webhooks) {
                Some(webhooks) => {
                    let token = format!("{:032x}", rand::random::<u128>());
                    self.table.borrow_mut().insert(
                        token.clone(),
                        GrantedSlot::webhooks_only(
                            Rc::from(webhooks),
                            grant_expiry(invocation.deadline_unix_ms),
                        ),
                    );
                    (
                        Some(token.clone()),
                        Some(RevokeGrant {
                            table: Rc::clone(&self.table),
                            grant: token,
                        }),
                    )
                }
                None => (None, None),
            };
        // A notify-only grant token for the `NOTIFY` binding: the adapter
        // isolate raises through `/notify/raise` with it and installs
        // `env.NOTIFY` on the author's `env`.
        let (notify_token, notify_grant) = match bindings.notify {
            Some(raiser) => {
                let token = format!("{:032x}", rand::random::<u128>());
                self.table.borrow_mut().insert(
                    token.clone(),
                    GrantedSlot::notify_only(
                        Rc::from(raiser),
                        grant_expiry(invocation.deadline_unix_ms),
                    ),
                );
                (
                    Some(token.clone()),
                    Some(RevokeGrant {
                        table: Rc::clone(&self.table),
                        grant: token,
                    }),
                )
            }
            None => (None, None),
        };
        // One origin-only grant token for a relay ingress plugin: the
        // adapter isolate reaches the library over `/origin/fetch` and
        // installs `ORIGIN` on the author's `env`.
        let (origin_token, origin_grant) = match bindings
            .origin
            .filter(|_| self.exports(Entrypoint::Ingress))
        {
            Some(origin) => {
                let token = format!("{:032x}", rand::random::<u128>());
                self.table.borrow_mut().insert(
                    token.clone(),
                    GrantedSlot::origin_only(
                        Rc::from(origin),
                        grant_expiry(invocation.deadline_unix_ms),
                    ),
                );
                (
                    Some(token.clone()),
                    Some(RevokeGrant {
                        table: Rc::clone(&self.table),
                        grant: token,
                    }),
                )
            }
            None => (None, None),
        };
        // An ai-only grant token for the `AI` binding: the adapter isolate
        // runs models through `/ai/run` with it and installs `env.AI` on
        // the author's `env`.
        let (ai_token, ai_grant) = match bindings.ai {
            Some(runner) => {
                let token = format!("{:032x}", rand::random::<u128>());
                self.table.borrow_mut().insert(
                    token.clone(),
                    GrantedSlot::ai_only(
                        Rc::from(runner),
                        grant_expiry(invocation.deadline_unix_ms),
                    ),
                );
                (
                    Some(token.clone()),
                    Some(RevokeGrant {
                        table: Rc::clone(&self.table),
                        grant: token,
                    }),
                )
            }
            None => (None, None),
        };
        // One grant token for the `[bindings]` bindings, which the adapter
        // isolate reaches over `/library/*`, `/activity/*`, `/discover/*`
        // and `/patrons/*` and installs on the author's `env`.
        let binding_grant = BindingGrant {
            activity: ActivityGrant {
                activity: bindings.activity.map(Rc::from),
                patrons: bindings.patrons.map(Rc::from),
            },
            library: LibraryGrant {
                library: bindings.library.map(Rc::from),
                discover: bindings.discover.map(Rc::from),
            },
        };
        let (bindings_token, bindings_revoke) = if binding_grant.is_empty() {
            (None, None)
        } else {
            let token = format!("{:032x}", rand::random::<u128>());
            self.table.borrow_mut().insert(
                token.clone(),
                GrantedSlot::bindings_only(
                    binding_grant,
                    grant_expiry(invocation.deadline_unix_ms),
                ),
            );
            (
                Some(token.clone()),
                Some(RevokeGrant {
                    table: Rc::clone(&self.table),
                    grant: token,
                }),
            )
        };
        let ctx = BridgeContext {
            invocation,
            config: bindings.config,
            secrets: bindings.secrets,
            events_token,
            databases,
            queues,
            kv,
            buckets,
            metrics_datasets,
            sockets,
            webhooks_token,
            network: bindings.network,
            notify_token,
            origin_token,
            ai_token,
            bindings_token,
            host_env: bindings.host_env,
            host_files: bindings.host_files,
            scopes: bindings.scopes,
        };
        let ctx_json = context_header(&ctx)?;
        let grants = Rc::new(OpenGrants {
            _events: events_grant,
            _databases: database_grants,
            _queues: queue_grants,
            _kv: kv_grants,
            _buckets: bucket_grants,
            _metrics_datasets: dataset_grants,
            _sockets: sockets_grant,
            _webhooks: webhooks_grant,
            _notify: notify_grant,
            _origin: origin_grant,
            _ai: ai_grant,
            _bindings: bindings_revoke,
        });
        let keepalive: Option<Rc<dyn std::any::Any>> =
            Some(Rc::clone(&grants) as Rc<dyn std::any::Any>);
        let invoke =
            InvokeClient::with_keepalive(self.http.clone(), Some(ctx_json.clone()), keepalive);

        let mut exported = Entrypoints::default();
        if self.exports(Entrypoint::Storefront) {
            exported.storefront = Some(Box::new(ContentSourceClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Storage) {
            exported.storage = Some(Box::new(InvokeDestination {
                http: self.http.clone(),
                ctx: Rc::from(ctx_json.as_str()),
                typed: DestinationClient::new(invoke.typed(), MAX_STREAM_WINDOW_BYTES),
            }));
        }
        if self.exports(Entrypoint::DatabaseAdapter) {
            exported.database_adapter = Some(Box::new(DatabaseClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::RemoteLibrary) {
            exported.remote_library = Some(Box::new(RemoteLibraryClient::new(invoke.typed())));
        }
        if !self.capabilities.consumes.is_empty() {
            exported.event_consumer = Some(Box::new(EventConsumerClient::new(invoke.typed())));
        }
        if !self.capabilities.queue_consumers.is_empty() {
            exported.queue_consumer = Some(Box::new(QueueConsumerClient::new(invoke.typed())));
        }
        if !self.capabilities.crons.is_empty() {
            exported.scheduled_handler = Some(Box::new(InvokeScheduledHandler {
                http: self.http.clone(),
                ctx: ctx.clone(),
                grants: Rc::clone(&grants),
                table: Rc::clone(&self.table),
            }));
        }
        if self.exports(Entrypoint::Oidc) {
            exported.oidc = Some(Box::new(OidcClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Cli) {
            exported.cli = Some(Box::new(PluginCliClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Metadata) {
            exported.metadata = Some(Box::new(MetadataProviderClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::MetadataFiles) {
            exported.metadata_files = Some(Box::new(MetadataFilesClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Notifier) {
            exported.notifier = Some(Box::new(NotifierClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Ai) {
            exported.ai = Some(Box::new(AiModelsClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Provisioning) {
            exported.provisioning = Some(Box::new(ProvisioningClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::ObservabilityDestination) {
            exported.observability_destination = Some(Box::new(
                ObservabilityDestinationClient::new(invoke.typed()),
            ));
        }
        if self.capabilities.sockets {
            exported.socket_handler = Some(Box::new(SocketHandlerClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::Ingress) {
            exported.ingress = Some(Box::new(IngressClient::new(invoke.typed())));
        }
        if self.capabilities.webhooks {
            exported.webhook_handler = Some(Box::new(WebhookHandlerClient::new(invoke.typed())));
        }
        if self.exports(Entrypoint::MediaDownload) {
            exported.media_download = Some(Box::new(InvokeMediaDownloader {
                typed: MediaDownloaderClient::new(invoke.typed(), MAX_STREAM_WINDOW_BYTES),
                table: Rc::clone(&self.table),
            }));
        }
        if self.runs_jobs() {
            exported.job_runner = Some(Box::new(InvokeJobRunner {
                http: self.http.clone(),
                ctx,
                table: Rc::clone(&self.table),
                _grants: grants,
            }));
        }
        Ok(exported)
    }
}

/// Boxes the guest's typed clients as the exported [`Entrypoints`], keeping
/// only the families in `allowed`.
fn native_entrypoints(opened: OpenedEntrypoints, allowed: &[&str]) -> Entrypoints {
    let allow = |name: &str| allowed.contains(&name);
    let OpenedEntrypoints {
        event_consumer,
        job_runner,
        storefront,
        storage,
        database_adapter,
        remote_library,
        cli,
        oidc,
        queue_consumer,
        scheduled_handler,
        metadata,
        media_download,
        socket_handler,
        webhook_handler,
        metadata_files,
        notifier,
        ingress,
        ai,
        provisioning,
        observability_destination,
    } = opened;
    Entrypoints {
        event_consumer: event_consumer
            .filter(|_| allow(FAMILY_EVENT_CONSUMER))
            .map(|c| Box::new(c) as Box<dyn EventConsumer>),
        queue_consumer: queue_consumer
            .filter(|_| allow(FAMILY_QUEUE_CONSUMER))
            .map(|c| Box::new(c) as Box<dyn QueueConsumer>),
        scheduled_handler: scheduled_handler
            .filter(|_| allow(FAMILY_SCHEDULED_HANDLER))
            .map(|c| Box::new(c) as Box<dyn ScheduledHandler>),
        job_runner: job_runner
            .filter(|_| allow(FAMILY_JOB_RUNNER))
            .map(|c| Box::new(c) as Box<dyn JobRunner>),
        storefront: storefront
            .filter(|_| allow(Entrypoint::Storefront.wire_name()))
            .map(|c| Box::new(c) as Box<dyn ContentSource>),
        storage: storage
            .filter(|_| allow(Entrypoint::Storage.wire_name()))
            .map(|c| Box::new(c) as Box<dyn Destination>),
        database_adapter: database_adapter
            .filter(|_| allow(Entrypoint::DatabaseAdapter.wire_name()))
            .map(|c| Box::new(c) as Box<dyn Database>),
        remote_library: remote_library
            .filter(|_| allow(Entrypoint::RemoteLibrary.wire_name()))
            .map(|c| Box::new(c) as Box<dyn RemoteLibrary>),
        cli: cli
            .filter(|_| allow(Entrypoint::Cli.wire_name()))
            .map(|c| Box::new(c) as Box<dyn PluginCli>),
        oidc: oidc
            .filter(|_| allow(Entrypoint::Oidc.wire_name()))
            .map(|c| Box::new(c) as Box<dyn Oidc>),
        metadata: metadata
            .filter(|_| allow(Entrypoint::Metadata.wire_name()))
            .map(|c| Box::new(c) as Box<dyn MetadataProvider>),
        media_download: media_download
            .filter(|_| allow(Entrypoint::MediaDownload.wire_name()))
            .map(|c| Box::new(c) as Box<dyn MediaDownloader>),
        socket_handler: socket_handler
            .filter(|_| allow(FAMILY_SOCKET_HANDLER))
            .map(|c| Box::new(c) as Box<dyn SocketHandler>),
        webhook_handler: webhook_handler
            .filter(|_| allow(FAMILY_WEBHOOK_HANDLER))
            .map(|c| Box::new(c) as Box<dyn WebhookHandler>),
        metadata_files: metadata_files
            .filter(|_| allow(Entrypoint::MetadataFiles.wire_name()))
            .map(|c| Box::new(c) as Box<dyn MetadataFiles>),
        notifier: notifier
            .filter(|_| allow(Entrypoint::Notifier.wire_name()))
            .map(|c| Box::new(c) as Box<dyn Notifier>),
        ingress: ingress
            .filter(|_| allow(Entrypoint::Ingress.wire_name()))
            .map(|c| Box::new(c) as Box<dyn Ingress>),
        ai: ai
            .filter(|_| allow(Entrypoint::Ai.wire_name()))
            .map(|c| Box::new(c) as Box<dyn AiModels>),
        provisioning: provisioning
            .filter(|_| allow(Entrypoint::Provisioning.wire_name()))
            .map(|c| Box::new(c) as Box<dyn Provisioning>),
        observability_destination: observability_destination
            .filter(|_| allow(Entrypoint::ObservabilityDestination.wire_name()))
            .map(|c| Box::new(c) as Box<dyn ObservabilityDestination>),
    }
}

/// `POST /open` body: the open context plus the families the launcher asks
/// the adapter isolate to authorize.
#[derive(Serialize)]
struct OpenCall<'a> {
    context: &'a BridgeContext,
    entrypoints: &'a [&'static str],
}

/// `POST /open` reply: the authorized subset of the requested families.
#[derive(serde::Deserialize)]
struct OpenReply {
    #[serde(default)]
    entrypoints: Vec<String>,
}

/// Bridge projection of one `PluginWorker.open`: the `Invocation` envelope
/// plus the granted `CONFIG` / `SECRETS` bindings, carried as the `context`
/// field of `/open` and the `x-bookclerk-context` header of every `/invoke`
/// and stream request, which the isolate-side SDK installs on the author's
/// `env`. `eventsToken` is the granted-channel bearer the adapter isolate
/// turns into the author's `EVENTS` binding, `databases` maps each named
/// `[[databases]]` binding to its database-only bearer for `/db/execute`,
/// `queues` maps each `[[queues.producers]]` binding to its queue-only
/// bearer for `/queues/send`, and `sockets` maps the `[sockets]` binding to
/// its bearer for `/sockets/*`; the author sees no token, only the bindings
/// the adapter builds.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeContext {
    invocation: Invocation,
    config: ExtensibleConfig,
    secrets: ExtensibleConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    events_token: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    databases: BTreeMap<String, String>,
    /// `[[queues.producers]]` binding → queue-only bearer for `/queues/send`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    queues: BTreeMap<String, String>,
    /// `[[kv_namespaces]]` binding → kv-only bearer for `/kv/*`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    kv: BTreeMap<String, String>,
    /// `[[buckets]]` binding → bucket-only bearer for `/bucket/*`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    buckets: BTreeMap<String, String>,
    /// `[[metrics.datasets]]` binding → dataset-only bearer for
    /// `/metrics/write`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    metrics_datasets: BTreeMap<String, String>,
    /// `[sockets]` binding name → sockets-only bearer for `/sockets/*`; at
    /// most one entry.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sockets: BTreeMap<String, String>,
    /// Webhooks-only bearer for `/webhooks/*`, when the manifest declares
    /// `[[webhooks]]`; the binding is always named `WEBHOOKS`.
    #[serde(skip_serializing_if = "Option::is_none")]
    webhooks_token: Option<String>,
    /// `NETWORK`: the network grant in effect, which the adapter hands the
    /// author as `env.NETWORK`.
    network: bookclerk_plugin_abi::NetworkGrant,
    /// Notify-only bearer for `/notify/raise`, when the manifest declares
    /// `[[notifications.types]]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    notify_token: Option<String>,
    /// Origin-only bearer for `/origin/fetch`: the `ORIGIN` binding of the
    /// active relay ingress plugin.
    #[serde(skip_serializing_if = "Option::is_none")]
    origin_token: Option<String>,
    /// Ai-only bearer for `/ai/run`, when the manifest declares
    /// `[ai].calls` and the operator approved it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_token: Option<String>,
    /// Bearer for the `[bindings]` calls, when the operator approved a scope
    /// of any; the adapter installs `env.LIBRARY`, `env.ACTIVITY`,
    /// `env.DISCOVER` and `env.PATRONS` by the scopes in [`Self::scopes`].
    #[serde(skip_serializing_if = "Option::is_none")]
    bindings_token: Option<String>,
    /// `HOST_ENV`: approved host variables by short name, which the adapter
    /// hands the author as `env.HOST_ENV`; omitted when empty.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    host_env: bookclerk_plugin_abi::HostValues,
    /// `HOST_FILES`: approved host file contents by manifest path, which the
    /// adapter hands the author as `env.HOST_FILES`; omitted when empty.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    host_files: bookclerk_plugin_abi::HostValues,
    /// Approved consent scopes, which the adapter answers
    /// `env.EVENTS.granted(scope)` from; omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    scopes: Vec<String>,
}

/// `JobRunner.job` context: the durable job id on top of the open context.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JobBridgeContext<'a> {
    job_id: &'a str,
    #[serde(flatten)]
    base: &'a BridgeContext,
}

/// Grants minted at `open` that live as long as any exported entrypoint of
/// that `open` (the `InvokeClient` keepalive and the job runner both hold
/// this).
struct OpenGrants {
    _events: Option<Rc<RevokeGrant>>,
    _databases: Vec<RevokeGrant>,
    _queues: Vec<RevokeGrant>,
    _kv: Vec<RevokeGrant>,
    _buckets: Vec<RevokeGrant>,
    _metrics_datasets: Vec<RevokeGrant>,
    _sockets: Option<RevokeGrant>,
    _webhooks: Option<RevokeGrant>,
    _notify: Option<RevokeGrant>,
    _origin: Option<RevokeGrant>,
    _ai: Option<RevokeGrant>,
    _bindings: Option<RevokeGrant>,
}

/// Grant expiry for an `open`: the invocation deadline when it has one,
/// otherwise effectively the process lifetime (primary opens live as long as
/// the session).
fn grant_expiry(deadline_unix_ms: u64) -> std::time::Instant {
    let now = std::time::Instant::now();
    if deadline_unix_ms == 0 {
        return now + std::time::Duration::from_secs(10 * 365 * 24 * 3600);
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    now + std::time::Duration::from_millis(deadline_unix_ms.saturating_sub(now_ms))
        + std::time::Duration::from_secs(60)
}

fn map_http(err: anyhow::Error) -> PluginError {
    let msg = err.to_string();
    if let Some((code, rest)) = msg.split_once(": ") {
        return PluginError::from_wire(code, rest);
    }
    PluginError::internal(msg)
}

/// Bridge JSON is the camelCase projection of the typed Cap'n structs (bytes
/// as base64), used by the control plane only. The isolate side decodes with
/// the same generated types.
fn to_bridge_json<T: Serialize>(value: &T) -> AbiResult<serde_json::Value> {
    serde_json::to_value(value)
        .map_err(|err| PluginError::internal(format!("bridge request encode failed: {err}")))
}

fn from_bridge_json<T: DeserializeOwned>(path: &str, value: serde_json::Value) -> AbiResult<T> {
    serde_json::from_value(value).map_err(|err| {
        PluginError::internal(format!("bridge reply for {path} is malformed: {err}"))
    })
}

/// POST a control-plane envelope and decode its JSON reply.
async fn call<P: Serialize, R: DeserializeOwned>(
    http: &BridgeHttp,
    path: &str,
    body: &P,
) -> AbiResult<R> {
    let reply = http
        .json_post(path, &to_bridge_json(body)?)
        .await
        .map_err(map_http)?;
    from_bridge_json(path, reply)
}

/// `x-bookclerk-context` header value: the typed context as bridge JSON.
fn context_header<C: Serialize>(ctx: &C) -> AbiResult<String> {
    serde_json::to_string(ctx)
        .map_err(|err| PluginError::internal(format!("context encode failed: {err}")))
}

#[async_trait(?Send)]
impl PluginWorker for WorkerdRoot {
    async fn describe(&self) -> AbiResult<PluginDescribe> {
        let describe: PluginDescribe = match &self.backend {
            Backend::Author { .. } => call(&self.http, "/describe", &serde_json::json!({})).await?,
            Backend::Native(client) => self.describe_native(client).await?,
        };
        if describe.api_version != PRODUCT_API_VERSION {
            return Err(PluginError::unsupported(format!(
                "unsupported apiVersion {}",
                describe.api_version
            )));
        }
        Ok(describe)
    }

    async fn open(&self, invocation: Invocation, bindings: Bindings) -> AbiResult<Entrypoints> {
        match &self.backend {
            Backend::Native(client) => self.open_native(client, invocation, bindings).await,
            Backend::Author { sockets_binding } => {
                self.open_author(invocation, bindings, sockets_binding)
            }
        }
    }

    /// `PluginWorker.databaseMigrations`: typed forward to the native guest,
    /// or the same Cap'n envelope on `/invoke` (no context: this is a
    /// worker-level call, not an entrypoint call).
    async fn database_migrations(&self, binding: &str) -> AbiResult<Vec<PluginMigration>> {
        let migrations = match &self.backend {
            Backend::Native(client) => client.database_migrations(binding).await?,
            Backend::Author { .. } => {
                let worker = PluginClient::new(
                    InvokeClient::new(self.http.clone(), None).typed(),
                    MAX_STREAM_WINDOW_BYTES,
                );
                worker.database_migrations(binding).await?
            }
        };
        require_plugin_migration_registration(&migrations)?;
        Ok(migrations)
    }

    /// Fans `shutdown` out to the native guest (when present) and to the
    /// adapter isolate's `shutdown` hook; both run even if one fails.
    async fn shutdown(&self) -> AbiResult<()> {
        let native = match &self.backend {
            Backend::Native(client) => client.shutdown().await,
            Backend::Author { .. } => Ok(()),
        };
        let bridge = self
            .http
            .json_post("/shutdown", &serde_json::json!({}))
            .await
            .map(|_| ())
            .map_err(map_http);
        native.and(bridge)
    }
}

/// `storage` entrypoint of an author isolate: scalar methods ride `/invoke`
/// through the typed [`DestinationClient`]; object bodies stream over the
/// dedicated routes so they never enter a Cap'n message.
struct InvokeDestination {
    http: BridgeHttp,
    /// `x-bookclerk-context` for the stream routes.
    ctx: Rc<str>,
    typed: DestinationClient,
}

#[async_trait(?Send)]
impl Destination for InvokeDestination {
    async fn head(&self, key: &str) -> AbiResult<Option<ObjectMetadata>> {
        self.typed.head(key).await
    }

    async fn list(&self, options: ListOptions) -> AbiResult<ListPage> {
        self.typed.list(options).await
    }

    async fn get(&self, key: &str, range: Option<ByteRange>) -> AbiResult<ReadResult> {
        let mut path = format!("/destination/get?key={}", percent_encode(key));
        if let Some(r) = range {
            path.push_str(&format!("&offset={}", r.offset));
            if let Some(len) = r.length {
                path.push_str(&format!("&length={len}"));
            }
        }
        let (meta, body) = self
            .http
            .get_stream_headers(&path, &[("x-bookclerk-context", &self.ctx)])
            .await
            .map_err(map_http)?;
        Ok(ReadResult { meta, body })
    }

    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> AbiResult<PutResult> {
        let path = format!("/destination/put?key={}", percent_encode(key));
        let mut extra = vec![("x-bookclerk-context", &*self.ctx)];
        let token;
        if let Some(t) = &options.commit_token {
            token = t.clone();
            extra.push(("x-bookclerk-commit-token", token.as_str()));
        }
        let stage = if options.stage_only { "1" } else { "0" };
        extra.push(("x-bookclerk-stage-only", stage));
        self.http
            .put_stream_headers(
                &path,
                body,
                options.content_type.as_deref(),
                options.content_length,
                &extra,
            )
            .await
            .map_err(map_http)
    }

    async fn copy(&self, from: &str, to: &str) -> AbiResult<CopyResult> {
        self.typed.copy(from, to).await
    }

    async fn delete(&self, key: &str) -> AbiResult<()> {
        self.typed.delete(key).await
    }

    async fn commit(&self, key: &str, commit_token: &str) -> AbiResult<PutResult> {
        self.typed.commit(key, commit_token).await
    }

    async fn abort_stage(&self, key: &str, commit_token: &str) -> AbiResult<()> {
        self.typed.abort_stage(key, commit_token).await
    }
}

/// `jobRunner` entrypoint of an author isolate. Each run mints one grant
/// token for the host `JobController` stubs (input / output / progress /
/// cancel), which travel in the `JobRunner.job$Params` capability table as
/// [`GrantCap`] descriptors; named database bindings ride the open context.
struct InvokeJobRunner {
    http: BridgeHttp,
    ctx: BridgeContext,
    table: GrantedTable,
    /// Keeps the `EVENTS` and database grants alive while the job runner is
    /// exported.
    _grants: Rc<OpenGrants>,
}

#[async_trait(?Send)]
impl JobRunner for InvokeJobRunner {
    async fn job(&self, controller: JobController) -> AbiResult<JobOutcome> {
        let JobController {
            invocation,
            input,
            output,
            progress,
            cancel,
        } = controller;
        // Jobs never receive the host library as guest SQL; durable plugin
        // state uses the named bindings below.
        let (allow_database, max_request_bytes) = granted_database_budget(None);
        let grant = format!("{:032x}", rand::random::<u128>());
        self.table.borrow_mut().insert(
            grant.clone(),
            GrantedSlot {
                input: Some(input),
                output: Some(Rc::from(output)),
                progress: Some(progress),
                cancel: Some(cancel),
                expires: std::time::Instant::now() + std::time::Duration::from_secs(3600),
                allow_open: true,
                allow_put: true,
                allow_progress: true,
                database: None,
                allow_database,
                sql_policy: GuestSqlPolicy::host_authoritative(),
                max_request_bytes,
                events: None,
                queue: None,
                kv: None,
                bucket: None,
                metrics_dataset: None,
                sockets: None,
                webhooks: None,
                bindings: None,
                notify: None,
                origin: None,
                ai: None,
            },
        );
        let _revoke = RevokeGrant {
            table: Rc::clone(&self.table),
            grant: grant.clone(),
        };
        let ctx_json = context_header(&JobBridgeContext {
            job_id: &self.ctx.invocation.id,
            base: &self.ctx,
        })?;
        let runner = JobRunnerClient::new(
            InvokeClient::new(self.http.clone(), Some(ctx_json)).typed(),
            MAX_STREAM_WINDOW_BYTES,
        );
        let token = || grant.clone();
        runner
            .job_with_capabilities(
                &invocation,
                GrantCap::client(CapDescriptor::Source { token: token() }),
                GrantCap::client(CapDescriptor::Destination { token: token() }),
                GrantCap::client(CapDescriptor::Progress { token: token() }),
                GrantCap::client(CapDescriptor::Cancellation { token: token() }),
            )
            .await
    }
}

/// `scheduled` trigger of an author isolate. Each fire mints one
/// cancel-only grant for the host's probe, which travels in the
/// `scheduled$Params` capability table as a [`GrantCap`] descriptor; the
/// isolate long-polls the granted `GET /cancel` route and aborts the
/// controller's signal when it answers.
///
/// The fire also runs on its own copies of the open's binding grants
/// (`EVENTS`, databases, queues, KV, sockets, webhooks, `NOTIFY`, `ORIGIN`,
/// `AI`, and those of `[bindings]`). They are revoked when the fire returns or is dropped, and as soon
/// as the cancellation probe reports the fire cancelled (or fails), so a
/// handler that keeps running after the host stopped awaiting it has no
/// granted side effects left.
struct InvokeScheduledHandler {
    /// Bridge HTTP client for the fire's `/invoke` call.
    http: BridgeHttp,
    /// The open's bridge context, whose grant tokens each fire copies.
    ctx: BridgeContext,
    /// The open's grants, kept alive for the fire's call.
    grants: Rc<OpenGrants>,
    /// Granted-channel table the fire's grants live in.
    table: GrantedTable,
}

impl InvokeScheduledHandler {
    /// Copies the open's binding grants for one fire.
    ///
    /// # Returns
    ///
    /// The fire's bridge context (the open's, with each grant token replaced
    /// by the fire's copy) and the copies' tokens. A token whose grant is
    /// already gone gets a fresh token with no grant, so the binding stays
    /// refused.
    fn fire_grants(&self) -> (BridgeContext, Vec<String>) {
        let expires = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        let mut minted = Vec::new();
        let mut copy = |token: &mut String| {
            let fresh = format!("{:032x}", rand::random::<u128>());
            let slot = self
                .table
                .borrow()
                .get(token.as_str())
                .and_then(|slot| slot.invocation_copy(expires));
            if let Some(slot) = slot {
                self.table.borrow_mut().insert(fresh.clone(), slot);
            }
            minted.push(fresh.clone());
            *token = fresh;
        };
        let mut ctx = self.ctx.clone();
        let singles = [
            &mut ctx.events_token,
            &mut ctx.webhooks_token,
            &mut ctx.notify_token,
            &mut ctx.origin_token,
            &mut ctx.ai_token,
            &mut ctx.bindings_token,
        ];
        for token in singles.into_iter().flatten() {
            copy(token);
        }
        for map in [
            &mut ctx.databases,
            &mut ctx.queues,
            &mut ctx.kv,
            &mut ctx.buckets,
            &mut ctx.metrics_datasets,
            &mut ctx.sockets,
        ] {
            map.values_mut().for_each(&mut copy);
        }
        (ctx, minted)
    }
}

/// Revokes a set of grants at most once: when the holder drops, or earlier
/// through [`FireGrants::revoke`].
struct FireGrants {
    /// Table the grants live in.
    table: GrantedTable,
    /// Tokens still to revoke; emptied by the first revoke.
    tokens: RefCell<Vec<String>>,
}

impl FireGrants {
    /// Removes every grant still listed.
    fn revoke(&self) {
        let tokens = std::mem::take(&mut *self.tokens.borrow_mut());
        // Collected first, dropped after the table borrow ends.
        let removed: Vec<_> = {
            let mut table = self.table.borrow_mut();
            tokens
                .iter()
                .filter_map(|token| table.remove(token))
                .collect()
        };
        drop(removed);
    }
}

impl Drop for FireGrants {
    fn drop(&mut self) {
        self.revoke();
    }
}

/// The host's cancellation probe for one fire, which revokes the fire's
/// binding grants once a poll reports the fire cancelled or fails (a failed
/// poll is treated as cancelled, as every caller of the probe must).
struct RevokeOnCancel {
    /// The host's probe.
    inner: Box<dyn Cancellation>,
    /// The fire's binding grants. Weak, so the probe's slot never owns them:
    /// they drop with the fire, never inside a table borrow.
    grants: std::rc::Weak<FireGrants>,
}

#[async_trait(?Send)]
impl Cancellation for RevokeOnCancel {
    async fn poll(&self) -> AbiResult<bool> {
        let out = self.inner.poll().await;
        if !matches!(out, Ok(false)) {
            if let Some(grants) = self.grants.upgrade() {
                grants.revoke();
            }
        }
        out
    }
}

#[async_trait(?Send)]
impl ScheduledHandler for InvokeScheduledHandler {
    async fn scheduled(
        &self,
        controller: ScheduledController,
        cancel: Box<dyn Cancellation>,
    ) -> AbiResult<()> {
        let (ctx, minted) = self.fire_grants();
        let fire_grants = Rc::new(FireGrants {
            table: Rc::clone(&self.table),
            tokens: RefCell::new(minted),
        });
        let grant = format!("{:032x}", rand::random::<u128>());
        self.table.borrow_mut().insert(
            grant.clone(),
            GrantedSlot::cancel_only(
                Box::new(RevokeOnCancel {
                    inner: cancel,
                    grants: Rc::downgrade(&fire_grants),
                }),
                std::time::Instant::now() + std::time::Duration::from_secs(3600),
            ),
        );
        let _revoke = RevokeGrant {
            table: Rc::clone(&self.table),
            grant: grant.clone(),
        };
        let keepalive: Option<Rc<dyn std::any::Any>> =
            Some(Rc::clone(&self.grants) as Rc<dyn std::any::Any>);
        let typed = ScheduledHandlerClient::new(
            InvokeClient::with_keepalive(self.http.clone(), Some(context_header(&ctx)?), keepalive)
                .typed(),
        );
        let out = typed
            .scheduled_with_cancel(
                &controller,
                GrantCap::client(CapDescriptor::Cancellation { token: grant }),
            )
            .await;
        drop(fire_grants);
        out
    }
}

/// `mediaDownload` entrypoint of an author isolate. Each `downloadMedia` call mints
/// one put-only grant token for the host sink, which travels in the
/// `downloadMedia$Params` capability table as a [`GrantCap`] descriptor; the
/// isolate streams each body to the granted `PUT /put` route.
struct InvokeMediaDownloader {
    /// Typed client over `/invoke`.
    typed: MediaDownloaderClient,
    /// Granted-channel table the sink grant lives in.
    table: GrantedTable,
}

#[async_trait(?Send)]
impl MediaDownloader for InvokeMediaDownloader {
    async fn health(&self) -> AbiResult<HealthOk> {
        self.typed.health().await
    }

    async fn download_media(
        &self,
        params: MediaDownloadParams,
        sink: Box<dyn Destination>,
    ) -> AbiResult<Vec<DownloadResult>> {
        let grant = format!("{:032x}", rand::random::<u128>());
        self.table.borrow_mut().insert(
            grant.clone(),
            GrantedSlot::output_only(
                Rc::from(sink),
                std::time::Instant::now() + std::time::Duration::from_secs(3600),
            ),
        );
        let _revoke = RevokeGrant {
            table: Rc::clone(&self.table),
            grant: grant.clone(),
        };
        self.typed
            .download_media_with_sink(
                params,
                GrantCap::client(CapDescriptor::Destination { token: grant }),
            )
            .await
    }
}

/// Negotiates the granted `execute` body budget.
///
/// When no session is granted, the isolate cannot call `/db/execute`.
/// When a session is granted, the host scalar ceiling applies.
fn granted_database_budget(database: Option<&dyn GuestDatabase>) -> (bool, u32) {
    match database {
        None => (false, 0),
        Some(_) => (true, MAX_SCALAR_BYTES),
    }
}

struct RevokeGrant {
    table: GrantedTable,
    grant: String,
}

impl Drop for RevokeGrant {
    fn drop(&mut self) {
        // The slot drops after the table borrow ends: dropping it may run
        // code that reaches the table again.
        let removed = self.table.borrow_mut().remove(&self.grant);
        drop(removed);
    }
}

pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    use bookclerk_plugin_abi::ExecuteReply;

    struct BudgetSession;

    #[async_trait(?Send)]
    impl GuestDatabase for BudgetSession {
        async fn execute(
            &self,
            _request: bookclerk_plugin_abi::ExecuteRequest,
        ) -> AbiResult<ExecuteReply> {
            Err(PluginError::unsupported("execute"))
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn granted_budget_fails_closed_without_database() {
        assert_eq!(granted_database_budget(None), (false, 0));
        assert_eq!(
            granted_database_budget(Some(&BudgetSession)),
            (true, MAX_SCALAR_BYTES)
        );
    }

    /// A probe that answers its polls in order, then `true`.
    struct ScriptedCancel(RefCell<Vec<AbiResult<bool>>>);

    #[async_trait(?Send)]
    impl Cancellation for ScriptedCancel {
        async fn poll(&self) -> AbiResult<bool> {
            let mut left = self.0.borrow_mut();
            if left.is_empty() {
                Ok(true)
            } else {
                left.remove(0)
            }
        }
    }

    /// A scheduled handler over an open whose `eventsToken` and `DB` grants
    /// exist and whose `webhooksToken` was already revoked.
    fn fire_handler(table: &GrantedTable) -> InvokeScheduledHandler {
        let expires = std::time::Instant::now() + std::time::Duration::from_secs(60);
        for token in ["ev", "tok"] {
            table.borrow_mut().insert(
                token.to_string(),
                GrantedSlot::database_only(Rc::new(BudgetSession), expires),
            );
        }
        InvokeScheduledHandler {
            http: BridgeHttp {
                addr: crate::bridge_addr::BridgeAddr::Tcp(1),
                token: "t".into(),
            },
            ctx: BridgeContext {
                invocation: Invocation::default(),
                config: ExtensibleConfig::default(),
                secrets: ExtensibleConfig::default(),
                events_token: Some("ev".into()),
                databases: BTreeMap::from([("DB".to_string(), "tok".to_string())]),
                queues: BTreeMap::new(),
                kv: BTreeMap::new(),
                buckets: BTreeMap::new(),
                metrics_datasets: BTreeMap::new(),
                sockets: BTreeMap::new(),
                webhooks_token: Some("wtok".into()),
                network: bookclerk_plugin_abi::NetworkGrant::default(),
                notify_token: None,
                origin_token: None,
                ai_token: None,
                bindings_token: None,
                host_env: BTreeMap::new(),
                host_files: BTreeMap::new(),
                scopes: vec!["activity.progress:read".into()],
            },
            grants: Rc::new(OpenGrants {
                _events: None,
                _databases: Vec::new(),
                _queues: Vec::new(),
                _kv: Vec::new(),
                _buckets: Vec::new(),
                _metrics_datasets: Vec::new(),
                _sockets: None,
                _webhooks: None,
                _notify: None,
                _origin: None,
                _ai: None,
                _bindings: None,
            }),
            table: Rc::clone(table),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_cancelled_fire_loses_its_granted_bindings() {
        let table: GrantedTable = Rc::default();
        let handler = fire_handler(&table);
        let (ctx, minted) = handler.fire_grants();
        let events = ctx.events_token.clone().expect("events copy");
        let db = ctx.databases["DB"].clone();
        let webhooks = ctx.webhooks_token.clone().expect("webhooks copy");
        assert_eq!(minted.len(), 3);
        assert!(![events.as_str(), db.as_str()].contains(&"ev"));
        assert!(
            table.borrow().contains_key(&events),
            "the fire's EVENTS copy"
        );
        assert!(table.borrow().contains_key(&db), "the fire's DB copy");
        assert!(
            !table.borrow().contains_key(&webhooks),
            "a revoked open grant stays refused for the fire"
        );

        let grants = Rc::new(FireGrants {
            table: Rc::clone(&table),
            tokens: RefCell::new(minted),
        });
        let probe = RevokeOnCancel {
            inner: Box::new(ScriptedCancel(RefCell::new(vec![Ok(false)]))),
            grants: Rc::downgrade(&grants),
        };
        assert!(!probe.poll().await.expect("poll"));
        assert!(table.borrow().contains_key(&db), "still running: kept");
        assert!(
            probe.poll().await.expect("poll"),
            "the host cancelled the fire"
        );
        assert!(!table.borrow().contains_key(&events));
        assert!(!table.borrow().contains_key(&db));
        assert!(
            table.borrow().contains_key("ev") && table.borrow().contains_key("tok"),
            "the open's own grants outlive the fire"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_probe_or_a_finished_fire_revokes_its_bindings() {
        let table: GrantedTable = Rc::default();
        let handler = fire_handler(&table);
        let (ctx, minted) = handler.fire_grants();
        let db = ctx.databases["DB"].clone();
        let grants = Rc::new(FireGrants {
            table: Rc::clone(&table),
            tokens: RefCell::new(minted),
        });
        let probe = RevokeOnCancel {
            inner: Box::new(ScriptedCancel(RefCell::new(vec![Err(
                PluginError::unavailable("host gone"),
            )]))),
            grants: Rc::downgrade(&grants),
        };
        assert!(probe.poll().await.is_err());
        assert!(
            !table.borrow().contains_key(&db),
            "a failed poll fails closed"
        );

        let (ctx, minted) = handler.fire_grants();
        let db = ctx.databases["DB"].clone();
        let grants = FireGrants {
            table: Rc::clone(&table),
            tokens: RefCell::new(minted),
        };
        assert!(table.borrow().contains_key(&db));
        drop(grants);
        assert!(
            !table.borrow().contains_key(&db),
            "the fire's end revokes them"
        );
        assert!(table.borrow().contains_key("tok"));
    }

    #[test]
    fn invocation_copies_never_share_per_call_capabilities() {
        let expires = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let cancel =
            GrantedSlot::cancel_only(Box::new(ScriptedCancel(RefCell::new(Vec::new()))), expires);
        assert!(cancel.invocation_copy(expires).is_none());
        let later = expires + std::time::Duration::from_secs(600);
        let db = GrantedSlot::database_only(Rc::new(BudgetSession), expires)
            .invocation_copy(later)
            .expect("binding-only grants copy");
        assert_eq!(db.expires, expires, "a copy never outlives the original");
        assert!(db.database.is_some());
    }

    #[test]
    fn job_context_flattens_the_open_context() {
        let base = BridgeContext {
            invocation: Invocation {
                id: "open-1".into(),
                ..Invocation::default()
            },
            config: ExtensibleConfig::default(),
            secrets: ExtensibleConfig::default(),
            events_token: Some("ev".into()),
            databases: BTreeMap::from([("DB".to_string(), "tok".to_string())]),
            queues: BTreeMap::from([("NOTIFY".to_string(), "qtok".to_string())]),
            kv: BTreeMap::from([("KV".to_string(), "ktok".to_string())]),
            buckets: BTreeMap::from([("FILES".to_string(), "btok".to_string())]),
            metrics_datasets: BTreeMap::from([("DOWNLOADS".to_string(), "mtok".to_string())]),
            sockets: BTreeMap::from([("SOCKETS".to_string(), "stok".to_string())]),
            webhooks_token: Some("wtok".into()),
            network: bookclerk_plugin_abi::NetworkGrant::default(),
            notify_token: None,
            origin_token: Some("otok".into()),
            ai_token: None,
            bindings_token: None,
            host_env: BTreeMap::from([("AWS_PROFILE".to_string(), "prod".to_string())]),
            host_files: BTreeMap::new(),
            scopes: vec!["activity.progress:read".into()],
        };
        let json = context_header(&JobBridgeContext {
            job_id: &base.invocation.id,
            base: &base,
        })
        .expect("encode");
        let v: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(v["jobId"], "open-1");
        assert_eq!(v["invocation"]["id"], "open-1");
        assert_eq!(v["eventsToken"], "ev");
        assert_eq!(v["databases"]["DB"], "tok");
        assert_eq!(v["queues"]["NOTIFY"], "qtok");
        assert_eq!(v["kv"]["KV"], "ktok");
        assert_eq!(v["buckets"]["FILES"], "btok");
        assert_eq!(v["metricsDatasets"]["DOWNLOADS"], "mtok");
        assert_eq!(v["scopes"][0], "activity.progress:read");
        assert_eq!(v["sockets"]["SOCKETS"], "stok");
        assert_eq!(v["originToken"], "otok");
        assert_eq!(v["webhooksToken"], "wtok");
        assert!(v.get("config").is_some());
        assert_eq!(v["network"]["outbound"], false, "{v}");
        assert_eq!(v["hostEnv"]["AWS_PROFILE"], "prod");
        assert!(v.get("hostFiles").is_none(), "empty maps are omitted: {v}");
    }
}
