//! Host session for plugin Cap'n Proto guests (object-capability + streams).
//!
//! Cap'n Proto clients are `!Send`, so the vat runs on a dedicated current-thread
//! runtime. Host [`StorageBackend`] methods send work onto that thread.

#![allow(clippy::missing_docs_in_private_items)]
#![allow(clippy::arc_with_non_send_sync)]

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::anyhow;
use async_trait::async_trait;
use bookclerk_config::Config;
use bookclerk_plugin_abi::HostAdapterDatabaseSession;
use bookclerk_plugin_sdk::{
    connect_plugin, negotiate_rpc_features, BindingValues, ByteRange as AbiByteRange, Cancellation,
    CopyResult, Database, Destination, DomainEvent, EventConsumer, EventPublisher, EventResult,
    HostBindings, Invocation, JobInvocation, JobInvocationLease, ListOptions, ObjectMetadata, Oidc,
    OidcClientTemplate, OpenedEntrypoints, PluginCli, PluginClient, PluginDescribe, PutResult,
    ReadResult, ScalarLimits, Source, StreamCopySpec, WriteOptions, FEATURE_SCALAR_LIMITS,
    FEATURE_STORAGE_COPY, FEATURE_STREAMS, MAX_STREAM_WINDOW_BYTES, PRODUCT_API_VERSION,
};
use bookclerk_storage::{
    ByteRange, ListPage, ObjectMeta, ObjectProbe, PutStreamResult, StorageBackend, StorageError,
};
use bytes::Bytes;
use serde_json::Value;
use tokio::io::AsyncRead;
use tokio::sync::{mpsc, oneshot, Notify};

use crate::consent::EventAccess;
use crate::discover::DiscoveredPlugin;
use crate::event_publisher::{
    granted_event_subscriptions, without_identity, EventOutbox, EventReaders,
};
use crate::host::statement_trace::StatementTrace;
use crate::kv_binding::KvNamespaces;
use crate::notify_raiser::NotifyOutbox;
use crate::queue_producer::QueueOutbox;
use crate::spawn_plan::{GuestRuntimeKind, SpawnPlan, SpawnTransport};
use crate::storage_intent::{StorageOp, StorageOpReply};
use crate::vat_admission::{Admission, Ingress, VatAdmission, VatStop};
use crate::PluginManifest;
use crate::{PluginError, Result};

/// Send-safe constructor for a per-binding [`bookclerk_plugin_sdk::GuestDatabase`].
///
/// `GuestDatabase` trait objects are `?Send`, so named plugin database
/// bindings cross into the vat task as factories and are constructed on the
/// vat thread just before each `PluginWorker.open`. The factory receives the
/// session's or the job's cancel flag and the host lease deadline (`0` for
/// none), so binding execute can abort and cap `deadlineUnixMs`.
pub type GuestDatabaseFactory =
    Arc<dyn Fn(Arc<AtomicBool>, u64) -> Arc<dyn bookclerk_plugin_sdk::GuestDatabase> + Send + Sync>;

/// One session's `[[databases]]`, by binding name.
///
/// Shared between the session and its vat: the databases are opened with the
/// running guest's migrations, so they arrive after the vat has started and
/// before the session takes its first call. Unset means none.
#[derive(Clone, Default)]
struct SessionDatabases(Arc<std::sync::OnceLock<Vec<(String, GuestDatabaseFactory)>>>);

impl SessionDatabases {
    /// Hands `opened` to every later `open`. Only the first call counts.
    fn set(&self, opened: Vec<(String, GuestDatabaseFactory)>) {
        let _ = self.0.set(opened);
    }

    /// The databases bound to one open's `cancel` flag and deadline.
    ///
    /// # Arguments
    ///
    /// * `cancel` - Raised, every later statement is refused as cancelled.
    /// * `deadline_unix_ms` - Latest any statement may run until, in Unix
    ///   milliseconds; `0` sets no limit.
    fn bindings(
        &self,
        cancel: &Arc<AtomicBool>,
        deadline_unix_ms: u64,
    ) -> Vec<(String, Arc<dyn bookclerk_plugin_sdk::GuestDatabase>)> {
        self.0
            .get()
            .into_iter()
            .flatten()
            .map(|(name, open)| (name.clone(), open(Arc::clone(cancel), deadline_unix_ms)))
            .collect()
    }
}

/// Type-erased typed call executed on the vat thread against one opened
/// named entrypoint `S` (or the open / missing-entrypoint error).
type EntrypointCall<S> = Box<
    dyn FnOnce(
            std::result::Result<Box<S>, bookclerk_plugin_sdk::PluginError>,
        ) -> LocalBoxFuture<'static, ()>
        + Send,
>;

/// Typed storefront call against the opened `storefront` entrypoint.
type ContentSourceCall = EntrypointCall<dyn bookclerk_plugin_sdk::ContentSource>;

/// Type-erased typed remote-library call executed on the vat thread against
/// the opened `remoteLibrary` entrypoint (or the open / missing error).
type RemoteLibraryCall = Box<
    dyn FnOnce(
            std::result::Result<
                Box<dyn bookclerk_plugin_sdk::RemoteLibrary>,
                bookclerk_plugin_sdk::PluginError,
            >,
        ) -> LocalBoxFuture<'static, ()>
        + Send,
>;

/// Typed metadata call against the opened `metadata` entrypoint.
type MetadataCall = EntrypointCall<dyn bookclerk_plugin_sdk::MetadataProvider>;

/// Typed media download call against the opened `mediaDownload` entrypoint.
type CoversCall = EntrypointCall<dyn bookclerk_plugin_sdk::MediaDownloader>;

/// Typed call against the opened `metadataFiles` entrypoint.
type MetadataFilesCall = EntrypointCall<dyn bookclerk_plugin_sdk::MetadataFiles>;

/// Typed call against the opened `notifier` entrypoint.
type NotifierCall = EntrypointCall<dyn bookclerk_plugin_sdk::Notifier>;

/// Typed call against the opened `observabilityDestination` entrypoint.
type ObservabilityCall = EntrypointCall<dyn bookclerk_plugin_abi::ObservabilityDestination>;

/// Typed call against the opened `ai` entrypoint.
type AiCall = EntrypointCall<dyn bookclerk_plugin_sdk::AiModels>;

/// Typed call against the opened `provisioning` entrypoint.
type ProvisioningCall = EntrypointCall<dyn bookclerk_plugin_abi::Provisioning>;

/// Typed call against the opened `ingress` entrypoint.
type IngressCall = EntrypointCall<dyn bookclerk_plugin_abi::Ingress>;

/// Typed call against the opened `socketHandler` entrypoint.
type SocketHandlerCall = EntrypointCall<dyn bookclerk_plugin_abi::SocketHandler>;

/// Typed call against the opened `webhookHandler` entrypoint.
type WebhookHandlerCall = EntrypointCall<dyn bookclerk_plugin_abi::WebhookHandler>;

/// `!Send` boxed future pinned for the vat's `LocalSet`.
type LocalBoxFuture<'a, T> = Pin<Box<dyn std::future::Future<Output = T> + 'a>>;

/// Work item executed on the plugin vat thread.
enum Work {
    /// `PluginWorker.describe`.
    Describe {
        /// Reply channel.
        reply: oneshot::Sender<Result<PluginDescribe>>,
    },
    /// `PluginWorker.open` for the session's primary entrypoints with the
    /// granted binding values (re-opens when the values change).
    Open {
        /// `CONFIG` / `SECRETS` values.
        values: BindingValues,
        /// Reply channel.
        reply: oneshot::Sender<Result<()>>,
    },
    /// `Destination.head`.
    Head {
        /// Object key.
        key: String,
        /// Reply channel.
        reply: oneshot::Sender<Result<Option<ObjectMetadata>>>,
    },
    /// `Destination.list`.
    List {
        /// List options.
        options: ListOptions,
        /// Reply channel.
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::ListPage>>,
    },
    /// Streamed get.
    GetStream {
        /// Object key.
        key: String,
        /// Optional range.
        range: Option<AbiByteRange>,
        /// Reply channel.
        reply: oneshot::Sender<Result<ReadResult>>,
    },
    /// Streamed put.
    PutStream {
        /// Object key.
        key: String,
        /// Body stream.
        body: Pin<Box<dyn AsyncRead + Send>>,
        /// Write options.
        options: WriteOptions,
        /// Reply channel.
        reply: oneshot::Sender<Result<PutResult>>,
    },
    /// Server-side copy.
    Copy {
        /// Source key.
        from: String,
        /// Destination key.
        to: String,
        /// Reply channel.
        reply: oneshot::Sender<Result<u64>>,
    },
    /// Delete key.
    Delete {
        /// Object key.
        key: String,
        /// Reply channel.
        reply: oneshot::Sender<Result<()>>,
    },
    /// An intent storage operation (`storage.*` features).
    StorageOp {
        /// The operation.
        op: crate::storage_intent::StorageOp,
        /// Reply channel.
        reply: oneshot::Sender<Result<crate::storage_intent::StorageOpReply>>,
    },
    /// `JobRunner.job` stream-copy vertical slice (one `open` per job).
    StreamCopy {
        /// Claimed-lease invocation envelope.
        lease: bookclerk_plugin_sdk::JobInvocationLease,
        /// Copy spec.
        spec: StreamCopySpec,
        /// Host fence / cancel flag.
        cancel: Arc<AtomicBool>,
        /// Durable fenced progress (library row + lease identity).
        progress: Option<(bookclerk_library::LibraryStore, bookclerk_library::JobFence)>,
        /// Reply channel.
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::JobOutcome>>,
    },
    /// One typed `storefront` method on the opened primary entrypoints.
    Storefront {
        /// Typed call; replies through the sender it captured.
        call: ContentSourceCall,
    },
    /// One typed `storefront` method that runs beside the queue instead of
    /// in it: a call that waits on others (`loginComplete` waits for the
    /// browser requests of its sign-in) and would otherwise hold them back.
    StorefrontDetached {
        /// Typed call; replies through the sender it captured.
        call: ContentSourceCall,
    },
    /// One typed `metadata` method on the opened primary entrypoints.
    Metadata {
        /// Typed call; replies through the sender it captured.
        call: MetadataCall,
    },
    /// One typed `mediaDownload` method. Its open takes its turn in the
    /// queue; the download then runs beside it.
    MediaDownload {
        /// Typed call; replies through the sender it captured.
        call: CoversCall,
    },
    /// One typed `metadataFiles` method on the opened primary entrypoints.
    MetadataFiles {
        /// Typed call; replies through the sender it captured.
        call: MetadataFilesCall,
    },
    /// One typed `notifier` method on the opened primary entrypoints.
    Notifier {
        /// Typed call; replies through the sender it captured.
        call: NotifierCall,
    },
    /// One typed `ai` method on the opened primary entrypoints.
    Ai {
        /// Typed call; replies through the sender it captured.
        call: AiCall,
    },
    /// One typed `observabilityDestination` method on the opened primary
    /// entrypoints.
    ObservabilityDestination {
        /// Typed call; replies through the sender it captured.
        call: ObservabilityCall,
    },
    /// One typed `provisioning` method on the opened primary entrypoints.
    Provisioning {
        /// Typed call; replies through the sender it captured.
        call: ProvisioningCall,
    },
    /// One typed `ingress` method on the opened primary entrypoints.
    Ingress {
        /// Typed call; replies through the sender it captured.
        call: IngressCall,
    },
    /// One socket event for the opened `socketHandler` entrypoint.
    SocketHandler {
        /// Typed call; replies through the sender it captured.
        call: SocketHandlerCall,
    },
    /// One `WebhookHandler.delivered` wake on the opened primary entrypoints.
    WebhookHandler {
        /// Typed call; replies through the sender it captured.
        call: WebhookHandlerCall,
    },
    /// A webhook request to answer that found no usable open: opens the
    /// primary entrypoints in turn, then answers beside the queue.
    WebhookAnswer {
        /// The request and its reply channel.
        ask: WebhookAsk,
    },
    /// One typed `remoteLibrary` method on the opened primary entrypoints.
    RemoteLibrary {
        /// Typed call; replies through the sender it captured.
        call: RemoteLibraryCall,
        /// Abort flag (fence loss).
        cancel: Arc<AtomicBool>,
    },
    /// `EventConsumer.event` batch delivery on the opened primary entrypoints.
    DeliverEvents {
        /// Ordered batch (at most `MAX_LIST_PAGE`).
        batch: Vec<DomainEvent>,
        /// Abort flag (delivery fence loss).
        cancel: Arc<AtomicBool>,
        /// Reply channel.
        reply: oneshot::Sender<Result<Vec<EventResult>>>,
    },
    DeliverQueue {
        /// Ordered batch from one queue (at most `MAX_LIST_PAGE`).
        batch: bookclerk_plugin_abi::QueueBatch,
        /// Abort flag (delivery fence loss).
        cancel: Arc<AtomicBool>,
        /// Reply channel.
        reply: oneshot::Sender<Result<Vec<bookclerk_plugin_abi::QueueResult>>>,
    },
    /// One `[triggers] crons` fire for the `scheduled(controller)` trigger.
    RunScheduled {
        /// The fire.
        controller: bookclerk_plugin_abi::ScheduledController,
        /// Abort flag (job fence loss or operator cancel).
        cancel: Arc<AtomicBool>,
        /// Reply channel.
        reply: oneshot::Sender<Result<()>>,
    },
    CliDescribe {
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::CliSchema>>,
    },
    CliInvoke {
        params: bookclerk_plugin_sdk::CliInvokeParams,
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::CliInvokeResult>>,
    },
    OidcClients {
        reply: oneshot::Sender<Result<Vec<OidcClientTemplate>>>,
    },
    /// `Oidc.authenticateUser` on the opened primary entrypoints.
    OidcAuthenticate {
        params: bookclerk_plugin_sdk::AuthenticateUserParams,
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::ExternalUser>>,
    },
    DatabaseMigrations {
        binding: String,
        reply: oneshot::Sender<Result<Vec<bookclerk_plugin_sdk::PluginMigration>>>,
    },
    /// Opens the library adapter session: its own `PluginWorker.open` with
    /// host-private connect params, taking the `databaseAdapter` entrypoint.
    DbOpen {
        values: BindingValues,
        reply: oneshot::Sender<Result<()>>,
    },
    /// `Database.dropUnit` on a dedicated adapter open (no session retained).
    DbDropUnit {
        values: BindingValues,
        unit_ref: String,
        reply: oneshot::Sender<Result<()>>,
    },
    DbCapabilities {
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::DbCapabilities>>,
    },
    DbBootstrap {
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::DbBootstrap>>,
    },
    /// Opens an isolated adapter session for one named plugin database binding.
    DbOpenBinding {
        /// Binding name (`plugin.toml` `[[databases]]`).
        name: String,
        /// Per-binding open values (host-private connect params).
        values: BindingValues,
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::DbCapabilities>>,
    },
    DbBackup {
        binding: Option<String>,
        kind: BackupKind,
        reply: oneshot::Sender<Result<BackupOutcome>>,
    },
}

/// A database call the vat runs beside its loop, on lanes its admission
/// already holds (see [`crate::vat_admission`]).
enum DbWork {
    /// An autocommit statement batch on the library or a plugin binding.
    Execute {
        /// The session the batch runs on.
        target: DbTarget,
        /// How the batch is sent and its reply read.
        mode: DbExecMode,
        /// Typed atomic request.
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        /// The caller's cancel flag.
        cancel: Arc<AtomicBool>,
        /// Reply channel.
        reply: oneshot::Sender<Result<bookclerk_plugin_sdk::ExecuteReply>>,
    },
    /// An autocommit batch whose reply is opened as a stream
    /// (`AdapterDatabaseSession.executeStreamed`) and handed to the caller
    /// unread: the caller pulls the frames as it reads them.
    OpenStream {
        /// The session the batch runs on.
        target: DbTarget,
        /// Typed atomic request.
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        /// The caller's cancel flag.
        cancel: Arc<AtomicBool>,
        /// Reply channel: the opened stream.
        reply: oneshot::Sender<Result<bookclerk_plugin_abi::ExecuteStream>>,
    },
    /// Opening a read view, or a batch on an open view or staged unit
    /// ([`BackupKind::beside_loop_ingress`]).
    Handle {
        /// Binding name, or `None` for the library session.
        binding: Option<String>,
        /// The call.
        kind: BackupKind,
        /// Reply channel.
        reply: oneshot::Sender<Result<BackupOutcome>>,
        /// For a snapshot or transaction open: resolves once the caller
        /// has taken the handle out of `reply`. Dropped instead (the caller
        /// left after the reply was sent but before it read it), the vat
        /// closes the handle rather than leave it open for nobody.
        adopted: Option<oneshot::Receiver<()>>,
    },
}

impl Work {
    /// The call's name in logs (`method` on its `plugin.call` span).
    fn label(&self) -> &'static str {
        match self {
            Work::Describe { .. } => "describe",
            Work::Open { .. } => "open",
            Work::Head { .. } => "head",
            Work::List { .. } => "list",
            Work::GetStream { .. } => "get_stream",
            Work::PutStream { .. } => "put_stream",
            Work::Copy { .. } => "copy",
            Work::Delete { .. } => "delete",
            Work::StorageOp { .. } => "storage_op",
            Work::StreamCopy { .. } => "stream_copy",
            Work::Storefront { .. } => "storefront",
            Work::StorefrontDetached { .. } => "storefront_detached",
            Work::Metadata { .. } => "metadata",
            Work::MediaDownload { .. } => MEDIA_DOWNLOAD_LABEL,
            Work::MetadataFiles { .. } => "metadata_files",
            Work::Notifier { .. } => "notifier",
            Work::Ai { .. } => "ai",
            Work::ObservabilityDestination { .. } => "observability_destination",
            Work::Provisioning { .. } => "provisioning",
            Work::Ingress { .. } => "ingress",
            Work::SocketHandler { .. } => "socket_handler",
            Work::WebhookHandler { .. } => "webhook_handler",
            Work::WebhookAnswer { .. } => WEBHOOK_ANSWER_LABEL,
            Work::RemoteLibrary { .. } => "remote_library",
            Work::DeliverEvents { .. } => "deliver_events",
            Work::DeliverQueue { .. } => "deliver_queue",
            Work::RunScheduled { .. } => "run_scheduled",
            Work::CliDescribe { .. } => "cli_describe",
            Work::CliInvoke { .. } => "cli_invoke",
            Work::OidcClients { .. } => "oidc_clients",
            Work::OidcAuthenticate { .. } => "oidc_authenticate",
            Work::DatabaseMigrations { .. } => "database_migrations",
            Work::DbOpen { .. } => "db_open",
            Work::DbDropUnit { .. } => "db_drop_unit",
            Work::DbCapabilities { .. } => "db_capabilities",
            Work::DbBootstrap { .. } => "db_bootstrap",
            Work::DbOpenBinding { .. } => "db_open_binding",
            Work::DbBackup { .. } => "db_backup",
        }
    }
}

impl DbWork {
    /// The call's name in logs (`method` on its `plugin.call` span).
    fn label(&self) -> &'static str {
        match self {
            DbWork::Execute { .. } => "db_execute",
            DbWork::OpenStream { .. } => "db_open_stream",
            DbWork::Handle { .. } => "db_handle",
        }
    }
}

/// The adapter session a database call runs on.
enum DbTarget {
    /// The library session.
    Library,
    /// A named plugin database binding (`plugin.toml` `[[databases]]`).
    Binding(String),
}

impl DbTarget {
    /// The binding name, or `None` for the library.
    fn binding(&self) -> Option<&str> {
        match self {
            Self::Library => None,
            Self::Binding(name) => Some(name),
        }
    }

    /// The error for a call on a session that is not open.
    fn not_open(&self) -> PluginError {
        match self {
            Self::Library => PluginError::message("database session not open"),
            Self::Binding(name) => {
                PluginError::message(format!("database binding `{name}` session not open"))
            }
        }
    }
}

/// How an autocommit batch is sent and its reply read.
enum DbExecMode {
    /// `AdapterDatabaseSession.execute`.
    Plain,
    /// `HostAdapterDatabaseSession.execute` (host-private envelope).
    Envelope,
}

/// A call on its way to the vat with the admission slots it holds.
struct Admitted<W> {
    /// The call.
    work: W,
    /// Its slots, freed when the call ends.
    admission: Admission,
    /// The caller's span: the vat opens the call's `plugin.call` span as
    /// its child, so the call joins the caller's trace.
    caller: tracing::Span,
}

enum BackupKind {
    ExportIdentity,
    ImportIdentity(Vec<bookclerk_plugin_abi::DbIdentityHighWater>),
    ListUserRelations,
    PrepareUnitRestore,
    DropUserRelations(Vec<String>),
    AssertRestoreConstraints,
    /// `AdapterDatabaseSession.openReadView`.
    OpenReadView,
    /// `AdapterDatabaseSession.openStagedUnit`.
    OpenStagedUnit,
    /// `AdapterDatabaseSession.executeOnHandle`.
    ExecuteOnHandle {
        /// Handle id from this session.
        handle: String,
        /// Stamped batch.
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
    },
    /// `AdapterDatabaseSession.exportHandleIdentity`.
    ExportHandleIdentity(String),
    /// `AdapterDatabaseSession.importHandleIdentity`.
    ImportHandleIdentity(String, Vec<bookclerk_plugin_abi::DbIdentityHighWater>),
    /// `AdapterDatabaseSession.assertHandleConstraints`.
    AssertHandleConstraints(String),
    /// `AdapterDatabaseSession.commitStagedUnit`.
    CommitStagedUnit(String),
    /// `AdapterDatabaseSession.closeHandle`.
    CloseHandle(String),
    /// `AdapterDatabaseSession.openSnapshot`.
    OpenSnapshot(bookclerk_plugin_abi::SnapshotOptions),
    /// `AdapterDatabaseSession.beginTransaction`.
    BeginTransaction(bookclerk_plugin_abi::TransactionOptions),
    /// `AdapterDatabaseSession.commitTransaction`.
    CommitTransaction(String),
    /// `AdapterDatabaseSession.rollbackTransaction`.
    RollbackTransaction(String),
    /// `AdapterDatabaseSession.subscribe`.
    Subscribe(Vec<bookclerk_plugin_abi::SubscriptionChannel>),
    /// `AdapterDatabaseSession.awaitNotifications`.
    AwaitNotifications {
        /// Subscription from this session.
        subscription: bookclerk_plugin_abi::DbSubscriptionId,
        /// Longest wait in milliseconds.
        wait_ms: u32,
    },
    /// `AdapterDatabaseSession.unsubscribe`.
    Unsubscribe(bookclerk_plugin_abi::DbSubscriptionId),
}

impl BackupKind {
    /// The admission a call the vat runs beside its loop needs (opening a
    /// read view and a batch on a handle), or `None` for one the loop runs
    /// (on reserved control slots).
    fn beside_loop_ingress(&self) -> Option<Ingress<'static>> {
        match self {
            // A snapshot or transaction open can wait in the adapter for a
            // connection or the writer, exactly like a read view open.
            Self::OpenReadView | Self::OpenSnapshot(_) | Self::BeginTransaction(_) => {
                Some(Ingress::ViewOpen)
            }
            Self::ExecuteOnHandle { request, .. } => Some(Ingress::Handle {
                request_bytes: crate::vat_admission::request_bytes(request),
                deadline_unix_ms: request.request.deadline_unix_ms,
            }),
            // Ending a transaction runs beside the loop on lanes of its
            // own, so neither a busy loop nor batches filling the handle
            // lanes keep a commit or rollback from the adapter.
            Self::CommitTransaction(_) | Self::RollbackTransaction(_) => Some(Ingress::HandleEnd),
            // A subscribe can wait for the listener to connect and a wait
            // holds its lane for seconds: never on the loop.
            Self::Subscribe(_) | Self::AwaitNotifications { .. } => Some(Ingress::Subscription),
            Self::OpenStagedUnit
            | Self::ExportHandleIdentity(_)
            | Self::ImportHandleIdentity(..)
            | Self::AssertHandleConstraints(_)
            | Self::CommitStagedUnit(_)
            | Self::CloseHandle(_)
            | Self::Unsubscribe(_)
            | Self::ExportIdentity
            | Self::ImportIdentity(_)
            | Self::ListUserRelations
            | Self::PrepareUnitRestore
            | Self::DropUserRelations(_)
            | Self::AssertRestoreConstraints => None,
        }
    }

    /// The call's request deadline in Unix milliseconds (`0` = none): only
    /// a batch on a handle carries one.
    fn deadline_unix_ms(&self) -> u64 {
        match self {
            Self::ExecuteOnHandle { request, .. } => request.request.deadline_unix_ms,
            Self::OpenSnapshot(_)
            | Self::BeginTransaction(_)
            | Self::CommitTransaction(_)
            | Self::RollbackTransaction(_)
            | Self::OpenReadView
            | Self::OpenStagedUnit
            | Self::ExportHandleIdentity(_)
            | Self::ImportHandleIdentity(..)
            | Self::AssertHandleConstraints(_)
            | Self::CommitStagedUnit(_)
            | Self::CloseHandle(_)
            | Self::Subscribe(_)
            | Self::AwaitNotifications { .. }
            | Self::Unsubscribe(_)
            | Self::ExportIdentity
            | Self::ImportIdentity(_)
            | Self::ListUserRelations
            | Self::PrepareUnitRestore
            | Self::DropUserRelations(_)
            | Self::AssertRestoreConstraints => 0,
        }
    }
}

enum BackupOutcome {
    Identity(Vec<bookclerk_plugin_abi::DbIdentityHighWater>),
    Names(Vec<String>),
    Unit,
    /// An opened read view or staged unit.
    Handle(bookclerk_plugin_abi::DbUnitHandle),
    /// The reply of a batch on a handle.
    Reply(bookclerk_plugin_sdk::ExecuteReply),
    /// Where a committed staged unit now lives.
    Commit(bookclerk_plugin_abi::StagedUnitCommit),
    /// An opened subscription.
    Subscription(bookclerk_plugin_abi::DbSubscriptionId),
    /// Commit hints since the previous wait.
    Notifications(bookclerk_plugin_abi::DbNotifications),
}

/// Isolation key: different accounts never share a plugin isolate.
pub const OPERATOR_ACCOUNT: &str = "operator";

/// Registry-loaded source/integration guests (not a user account).
pub const HOST_SHARED_ACCOUNT: &str = "host";

/// Isolation key: different accounts never share a plugin isolate.
#[must_use]
pub fn plugin_instance_key(plugin_id: &str, account_id: &str) -> String {
    format!("{plugin_id}:{account_id}")
}

/// Expanded executor identity. Pooling is an optimization; correctness must not
/// depend on a PID surviving.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExecutorIdentity {
    /// Provenance-qualified [`bookclerk_plugin_catalog::PluginKey`] (canonical text).
    pub plugin_id: String,
    /// Artifact payload-root digest (or install-path stand-in when unsigned/dev).
    pub artifact_digest: String,
    /// Manifest version.
    pub version: String,
    /// Role (`destination`, `source`, `database`, `integration`).
    pub role: String,
    /// Account / principal.
    pub account_id: String,
    /// Configuration revision (installed `plugin.toml` SHA-256).
    pub configuration_revision: String,
    /// Grant revision (persisted operator consent; revocation changes this).
    pub grant_revision: String,
    /// Effective runtime authority (host overlays + clamped budgets).
    pub authority_revision: String,
    /// `workerd` / `native-behind-workerd` / `native-direct`
    /// ([`GuestRuntimeKind::label`]).
    pub runtime_backend: String,
    /// Workerd compatibility date when applicable.
    pub compatibility_date: String,
}

impl ExecutorIdentity {
    /// Builds an identity from a discovered plugin and account on the default
    /// (front-door) transport.
    #[must_use]
    pub fn from_plugin(plugin: &DiscoveredPlugin, account_id: &str) -> Self {
        Self::from_plugin_on(plugin, account_id, SpawnTransport::default())
    }

    /// Builds an identity for `plugin` spawned over `transport`.
    #[must_use]
    pub fn from_plugin_on(
        plugin: &DiscoveredPlugin,
        account_id: &str,
        transport: SpawnTransport,
    ) -> Self {
        Self::from_plugin_with_runtime(
            plugin,
            account_id,
            GuestRuntimeKind::for_manifest(plugin.manifest.runtime, transport),
        )
    }

    /// Builds an identity whose `runtime_backend` is the resolved launcher tree.
    #[must_use]
    pub fn from_plugin_with_runtime(
        plugin: &DiscoveredPlugin,
        account_id: &str,
        runtime: GuestRuntimeKind,
    ) -> Self {
        Self {
            plugin_id: plugin.plugin_key().canonical().to_string(),
            artifact_digest: {
                let payload = plugin.identity.artifact.payload_root_sha256.clone();
                if payload.is_empty() {
                    plugin.command.to_string_lossy().into_owned()
                } else {
                    payload
                }
            },
            version: plugin.manifest.version.clone().unwrap_or_default(),
            role: plugin.manifest.primary_family().as_str().to_string(),
            account_id: account_id.to_string(),
            configuration_revision: plugin.identity.artifact.manifest_sha256.clone(),
            grant_revision: String::new(),
            authority_revision: String::new(),
            runtime_backend: runtime.label().to_string(),
            compatibility_date: plugin
                .manifest
                .workerd
                .as_ref()
                .map(|w| w.compatibility_date.clone())
                .unwrap_or_default(),
        }
    }

    /// Folds overlay-relevant host config into [`Self::configuration_revision`].
    ///
    /// Changing a Postgres URL / S3 endpoint must not reuse a
    /// session that was spawned under the old overlay.
    #[must_use]
    pub fn with_overlay_config(mut self, config: &Config) -> Self {
        let digest = crate::consent::host_overlay_config_digest(config);
        if !digest.is_empty() {
            if self.configuration_revision.is_empty() {
                self.configuration_revision = digest;
            } else {
                self.configuration_revision = format!("{}:{digest}", self.configuration_revision);
            }
        }
        self
    }

    /// Fills persisted [`Self::grant_revision`] and effective
    /// [`Self::authority_revision`] from a grant snapshot.
    ///
    /// When host overlays apply, pass the persisted grant to
    /// [`Self::with_persisted_and_effective`].
    #[must_use]
    pub fn with_grant_revision(mut self, grant: &crate::PluginGrant) -> Self {
        self.grant_revision = crate::consent::grant_revision(grant);
        self.authority_revision = crate::authority::authority_revision(grant);
        self
    }

    /// Fills revisions from a persisted operator grant and the effective runtime grant.
    #[must_use]
    pub fn with_persisted_and_effective(
        mut self,
        persisted: &crate::PluginGrant,
        effective: &crate::PluginGrant,
    ) -> Self {
        self.grant_revision = crate::consent::grant_revision(persisted);
        self.authority_revision = crate::authority::authority_revision(effective);
        self
    }

    /// Stable session key. Distinct PIDs with the same key are the same logical
    /// instance; pooling must use this key, not a PID.
    #[must_use]
    pub fn session_key(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
            self.plugin_id,
            self.artifact_digest,
            self.version,
            self.role,
            self.account_id,
            self.configuration_revision,
            self.grant_revision,
            self.authority_revision,
            self.runtime_backend,
            self.compatibility_date
        )
    }
}

/// Sources and integrations must not share the operator isolate.
#[must_use]
fn account_bearing_requires_non_operator(manifest: &PluginManifest, account_id: &str) -> bool {
    manifest.families().iter().any(|family| {
        matches!(
            family,
            crate::PluginFamily::Source | crate::PluginFamily::Integration
        )
    }) && (account_id.is_empty() || account_id == OPERATOR_ACCOUNT)
}

/// Host services a session hands its guest as `Bindings` on every
/// `PluginWorker.open`.
///
/// Nothing here is guest-visible on its own: the session still gates each
/// binding on the manifest declaration plus the covering consent grant.
#[derive(Clone, Default)]
pub struct SessionServices {
    /// Library store whose outbox backs the `EVENTS` binding. `None` (the
    /// default) never exposes `EVENTS`, even to a granted producer.
    pub event_outbox: Option<bookclerk_library::LibraryStore>,
    /// How the guest is reached. The default fronts every guest with
    /// `bookclerk-workerd`; [`SpawnTransport::DirectNativeDiagnostic`] is for
    /// tests and diagnostics only and no product binary selects it.
    pub spawn_transport: SpawnTransport,
    /// Plugin instance id selected by CLI scan or acquire.
    ///
    /// `None` uses the only instance document for a plugin key, or transitional
    /// file settings when that key has no document. Several documents require
    /// this id. An id selects only the plugin key it belongs to.
    pub selected_instance_id: Option<String>,
    /// Writable root for a deployed local destination.
    ///
    /// Set from the deployed local destination's instance document; it is the
    /// jail write grant. `None` grants no output directory.
    pub local_output_root: Option<std::path::PathBuf>,
    /// The instance's socket broker, behind the `SOCKETS` binding.
    ///
    /// Owned by the deployment so sockets outlive the guest process. The
    /// session hands it out only when the manifest declares `[sockets]` and
    /// the covering grant has the `sockets` token; `None` never exposes
    /// `SOCKETS`.
    pub sockets: Option<crate::SocketBroker>,
    /// The node's model router, behind the `AI` binding.
    ///
    /// The session hands it out only when the manifest lists tasks under
    /// `[ai].calls` and the covering grant has the token of at least one;
    /// `None` never exposes `AI`.
    pub ai: Option<Arc<bookclerk_integrations::AiRouter>>,
    /// The library as a relay ingress plugin reaches it, behind the `ORIGIN`
    /// binding.
    ///
    /// The deployment sets it only for the library's active ingress
    /// instance. The session hands it out only when the manifest also
    /// exports `ingress` with `[ingress] kind = "relay"`; `None` never
    /// exposes `ORIGIN`.
    pub origin: Option<Arc<dyn crate::LibraryOrigin>>,
    /// The deployed instance whose inbound webhooks back the `WEBHOOKS`
    /// binding. The session hands the binding out only when the manifest
    /// declares a `[[webhooks]]` row, the covering grant has its
    /// `webhook:<name>` token and the library store is attached; `None` never exposes `WEBHOOKS`.
    pub webhooks: Option<bookclerk_control_plane::PluginInstanceId>,
    /// The node's storage destinations, behind `[[buckets]]` bindings.
    ///
    /// The session hands a binding out only when the manifest declares it,
    /// the covering grant has its `bucket:<BINDING>` token and the operator
    /// mapped it to a destination and prefix; `None` never exposes a bucket.
    pub buckets: Option<Arc<dyn crate::BucketBackends>>,
    /// The active database plugin, behind `[[databases]]` bindings.
    ///
    /// The session opens a binding only when the manifest declares it and
    /// the covering grant has its `database:<NAME>` token, and hands it to
    /// every `open`. An approved database that cannot be opened fails the
    /// spawn. `None` never exposes a database.
    pub databases: Option<crate::PluginDatabases>,
}

impl SessionServices {
    /// Services with the library outbox attached.
    #[must_use]
    pub fn with_event_outbox(store: bookclerk_library::LibraryStore) -> Self {
        Self {
            event_outbox: Some(store),
            spawn_transport: SpawnTransport::default(),
            selected_instance_id: None,
            local_output_root: None,
            sockets: None,
            ai: None,
            origin: None,
            webhooks: None,
            buckets: None,
            databases: None,
        }
    }

    /// Services with the library outbox attached when `store` is present.
    #[must_use]
    pub fn from_outbox(store: Option<&bookclerk_library::LibraryStore>) -> Self {
        Self {
            event_outbox: store.cloned(),
            spawn_transport: SpawnTransport::default(),
            selected_instance_id: None,
            local_output_root: None,
            sockets: None,
            ai: None,
            origin: None,
            webhooks: None,
            buckets: None,
            databases: None,
        }
    }

    /// Default services on the direct native diagnostic transport.
    ///
    /// For shell-probe jail tests and transport benchmarks: the host speaks
    /// Cap'n Proto to the native guest's stdio with no `bookclerk-workerd`.
    #[must_use]
    pub fn direct_native_diagnostic() -> Self {
        Self {
            event_outbox: None,
            spawn_transport: SpawnTransport::DirectNativeDiagnostic,
            selected_instance_id: None,
            local_output_root: None,
            sockets: None,
            ai: None,
            origin: None,
            webhooks: None,
            buckets: None,
            databases: None,
        }
    }
}

/// Host-side plugin session (one jailed child + one vat thread).
pub struct PluginSession {
    /// Loop work queue into the vat thread, bounded by `admission`.
    tx: mpsc::Sender<Admitted<Work>>,
    /// Database calls the vat runs beside its loop, bounded by `admission`.
    db_tx: mpsc::Sender<Admitted<DbWork>>,
    /// Calls the guest answers beside the vat's loop, bounded by `admission`.
    beside_tx: mpsc::Sender<Admitted<BesideWork>>,
    /// Asks the vat to stop, apart from the queues.
    stop: Arc<VatStop>,
    /// The vat's admission slots, taken before a call is queued.
    admission: Arc<VatAdmission>,
    /// Lanes of [`Self::storefront_lookup`].
    lookups: LookupLanes,
    /// Lanes of the calls that hold a batch of pictures in memory.
    picture_lanes: Arc<tokio::sync::Semaphore>,
    /// Provenance-qualified PluginKey (canonical text).
    id: String,
    /// Manifest display alias (`plugin.toml` `id`).
    alias: String,
    /// Guest data directory.
    data: std::path::PathBuf,
    /// Instance key `(plugin_id, account_id)`.
    instance_key: String,
    /// Account scope carried on every `Invocation`.
    account_id: String,
    /// Expanded executor identity (not a PID).
    session_key: String,
    /// Native guest PID (sibling) or the single child when there is no sibling.
    guest_pid: Option<u32>,
    /// Gateway / Cap'n Proto child PID for native-behind-workerd.
    gateway_pid: Option<u32>,
    /// Host-owned gateway session directory (native-behind-workerd).
    session_dir: Option<std::path::PathBuf>,
    /// Negotiated scalar limits.
    limits: ScalarLimits,
    /// Intersected RPC features.
    features: Vec<String>,
    /// Last `describe()` snapshot (identity + metadata JSON).
    describe: PluginDescribe,
    /// Sources whose own ids the plugin may report (`[source_ids]`).
    source_ids: bookclerk_plugin_manifest::SourceIdsManifest,
    /// Covering operator grant.
    grant: crate::PluginGrant,
    /// The plugin's own databases, shared with the vat; set once, before
    /// [`Self::spawn_with`] returns.
    databases: SessionDatabases,
    /// Guest TMPDIR.
    scratch: std::path::PathBuf,
    /// Private pathname-socket directory for this native guest.
    #[cfg(unix)]
    guest_ipc_dir: Option<std::path::PathBuf>,
    /// Spawn config JSON captured at spawn.
    spawn_config: Value,
    /// Cancelled when effective authority for this PluginKey changes.
    authority_fence: Arc<AtomicBool>,
    /// AppContainer package SID.
    #[cfg(windows)]
    package_sid: Option<String>,
}

impl PluginSession {
    /// Whether every admission slot of this session is free (see
    /// [`VatAdmission::is_idle`]).
    #[cfg(test)]
    pub(crate) fn admission_is_idle(&self) -> bool {
        self.admission.is_idle()
    }

    /// Spawns a plugin guest and connects Cap'n Proto on stdio.
    ///
    /// # Errors
    ///
    /// Fails when the child cannot start, describe fails, or `apiVersion` is not 2.
    pub async fn spawn(
        plugin: &DiscoveredPlugin,
        config: &Config,
        config_table: Value,
    ) -> Result<Self> {
        Self::spawn_for_account(plugin, config, config_table, OPERATOR_ACCOUNT).await
    }

    /// [`Self::spawn`] keyed by `(plugin_id, account_id)` so different accounts
    /// never share a plugin isolate.
    ///
    /// # Errors
    ///
    /// Fails when the child cannot start, describe fails, or negotiation fails.
    pub async fn spawn_for_account(
        plugin: &DiscoveredPlugin,
        config: &Config,
        config_table: Value,
        account_id: &str,
    ) -> Result<Self> {
        Self::spawn_for_account_with_env(plugin, config, config_table, account_id, &[]).await
    }

    /// [`Self::spawn_for_account`] with transport-private extra environment.
    ///
    /// # Errors
    ///
    /// Fails when the child cannot start, describe fails, or negotiation fails.
    pub async fn spawn_for_account_with_env(
        plugin: &DiscoveredPlugin,
        config: &Config,
        config_table: Value,
        account_id: &str,
        extra_env: &[(&str, std::ffi::OsString)],
    ) -> Result<Self> {
        Self::spawn_with(
            plugin,
            config,
            config_table,
            account_id,
            extra_env,
            SessionServices::default(),
        )
        .await
    }

    /// [`Self::spawn_for_account_with_env`] plus the host services the guest
    /// may receive as bindings (`EVENTS` outbox, …) and the spawn transport.
    ///
    /// This is the one place every product spawn passes through: the
    /// [`SpawnPlan`] resolved here decides that a `runtime = "native"` manifest
    /// is fronted by `bookclerk-workerd` (host-spawned sibling jails joined by
    /// inherited links) unless `services.spawn_transport` opted into the
    /// diagnostic direct transport.
    ///
    /// # Errors
    ///
    /// Fails when the front door (`bookclerk-workerd` + pinned `workerd`) is
    /// missing, the child cannot start, describe fails, or negotiation fails.
    pub async fn spawn_with(
        plugin: &DiscoveredPlugin,
        config: &Config,
        config_table: Value,
        account_id: &str,
        extra_env: &[(&str, std::ffi::OsString)],
        services: SessionServices,
    ) -> Result<Self> {
        if plugin.manifest.api_version != PRODUCT_API_VERSION {
            return Err(PluginError::message(format!(
                "plugin `{}` api_version {} is not supported",
                plugin.manifest.id, plugin.manifest.api_version
            )));
        }
        if account_bearing_requires_non_operator(&plugin.manifest, account_id) {
            return Err(PluginError::message(format!(
                "plugin `{}` is account-bearing and requires a non-operator account_id",
                plugin.manifest.id
            )));
        }
        // Counted until the vat registers (inside `connect_spawned`), so a
        // host stop that begins meanwhile waits for this guest too.
        let Some(_launch) = crate::vat_stop::begin_launch() else {
            return Err(PluginError::unavailable(
                "the host is stopping; no new plugin guest starts",
            ));
        };
        let plan = SpawnPlan::resolve(plugin, services.spawn_transport)?;
        let databases = services.databases.clone();
        let spawned = crate::spawn_stdio::spawn_stdio_guest(
            plugin,
            &plan,
            config,
            config_table,
            extra_env,
            services.local_output_root.as_deref(),
        )
        .await?;
        let session =
            Self::connect_spawned(spawned, plugin, &plan, account_id, services, config).await?;
        // Opened before anyone holds the session, so its first `open`
        // already carries them. The guest supplies their migrations, so it
        // has to be running.
        if let Some(databases) = databases {
            let opened = databases
                .open_granted(config, &plugin.manifest, &session)
                .await?;
            session.databases.set(opened);
        } else if !crate::granted_database_bindings(session.grant()).is_empty() {
            tracing::debug!(
                plugin_id = %session.id(),
                "plugin starts without its approved databases: this spawn serves none"
            );
        }
        Ok(session)
    }

    /// Connects Cap'n Proto over the spawned stdio and negotiates `describe`.
    ///
    /// A [`StartupOwner`] is registered before describe. Dropping this future,
    /// a failed ready delivery, or a grant change tears the siblings, proxy,
    /// and session directory down instead of entering the work loop.
    async fn connect_spawned(
        spawned: crate::spawn_stdio::SpawnedStdio,
        plugin: &DiscoveredPlugin,
        plan: &SpawnPlan,
        account_id: &str,
        services: SessionServices,
        config: &Config,
    ) -> Result<Self> {
        let manifest = plugin.manifest.clone();
        let id = spawned.id.clone();
        let alias = spawned.alias.clone();
        let data = spawned.data.clone();
        let scratch = spawned.scratch.clone();
        #[cfg(unix)]
        let guest_ipc_dir = spawned
            .guest_ipc
            .as_ref()
            .and_then(|dir| dir.path().map(std::path::Path::to_path_buf));
        let grant = spawned.grant.clone();
        let approved_scopes: Vec<String> = grant.scopes.iter().map(ToString::to_string).collect();
        // `EVENTS` needs a host outbox plus a manifest producer or consumer
        // the operator grant covers: producers may publish, consumers may
        // read back what they subscribe to.
        let readers = EventReaders {
            subscriptions: granted_event_subscriptions(&manifest, &grant),
            retention_days: config.events.retention_days,
            settle_secs: bookclerk_library::EVENT_STREAM_SETTLE_SECS,
        };
        let events = services.event_outbox.clone().and_then(|store| {
            EventOutbox::new(store, &id, manifest.producer_types(), &grant, readers)
        });
        // Queue producer bindings likewise need the outbox, a manifest row,
        // and the `queue:<BINDING>` grant token.
        let queues = services
            .event_outbox
            .clone()
            .and_then(|store| QueueOutbox::new(store, &id, &manifest, &grant));
        // `WEBHOOKS` needs the library, the deployed instance, and a
        // `[[webhooks]]` row with its `webhook:<name>` grant token.
        let webhooks = crate::webhook_binding::granted(
            services.event_outbox.clone(),
            services.webhooks.clone(),
            &manifest,
            &grant,
        );
        // `NOTIFY` needs the library and a `[[notifications.types]]` row
        // with its `notify:<type>` grant token (the host decides who
        // receives them), or a notifier that declares delivery reports.
        let notify = services.event_outbox.clone().and_then(|store| {
            NotifyOutbox::new(
                store,
                &id,
                &manifest,
                &grant,
                services.webhooks.clone(),
                bookclerk_library::NotifyQueueLimits {
                    max_pending: i64::from(config.jobs.max_pending),
                    max_attempts: i64::from(config.jobs.max_attempts),
                },
            )
            .map(NotifyOutbox::sharing_calls)
        });
        // `ACTIVITY` and `PATRONS` need the library and an approved scope of
        // theirs; the scopes decide each call.
        let activity = services.event_outbox.clone().map(|store| {
            crate::activity_binding::HostActivity::new(store, &id, &approved_scopes).sharing_calls()
        });
        // `LIBRARY` and `DISCOVER` likewise.
        let library = services.event_outbox.clone().map(|store| {
            crate::library_binding::HostLibrary::new(store, &id, &approved_scopes).sharing_calls()
        });
        // `[[kv_namespaces]]` rows live on the same library, each with its
        // own `kv:<BINDING>` grant token.
        let kv = services
            .event_outbox
            .and_then(|store| KvNamespaces::new(store, &id, &manifest, &grant));
        // `SOCKETS` needs the deployment's broker, a `[sockets]` declaration
        // and the `sockets` grant token.
        let sockets = crate::socket_broker::granted(services.sockets, &manifest, &grant);
        // `ORIGIN` needs the deployment's origin (the active ingress only)
        // and a manifest exporting a relay `ingress`.
        let origin = granted_origin(services.origin, &manifest).map(|library| {
            Arc::new(crate::BrokeredOrigin::new(library, sockets.clone()))
                as Arc<dyn bookclerk_plugin_abi::Origin + Send + Sync>
        });
        let network = spawned.network.clone();
        // `AI` needs the node's model router, tasks under `[ai].calls` and
        // their `ai:<task>` grant tokens.
        let ai = crate::ai_binding::GrantedAi::granted(services.ai, &manifest, &grant);
        // `HOST_ENV` / `HOST_FILES` need a declared table and the operator's
        // `host_env:` / `host_file:` tokens.
        // `[[buckets]]` need the node's destinations, the `bucket:<BINDING>`
        // token and the operator's destination and prefix for the binding.
        let buckets = crate::HostBuckets::granted(
            services.buckets,
            &manifest,
            &grant,
            services.webhooks.as_ref().map(|id| id.as_str()),
        );
        // `[[metrics.datasets]]` need the declared row and the
        // `metrics:<BINDING>` token.
        let datasets = crate::metrics_dataset::HostDatasets::new(&id, &manifest, &grant);
        // `[[databases]]` need the running guest's migrations: `spawn_with`
        // fills this once describe has succeeded.
        let databases = SessionDatabases::default();
        let host = crate::HostGrants::granted(&manifest, &grant, &spawned.files_dir).map(|host| {
            host.with_state_files(crate::host_paths::state_files(config.paths()))
                .with_scratch(crate::host_paths::scratch_folders(config))
        });
        let spawn_config = spawned.spawn_config.clone();
        #[cfg(windows)]
        let package_sid = spawned.package_sid.clone();
        let guest_pid = spawned.guest_pid;
        let gateway_pid = spawned.gateway_pid;
        let session_dir = spawned.session_dir.clone();
        let instance_key = plugin_instance_key(&id, account_id);
        let identity = ExecutorIdentity::from_plugin_with_runtime(plugin, account_id, plan.runtime)
            .with_overlay_config(config)
            .with_persisted_and_effective(&spawned.persisted_grant, &spawned.grant);
        let files_dir = spawned.files_dir.clone();
        let cancel = Arc::clone(&spawned.cancel);
        publish_test_hold_facts(gateway_pid, guest_pid, {
            #[cfg(windows)]
            {
                package_sid.as_deref()
            }
            #[cfg(not(windows))]
            {
                None
            }
        });
        let mut held = SpawnHold {
            spawned: Some(spawned),
        };
        if identity.grant_revision.is_empty() {
            return Err(PluginError::message(format!(
                "plugin `{}` spawn is missing an authority revision",
                plugin.plugin_key().canonical()
            )));
        }
        // Describe has not started. This hold is before the first grant read.
        // `revoke_before_register_fails_startup` pauses here.
        wait_test_hold("BOOKCLERK_TEST_STARTUP_HOLD_DIR", None).await;
        {
            let _epoch = crate::authority::lock_grant_epoch();
            grant_still_current(&files_dir, plugin, config, &identity)?;
        }
        // The first read matched. Release the epoch lock so a revoke can land,
        // then re-read and register as one critical section. Describe starts
        // only after that handshake.
        note_test_hold_file("BOOKCLERK_TEST_GRANT_REGISTER_HOLD_DIR", "validated");
        wait_test_hold("BOOKCLERK_TEST_GRANT_REGISTER_HOLD_DIR", None).await;
        // The queues hold only admitted calls, so their capacity is every
        // admission slot and a send never waits or fails while the vat runs.
        let (tx, rx) = mpsc::channel(VatAdmission::loop_channel_capacity());
        let (db_tx, db_rx) = mpsc::channel(VatAdmission::db_channel_capacity());
        // A call beside the loop holds a loop slot too.
        let (beside_tx, beside_rx) = mpsc::channel(VatAdmission::loop_channel_capacity());
        let stop = Arc::new(VatStop::default());
        let admission = Arc::new(VatAdmission::new());
        let (ready_tx, mut ready_rx) =
            oneshot::channel::<Result<(PluginDescribe, ScalarLimits, Vec<String>)>>();
        let vat_account = account_id.to_string();
        let vat_databases = databases.clone();
        let shutdown_stop = Arc::clone(&stop);
        let authority_fence = {
            let _epoch = crate::authority::lock_grant_epoch();
            if let Err(err) = grant_still_current(&files_dir, plugin, config, &identity) {
                cancel.store(true, Ordering::SeqCst);
                return Err(err);
            }
            crate::authority::register_session_revisions_on(
                plugin.plugin_key().canonical(),
                &identity.grant_revision,
                &identity.authority_revision,
                Arc::new(move || shutdown_stop.request()),
                Arc::clone(&cancel),
            )
        };
        let spawned = held
            .spawned
            .take()
            .ok_or_else(|| PluginError::message("plugin spawn already released"))?;
        let owner = StartupOwner {
            active: true,
            cancel: Arc::clone(&cancel),
            shutdown: Arc::clone(&stop),
            fence: Some(authority_fence),
        };
        let guard = SpawnGuard {
            spawned: Some(spawned),
        };
        let wave_stop = Arc::clone(&stop);
        let registration = crate::vat_stop::register(
            if manifest.primary_family() == bookclerk_plugin_manifest::PluginFamily::Database {
                crate::vat_stop::StopWave::Database
            } else {
                crate::vat_stop::StopWave::Plugins
            },
            Arc::clone(&cancel),
            Arc::new(move || wave_stop.request()),
        );
        // The vat outlives the call that started it, so its lifecycle lines
        // (cancel, exit, errors) sit in a trace of their own.
        let vat_span = bookclerk_config::root_span!("plugin.vat", plugin = %id);
        let vat_queues = VatQueues {
            rx,
            db_rx,
            beside_rx,
            stop: Arc::clone(&stop),
            admission: Arc::clone(&admission),
        };
        bookclerk_config::task::spawn_thread_detached(
            thread::Builder::new().name(vat_thread_name(&id)),
            move || {
                let _entered = vat_span.enter();
                // Dropped when the vat (and its process teardown) is done.
                let _registration = registration;
                vat_thread(
                    guard,
                    manifest,
                    vat_account,
                    BindingHooks {
                        events,
                        queues,
                        kv,
                        buckets,
                        datasets,
                        databases: vat_databases,
                        sockets,
                        notify,
                        activity,
                        library,
                        origin,
                        webhooks,
                        network,
                        scopes: approved_scopes,
                        ai,
                        host,
                    },
                    vat_queues,
                    ready_tx,
                )
            },
        )
        .map_err(|err| PluginError::message(format!("plugin vat thread: {err}")))?;
        crate::spawn_stdio::note_spawn_stage(&format!(
            "describe wait plugin={id} gateway_pid={} guest_pid={}",
            gateway_pid.unwrap_or(0),
            guest_pid.unwrap_or(0)
        ));
        let describe_started = tokio::time::Instant::now();
        let ready = loop {
            tokio::select! {
                ready = &mut ready_rx => break ready,
                () = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                    crate::spawn_stdio::note_spawn_stage(&format!(
                        "describe still waiting plugin={id} gateway_pid={} guest_pid={} elapsed_ms={}",
                        gateway_pid.unwrap_or(0),
                        guest_pid.unwrap_or(0),
                        describe_started.elapsed().as_millis()
                    ));
                }
            }
        };
        let (desc, limits, features) = match ready {
            Ok(Ok(ready)) => ready,
            Ok(Err(err)) => return Err(err),
            Err(err) => {
                return Err(PluginError::message(format!("plugin vat dropped: {err}")));
            }
        };
        crate::spawn_stdio::note_spawn_stage(&format!("describe ready plugin={id}"));
        if desc.api_version != PRODUCT_API_VERSION {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe apiVersion {} is not {PRODUCT_API_VERSION}",
                desc.api_version
            )));
        }
        grant_still_current(&files_dir, plugin, config, &identity)?;
        let authority_fence = owner.disarm();
        Ok(Self {
            tx,
            db_tx,
            beside_tx,
            stop,
            admission,
            id,
            alias,
            data,
            instance_key,
            account_id: account_id.to_string(),
            session_key: identity.session_key(),
            guest_pid,
            gateway_pid,
            session_dir,
            limits,
            features,
            describe: desc,
            source_ids: plugin.manifest.source_ids.clone().unwrap_or_default(),
            grant,
            databases,
            scratch,
            #[cfg(unix)]
            guest_ipc_dir,
            spawn_config,
            authority_fence,
            lookups: LookupLanes::default(),
            picture_lanes: Arc::new(tokio::sync::Semaphore::new(PICTURE_DOWNLOAD_LANES)),
            #[cfg(windows)]
            package_sid,
        })
    }

    /// Isolation instance key (`plugin_id:account_id`).
    #[must_use]
    pub fn instance_key(&self) -> &str {
        &self.instance_key
    }

    /// Account scope carried on every `PluginWorker.open` invocation.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    /// Expanded executor session key (artifact, role, grant revision, …).
    #[must_use]
    pub fn session_key(&self) -> &str {
        &self.session_key
    }

    /// Native guest PID (sibling jail) or the single child when there is none.
    #[must_use]
    pub fn guest_pid(&self) -> Option<u32> {
        self.guest_pid
    }

    /// Gateway / Cap'n Proto child PID for native-behind-workerd, when known.
    #[must_use]
    pub fn gateway_pid(&self) -> Option<u32> {
        self.gateway_pid
    }

    /// True when the guest process, and the gateway when one was spawned, are
    /// still running.
    #[must_use]
    pub fn guest_running(&self) -> bool {
        let guest_ok = self
            .guest_pid
            .is_some_and(crate::spawn_stdio::process_still_running);
        let gateway_ok = self
            .gateway_pid
            .map(crate::spawn_stdio::process_still_running)
            .unwrap_or(true);
        guest_ok && gateway_ok
    }

    /// Host-owned gateway session directory, when this session has a sibling.
    #[must_use]
    pub fn session_dir(&self) -> Option<&std::path::Path> {
        self.session_dir.as_deref()
    }

    /// Negotiated scalar limits.
    #[must_use]
    pub fn limits(&self) -> ScalarLimits {
        self.limits
    }

    /// True when the guest accepted `storage.copy`.
    #[must_use]
    pub fn supports_server_copy(&self) -> bool {
        self.features.iter().any(|f| f == FEATURE_STORAGE_COPY)
    }

    /// The optional storage operations the guest accepted (`storage.*`).
    #[must_use]
    pub fn storage_capabilities(&self) -> bookclerk_storage::StorageCapabilities {
        crate::storage_intent::capabilities_from_features(|name| {
            self.features.iter().any(|f| f == name)
        })
    }

    /// Runs one intent storage operation on the guest.
    ///
    /// # Errors
    ///
    /// Returns the guest's typed error, a reply validation error, or a
    /// transport error.
    pub(crate) async fn storage_op(
        &self,
        op: crate::storage_intent::StorageOp,
    ) -> Result<crate::storage_intent::StorageOpReply> {
        self.call(|reply| Work::StorageOp { op, reply }).await
    }

    /// Provenance-qualified PluginKey (canonical text).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Manifest display / CLI alias (`plugin.toml` `id`).
    #[must_use]
    pub fn alias(&self) -> &str {
        &self.alias
    }

    /// Guest data directory.
    #[must_use]
    pub fn data_dir(&self) -> &std::path::Path {
        &self.data
    }

    /// Sends loop work to the vat thread.
    async fn call<T>(&self, build: impl FnOnce(oneshot::Sender<Result<T>>) -> Work) -> Result<T> {
        self.call_as(Ingress::Loop, build).await
    }

    /// Sends loop work to the vat thread once `ingress` is admitted.
    async fn call_as<T>(
        &self,
        ingress: Ingress<'_>,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> Work,
    ) -> Result<T> {
        self.fence_check()?;
        let admission = self.admission.admit(ingress, &self.authority_fence).await?;
        self.send_admitted(&self.tx, admission, build).await
    }

    /// Sends a database call the vat runs beside its loop once `ingress` is
    /// admitted.
    async fn call_db<T>(
        &self,
        ingress: Ingress<'_>,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> DbWork,
    ) -> Result<T> {
        self.fence_check()?;
        let admission = self.admission.admit(ingress, &self.authority_fence).await?;
        self.send_admitted(&self.db_tx, admission, build).await
    }

    /// Fails with the fence, and asks the vat to stop, once the session's
    /// authority changed.
    fn fence_check(&self) -> Result<()> {
        if crate::authority::is_fenced(&self.authority_fence) {
            self.stop.request();
            return Err(crate::authority::fenced_error());
        }
        Ok(())
    }

    /// Queues an admitted call on `tx` and waits for its reply.
    ///
    /// The queue's capacity is every admission slot, so `try_send` fails
    /// only once the vat has gone.
    async fn send_admitted<W, T>(
        &self,
        tx: &mpsc::Sender<Admitted<W>>,
        admission: Admission,
        build: impl FnOnce(oneshot::Sender<Result<T>>) -> W,
    ) -> Result<T> {
        let (reply, rx) = oneshot::channel();
        tx.try_send(Admitted {
            work: build(reply),
            admission,
            caller: tracing::Span::current(),
        })
        .map_err(|_| PluginError::unavailable("plugin vat thread closed"))?;
        let result = rx
            .await
            .map_err(|_| PluginError::unavailable("plugin vat thread dropped reply"))?;
        // The vat can observe the guest's reply in the same turn the cancel
        // flag is set. Deliver the fence, not a result from a revoked grant.
        self.fence_check()?;
        result
    }

    /// Runs an autocommit batch on `target` beside the vat's loop.
    async fn db_exec(
        &self,
        target: DbTarget,
        mode: DbExecMode,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let ingress = Ingress::DbCall {
            binding: target.binding(),
            request_bytes: crate::vat_admission::request_bytes(&request),
            streamed: false,
            deadline_unix_ms: request.request.deadline_unix_ms,
            cancel: &cancel,
        };
        self.fence_check()?;
        let admission = self.admission.admit(ingress, &self.authority_fence).await?;
        self.send_admitted(&self.db_tx, admission, |reply| DbWork::Execute {
            target,
            mode,
            request,
            cancel,
            reply,
        })
        .await
    }

    /// Opens a streamed autocommit batch on `target` and hands back the
    /// unread stream (see [`crate::DbStream`]).
    ///
    /// The call waits for a stream slot before it takes a lane, holds the
    /// lane only until the adapter has opened its reply, and leaves the
    /// slot with the stream until the stream is dropped.
    ///
    /// # Errors
    ///
    /// As an autocommit call: admission refusals, the fence, cancellation,
    /// a passed deadline, or the adapter's refusal to open the reply.
    async fn db_open_stream(
        &self,
        target: DbTarget,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        limits: bookclerk_plugin_abi::ExecuteStreamLimits,
        cancel: Arc<AtomicBool>,
    ) -> Result<crate::db_stream::DbStream> {
        let deadline_unix_ms = request.request.deadline_unix_ms;
        let ingress = Ingress::DbCall {
            binding: target.binding(),
            request_bytes: crate::vat_admission::request_bytes(&request),
            streamed: true,
            deadline_unix_ms,
            cancel: &cancel,
        };
        self.fence_check()?;
        let mut admission = self.admission.admit(ingress, &self.authority_fence).await?;
        let slots = admission.take_stream_slots();
        let stream_cancel = Arc::clone(&cancel);
        let stream = self
            .send_admitted(&self.db_tx, admission, |reply| DbWork::OpenStream {
                target,
                request,
                cancel,
                reply,
            })
            .await?;
        Ok(crate::db_stream::DbStream::new(
            stream,
            limits,
            deadline_unix_ms,
            slots,
            stream_cancel,
            Arc::clone(&self.authority_fence),
        ))
    }

    /// Opens the session's primary entrypoints with the granted binding
    /// values (`CONFIG` / `SECRETS`).
    ///
    /// Idempotent for equal values; different values re-open. Entrypoint
    /// calls that run before `open` use empty bindings.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when `PluginWorker.open` fails.
    pub async fn open(&self, values: BindingValues) -> Result<()> {
        self.call(|reply| Work::Open { values, reply }).await
    }

    /// Calls `PluginWorker.describe`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails.
    pub async fn describe(&self) -> Result<PluginDescribe> {
        self.call(|reply| Work::Describe { reply }).await
    }

    /// Runs the stream-copy job handler on the guest.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the handler fails.
    pub async fn stream_copy(
        &self,
        job_id: &str,
        from: &str,
        to: &str,
    ) -> Result<bookclerk_plugin_sdk::JobOutcome> {
        let job_id = job_id.to_string();
        self.stream_copy_with_cancel(
            JobInvocationLease {
                job_id: job_id.clone(),
                attempt: 1,
                generation: 1,
                dedup_key: job_id,
                deadline_unix_ms: u64::MAX / 2,
                checkpoint: None,
                invocation_sequence: 1,
            },
            from,
            to,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .await
    }

    /// [`Self::stream_copy`] raced against a host cancel/fence flag.
    ///
    /// When `progress` is set, reports are persisted with
    /// `LibraryStore::set_job_progress`; a lost fence surfaces as cancellation.
    ///
    /// The job's own `PluginWorker.open` carries the plugin's approved
    /// databases, bound to the job's cancel flag and lease deadline.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the handler fails or the fence is lost.
    pub async fn stream_copy_with_cancel(
        &self,
        lease: JobInvocationLease,
        from: &str,
        to: &str,
        cancel: Arc<AtomicBool>,
        progress: Option<(bookclerk_library::LibraryStore, bookclerk_library::JobFence)>,
    ) -> Result<bookclerk_plugin_sdk::JobOutcome> {
        if !self.grant.allows_job("stream_copy") {
            return Err(PluginError::message(
                "plugin grant does not authorize job trigger `stream_copy`",
            ));
        }
        self.call(|reply| Work::StreamCopy {
            lease,
            spec: StreamCopySpec {
                from: from.into(),
                to: to.into(),
            },
            cancel,
            progress,
            reply,
        })
        .await
    }

    /// Snapshot from the guest `describe()` call at spawn.
    #[must_use]
    pub fn describe_snapshot(&self) -> &PluginDescribe {
        &self.describe
    }

    /// Sources whose own ids the plugin declares (`[source_ids]`); empty
    /// when it has no such table.
    #[must_use]
    pub fn source_ids(&self) -> &bookclerk_plugin_manifest::SourceIdsManifest {
        &self.source_ids
    }

    /// Covering consent grant from spawn.
    #[must_use]
    pub fn grant(&self) -> &crate::PluginGrant {
        &self.grant
    }

    /// Fail closed when a delivery site needs an ungranted binding.
    ///
    /// # Errors
    ///
    /// Returns an error when the binding is missing from the grant.
    pub fn require_binding(&self, name: &str) -> Result<()> {
        crate::require_binding(&self.grant, name)
    }

    /// Guest TMPDIR / scratch directory.
    #[must_use]
    pub fn scratch_dir(&self) -> &std::path::Path {
        &self.scratch
    }

    /// Directory the guest may use for pathname sockets, when this session has one.
    #[must_use]
    pub fn guest_ipc_dir(&self) -> Option<&std::path::Path> {
        #[cfg(unix)]
        {
            self.guest_ipc_dir.as_deref()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// AppContainer package SID when the guest is jailed on Windows.
    #[must_use]
    #[cfg(windows)]
    pub fn package_sid(&self) -> Option<&str> {
        self.package_sid.as_deref()
    }

    /// AppContainer package SID when the guest is jailed on Windows.
    #[must_use]
    #[cfg(not(windows))]
    pub fn package_sid(&self) -> Option<&str> {
        None
    }

    /// Spawn config JSON captured at spawn.
    #[must_use]
    pub fn spawn_config(&self) -> &Value {
        &self.spawn_config
    }

    /// True when the guest exported `entrypoint` in `describe()`.
    #[must_use]
    pub fn has_entrypoint(&self, entrypoint: crate::Entrypoint) -> bool {
        self.describe.has_entrypoint(entrypoint)
    }

    /// True when the guest's default entrypoint consumes `event_type`.
    #[must_use]
    pub fn consumes_event(&self, event_type: &str) -> bool {
        self.describe.consumes_event(event_type)
    }

    /// True when the guest's default entrypoint consumes any event type.
    #[must_use]
    pub fn consumes_events(&self) -> bool {
        !self.describe.capabilities.consumes.is_empty()
    }

    /// True when the guest's default entrypoint consumes at least one
    /// `[[queues.consumers]]` queue.
    #[must_use]
    pub fn consumes_queues(&self) -> bool {
        !self.describe.capabilities.queue_consumers.is_empty()
    }

    /// One typed `storefront` method on the opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `storefront` or
    /// the method fails.
    pub async fn storefront<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::ContentSource>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::Storefront { call })
            .await
    }

    /// One typed `storefront` method that does not hold the session's queue
    /// while it runs.
    ///
    /// The session runs its calls one after another. A call that waits for
    /// other calls of the same plugin to finish, such as `loginComplete`
    /// waiting for the `loginRequest` calls of a browser sign-in, would
    /// deadlock there, so this one starts on the vat and the queue moves on.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `storefront` or
    /// the method fails.
    pub async fn storefront_detached<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::ContentSource>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::StorefrontDetached { call })
            .await
    }

    /// One typed `storefront` method that never waits for the call the
    /// session is running, for work that must start soon: a sign-in refresh
    /// holds its account's lease, and the running call may be another
    /// account's long download.
    ///
    /// Unlike [`Self::storefront_detached`], which waits for its turn before
    /// it starts, this one starts at once on the entrypoints already open.
    /// Only a guest that must be opened first (nothing is open yet, or an
    /// approved host value changed) makes it wait for the loop, ahead of the
    /// queue. The call is skipped when the returned future was dropped
    /// before it started.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `storefront` or
    /// the method fails.
    pub async fn storefront_beside_queue<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::ContentSource>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.fence_check()?;
        let admission = self
            .admission
            .admit(Ingress::Loop, &self.authority_fence)
            .await?;
        self.send_admitted(&self.beside_tx, admission, |reply| {
            BesideWork::Storefront(erase_entrypoint_call(call, reply))
        })
        .await
    }

    /// One typed `storefront` method that only reads the store's public
    /// catalog for a page someone is looking at: a search, a title's detail
    /// or its prices.
    ///
    /// It runs beside the session's queue
    /// ([`Self::storefront_beside_queue`]), so it waits neither for a scan or
    /// a download nor, while a lane of its `kind` is free, for the page's
    /// other lookups; past that, lookups of a kind follow in order. When the returned future is dropped (its deadline passed), the
    /// guest's call is dropped with it, which tells the guest it is over and
    /// frees the lane.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `storefront`, the
    /// session has ended or the method fails.
    pub async fn storefront_lookup<T, F, Fut>(&self, kind: LookupKind, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::ContentSource>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        let lane = Arc::clone(self.lookups.of(kind))
            .acquire_owned()
            .await
            .map_err(|_| PluginError::unavailable("the plugin session has ended"))?;
        // Held while the caller waits; dropping it ends the guest's call.
        let (_waiting, gone) = oneshot::channel::<()>();
        self.storefront_beside_queue(move |src| async move {
            let _lane = lane;
            tokio::select! {
                biased;
                out = call(src) => out,
                _ = gone => Err(bookclerk_plugin_sdk::PluginError::cancelled(
                    "the caller stopped waiting",
                )),
            }
        })
        .await
    }

    /// One typed `metadata` method on the opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `metadata` or the
    /// method fails.
    pub async fn metadata<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::MetadataProvider>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::Metadata { call })
            .await
    }

    /// One typed `mediaDownload` method, beside the session's queue.
    ///
    /// Downloads wait on servers, not on each other: a store's sample is
    /// read while it is still arriving, and the end of its file is fetched
    /// before the front has arrived, so one download must never hold back
    /// the next. The caller bounds how many it starts.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `mediaDownload`
    /// or the method fails.
    pub async fn media_download<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::MediaDownloader>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.fence_check()?;
        let admission = self
            .admission
            .admit(Ingress::Loop, &self.authority_fence)
            .await?;
        self.send_admitted(&self.beside_tx, admission, |reply| {
            BesideWork::MediaDownload(erase_entrypoint_call(call, reply))
        })
        .await
    }

    /// Waits for one of the session's [`PICTURE_DOWNLOAD_LANES`]. Hold the
    /// permit inside the download, so that a caller who leaves does not free
    /// the lane while the guest still sends pictures.
    ///
    /// # Errors
    ///
    /// Returns `unavailable` when the session has ended.
    pub(crate) async fn picture_lane(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        Arc::clone(&self.picture_lanes)
            .acquire_owned()
            .await
            .map_err(|_| PluginError::unavailable("the plugin session has ended"))
    }

    /// One typed `metadataFiles` method on the opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `metadataFiles`
    /// or the method fails.
    pub async fn metadata_files<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::MetadataFiles>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::MetadataFiles { call })
            .await
    }

    /// One typed `notifier` method on the opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `notifier` or
    /// the method fails.
    pub async fn notifier<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::Notifier>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::Notifier { call })
            .await
    }

    /// One typed `ai` method on the opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `ai` or the
    /// method fails.
    pub async fn ai<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::AiModels>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::Ai { call }).await
    }

    /// One typed `observabilityDestination` method (`logs`, `traces` or
    /// `metrics`) on the opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export
    /// `observabilityDestination` or the method fails.
    pub async fn observability_destination<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_abi::ObservabilityDestination>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::ObservabilityDestination { call })
            .await
    }

    /// One typed `provisioning` method (`provision` or `deprovision`) on
    /// the opened primary entrypoints. Open the session with
    /// [`bookclerk_plugin_sdk::InvocationPurpose::Provision`] first.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `provisioning`
    /// or the method fails.
    pub async fn provisioning<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_abi::Provisioning>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::Provisioning { call })
            .await
    }

    /// One typed `ingress` method (`start`, `health` or `stop`) on the
    /// opened primary entrypoints.
    ///
    /// `call` runs on the vat thread; its output crosses back to the caller's
    /// runtime.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `ingress` or the
    /// method fails.
    pub async fn ingress<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_abi::Ingress>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.entrypoint_call(call, |call| Work::Ingress { call })
            .await
    }

    /// Tells the guest's `webhookHandler` entrypoint that requests wait for
    /// one of its webhooks.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `webhookHandler`
    /// or its handler failed.
    pub async fn deliver_webhook_wake(
        &self,
        event: bookclerk_plugin_abi::WebhookDelivered,
    ) -> Result<()> {
        self.entrypoint_call(
            move |handler: Box<dyn bookclerk_plugin_abi::WebhookHandler>| async move {
                handler.delivered(event).await
            },
            |call| Work::WebhookHandler { call },
        )
        .await
    }

    /// Has the guest's `webhookHandler` entrypoint answer one verified
    /// request, for a `[[webhooks]]` row with `respond = true`.
    ///
    /// The call runs beside the session's queue, so a long job, copy or
    /// queue batch does not use up the sender's time, and a slow answer
    /// holds nothing else back. Dropping the returned future cancels it.
    ///
    /// # Returns
    ///
    /// The checked response the sender gets.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export
    /// `webhookHandler`, its handler failed, or its response breaks the
    /// contract's bounds, and without calling the guest when the operator's
    /// grant lacks the token to receive this webhook or the one to answer it.
    pub async fn respond_webhook(
        &self,
        request: bookclerk_plugin_abi::WebhookRequest,
    ) -> Result<bookclerk_plugin_abi::WebhookResponse> {
        self.fence_check()?;
        if !self.grant.allows_webhook(&request.name) {
            return Err(PluginError::message(format!(
                "the operator's grant does not include webhook `{}`",
                request.name
            )));
        }
        if !self.grant.allows_webhook_respond(&request.name) {
            return Err(PluginError::message(format!(
                "the operator's grant does not let the plugin answer webhook `{}`",
                request.name
            )));
        }
        let admission = self
            .admission
            .admit(Ingress::Loop, &self.authority_fence)
            .await?;
        self.send_admitted(&self.beside_tx, admission, |reply| {
            BesideWork::Webhook(WebhookAsk { request, reply })
        })
        .await
    }

    /// Hands one socket event to the guest's `socketHandler` entrypoint.
    ///
    /// # Returns
    ///
    /// The guest's reply to a message (whether it asks for an events poll
    /// now); the default for a close.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `socketHandler`
    /// or its handler failed.
    pub async fn deliver_socket_event(
        &self,
        event: crate::SocketEvent,
    ) -> Result<bookclerk_plugin_abi::SocketMessageOk> {
        self.entrypoint_call(
            move |handler: Box<dyn bookclerk_plugin_abi::SocketHandler>| async move {
                match event {
                    crate::SocketEvent::Message(message) => handler.message(message).await,
                    crate::SocketEvent::Closed(closed) => handler
                        .closed(closed)
                        .await
                        .map(|()| bookclerk_plugin_abi::SocketMessageOk::default()),
                }
            },
            |call| Work::SocketHandler { call },
        )
        .await
    }

    /// Sends one typed call against the named entrypoint `S` to the vat
    /// thread and waits for its output.
    ///
    /// # Arguments
    ///
    /// * `call` - runs on the vat thread with the opened entrypoint stub.
    /// * `work` - wraps the erased call in the [`Work`] variant that opens
    ///   `S`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the session's grant was revoked, the vat
    /// thread is gone, the guest did not export the entrypoint, or the method
    /// fails.
    async fn entrypoint_call<S, T, F, Fut>(
        &self,
        call: F,
        work: impl FnOnce(EntrypointCall<S>) -> Work,
    ) -> Result<T>
    where
        S: ?Sized + 'static,
        T: Send + 'static,
        F: FnOnce(Box<S>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        // Goes through `call`, so a revoked grant is fenced before the work
        // is sent and again after the reply, like every other method.
        self.call(move |reply: oneshot::Sender<Result<T>>| work(erase_entrypoint_call(call, reply)))
            .await
    }

    /// One typed `remoteLibrary` method on the opened primary entrypoints.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest did not export `remoteLibrary`
    /// or the method fails.
    pub async fn remote_library<T, F, Fut>(&self, call: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::RemoteLibrary>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.remote_library_cancelable(Arc::new(AtomicBool::new(false)), call)
            .await
    }

    /// Typed `remoteLibrary` method aborted when `cancel` is set.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails or is cancelled.
    pub async fn remote_library_cancelable<T, F, Fut>(
        &self,
        cancel: Arc<AtomicBool>,
        call: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::RemoteLibrary>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        let (reply, rx) = oneshot::channel::<Result<T>>();
        let erased: RemoteLibraryCall = Box::new(move |stub| {
            Box::pin(async move {
                let out = match stub {
                    Ok(stub) => call(stub).await.map_err(map_abi),
                    Err(err) => Err(map_abi(err)),
                };
                record_outcome(&tracing::Span::current(), &out);
                let _ = reply.send(out);
            })
        });
        let admission = self
            .admission
            .admit(Ingress::Loop, &self.authority_fence)
            .await?;
        self.tx
            .try_send(Admitted {
                work: Work::RemoteLibrary {
                    call: erased,
                    cancel,
                },
                admission,
                caller: tracing::Span::current(),
            })
            .map_err(|_| PluginError::unavailable("plugin vat thread closed"))?;
        rx.await
            .map_err(|_| PluginError::unavailable("plugin vat thread dropped reply"))?
    }

    /// Delivers one ordered event batch to the guest `eventConsumer` trigger
    /// (`EventConsumer.event`), aborted when `cancel` is set (fence loss).
    ///
    /// Every event passes the approved scopes here, whoever queued it: one
    /// they do not cover is refused, and one they cover without identity
    /// loses who it is about ([`crate::event_publisher::without_identity`]).
    ///
    /// Returns exactly one [`EventResult`] per input event.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when no approved scope covers an event, the
    /// guest did not export an event consumer, the RPC fails, or the delivery
    /// is cancelled.
    pub async fn deliver_events(
        &self,
        batch: Vec<DomainEvent>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<EventResult>> {
        let batch = batch
            .into_iter()
            .map(
                |event| match self.grant.event_access(&event.event_type, &event.source) {
                    Some(EventAccess::WithIdentity) => Ok(event),
                    Some(EventAccess::WithoutIdentity) => Ok(without_identity(event)),
                    None => Err(PluginError::message(format!(
                        "no approved scope lets the plugin receive `{}` events",
                        event.event_type
                    ))),
                },
            )
            .collect::<Result<Vec<_>>>()?;
        self.call(|reply| Work::DeliverEvents {
            batch,
            cancel,
            reply,
        })
        .await
    }

    /// Delivers one ordered batch from a `[[queues.consumers]]` queue to the
    /// guest's `queue(batch)` trigger.
    ///
    /// Returns exactly one [`bookclerk_plugin_abi::QueueResult`] per message.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the grant does not cover the queue, the
    /// guest did not export a queue consumer, the RPC fails, or the delivery
    /// is cancelled.
    pub async fn deliver_queue(
        &self,
        batch: bookclerk_plugin_abi::QueueBatch,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<bookclerk_plugin_abi::QueueResult>> {
        if !self.grant.allows_queue_consumer(&batch.queue) {
            return Err(PluginError::message(format!(
                "plugin grant does not authorize queue consumer `{}`",
                batch.queue
            )));
        }
        self.call(|reply| Work::DeliverQueue {
            batch,
            cancel,
            reply,
        })
        .await
    }

    /// Runs one cron fire through the guest's `scheduled(controller)`
    /// trigger, aborted when `cancel` is set. It runs beside the session's
    /// queue, so other calls do not wait for it.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the grant does not cover the cron, the
    /// guest did not export a scheduled handler, the handler fails, or the
    /// fire is cancelled.
    pub async fn run_scheduled(
        &self,
        controller: bookclerk_plugin_abi::ScheduledController,
        cancel: Arc<AtomicBool>,
    ) -> Result<()> {
        if !self.grant.allows_cron(&controller.cron) {
            return Err(PluginError::message(format!(
                "plugin grant does not authorize cron `{}`",
                controller.cron
            )));
        }
        self.call(|reply| Work::RunScheduled {
            controller,
            cancel,
            reply,
        })
        .await
    }

    /// Guest CLI schema.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails.
    pub async fn cli_describe(&self) -> Result<bookclerk_plugin_sdk::CliSchema> {
        self.call(|reply| Work::CliDescribe { reply }).await
    }

    /// Guest CLI invoke.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails.
    pub async fn cli_invoke(
        &self,
        params: bookclerk_plugin_sdk::CliInvokeParams,
    ) -> Result<bookclerk_plugin_sdk::CliInvokeResult> {
        self.call(|reply| Work::CliInvoke { params, reply }).await
    }

    /// Plugin-provided OIDC authorization-server client templates
    /// (`Oidc.clients`); empty when the guest exports no `oidc` entrypoint.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails.
    pub async fn oidc_clients(&self) -> Result<Vec<OidcClientTemplate>> {
        self.call(|reply| Work::OidcClients { reply }).await
    }

    /// Verifies remote credentials through the guest `oidc` entrypoint
    /// (`Oidc.authenticateUser`).
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest exports no `oidc` entrypoint or
    /// the RPC fails.
    pub async fn oidc_authenticate_user(
        &self,
        params: bookclerk_plugin_sdk::AuthenticateUserParams,
    ) -> Result<bookclerk_plugin_sdk::ExternalUser> {
        self.call(|reply| Work::OidcAuthenticate { params, reply })
            .await
    }

    /// Complete ordered plugin-owned migration sequence for one named binding.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the RPC fails.
    pub async fn database_migrations(
        &self,
        binding: &str,
    ) -> Result<Vec<bookclerk_plugin_sdk::PluginMigration>> {
        let binding = binding.to_string();
        self.call(|reply| Work::DatabaseMigrations { binding, reply })
            .await
    }

    /// Opens the library adapter session (held on the vat until drop).
    ///
    /// Performs a dedicated `PluginWorker.open` whose bindings carry the
    /// host-private connect params in `values`, then `openSession` on the
    /// returned `databaseAdapter` entrypoint.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when `open` / `openSession` fails or the guest
    /// exports no `databaseAdapter`.
    pub async fn db_open(&self, values: BindingValues) -> Result<()> {
        self.call(|reply| Work::DbOpen { values, reply }).await
    }

    /// Physically drops one provisioned binding unit via `Database.dropUnit`.
    ///
    /// Opens the adapter factory with `values` (library connect params) and
    /// does not retain a session. Used by `plugins db drop`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when `open` / `dropUnit` fails or the guest
    /// exports no `databaseAdapter`.
    pub async fn db_drop_unit(&self, values: BindingValues, unit_ref: &str) -> Result<()> {
        let unit_ref = unit_ref.to_string();
        self.call(|reply| Work::DbDropUnit {
            values,
            unit_ref,
            reply,
        })
        .await
    }

    /// Opens an isolated adapter session for one named plugin database binding.
    ///
    /// Negotiates [`bookclerk_plugin_sdk::DbCapabilities`] on the binding
    /// session itself (not the library session).
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest rejects the open or the binding
    /// session fails host capability minima.
    pub async fn db_open_binding(
        &self,
        name: &str,
        values: BindingValues,
    ) -> Result<bookclerk_plugin_sdk::DbCapabilities> {
        let name = name.to_string();
        self.call(|reply| Work::DbOpenBinding {
            name,
            values,
            reply,
        })
        .await
    }

    /// Typed execute on a named plugin database binding session.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the binding is not open or the guest
    /// rejects the call.
    pub async fn db_execute_binding_request(
        &self,
        name: &str,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let name = name.to_string();
        begin_batch(Some(&name), "plain", &request.request, false)
            .run(self.db_exec(DbTarget::Binding(name), DbExecMode::Plain, request, cancel))
            .await
    }

    /// Typed `AdapterDatabaseSession.executeStreamed` on a named plugin
    /// database binding, collected into one reply under `limits`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the binding is not open, the adapter rejects
    /// the call or does not implement streaming, the frames break the budget,
    /// or `cancel` is set.
    pub async fn db_execute_streamed_binding_request(
        &self,
        name: &str,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        limits: bookclerk_plugin_abi::ExecuteStreamLimits,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let name = name.to_string();
        let batch = begin_batch(Some(&name), "streamed", &request.request, false);
        batch
            .run(async move {
                self.db_open_stream(DbTarget::Binding(name), request, limits, cancel)
                    .await?
                    .collect()
                    .await
            })
            .await
    }

    /// Typed `AdapterDatabaseSession.executeStreamed` on a named plugin
    /// database binding, handed back unread (see [`crate::DbStream`]).
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the binding is not open, the adapter
    /// refuses the call, admission refuses it, or `cancel` is set.
    pub async fn db_open_streamed_binding_request(
        &self,
        name: &str,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        limits: bookclerk_plugin_abi::ExecuteStreamLimits,
        cancel: Arc<AtomicBool>,
    ) -> Result<crate::db_stream::DbStream> {
        self.db_open_stream(DbTarget::Binding(name.to_string()), request, limits, cancel)
            .await
    }

    /// Host-private envelope execute on a named plugin database binding.
    ///
    /// Forwards [`bookclerk_plugin_abi::AdapterExecuteRequest`] so the adapter
    /// persists guest receipt payloads before COMMIT.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the binding is not open, the guest rejects
    /// the call, or `cancel` is set.
    pub async fn db_execute_binding_envelope_request(
        &self,
        name: &str,
        envelope: bookclerk_plugin_abi::AdapterExecuteRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let name = name.to_string();
        begin_batch(Some(&name), "envelope", &envelope.request, false)
            .run(self.db_exec(
                DbTarget::Binding(name),
                DbExecMode::Envelope,
                envelope,
                cancel,
            ))
            .await
    }

    /// Typed `AdapterDatabaseSession.capabilities`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest rejects the call.
    pub async fn db_capabilities(&self) -> Result<bookclerk_plugin_sdk::DbCapabilities> {
        self.call(|reply| Work::DbCapabilities { reply }).await
    }

    /// Typed `AdapterDatabaseSession.bootstrap`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest rejects the call or lacks `bootstrap`.
    pub async fn db_bootstrap(&self) -> Result<bookclerk_plugin_sdk::DbBootstrap> {
        self.call(|reply| Work::DbBootstrap { reply }).await
    }

    /// Typed `AdapterDatabaseSession.execute`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest rejects the call or `cancel` is set.
    pub async fn db_execute_request(
        &self,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        begin_batch(None, "plain", &request.request, false)
            .run(self.db_exec(DbTarget::Library, DbExecMode::Plain, request, cancel))
            .await
    }

    /// Typed `AdapterDatabaseSession.executeStreamed`, collected into one
    /// reply.
    ///
    /// The frames are decoded as they arrive, on the caller's task, and the
    /// read stops with `limit_exceeded` as soon as the collected rows or
    /// bytes pass `limits`, so a runaway result never fully lands in host
    /// memory. A caller that can use rows one at a time opens the stream
    /// instead ([`Self::db_open_streamed_request`]).
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the adapter rejects the call or does not
    /// implement streaming, the frames break the budget, or `cancel` is set.
    pub async fn db_execute_streamed_request(
        &self,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        limits: bookclerk_plugin_abi::ExecuteStreamLimits,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let batch = begin_batch(None, "streamed", &request.request, false);
        batch
            .run(async move {
                self.db_open_stream(DbTarget::Library, request, limits, cancel)
                    .await?
                    .collect()
                    .await
            })
            .await
    }

    /// Typed `AdapterDatabaseSession.executeStreamed` on the library
    /// session, handed back unread: the caller reads the rows as they
    /// arrive (see [`crate::DbStream`]).
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the adapter refuses the call, admission
    /// refuses it, or `cancel` is set.
    pub async fn db_open_streamed_request(
        &self,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
        limits: bookclerk_plugin_abi::ExecuteStreamLimits,
        cancel: Arc<AtomicBool>,
    ) -> Result<crate::db_stream::DbStream> {
        self.db_open_stream(DbTarget::Library, request, limits, cancel)
            .await
    }

    /// Typed `HostAdapterDatabaseSession.execute`.
    ///
    /// # Errors
    ///
    /// Returns a plugin error when the guest rejects the call or `cancel` is set.
    pub async fn db_execute_envelope_request(
        &self,
        envelope: bookclerk_plugin_abi::AdapterExecuteRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        begin_batch(None, "envelope", &envelope.request, false)
            .run(self.db_exec(DbTarget::Library, DbExecMode::Envelope, envelope, cancel))
            .await
    }

    /// Adapter backup or handle primitive on the library or binding session.
    ///
    /// Opening a read view, snapshot or transaction, a batch on a handle,
    /// and ending a transaction run beside the vat's loop on lanes of their
    /// own; the rest (handle maintenance and close, backup steps) take
    /// reserved control slots, so a saturated session can still close what
    /// it opened.
    async fn db_backup(&self, binding: Option<&str>, kind: BackupKind) -> Result<BackupOutcome> {
        let binding = binding.map(str::to_string);
        if let Some(ingress) = kind.beside_loop_ingress() {
            return self
                .call_db(ingress, |reply| DbWork::Handle {
                    binding,
                    kind,
                    reply,
                    adopted: None,
                })
                .await;
        }
        self.call_as(Ingress::Control, |reply| Work::DbBackup {
            binding,
            kind,
            reply,
        })
        .await
    }

    /// Opens a snapshot or transaction handle beside the vat loop, and
    /// tells the vat once the handle is in this caller's hands, so a caller
    /// that leaves after the vat replied (but before it read the reply)
    /// does not leave the handle open until its lifetime ends.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses the open.
    async fn db_open_handle(
        &self,
        binding: Option<&str>,
        kind: BackupKind,
    ) -> Result<bookclerk_plugin_abi::DbUnitHandle> {
        let binding = binding.map(str::to_string);
        let (adopt, adopted) = oneshot::channel();
        let ingress = kind
            .beside_loop_ingress()
            .ok_or_else(|| PluginError::message("not a handle open"))?;
        let out = self
            .call_db(ingress, |reply| DbWork::Handle {
                binding,
                kind,
                reply,
                adopted: Some(adopted),
            })
            .await?;
        match out {
            BackupOutcome::Handle(handle) => {
                // The vat may already have gone; the handle went with it.
                let _ = adopt.send(());
                Ok(handle)
            }
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Identity high-water from the adapter (open txn if any).
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the guest rejects the call.
    pub async fn db_export_identity(
        &self,
        binding: Option<&str>,
    ) -> Result<Vec<bookclerk_plugin_abi::DbIdentityHighWater>> {
        match self.db_backup(binding, BackupKind::ExportIdentity).await? {
            BackupOutcome::Identity(rows) => Ok(rows),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Restore identity high-water into the adapter.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the guest rejects the call.
    pub async fn db_import_identity(
        &self,
        binding: Option<&str>,
        rows: Vec<bookclerk_plugin_abi::DbIdentityHighWater>,
    ) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::ImportIdentity(rows))
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// User-visible relation names from the adapter.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the guest rejects the call.
    pub async fn db_list_user_relations(&self, binding: Option<&str>) -> Result<Vec<String>> {
        match self
            .db_backup(binding, BackupKind::ListUserRelations)
            .await?
        {
            BackupOutcome::Names(names) => Ok(names),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Prepare the open restore transaction.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the guest rejects the call.
    pub async fn db_prepare_unit_restore(&self, binding: Option<&str>) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::PrepareUnitRestore)
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Drop named user relations.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the guest rejects the call.
    pub async fn db_drop_user_relations(
        &self,
        binding: Option<&str>,
        names: Vec<String>,
    ) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::DropUserRelations(names))
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Fail closed when restore FK checks still fail.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the guest rejects the call.
    pub async fn db_assert_restore_constraints(&self, binding: Option<&str>) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::AssertRestoreConstraints)
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Opens an adapter-held consistent read view (`openReadView`).
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses (for
    /// example `unsupported` without `consistentBackupRead`).
    pub async fn db_open_read_view(
        &self,
        binding: Option<&str>,
    ) -> Result<bookclerk_plugin_abi::DbUnitHandle> {
        match self.db_backup(binding, BackupKind::OpenReadView).await? {
            BackupOutcome::Handle(handle) => Ok(handle),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Opens an adapter-held staged restore unit (`openStagedUnit`).
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses (for
    /// example `unsupported` without `atomicUnitRestore`).
    pub async fn db_open_staged_unit(
        &self,
        binding: Option<&str>,
    ) -> Result<bookclerk_plugin_abi::DbUnitHandle> {
        match self.db_backup(binding, BackupKind::OpenStagedUnit).await? {
            BackupOutcome::Handle(handle) => Ok(handle),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Runs one stamped batch on a read view or staged unit.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter rejects the batch.
    pub async fn db_execute_on_handle(
        &self,
        binding: Option<&str>,
        handle: &str,
        request: bookclerk_plugin_abi::AdapterExecuteRequest,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let batch = begin_batch(binding, "handle", &request.request, false);
        let kind = BackupKind::ExecuteOnHandle {
            handle: handle.to_string(),
            request,
        };
        batch
            .run(async {
                match self.db_backup(binding, kind).await {
                    Ok(BackupOutcome::Reply(reply)) => Ok(reply),
                    Ok(_) => Err(PluginError::message("unexpected backup reply")),
                    Err(err) => Err(err),
                }
            })
            .await
    }

    /// Identity high-water marks as a handle sees them.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter rejects the call.
    pub async fn db_export_handle_identity(
        &self,
        binding: Option<&str>,
        handle: &str,
    ) -> Result<Vec<bookclerk_plugin_abi::DbIdentityHighWater>> {
        match self
            .db_backup(
                binding,
                BackupKind::ExportHandleIdentity(handle.to_string()),
            )
            .await?
        {
            BackupOutcome::Identity(rows) => Ok(rows),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Applies identity high-water marks to a staged unit.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter rejects the call.
    pub async fn db_import_handle_identity(
        &self,
        binding: Option<&str>,
        handle: &str,
        rows: Vec<bookclerk_plugin_abi::DbIdentityHighWater>,
    ) -> Result<()> {
        match self
            .db_backup(
                binding,
                BackupKind::ImportHandleIdentity(handle.to_string(), rows),
            )
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Fails unless every constraint of a staged unit holds.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or a constraint is violated.
    pub async fn db_assert_handle_constraints(
        &self,
        binding: Option<&str>,
        handle: &str,
    ) -> Result<()> {
        match self
            .db_backup(
                binding,
                BackupKind::AssertHandleConstraints(handle.to_string()),
            )
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Atomically swaps a staged unit in and closes its handle.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the swap fails (the live unit is
    /// then unchanged).
    pub async fn db_commit_staged_unit(
        &self,
        binding: Option<&str>,
        handle: &str,
    ) -> Result<bookclerk_plugin_abi::StagedUnitCommit> {
        match self
            .db_backup(binding, BackupKind::CommitStagedUnit(handle.to_string()))
            .await?
        {
            BackupOutcome::Commit(commit) => Ok(commit),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Releases a read view or discards a staged unit.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter cannot release it.
    pub async fn db_close_handle(&self, binding: Option<&str>, handle: &str) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::CloseHandle(handle.to_string()))
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }

    /// Subscribes the library session to commit hints on `channels`
    /// (`subscribe`); answers once the adapter listens.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses
    /// (`unsupported` without `nativeSubscriptions`).
    pub async fn db_subscribe(
        &self,
        channels: Vec<bookclerk_plugin_abi::SubscriptionChannel>,
    ) -> Result<bookclerk_plugin_abi::DbSubscriptionId> {
        match self
            .db_backup(None, BackupKind::Subscribe(channels))
            .await?
        {
            BackupOutcome::Subscription(id) => Ok(id),
            _ => Err(PluginError::message("unexpected subscribe reply")),
        }
    }

    /// Waits up to `wait_ms` for commit hints on a library subscription
    /// (`awaitNotifications`).
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses.
    pub async fn db_await_notifications(
        &self,
        subscription: &bookclerk_plugin_abi::DbSubscriptionId,
        wait_ms: u32,
    ) -> Result<bookclerk_plugin_abi::DbNotifications> {
        let kind = BackupKind::AwaitNotifications {
            subscription: subscription.clone(),
            wait_ms,
        };
        match self.db_backup(None, kind).await? {
            BackupOutcome::Notifications(answer) => Ok(answer),
            _ => Err(PluginError::message("unexpected awaitNotifications reply")),
        }
    }

    /// Ends a library subscription (`unsubscribe`).
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter fails to release it.
    pub async fn db_unsubscribe(
        &self,
        subscription: &bookclerk_plugin_abi::DbSubscriptionId,
    ) -> Result<()> {
        match self
            .db_backup(None, BackupKind::Unsubscribe(subscription.clone()))
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected unsubscribe reply")),
        }
    }

    /// Opens an adapter-held snapshot (`openSnapshot`): one point in time,
    /// `SELECT` only, ended by the adapter when its lifetime passes.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses
    /// (`unsupported` without `maxSnapshotMillis`, `unavailable` when its
    /// handle budget stays full).
    pub async fn db_open_snapshot(
        &self,
        binding: Option<&str>,
        options: bookclerk_plugin_abi::SnapshotOptions,
    ) -> Result<bookclerk_plugin_abi::DbUnitHandle> {
        self.db_open_handle(binding, BackupKind::OpenSnapshot(options))
            .await
    }

    /// Begins an adapter-held serializable transaction
    /// (`beginTransaction`), rolled back by the adapter when its lifetime
    /// passes before commit is sent.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter refuses
    /// (`unsupported` without `maxTransactionMillis`, `unavailable` or
    /// `deadline_exceeded` when no connection or writer frees up in time).
    pub async fn db_begin_transaction(
        &self,
        binding: Option<&str>,
        options: bookclerk_plugin_abi::TransactionOptions,
    ) -> Result<bookclerk_plugin_abi::DbUnitHandle> {
        self.db_open_handle(binding, BackupKind::BeginTransaction(options))
            .await
    }

    /// Commits a transaction handle (`commitTransaction`).
    ///
    /// `Ok` means committed. A failure the adapter did not answer with a
    /// typed code (the guest exited, the call was cut off or refused) comes
    /// back as `outcome_unknown`, because the commit may already have been
    /// sent: only the caller's reconciliation can tell.
    ///
    /// # Errors
    ///
    /// `transaction_aborted` for a retryable confirmed rollback,
    /// `outcome_unknown` when the outcome is unknown, and any other code
    /// for a confirmed rollback.
    pub async fn db_commit_transaction(&self, binding: Option<&str>, handle: &str) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::CommitTransaction(handle.to_string()))
            .await
        {
            Ok(BackupOutcome::Unit) => Ok(()),
            Ok(_) => Err(PluginError::message("unexpected backup reply")),
            Err(err) => Err(commit_failure(err)),
        }
    }

    /// Rolls a transaction handle back (`rollbackTransaction`); unknown or
    /// expired handles are success.
    ///
    /// # Errors
    ///
    /// Returns when the session is closed or the adapter cannot roll back.
    pub async fn db_rollback_transaction(&self, binding: Option<&str>, handle: &str) -> Result<()> {
        match self
            .db_backup(binding, BackupKind::RollbackTransaction(handle.to_string()))
            .await?
        {
            BackupOutcome::Unit => Ok(()),
            _ => Err(PluginError::message("unexpected backup reply")),
        }
    }
}

impl Drop for PluginSession {
    fn drop(&mut self) {
        self.authority_fence.store(true, Ordering::SeqCst);
        crate::authority::unregister_session(&self.authority_fence);
        self.stop.request();
    }
}

/// What a failed `commitTransaction` means to its caller: a typed answer
/// from the adapter stands, and anything else (the guest exited, the call
/// was cut off, refused or fenced) is `outcome_unknown`, because the
/// commit may have reached the database first.
///
/// # Arguments
///
/// * `err` - The failure the commit call returned.
///
/// # Returns
///
/// `err` when the adapter answered it with a wire code, else an
/// `outcome_unknown` error naming the cause.
fn commit_failure(err: PluginError) -> PluginError {
    match err {
        PluginError::Abi { .. }
        | PluginError::RateLimited { .. }
        | PluginError::RefreshKeptElsewhere(_) => err,
        other => PluginError::from_abi_error(bookclerk_plugin_abi::PluginError::outcome_unknown(
            format!("transaction commit outcome unknown: {other}"),
        )),
    }
}

/// Maps ABI errors onto host [`PluginError`].
pub(crate) fn map_abi(err: bookclerk_plugin_sdk::PluginError) -> PluginError {
    if err.code == bookclerk_plugin_sdk::PluginErrorCode::RateLimited {
        return PluginError::RateLimited {
            retry_after: err.retry_after(),
            message: err.message,
            details: err.details,
        };
    }
    if err.is_refresh_kept_elsewhere() {
        return PluginError::RefreshKeptElsewhere(err.message);
    }
    PluginError::from_abi_error(err)
}

/// Maps a host-side [`PluginError`] back to the guest ABI error, keeping the
/// wire code (and `unavailable`) so callers can branch on
/// [`bookclerk_plugin_abi::PluginErrorCode`], and the details the adapter
/// sent with it.
pub(crate) fn host_err_to_abi(err: PluginError) -> bookclerk_plugin_abi::PluginError {
    match err {
        PluginError::Abi {
            code,
            message,
            details,
        } => {
            let mut err = bookclerk_plugin_abi::PluginError::from_wire(&code, message);
            err.details = details;
            err
        }
        PluginError::Unavailable { message, details } => {
            let mut err = bookclerk_plugin_abi::PluginError::unavailable(message);
            err.details = details;
            err
        }
        PluginError::RateLimited {
            message,
            retry_after,
            details,
        } => {
            let mut err = bookclerk_plugin_abi::PluginError::rate_limited(message, retry_after);
            if let Some(sent) = details {
                let kept = err.details.get_or_insert_default();
                for (key, value) in sent {
                    kept.entry(key).or_insert(value);
                }
            }
            err
        }
        PluginError::RefreshKeptElsewhere(message) => {
            bookclerk_plugin_abi::PluginError::refresh_kept_elsewhere(message)
        }
        err @ (PluginError::Message(_)
        | PluginError::InstanceSelection(_)
        | PluginError::Conflict(_)
        | PluginError::NotFound(_)
        | PluginError::Io(_)
        | PluginError::Json(_)
        | PluginError::Toml(_)
        | PluginError::Manifest(_)
        | PluginError::Other(_)) => bookclerk_plugin_abi::PluginError::internal(err.to_string()),
    }
}

async fn backup_on_session(
    session: &dyn bookclerk_plugin_sdk::AdapterDatabaseSession,
    kind: BackupKind,
) -> Result<BackupOutcome> {
    match kind {
        BackupKind::ExportIdentity => Ok(BackupOutcome::Identity(
            session.export_identity().await.map_err(map_abi)?,
        )),
        BackupKind::ImportIdentity(rows) => {
            session.import_identity(&rows).await.map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::ListUserRelations => Ok(BackupOutcome::Names(
            session.list_user_relations().await.map_err(map_abi)?,
        )),
        BackupKind::PrepareUnitRestore => {
            session.prepare_unit_restore().await.map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::DropUserRelations(names) => {
            session.drop_user_relations(&names).await.map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::AssertRestoreConstraints => {
            session
                .assert_restore_constraints()
                .await
                .map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::OpenReadView => Ok(BackupOutcome::Handle(
            session.open_read_view().await.map_err(map_abi)?,
        )),
        BackupKind::OpenStagedUnit => Ok(BackupOutcome::Handle(
            session.open_staged_unit().await.map_err(map_abi)?,
        )),
        BackupKind::ExecuteOnHandle { handle, request } => Ok(BackupOutcome::Reply(
            session
                .execute_on_handle(&handle, request)
                .await
                .map_err(map_abi)?,
        )),
        BackupKind::ExportHandleIdentity(handle) => Ok(BackupOutcome::Identity(
            session
                .export_handle_identity(&handle)
                .await
                .map_err(map_abi)?,
        )),
        BackupKind::ImportHandleIdentity(handle, rows) => {
            session
                .import_handle_identity(&handle, &rows)
                .await
                .map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::AssertHandleConstraints(handle) => {
            session
                .assert_handle_constraints(&handle)
                .await
                .map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::CommitStagedUnit(handle) => Ok(BackupOutcome::Commit(
            session.commit_staged_unit(&handle).await.map_err(map_abi)?,
        )),
        BackupKind::CloseHandle(handle) => {
            session.close_handle(&handle).await.map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::Subscribe(channels) => Ok(BackupOutcome::Subscription(
            session.subscribe(&channels).await.map_err(map_abi)?,
        )),
        BackupKind::AwaitNotifications {
            subscription,
            wait_ms,
        } => Ok(BackupOutcome::Notifications(
            session
                .await_notifications(&subscription, wait_ms)
                .await
                .map_err(map_abi)?,
        )),
        BackupKind::Unsubscribe(subscription) => {
            session.unsubscribe(&subscription).await.map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::OpenSnapshot(options) => Ok(BackupOutcome::Handle(
            session.open_snapshot(options).await.map_err(map_abi)?,
        )),
        BackupKind::BeginTransaction(options) => Ok(BackupOutcome::Handle(
            session.begin_transaction(options).await.map_err(map_abi)?,
        )),
        BackupKind::CommitTransaction(handle) => {
            session.commit_transaction(&handle).await.map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
        BackupKind::RollbackTransaction(handle) => {
            session
                .rollback_transaction(&handle)
                .await
                .map_err(map_abi)?;
            Ok(BackupOutcome::Unit)
        }
    }
}

/// Send-safe backup primitives over a vat-held adapter session (or its open txn).
pub struct RpcBackupOps {
    session: Arc<PluginSession>,
    binding: Option<String>,
}

impl RpcBackupOps {
    /// Library adapter session (no named binding).
    #[must_use]
    pub fn library(session: Arc<PluginSession>) -> Self {
        Self {
            session,
            binding: None,
        }
    }

    /// Named plugin-database binding (`plugin_id/binding`).
    #[must_use]
    pub fn binding(session: Arc<PluginSession>, name: impl Into<String>) -> Self {
        Self {
            session,
            binding: Some(name.into()),
        }
    }

    /// Shared handle stored on backup/restore options.
    #[must_use]
    pub fn shared(self) -> bookclerk_plugin_abi::SharedAdapterBackupOps {
        Arc::new(self)
    }

    fn binding_ref(&self) -> Option<&str> {
        self.binding.as_deref()
    }
}

#[async_trait]
impl bookclerk_plugin_abi::AdapterBackupOps for RpcBackupOps {
    async fn export_identity(
        &self,
    ) -> bookclerk_plugin_abi::Result<Vec<bookclerk_plugin_abi::DbIdentityHighWater>> {
        self.session
            .db_export_identity(self.binding_ref())
            .await
            .map_err(host_err_to_abi)
    }

    async fn import_identity(
        &self,
        rows: &[bookclerk_plugin_abi::DbIdentityHighWater],
    ) -> bookclerk_plugin_abi::Result<()> {
        self.session
            .db_import_identity(self.binding_ref(), rows.to_vec())
            .await
            .map_err(host_err_to_abi)
    }

    async fn list_user_relations(&self) -> bookclerk_plugin_abi::Result<Vec<String>> {
        self.session
            .db_list_user_relations(self.binding_ref())
            .await
            .map_err(host_err_to_abi)
    }

    async fn prepare_unit_restore(&self) -> bookclerk_plugin_abi::Result<()> {
        self.session
            .db_prepare_unit_restore(self.binding_ref())
            .await
            .map_err(host_err_to_abi)
    }

    async fn drop_user_relations(&self, names: &[String]) -> bookclerk_plugin_abi::Result<()> {
        self.session
            .db_drop_user_relations(self.binding_ref(), names.to_vec())
            .await
            .map_err(host_err_to_abi)
    }

    async fn assert_restore_constraints(&self) -> bookclerk_plugin_abi::Result<()> {
        self.session
            .db_assert_restore_constraints(self.binding_ref())
            .await
            .map_err(host_err_to_abi)
    }
}

/// Runs one admitted autocommit database call on the vat's `LocalSet`,
/// beside the work loop, and answers `reply` when it ends.
///
/// The guest answers calls on its session concurrently (a SQLite adapter
/// sends reads to its read connections while the writer is busy), so the vat
/// must not hold the next statement until this one finishes. Statements of
/// one caller still run in order: each caller awaits its reply before it
/// sends the next. Transactions stay on the loop, where `begin`, their
/// statements and `commit` are ordered. A guest that exits fails the call
/// through the dropped connection, and a vat that ends drops the task with
/// its `reply`, which the caller sees as an unavailable plugin.
///
/// The lanes were taken when the call was admitted, on the caller's side
/// (see [`crate::vat_admission`]), so nothing waits here. A call whose
/// caller has gone, whose deadline passed or that was cancelled or fenced
/// while it sat in the queue never reaches the guest. A call already running
/// when its caller goes away runs to its end (its caller's cancel flag still
/// stops it), so an abandoned caller never cuts a statement off mid-flight.
///
/// # Arguments
///
/// * `calls` - The vat's count of running calls, which a stopping vat
///   drains before it asks the guest to stop ([`drain_db_calls`]).
/// * `admission` - The call's lanes, held until it ends.
/// * `deadline_unix_ms` - The request's deadline (`0` = none).
/// * `session_cancel` - The session's fence; raised, the call answers fenced.
/// * `cancel` - The caller's cancel flag.
/// * `reply` - Where the result goes.
/// * `call` - The adapter call.
fn spawn_db_call<T, F>(
    calls: &DbCallsInFlight,
    admission: Admission,
    deadline_unix_ms: u64,
    session_cancel: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    reply: oneshot::Sender<Result<T>>,
    call: F,
) where
    T: 'static,
    F: std::future::Future<Output = Result<T>> + 'static,
{
    spawn_db_call_ending(
        calls,
        admission,
        deadline_unix_ms,
        session_cancel,
        cancel,
        reply,
        call,
        DbCallEnd::default(),
    );
}

/// What a database call does when its caller has gone.
struct DbCallEnd<T> {
    /// Run the call even when the caller left while it was queued: a
    /// transaction's commit or rollback, which must reach the adapter so
    /// the handle, its connection and the writer free at once rather than
    /// when the adapter's lifetime timer ends.
    must_run: bool,
    /// Given a result, answers what undoes it if no caller ever takes it:
    /// for an opened snapshot or transaction, closing the handle, so it
    /// never stays open for nobody.
    orphan: Option<OrphanUndo<T>>,
    /// Resolves once the caller took the result out of its reply channel;
    /// dropped instead, the [`Self::orphan`] undo runs even though the
    /// reply was sent.
    adopted: Option<oneshot::Receiver<()>>,
}

/// Work that undoes a result nobody took (closing an opened handle).
type Undo = Box<dyn FnOnce()>;

/// Answers the [`Undo`] for a result, or `None` when it needs none.
type OrphanUndo<T> = Box<dyn FnOnce(&T) -> Option<Undo>>;

impl<T> Default for DbCallEnd<T> {
    fn default() -> Self {
        Self {
            must_run: false,
            orphan: None,
            adopted: None,
        }
    }
}

/// [`spawn_db_call`] with what happens when its caller has gone.
///
/// # Arguments
///
/// As for [`spawn_db_call`], plus `end`.
#[allow(clippy::too_many_arguments)]
fn spawn_db_call_ending<T, F>(
    calls: &DbCallsInFlight,
    admission: Admission,
    deadline_unix_ms: u64,
    session_cancel: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    reply: oneshot::Sender<Result<T>>,
    call: F,
    end: DbCallEnd<T>,
) where
    T: 'static,
    F: std::future::Future<Output = Result<T>> + 'static,
{
    let must_run = end.must_run;
    let Some(reply) = gate_queued_call(reply, &session_cancel, &cancel, deadline_unix_ms, must_run)
    else {
        return;
    };
    let running = calls.start();
    bookclerk_config::task::spawn_local(async move {
        let _running = running;
        let _admission = admission;
        // Checked again once the task runs: the caller may have left, or
        // the deadline passed, since it was spawned. `call` has not been
        // polled yet, so the guest has seen nothing.
        let Some(reply) =
            gate_queued_call(reply, &session_cancel, &cancel, deadline_unix_ms, must_run)
        else {
            return;
        };
        let out = tokio::select! {
            biased;
            () = wait_flag(session_cancel) => Err(crate::authority::fenced_error()),
            () = wait_flag(cancel) => Err(crate::vat_admission::cancelled()),
            out = call => out,
        };
        // The task runs in the call's span (spawned while it was entered).
        record_outcome(&tracing::Span::current(), &out);
        let undo = match (end.orphan, &out) {
            (Some(orphan), Ok(value)) => orphan(value),
            _ => None,
        };
        let sent = reply.send(out).is_ok();
        let Some(undo) = undo else {
            return;
        };
        if !sent {
            undo();
            return;
        }
        if let Some(adopted) = end.adopted {
            // The reply is in the channel, but the caller can still leave
            // before reading it: undo unless it says it took the result.
            if adopted.await.is_err() {
                undo();
            }
        }
    });
}

/// Lets a queued call through to the guest, or answers it without the guest
/// seeing it.
///
/// A call whose caller has gone is dropped without an answer; one whose
/// session was fenced, that was cancelled, or whose deadline passed is
/// answered with that error.
///
/// # Arguments
///
/// * `reply` - Where the call's result goes.
/// * `session_cancel` - The session's fence.
/// * `cancel` - The caller's cancel flag.
/// * `deadline_unix_ms` - The request's deadline (`0` = none).
/// * `must_run` - Run it even when its caller has gone (a transaction's
///   commit or rollback).
///
/// # Returns
///
/// `reply` when the call should run, else `None` (already answered or
/// abandoned).
fn gate_queued_call<T>(
    reply: oneshot::Sender<Result<T>>,
    session_cancel: &AtomicBool,
    cancel: &AtomicBool,
    deadline_unix_ms: u64,
    must_run: bool,
) -> Option<oneshot::Sender<Result<T>>> {
    if reply.is_closed() && !must_run {
        // The caller gave up while the call was queued.
        return None;
    }
    let refused = if session_cancel.load(Ordering::SeqCst) {
        Some(crate::authority::fenced_error())
    } else if cancel.load(Ordering::SeqCst) {
        Some(crate::vat_admission::cancelled())
    } else if crate::vat_admission::deadline_left(deadline_unix_ms)
        .is_some_and(|left| left.is_zero())
    {
        Some(crate::vat_admission::deadline_exceeded())
    } else {
        None
    };
    match refused {
        Some(err) => {
            let _ = reply.send(Err(err));
            None
        }
        None => Some(reply),
    }
}

/// How many autocommit database calls a vat has running beside its loop.
///
/// Each [`spawn_db_call`] holds a [`DbCallRunning`] until it answers, so a
/// vat told to stop can let accepted calls finish before it closes the
/// transport or signals the guest. Single-threaded: the vat and its calls
/// share one `LocalSet`.
#[derive(Clone, Default)]
struct DbCallsInFlight(std::rc::Rc<std::cell::Cell<usize>>);

impl DbCallsInFlight {
    /// Counts one more running call until the returned guard drops.
    fn start(&self) -> DbCallRunning {
        self.0.set(self.0.get() + 1);
        DbCallRunning(self.clone())
    }

    /// Calls still running.
    fn running(&self) -> usize {
        self.0.get()
    }
}

/// One running call of a [`DbCallsInFlight`]; dropping it ends the call.
struct DbCallRunning(DbCallsInFlight);

impl Drop for DbCallRunning {
    fn drop(&mut self) {
        let cell = &(self.0).0;
        cell.set(cell.get().saturating_sub(1));
    }
}

/// How long a stopping vat waits for its running database calls to answer
/// before it asks the guest to stop anyway.
///
/// The database's share of the stop covers this and [`SIBLING_STOP_GRACE`]
/// after it (see `vat_stop`), so the guest still has time to roll back and
/// checkpoint.
pub(crate) const DB_CALL_DRAIN: Duration = Duration::from_secs(3);

/// Waits until every running database call has answered, `budget` passes,
/// or the session's fence rises.
///
/// # Arguments
///
/// * `calls` - The vat's running calls.
/// * `budget` - The longest wait.
/// * `session_cancel` - The session's fence; raised, the calls are answered
///   fenced and the wait ends.
///
/// # Returns
///
/// The calls still running when the wait ended.
async fn drain_db_calls(
    calls: &DbCallsInFlight,
    budget: Duration,
    session_cancel: &AtomicBool,
) -> usize {
    let deadline = tokio::time::Instant::now() + budget;
    while calls.running() > 0
        && !session_cancel.load(Ordering::SeqCst)
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    calls.running()
}

async fn wait_flag(flag: Arc<AtomicBool>) {
    while !flag.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Validates `describe()` against the installed manifest and covering grant,
/// then negotiates RPC features and scalar limits.
///
/// The typed capability block must not widen `plugin.toml` (see
/// [`crate::validate_described_capabilities`]); a `storage` entrypoint also
/// requires the streams feature.
fn negotiate_describe(
    desc: &PluginDescribe,
    manifest: &PluginManifest,
    grant: &crate::PluginGrant,
) -> Result<(ScalarLimits, Vec<String>)> {
    let expected_id = manifest.id.as_str();
    if desc.api_version != PRODUCT_API_VERSION {
        return Err(PluginError::message(format!(
            "plugin `{}` describe apiVersion {} is not {PRODUCT_API_VERSION}",
            expected_id, desc.api_version
        )));
    }
    if desc.id != expected_id {
        return Err(PluginError::message(format!(
            "plugin id mismatch: described `{}`, expected `{expected_id}`",
            desc.id
        )));
    }
    crate::validate_described_capabilities(
        manifest,
        grant,
        &desc.capabilities,
        desc.portal_auth_mode,
    )?;
    crate::validate_described_config_options(manifest, &desc.config_options)?;
    crate::validate_described_media(manifest, desc)?;
    let features =
        negotiate_rpc_features(&host_offered_features(), &desc.rpc_features).map_err(map_abi)?;
    if desc.has_entrypoint(crate::Entrypoint::Storage)
        && !features.iter().any(|f| f == FEATURE_STREAMS)
    {
        return Err(PluginError::message(format!(
            "plugin `{expected_id}` entrypoint `storage` requires `{FEATURE_STREAMS}`"
        )));
    }
    let guest_limits = ScalarLimits::from(desc.scalar_limits)
        .validate()
        .map_err(map_abi)?;
    let limits = ScalarLimits::default()
        .intersect(guest_limits)
        .validate()
        .map_err(map_abi)?;
    Ok((limits, features))
}

/// `method` on the span of a [`WebhookAsk`]'s call.
const WEBHOOK_ANSWER_LABEL: &str = "webhook_answer";

/// One webhook request the guest answers itself.
struct WebhookAsk {
    /// The verified request.
    request: bookclerk_plugin_abi::WebhookRequest,
    /// Reply channel; closed once the sender stopped waiting.
    reply: oneshot::Sender<Result<bookclerk_plugin_abi::WebhookResponse>>,
}

/// What a catalog lookup asks a storefront, which decides the lanes it
/// shares ([`PluginSession::storefront_lookup`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupKind {
    /// Prices, of a page of titles or of one. A batch may take the guest
    /// several seconds and four store requests at a time.
    Prices,
    /// A search or one title's detail, usually a single store request.
    Titles,
}

/// Price lookups one storefront session runs at once: a page asks for the
/// prices of several shelves together.
const PRICE_LOOKUP_LANES: usize = 3;

/// Searches and title details one storefront session runs at once. With
/// [`PRICE_LOOKUP_LANES`] full of four-request batches, a store sees at most
/// sixteen requests from a node.
const TITLE_LOOKUP_LANES: usize = 4;

/// Batches of pictures one session downloads at once. The host holds a
/// batch's bodies in memory until the batch ends, so more lanes would cost
/// memory on a small server; audio is handed on as it arrives, or read a
/// bounded range at a time, and takes no lane.
const PICTURE_DOWNLOAD_LANES: usize = 4;

/// The lanes of a session's catalog lookups. Each kind has its own, so a
/// title's detail never waits behind a batch of prices. A lane is free again
/// once the guest's call has ended.
#[derive(Debug)]
struct LookupLanes {
    /// Lanes of [`LookupKind::Prices`].
    prices: Arc<tokio::sync::Semaphore>,
    /// Lanes of [`LookupKind::Titles`].
    titles: Arc<tokio::sync::Semaphore>,
}

impl Default for LookupLanes {
    fn default() -> Self {
        Self {
            prices: Arc::new(tokio::sync::Semaphore::new(PRICE_LOOKUP_LANES)),
            titles: Arc::new(tokio::sync::Semaphore::new(TITLE_LOOKUP_LANES)),
        }
    }
}

impl LookupLanes {
    /// The lanes lookups of `kind` share.
    fn of(&self, kind: LookupKind) -> &Arc<tokio::sync::Semaphore> {
        match kind {
            LookupKind::Prices => &self.prices,
            LookupKind::Titles => &self.titles,
        }
    }
}

/// `method` on the span of a storefront call run beside the loop.
const STOREFRONT_BESIDE_LABEL: &str = "storefront_beside_queue";

/// `method` on the span of a `mediaDownload` call, whether or not the guest
/// had to be opened for it.
const MEDIA_DOWNLOAD_LABEL: &str = "media_download";

/// One call the vat runs beside its loop on the entrypoints already open.
enum BesideWork {
    /// A webhook request the guest answers itself.
    Webhook(WebhookAsk),
    /// One typed `storefront` method; replies through the sender it captured.
    Storefront(ContentSourceCall),
    /// One typed `mediaDownload` method; replies through the sender it
    /// captured.
    MediaDownload(CoversCall),
}

impl BesideWork {
    /// `method` on the call's span.
    fn label(&self) -> &'static str {
        match self {
            Self::Webhook(_) => WEBHOOK_ANSWER_LABEL,
            Self::Storefront(_) => STOREFRONT_BESIDE_LABEL,
            Self::MediaDownload(_) => MEDIA_DOWNLOAD_LABEL,
        }
    }

    /// The same call as loop work, which opens the guest first.
    fn into_loop_work(self) -> Work {
        match self {
            Self::Webhook(ask) => Work::WebhookAnswer { ask },
            Self::Storefront(call) => Work::StorefrontDetached { call },
            Self::MediaDownload(call) => Work::MediaDownload { call },
        }
    }
}

/// The entrypoints of the current primary open that are called beside the
/// loop, shared between the vat's loop (which opens) and its dispatcher.
#[derive(Clone, Default)]
struct BesideStubs(std::rc::Rc<std::cell::RefCell<Option<OpenedStubs>>>);

/// What [`BesideStubs`] holds of one primary open.
#[derive(Clone)]
struct OpenedStubs {
    /// The guest's webhook handler; `None` when it exports none.
    webhook_handler: Option<bookclerk_plugin_abi::WebhookHandlerClient>,
    /// The guest's storefront; `None` when it exports none.
    storefront: Option<bookclerk_plugin_abi::ContentSourceClient>,
    /// The guest's media downloader; `None` when it exports none.
    media_download: Option<bookclerk_plugin_abi::MediaDownloaderClient>,
    /// Host variables the open carried.
    host_env: bookclerk_plugin_abi::HostValues,
    /// Host files the open carried.
    host_files: bookclerk_plugin_abi::HostValues,
}

impl BesideStubs {
    /// Remembers the entrypoints of a new primary open.
    fn opened(&self, values: &BindingValues, entrypoints: &OpenedEntrypoints) {
        *self.0.borrow_mut() = Some(OpenedStubs {
            webhook_handler: entrypoints.webhook_handler.clone(),
            storefront: entrypoints.storefront.clone(),
            media_download: entrypoints.media_download.clone(),
            host_env: values.host_env.clone(),
            host_files: values.host_files.clone(),
        });
    }

    /// The open entrypoints; `None` when the guest must be opened first,
    /// because nothing is open yet or an approved host value changed since.
    fn current(&self, host: Option<&crate::HostGrants>) -> Option<OpenedStubs> {
        let opened = self.0.borrow();
        let opened = opened.as_ref()?;
        let (host_env, host_files) = host.map(crate::HostGrants::read).unwrap_or_default();
        (opened.host_env == host_env && opened.host_files == host_files).then(|| opened.clone())
    }
}

/// A guest's webhook handler, ready to answer one request.
type WebhookResponder = Box<dyn bookclerk_plugin_abi::WebhookHandler>;

/// The opened webhook handler, or the missing-entrypoint error.
fn webhook_responder(
    handler: Option<&bookclerk_plugin_abi::WebhookHandlerClient>,
) -> Result<WebhookResponder> {
    handler
        .map(|handler| Box::new(handler.clone()) as WebhookResponder)
        .ok_or_else(|| missing_entrypoint("webhookHandler"))
}

/// Answers one webhook request on a task of its own beside the vat's loop.
///
/// The guest call ends with the sender's wait: once `ask.reply` is closed
/// the call is dropped, which cancels it, so a handler that never returns
/// holds nothing.
///
/// # Arguments
///
/// * `handler` - The guest's handler, or why there is none.
/// * `ask` - The request and its reply channel.
/// * `held` - Freed when the call ends (its admission and call scope).
/// * `session_cancel` - The session's fence.
/// * `span` - The call's `plugin.call` span.
fn spawn_webhook_answer(
    handler: Result<WebhookResponder>,
    ask: WebhookAsk,
    held: impl Sized + 'static,
    session_cancel: Arc<AtomicBool>,
    span: tracing::Span,
) {
    let WebhookAsk { request, mut reply } = ask;
    let call = async move {
        let _held = held;
        let out = tokio::select! {
            biased;
            () = reply.closed() => {
                tracing::Span::current().record("outcome", "canceled");
                return;
            }
            () = wait_flag(session_cancel) => Err(crate::authority::fenced_error()),
            out = async { handler?.respond(request).await.map_err(map_abi) } => out,
        };
        record_outcome(&tracing::Span::current(), &out);
        let _ = reply.send(out);
    };
    bookclerk_config::task::spawn_local(tracing::Instrument::instrument(call, span));
}

/// Runs one cron fire to its end, or until its own or the session's fence
/// is lost. Dropping the guest's call tells it to stop.
///
/// # Arguments
///
/// * `handler` - The guest's handler.
/// * `controller` - The fire.
/// * `cancel` - The fire's own fence.
/// * `session_cancel` - The session's fence.
///
/// # Errors
///
/// Returns the handler's error, or a cancelled or fenced error.
async fn run_scheduled_fire(
    handler: &impl bookclerk_plugin_abi::ScheduledHandler,
    controller: bookclerk_plugin_abi::ScheduledController,
    cancel: Arc<AtomicBool>,
    session_cancel: Arc<AtomicBool>,
) -> Result<()> {
    tokio::select! {
        biased;
        () = wait_flag(session_cancel) => Err(crate::authority::fenced_error()),
        () = wait_flag(Arc::clone(&cancel)) => {
            Err(PluginError::from_abi(Some("cancelled"), "fence lost"))
        }
        out = handler.scheduled(controller, Box::new(FlagCancel(Arc::clone(&cancel)))) => {
            out.map_err(map_abi)
        }
    }
}

/// Primary entrypoints opened for the session plus the values they were
/// opened with (re-open when values change).
struct PrimaryOpen {
    values: BindingValues,
    entrypoints: OpenedEntrypoints,
}

/// Vat-thread state for the session's primary `open` plus the host services
/// every `open` (primary or per-job) hands the guest as bindings.
struct PrimaryState {
    /// Current primary open, if any.
    open: Option<PrimaryOpen>,
    /// Where the open's entrypoints are shared with the dispatcher.
    beside: BesideStubs,
    /// `EVENTS` outbox hook; `None` when no producer is declared and granted.
    events: Option<EventOutbox>,
    /// `[[queues.producers]]` outbox hook; `None` when no row is granted.
    queues: Option<QueueOutbox>,
    /// `[[kv_namespaces]]` hook; `None` when no row is granted.
    kv: Option<KvNamespaces>,
    /// `[[buckets]]` hook; `None` when no binding is granted and mapped.
    buckets: Option<crate::HostBuckets>,
    /// `[[metrics.datasets]]` hook; `None` when no dataset is granted.
    datasets: Option<crate::metrics_dataset::HostDatasets>,
    /// `[[databases]]` the plugin was approved for.
    databases: SessionDatabases,
    /// The session's fence, which its databases stop at too.
    session_cancel: Arc<AtomicBool>,
    /// `SOCKETS` broker; `None` unless `[sockets]` is declared and granted.
    sockets: Option<crate::SocketBroker>,
    /// `NOTIFY` hook; `None` when no type is declared.
    notify: Option<NotifyOutbox>,
    /// `ACTIVITY` / `PATRONS` hook; `None` without a library.
    activity: Option<crate::activity_binding::HostActivity>,
    /// `LIBRARY` / `DISCOVER` hook; `None` without a library.
    library: Option<crate::library_binding::HostLibrary>,
    /// `ORIGIN`; `None` unless this is the active relay ingress.
    origin: Option<Arc<dyn bookclerk_plugin_abi::Origin + Send + Sync>>,
    /// `WEBHOOKS` store; `None` unless `[[webhooks]]` is declared and granted.
    webhooks: Option<crate::webhook_binding::HostWebhooks>,
    /// `NETWORK`: the grant in effect, carried by every `open`.
    network: bookclerk_plugin_abi::NetworkGrant,
    /// `AI` runner; `None` unless `[ai].calls` is declared and granted.
    ai: Option<Arc<crate::ai_binding::GrantedAi>>,
    /// `HOST_ENV` / `HOST_FILES` source, re-read on every open; `None`
    /// unless something is declared and approved.
    host: Option<crate::HostGrants>,
    /// Consent scopes in effect, carried by every `open`.
    scopes: Vec<String>,
}

/// Host-served bindings every `open` of one session receives: the `EVENTS`
/// publisher, `[[queues.producers]]`, and `[[kv_namespaces]]` hooks.
struct BindingHooks {
    /// `EVENTS` outbox hook.
    events: Option<EventOutbox>,
    /// `[[queues.producers]]` outbox hook.
    queues: Option<QueueOutbox>,
    /// `[[kv_namespaces]]` hook.
    kv: Option<KvNamespaces>,
    /// `[[buckets]]` hook.
    buckets: Option<crate::HostBuckets>,
    /// `[[metrics.datasets]]` hook.
    datasets: Option<crate::metrics_dataset::HostDatasets>,
    /// `[[databases]]`, filled once the guest runs.
    databases: SessionDatabases,
    /// `SOCKETS` broker.
    sockets: Option<crate::SocketBroker>,
    /// `NOTIFY` hook; `None` when no type is declared.
    notify: Option<NotifyOutbox>,
    /// `ACTIVITY` / `PATRONS` hook.
    activity: Option<crate::activity_binding::HostActivity>,
    /// `LIBRARY` / `DISCOVER` hook.
    library: Option<crate::library_binding::HostLibrary>,
    /// `ORIGIN`, already filtered by [`granted_origin`].
    origin: Option<Arc<dyn bookclerk_plugin_abi::Origin + Send + Sync>>,
    /// `WEBHOOKS` store.
    webhooks: Option<crate::webhook_binding::HostWebhooks>,
    /// `NETWORK` grant computed at spawn.
    network: bookclerk_plugin_abi::NetworkGrant,
    /// `AI` runner.
    ai: Option<Arc<crate::ai_binding::GrantedAi>>,
    /// `HOST_ENV` / `HOST_FILES` source.
    host: Option<crate::HostGrants>,
    /// Approved consent scopes, in name order.
    scopes: Vec<String>,
}

impl PrimaryState {
    /// Fresh state before the first `open`; `session_cancel` is the session's
    /// fence.
    fn new(hooks: BindingHooks, session_cancel: Arc<AtomicBool>) -> Self {
        Self {
            open: None,
            beside: BesideStubs::default(),
            events: hooks.events,
            queues: hooks.queues,
            kv: hooks.kv,
            buckets: hooks.buckets,
            datasets: hooks.datasets,
            databases: hooks.databases,
            session_cancel,
            sockets: hooks.sockets,
            notify: hooks.notify,
            activity: hooks.activity,
            library: hooks.library,
            origin: hooks.origin,
            webhooks: hooks.webhooks,
            network: hooks.network,
            ai: hooks.ai,
            host: hooks.host,
            scopes: hooks.scopes,
        }
    }

    /// Fills `values` with what every open carries whatever the caller built
    /// it from: the session's network grant and consent scopes, and freshly
    /// read host values.
    fn stamp(&self, values: &mut BindingValues) {
        values.network = self.network.clone();
        values.scopes = self.scopes.clone();
        let (host_env, host_files) = self
            .host
            .as_ref()
            .map(crate::HostGrants::read)
            .unwrap_or_default();
        values.host_env = host_env;
        values.host_files = host_files;
    }

    /// The `AI` binding, when model tasks are granted.
    fn ai_binding(&self) -> Option<Arc<dyn bookclerk_plugin_abi::AiRunner>> {
        self.ai
            .clone()
            .map(|ai| ai as Arc<dyn bookclerk_plugin_abi::AiRunner>)
    }

    /// The `SOCKETS` binding, when the broker is granted.
    fn sockets_binding(&self) -> Option<Arc<dyn bookclerk_plugin_abi::Sockets>> {
        self.sockets.clone().map(|broker| {
            Arc::new(crate::BrokerSockets::new(broker)) as Arc<dyn bookclerk_plugin_abi::Sockets>
        })
    }

    /// The `WEBHOOKS` binding, when granted.
    fn webhooks_binding(&self) -> Option<Arc<dyn bookclerk_plugin_abi::Webhooks>> {
        self.webhooks
            .clone()
            .map(|hooks| Arc::new(hooks) as Arc<dyn bookclerk_plugin_abi::Webhooks>)
    }

    /// KV namespace bindings, when any are granted.
    fn kv_bindings(&self) -> Vec<(String, String, Arc<dyn bookclerk_plugin_abi::KvNamespace>)> {
        self.kv
            .as_ref()
            .map(KvNamespaces::namespaces)
            .unwrap_or_default()
    }

    /// Bucket bindings, when any are granted and mapped.
    fn bucket_bindings(&self) -> Vec<(String, Arc<dyn bookclerk_plugin_abi::Destination>)> {
        self.buckets
            .as_ref()
            .map(crate::HostBuckets::bindings)
            .unwrap_or_default()
    }

    /// `[[metrics.datasets]]` bindings, when any are granted.
    fn dataset_bindings(&self) -> Vec<(String, Arc<dyn bookclerk_plugin_abi::MetricsDataset>)> {
        self.datasets
            .as_ref()
            .map(crate::metrics_dataset::HostDatasets::bindings)
            .unwrap_or_default()
    }

    /// `[[databases]]` bindings for the session's own open: they stop at the
    /// session's fence and carry no deadline of their own, since one open
    /// serves many calls.
    fn database_bindings(&self) -> Vec<(String, Arc<dyn bookclerk_plugin_sdk::GuestDatabase>)> {
        self.databases.bindings(&self.session_cancel, 0)
    }

    /// Queue producer bindings for `invocation`, when any are granted.
    fn queues_for(
        &self,
        invocation: &Invocation,
    ) -> Vec<(String, String, Arc<dyn bookclerk_plugin_abi::QueueProducer>)> {
        self.queues
            .as_ref()
            .map(|outbox| outbox.producers(invocation))
            .unwrap_or_default()
    }

    /// Binding values of the current primary open (empty before `open`).
    fn values(&self) -> BindingValues {
        let mut values = self
            .open
            .as_ref()
            .map(|p| p.values.clone())
            .unwrap_or_default();
        self.stamp(&mut values);
        values
    }

    /// `NOTIFY` raiser for `invocation`, when the manifest declares types.
    fn notify_for(
        &self,
        invocation: &Invocation,
    ) -> Option<Arc<dyn bookclerk_plugin_abi::NotificationRaiser>> {
        self.notify.as_ref().map(|outbox| {
            Arc::new(outbox.raiser(invocation)) as Arc<dyn bookclerk_plugin_abi::NotificationRaiser>
        })
    }

    /// `EVENTS` publisher for `invocation`, when the outbox is granted.
    fn events_for(&self, invocation: &Invocation) -> Option<Arc<dyn EventPublisher>> {
        self.events
            .as_ref()
            .map(|outbox| Arc::new(outbox.publisher(invocation)) as Arc<dyn EventPublisher>)
    }
}

/// The `ORIGIN` binding a session may hand out.
///
/// # Returns
///
/// `origin` when the manifest exports `ingress` and declares
/// `[ingress] kind = "relay"`; `None` otherwise, so a direct ingress plugin
/// or any other plugin never reaches the library this way, whatever the
/// caller passed.
fn granted_origin(
    origin: Option<Arc<dyn crate::LibraryOrigin>>,
    manifest: &crate::PluginManifest,
) -> Option<Arc<dyn crate::LibraryOrigin>> {
    let relay = manifest.has_entrypoint(bookclerk_plugin_manifest::Entrypoint::Ingress)
        && manifest
            .ingress
            .as_ref()
            .is_some_and(|ingress| ingress.kind == bookclerk_plugin_manifest::IngressKind::Relay);
    origin.filter(|_| relay)
}

/// Host-issued invocation identity for one `PluginWorker.open`.
fn new_invocation(account_id: &str, id: impl Into<String>, deadline_unix_ms: u64) -> Invocation {
    Invocation {
        id: id.into(),
        account_id: account_id.to_string(),
        deadline_unix_ms,
        ..Invocation::default()
    }
}

/// Opens (or reuses) the primary entrypoints for `values`.
async fn primary_entrypoints<'a>(
    client: &PluginClient,
    account_id: &str,
    primary: &'a mut PrimaryState,
    values: Option<BindingValues>,
) -> Result<&'a OpenedEntrypoints> {
    // Every open carries the session's network grant and the current host
    // values, whatever the caller built its values from. A changed host
    // value (rotated keys in a granted file) fails the reuse check below and
    // reopens the guest with it.
    // With no values from the caller, the current open's values are
    // re-stamped, so host values are checked on that path too.
    let values = values
        .or_else(|| primary.open.as_ref().map(|open| open.values.clone()))
        .map(|mut values| {
            primary.stamp(&mut values);
            values
        });
    let reuse = match (&primary.open, &values) {
        (Some(open), Some(values)) => open.values == *values,
        (Some(_), None) | (None, _) => false,
    };
    if !reuse {
        let want = values.unwrap_or_else(|| {
            let mut values = BindingValues::default();
            primary.stamp(&mut values);
            values
        });
        let invocation = Invocation {
            purpose: want.purpose,
            ..new_invocation(account_id, uuid::Uuid::new_v4().to_string(), 0)
        };
        let entrypoints = client
            .open(
                &invocation,
                HostBindings {
                    events: primary.events_for(&invocation),
                    queues: primary.queues_for(&invocation),
                    kv: primary.kv_bindings(),
                    buckets: primary.bucket_bindings(),
                    metrics_datasets: primary.dataset_bindings(),
                    databases: primary.database_bindings(),
                    sockets: primary.sockets_binding(),
                    ai: primary.ai_binding(),
                    notify: primary.notify_for(&invocation),
                    activity: primary.activity.as_ref().and_then(|a| a.activity()),
                    patrons: primary.activity.as_ref().and_then(|a| a.patrons()),
                    library: primary.library.as_ref().and_then(|l| l.library()),
                    discover: primary.library.as_ref().and_then(|l| l.discover()),
                    origin: primary
                        .origin
                        .clone()
                        .map(|origin| origin as Arc<dyn bookclerk_plugin_abi::Origin>),
                    webhooks: primary.webhooks_binding(),
                    ..HostBindings::from_values(want.clone())
                },
            )
            .await
            .map_err(map_abi)?;
        primary.beside.opened(&want, &entrypoints);
        primary.open = Some(PrimaryOpen {
            values: want,
            entrypoints,
        });
    }
    Ok(&primary.open.as_ref().expect("primary is open").entrypoints)
}

/// Fails closed when the guest did not export `name`.
/// Opens the primary entrypoints and runs one typed call against the named
/// entrypoint `S` that `pick` selects.
///
/// The call receives the open error, or the missing-entrypoint error when the
/// guest did not export `name`, instead of a stub.
///
/// # Arguments
///
/// * `name` - the entrypoint's wire name, for the missing-entrypoint error.
/// * `pick` - selects the entrypoint's stub from the opened set.
/// * `call` - the erased call from [`PluginSession::entrypoint_call`].
///
/// # Errors
///
/// Never fails: errors reach `call`. The `Result` fits [`with_session`].
async fn run_entrypoint_call<S: ?Sized>(
    span: &tracing::Span,
    client: &PluginClient,
    account_id: &str,
    primary: &mut PrimaryState,
    name: &str,
    pick: impl FnOnce(&OpenedEntrypoints) -> Option<Box<S>>,
    call: EntrypointCall<S>,
) -> Result<()> {
    let stub = primary_entrypoints(client, account_id, primary, None)
        .await
        .and_then(|eps| pick(eps).ok_or_else(|| missing_entrypoint(name)))
        .map_err(host_err_to_abi);
    tracing::Instrument::instrument(call(stub), span.clone()).await;
    Ok(())
}

/// Erases one typed entrypoint call for the vat's queue.
///
/// The session runs its calls one after another, so a call can wait behind
/// others for longer than its caller does (a model call's router deadline,
/// a dropped request). When its turn comes and the caller has stopped
/// waiting (`reply` is closed), the call is skipped: the guest never runs a
/// method whose result nobody would read.
///
/// # Arguments
///
/// * `call` - the typed method call against the opened entrypoint.
/// * `reply` - the caller's reply channel.
///
/// # Returns
///
/// The erased call [`run_entrypoint_call`] runs with the entrypoint stub.
fn erase_entrypoint_call<S, T, F, Fut>(
    call: F,
    reply: oneshot::Sender<Result<T>>,
) -> EntrypointCall<S>
where
    S: ?Sized + 'static,
    T: Send + 'static,
    F: FnOnce(Box<S>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
        + 'static,
{
    Box::new(move |stub| {
        Box::pin(async move {
            if reply.is_closed() {
                tracing::debug!("skipping an entrypoint call whose caller stopped waiting");
                return;
            }
            let out = match stub {
                Ok(stub) => call(stub).await.map_err(map_abi),
                Err(err) => Err(map_abi(err)),
            };
            record_outcome(&tracing::Span::current(), &out);
            let _ = reply.send(out);
        })
    })
}

/// Records how a guest call ended on its `plugin.call` span, so its
/// invocation log and built-in metrics tell a failed call from one that
/// finished.
///
/// A deadline error records `exceededDeadline`, a cancelled call
/// `canceled`, any other error `exception`, and a result `ok`.
///
/// # Arguments
///
/// * `span` - The call's span, which declares an empty `outcome` field.
/// * `out` - The call's result.
fn record_outcome<T>(span: &tracing::Span, out: &Result<T>) {
    span.record("outcome", outcome_of(out));
}

/// The outcome name [`record_outcome`] records for a call's result.
///
/// # Arguments
///
/// * `out` - The call's result.
///
/// # Returns
///
/// `ok`, `exceededDeadline`, `canceled` or `exception`.
fn outcome_of<T>(out: &Result<T>) -> &'static str {
    match out {
        Ok(_) => "ok",
        Err(PluginError::Abi { code, .. }) => match code.as_str() {
            "deadline_exceeded" => "exceededDeadline",
            "cancelled" => "canceled",
            _ => "exception",
        },
        Err(_) => "exception",
    }
}

fn missing_entrypoint(name: &str) -> PluginError {
    PluginError::message(format!("plugin exported no `{name}` entrypoint"))
}

/// Windows profiles and the host ACL journal for one vat.
///
/// Field order is the release order: both AppContainer profiles, then the
/// journal. `DeleteAppContainerProfile` does not remove package-SID ACEs.
#[cfg(windows)]
struct WindowsPackageCleanup {
    // Underscore names: nothing reads these. Drop still runs, profiles then journal.
    _gateway: Option<bookclerk_sandbox::spawn::AppContainerSession>,
    _guest: Option<bookclerk_sandbox::spawn::AppContainerSession>,
    _journal: crate::spawn_stdio::AclJournal,
}

/// Isolation state released after the siblings have exited.
///
/// Drop deletes AppContainer profiles, then revokes the package-SID journal.
/// The session directory is removed only when that revoke returns `Ok`.
/// `acl-journals/<session>.json` is written before ACEs are granted, outside
/// the session directory the gateway can write. A failed revoke keeps the
/// directory and tries to refresh that file with the unrevoked suffix. If the
/// refresh cannot be written, the earlier file remains and the next session
/// plan retries it. Directory removal is the success signal the one-read SID
/// check waits on; it is not crossed on the error path.
struct VatHostCleanup {
    #[cfg(windows)]
    packages: Option<WindowsPackageCleanup>,
    #[cfg(target_os = "linux")]
    cgroup: Option<crate::jail::SessionCgroup>,
    session_dir: Option<RemoveOnDrop>,
}

impl Drop for VatHostCleanup {
    fn drop(&mut self) {
        #[cfg(windows)]
        let revoke_ok = release_windows_packages(self.packages.take(), self.session_dir.as_ref());
        #[cfg(not(windows))]
        let revoke_ok = true;
        #[cfg(target_os = "linux")]
        drop(self.cgroup.take());
        release_session_dir(revoke_ok, self.session_dir.take());
    }
}

/// Remove the session directory only when journal revoke succeeded.
fn release_session_dir(revoke_ok: bool, dir: Option<RemoveOnDrop>) {
    match dir {
        Some(dir) if revoke_ok => drop(dir),
        Some(dir) => dir.disarm(),
        None => {}
    }
}

/// Deletes profiles, then revokes the journal. `false` means the session
/// directory must stay: revoke failed and the unrevoked entries were kept.
#[cfg(windows)]
fn release_windows_packages(
    packages: Option<WindowsPackageCleanup>,
    session_dir: Option<&RemoveOnDrop>,
) -> bool {
    let Some(mut packages) = packages else {
        return true;
    };
    drop(packages._gateway.take());
    drop(packages._guest.take());
    let Some(dir) = session_dir else {
        // No session directory to withhold. Journal `Drop` revokes what remains.
        return true;
    };
    let mut entries = packages._journal.take_entries();
    let revoked = crate::spawn_stdio::revoke_journal_for_session(&mut entries, dir.path());
    if !entries.is_empty() {
        packages._journal.restore_entries(entries);
    }
    revoked.is_ok()
}

/// Removes a host-owned session directory when the vat thread exits.
struct RemoveOnDrop {
    path: std::path::PathBuf,
    /// Set false when journal revoke failed and the directory is the retry record.
    remove: bool,
}

impl RemoveOnDrop {
    fn arm(path: std::path::PathBuf) -> Self {
        Self { path, remove: true }
    }

    #[cfg(windows)]
    fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Keep the directory. Drop then does not delete it.
    fn disarm(mut self) {
        self.remove = false;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if !self.remove {
            return;
        }
        // `workerd` keeps this directory as its cwd until it exits. The Linux
        // session cgroup is destroyed first so members, including a descendant
        // that left the process group, are dead before this removal. The first
        // `remove_dir_all` can still lose that race (`EBUSY`); retry until it
        // is gone.
        for attempt in 0..40 {
            match std::fs::remove_dir_all(&self.path) {
                Ok(()) => return,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) if attempt == 39 => return,
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

/// Dedicated `open` for a database adapter: returns the `databaseAdapter`
/// entrypoint or fails closed.
async fn open_database_adapter(
    client: &PluginClient,
    account_id: &str,
    values: BindingValues,
) -> Result<bookclerk_plugin_sdk::DatabaseClient> {
    let opened = client
        .open(
            &new_invocation(account_id, uuid::Uuid::new_v4().to_string(), 0),
            HostBindings::from_values(values),
        )
        .await
        .map_err(map_abi)?;
    opened
        .database_adapter
        .ok_or_else(|| missing_entrypoint("databaseAdapter"))
}

/// True when the gateway or native guest has already exited.
///
/// On Unix this uses `waitid(WNOWAIT)` so the zombie keeps the start time
/// recorded at spawn. [`reap_siblings`] signals the process group only while
/// that start time matches, then reaps. A `setsid` descendant is outside the
/// group and is not owned here unless a delegated cgroup contains it.
fn sibling_exited(
    gateway: &mut tokio::process::Child,
    guest: Option<&mut tokio::process::Child>,
) -> bool {
    #[cfg(unix)]
    {
        fn gone(child: &tokio::process::Child) -> bool {
            match child.id() {
                Some(pid) => crate::spawn_stdio::exited_without_reaping(pid),
                None => true,
            }
        }
        gone(gateway) || guest.as_deref().is_some_and(gone)
    }
    #[cfg(not(unix))]
    {
        gateway.try_wait().ok().flatten().is_some()
            || guest.is_some_and(|child| child.try_wait().ok().flatten().is_some())
    }
}

/// Kills both siblings and waits until they exit.
///
/// On Unix the spawn put each child in its own process group. The signal uses
/// the pid and start time recorded at spawn. The leader is still a zombie at
/// this point (`waitid` `WNOWAIT`), so the start time is readable. A recycled
/// pid is not signalled. `wait` reaps only after the group signal. A
/// descendant that called `setsid` is outside the group; without a delegated
/// cgroup this does not own it.
async fn reap_siblings(
    gateway: &mut tokio::process::Child,
    guest: &mut Option<tokio::process::Child>,
    identities: &crate::spawn_stdio::SiblingIdentities,
) {
    ask_siblings_to_stop(gateway, guest.as_ref(), identities).await;
    identities.kill_matching();
    let _ = gateway.start_kill();
    if let Some(child) = guest.as_mut() {
        let _ = child.start_kill();
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), gateway.wait()).await;
    if let Some(child) = guest.as_mut() {
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    }
}

/// How long a stopping guest gets after its stop request (SIGTERM, or the
/// transport closing on Windows) before it is killed.
///
/// Enough for the SQLite guest to roll back and checkpoint its WAL on a
/// loaded machine; a guest that is already gone ends the wait at once.
pub(crate) const SIBLING_STOP_GRACE: Duration = Duration::from_secs(6);

/// Asks both siblings to stop and waits (up to [`SIBLING_STOP_GRACE`]) for
/// them to exit, without reaping them.
///
/// On Unix each recorded process group gets SIGTERM, so a guest can finish
/// cleanly (the SQLite guest checkpoints its WAL, issue #1655). The leaders
/// stay unreaped zombies so the SIGKILL that follows in [`reap_siblings`]
/// still matches their start times and sweeps anything left in the groups.
/// Windows has no SIGTERM; the vat closes the transport instead before it
/// gets here (see `wait_for_siblings_to_exit`).
#[cfg_attr(not(unix), allow(clippy::unused_async))]
async fn ask_siblings_to_stop(
    gateway: &tokio::process::Child,
    guest: Option<&tokio::process::Child>,
    identities: &crate::spawn_stdio::SiblingIdentities,
) {
    #[cfg(unix)]
    {
        fn running(child: &tokio::process::Child) -> bool {
            child
                .id()
                .is_some_and(|pid| !crate::spawn_stdio::exited_without_reaping(pid))
        }
        if !running(gateway) && !guest.is_some_and(running) {
            return;
        }
        let deadline = tokio::time::Instant::now() + SIBLING_STOP_GRACE;
        // The native guest stops first, while the gateway still forwards
        // its calls: a guest that writes on stop (the observability store
        // pages its memory out to its bucket) needs that path. Then the
        // gateway, within the same grace.
        identities.terminate_guest();
        while guest.is_some_and(running) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        identities.terminate_gateway();
        while (running(gateway) || guest.is_some_and(running))
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (gateway, guest, identities);
    }
}

/// Waits up to `grace` for the gateway and the native guest both to exit.
///
/// Reaps them, so it is only for Windows, where nothing matches a process
/// by its unreaped leader afterwards.
#[cfg(windows)]
async fn wait_for_siblings_to_exit(
    gateway: &mut tokio::process::Child,
    guest: &mut Option<tokio::process::Child>,
    grace: Duration,
) {
    fn gone(child: &mut tokio::process::Child) -> bool {
        !matches!(child.try_wait(), Ok(None))
    }
    let deadline = tokio::time::Instant::now() + grace;
    while !(gone(gateway) && guest.as_mut().is_none_or(gone))
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Resolves when the gateway or native guest exits.
async fn sibling_exit(
    gateway: &mut tokio::process::Child,
    guest: &mut Option<tokio::process::Child>,
) {
    loop {
        if sibling_exited(gateway, guest.as_mut()) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// Races guest work against session revocation and sibling exit.
///
/// Per-call cancellation is a separate flag. This helper always watches the
/// session fence, so a caller is answered even when the guest never replies.
async fn with_session<T>(
    session_cancel: &Arc<AtomicBool>,
    gateway: &mut tokio::process::Child,
    guest: &mut Option<tokio::process::Child>,
    fut: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        () = wait_flag(Arc::clone(session_cancel)) => Err(crate::authority::fenced_error()),
        () = sibling_exit(gateway, guest) => {
            Err(PluginError::unavailable("plugin process exited"))
        }
        result = fut => result,
    }
}

/// Short OS thread name (Linux `TASK_COMM_LEN` is 16 bytes including NUL).
fn vat_thread_name(plugin_key: &str) -> String {
    let alias = plugin_key.rsplit('#').next().unwrap_or("plugin");
    let mut name = format!("bc-{alias}");
    name.truncate(15);
    name
}

/// Owns the spawned siblings until the vat thread takes them.
///
/// Drop kills the children, aborts the proxy, rolls back the ACL journal, and
/// removes the session directory when `connect_spawned` never starts the vat.
struct SpawnHold {
    spawned: Option<crate::spawn_stdio::SpawnedStdio>,
}

impl Drop for SpawnHold {
    fn drop(&mut self) {
        if let Some(spawned) = self.spawned.take() {
            abandon_spawned(spawned);
        }
    }
}

/// Same cleanup as [`SpawnHold`], moved into the vat thread.
///
/// The thread takes the child on entry. If the thread fails to start, this
/// drop is what tears the siblings down.
struct SpawnGuard {
    spawned: Option<crate::spawn_stdio::SpawnedStdio>,
}

impl Drop for SpawnGuard {
    fn drop(&mut self) {
        if let Some(spawned) = self.spawned.take() {
            abandon_spawned(spawned);
        }
    }
}

/// Registered before describe. Drop fences the session and asks the vat to exit
/// so an abandoned `spawn_with` cannot leave the work loop running.
struct StartupOwner {
    active: bool,
    cancel: Arc<AtomicBool>,
    shutdown: Arc<VatStop>,
    fence: Option<Arc<AtomicBool>>,
}

impl StartupOwner {
    /// Transfer the fence to the returned session. Later drops do not unregister it.
    fn disarm(mut self) -> Arc<AtomicBool> {
        self.active = false;
        self.fence
            .take()
            .unwrap_or_else(|| Arc::clone(&self.cancel))
    }
}

impl Drop for StartupOwner {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.cancel.store(true, Ordering::SeqCst);
        self.shutdown.request();
        if let Some(fence) = self.fence.take() {
            crate::authority::unregister_session(&fence);
        }
    }
}

/// Revoke the journal for a spawn the vat never took. `true` means the session
/// directory must stay.
#[cfg(windows)]
fn abandoned_revoke_failed(
    journal: &mut crate::spawn_stdio::AclJournal,
    dir: Option<&std::path::Path>,
) -> bool {
    let mut entries = journal.take_entries();
    let failed = match dir {
        Some(path) => crate::spawn_stdio::revoke_journal_for_session(&mut entries, path).is_err(),
        None => bookclerk_sandbox::spawn::revoke_acl_journal_retain(&mut entries).is_err(),
    };
    if !entries.is_empty() {
        journal.restore_entries(entries);
    }
    failed && dir.is_some()
}

/// Kill both siblings, abort the proxy, and remove host-owned session state.
///
/// On Windows the session directory is removed only after the ACL journal
/// revokes. A failed revoke leaves `acl-journals/<session>.json` beside that
/// directory, where the gateway cannot delete it.
pub(crate) fn abandon_spawned(mut spawned: crate::spawn_stdio::SpawnedStdio) {
    spawned.identities.kill_matching();
    let _ = spawned.child.start_kill();
    if let Some(guest) = spawned.guest.as_mut() {
        let _ = guest.start_kill();
    }
    drop(spawned.proxy.take());
    #[cfg(windows)]
    drop(spawned.session_job.take());
    #[cfg(target_os = "linux")]
    drop(spawned.session_cgroup.take());
    let dir = spawned.session_dir.take();
    #[cfg(windows)]
    let keep_dir = {
        drop(spawned.appcontainer.take());
        drop(spawned.guest_appcontainer.take());
        abandoned_revoke_failed(&mut spawned.acl_journal, dir.as_deref())
    };
    #[cfg(not(windows))]
    let keep_dir = false;
    drop(spawned);
    if keep_dir {
        return;
    }
    if let Some(dir) = dir {
        for _ in 0..100 {
            if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// True when the grant file still matches the revision captured at spawn.
pub(crate) fn grant_still_current(
    files_dir: &std::path::Path,
    plugin: &DiscoveredPlugin,
    config: &Config,
    identity: &ExecutorIdentity,
) -> Result<()> {
    let persisted = crate::consent::spawn_grant(files_dir, plugin)?;
    let effective = crate::spawn_stdio::effective_spawn_grant(&persisted, plugin, config);
    let grant_rev = crate::consent::grant_revision(&persisted);
    let authority_rev = crate::authority::authority_revision(&effective);
    if grant_rev != identity.grant_revision || authority_rev != identity.authority_revision {
        return Err(crate::authority::fenced_error());
    }
    Ok(())
}

/// Writes `name` under the directory named by `env_key`, when that variable is set.
fn note_test_hold_file(env_key: &str, name: &str) {
    let Ok(dir) = std::env::var(env_key) else {
        return;
    };
    if dir.is_empty() {
        return;
    }
    let dir = std::path::PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(name), b"1");
}

/// Block while `env_key` names a directory that has no `release` file.
///
/// `cancel` unblocks a vat that is already running. Dropping the caller future
/// is enough for the pre-registration hold, because that future owns the siblings.
async fn wait_test_hold(env_key: &str, cancel: Option<&Arc<AtomicBool>>) {
    let Ok(dir) = std::env::var(env_key) else {
        return;
    };
    if dir.is_empty() {
        return;
    }
    let dir = std::path::PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("holding"), b"1");
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return;
        }
        if dir.join("release").is_file() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Record pids (and the Windows package SID) for an armed test hold.
fn publish_test_hold_facts(
    gateway_pid: Option<u32>,
    guest_pid: Option<u32>,
    package_sid: Option<&str>,
) {
    for key in [
        "BOOKCLERK_TEST_STARTUP_HOLD_DIR",
        "BOOKCLERK_TEST_GRANT_REGISTER_HOLD_DIR",
        "BOOKCLERK_TEST_DESCRIBE_HOLD_DIR",
    ] {
        let Ok(dir) = std::env::var(key) else {
            continue;
        };
        if dir.is_empty() {
            continue;
        }
        let dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        if let Some(pid) = gateway_pid {
            let _ = std::fs::write(dir.join("gateway_pid"), pid.to_string());
        }
        if let Some(pid) = guest_pid {
            let _ = std::fs::write(dir.join("guest_pid"), pid.to_string());
        }
        if let Some(sid) = package_sid {
            let _ = std::fs::write(dir.join("package_sid"), sid);
        }
    }
}

/// What a vat receives from its session: three bounded queues of admitted
/// calls, the stop signal, and the admission it closes when it ends.
struct VatQueues {
    /// Loop calls.
    rx: mpsc::Receiver<Admitted<Work>>,
    /// Database calls run beside the loop.
    db_rx: mpsc::Receiver<Admitted<DbWork>>,
    /// Calls run beside the loop.
    beside_rx: mpsc::Receiver<Admitted<BesideWork>>,
    /// Asks the vat to stop.
    stop: Arc<VatStop>,
    /// Closed when the vat ends, so waiting callers fail at once.
    admission: Arc<VatAdmission>,
}

/// Closes a vat's admission when the vat ends, however it ends.
struct CloseAdmission(Arc<VatAdmission>);

impl Drop for CloseAdmission {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// The adapter sessions a vat holds, shared between its loop (which opens
/// them and runs transactions) and its database dispatcher (which runs
/// autocommit calls beside the loop).
#[derive(Default)]
struct DbSessions {
    /// The library session.
    library: Option<std::rc::Rc<dyn bookclerk_plugin_sdk::AdapterDatabaseSession>>,
    /// The library session's host-private side.
    library_host: Option<std::rc::Rc<bookclerk_plugin_abi::HostAdapterDatabaseSessionClient>>,
    /// Named plugin database binding sessions.
    bindings: std::collections::HashMap<String, BindingOpen>,
}

/// One open plugin database binding session.
struct BindingOpen {
    /// The binding's adapter session.
    session: std::rc::Rc<dyn bookclerk_plugin_sdk::AdapterDatabaseSession>,
    /// Its host-private side.
    host: std::rc::Rc<bookclerk_plugin_abi::HostAdapterDatabaseSessionClient>,
}

impl DbSessions {
    /// The adapter session `target` names, when open.
    fn session(
        &self,
        target: &DbTarget,
    ) -> Option<std::rc::Rc<dyn bookclerk_plugin_sdk::AdapterDatabaseSession>> {
        match target {
            DbTarget::Library => self.library.clone(),
            DbTarget::Binding(name) => self
                .bindings
                .get(name)
                .map(|open| std::rc::Rc::clone(&open.session)),
        }
    }

    /// The host-private session `target` names, when open.
    fn host(
        &self,
        target: &DbTarget,
    ) -> Option<std::rc::Rc<bookclerk_plugin_abi::HostAdapterDatabaseSessionClient>> {
        match target {
            DbTarget::Library => self.library_host.clone(),
            DbTarget::Binding(name) => self
                .bindings
                .get(name)
                .map(|open| std::rc::Rc::clone(&open.host)),
        }
    }
}

/// One database batch the host is sending: the span it runs in
/// (`db.batch`) and the statement trace that observes it.
struct Batch {
    /// The batch's span.
    span: tracing::Span,
    /// The statement trace, if a sink asks for it.
    trace: Option<StatementTrace>,
}

impl Batch {
    /// Runs `send` (the batch on its way to the database plugin) inside
    /// the batch's span, and writes the statement trace's event there.
    ///
    /// # Arguments
    ///
    /// * `send` - The future that sends the batch and reads its reply.
    ///
    /// # Returns
    ///
    /// The batch's reply.
    async fn run(
        mut self,
        send: impl std::future::Future<Output = Result<bookclerk_plugin_sdk::ExecuteReply>>,
    ) -> Result<bookclerk_plugin_sdk::ExecuteReply> {
        let reply = tracing::Instrument::instrument(send, self.span.clone()).await;
        let _entered = self.span.enter();
        StatementTrace::end(self.trace.take(), reply)
    }
}

impl Drop for Batch {
    /// Ends a batch whose caller gave up before the reply (a deadline, a
    /// dropped request) inside its span, so the statement trace's
    /// `abandoned` event keeps the batch's fields.
    fn drop(&mut self) {
        let _entered = self.span.enter();
        drop(self.trace.take());
    }
}

/// Opens the span one database batch runs in (`db.batch`), and starts the
/// statement trace that observes it.
///
/// The span carries only what the statement trace may: which session, how
/// the batch is sent, and how many statements it holds. Never the SQL, a
/// value, or the operation id. It uses the statement trace's `sql_trace`
/// target, so it follows the same switch.
///
/// # Arguments
///
/// * `binding` - The plugin database binding, or `None` for the library.
/// * `mode` - How the batch is sent (`plain`, `streamed`, `envelope`,
///   `transaction`, `handle`).
/// * `request` - The batch.
/// * `in_transaction` - Whether it runs inside an open adapter transaction.
///
/// # Returns
///
/// The batch, ready to [`Batch::run`].
fn begin_batch(
    binding: Option<&str>,
    mode: &'static str,
    request: &bookclerk_plugin_sdk::ExecuteRequest,
    in_transaction: bool,
) -> Batch {
    // The span shares the statement trace's target, so every sink that
    // shows the `sql_trace` event (it is on by default) shows its batch.
    let span = tracing::debug_span!(
        target: crate::host::statement_trace::TARGET,
        "db.batch",
        binding = binding.unwrap_or("library"),
        mode,
        statements = request.statements.len(),
        in_transaction,
    );
    let trace = {
        let _entered = span.enter();
        StatementTrace::start(request, in_transaction)
    };
    Batch { span, trace }
}

/// Runs one call beside the vat's loop, or hands it to the loop when the
/// guest must be opened first.
///
/// # Arguments
///
/// * `admitted` - The call and the slot its admission holds.
/// * `stubs` - The current open's entrypoints.
/// * `host` - The plugin's approved host values, to notice a changed one.
/// * `reopen` - The loop's queue for calls that need an open.
/// * `scope` - The calls the plugin process is serving.
/// * `session_cancel` - The session's fence.
/// * `plugin` - The plugin key, named on the call's span.
fn dispatch_beside_call(
    admitted: Admitted<BesideWork>,
    stubs: &BesideStubs,
    host: Option<&crate::HostGrants>,
    reopen: &mpsc::UnboundedSender<Admitted<Work>>,
    scope: &crate::call_scope::CallScope,
    session_cancel: &Arc<AtomicBool>,
    plugin: &str,
) {
    let Admitted {
        work,
        admission,
        caller,
    } = admitted;
    let Some(opened) = stubs.current(host) else {
        // Fails only when the loop has ended, which drops the reply.
        let _ = reopen.send(Admitted {
            work: work.into_loop_work(),
            admission,
            caller,
        });
        return;
    };
    let call_span = tracing::info_span!(
        parent: &caller,
        "plugin.call",
        method = work.label(),
        plugin = %plugin,
        outcome = tracing::field::Empty
    );
    let held = (admission, scope.begin(call_span.clone()));
    match work {
        BesideWork::Webhook(ask) => spawn_webhook_answer(
            webhook_responder(opened.webhook_handler.as_ref()),
            ask,
            held,
            Arc::clone(session_cancel),
            call_span,
        ),
        BesideWork::Storefront(call) => spawn_entrypoint_call(
            opened
                .storefront
                .map(|stub| Box::new(stub) as Box<dyn bookclerk_plugin_sdk::ContentSource>)
                .ok_or_else(|| missing_entrypoint("storefront")),
            call,
            held,
            call_span,
        ),
        BesideWork::MediaDownload(call) => spawn_entrypoint_call(
            opened
                .media_download
                .map(|stub| Box::new(stub) as Box<dyn bookclerk_plugin_sdk::MediaDownloader>)
                .ok_or_else(|| missing_entrypoint("mediaDownload")),
            call,
            held,
            call_span,
        ),
    }
}

/// Runs one entrypoint call on a task of its own on the vat, so the loop
/// moves on. A sibling exit fails it through the dropped connection; a
/// teardown drops it with the vat.
///
/// # Arguments
///
/// * `stub` - The guest's entrypoint, or why the call can't have it.
/// * `call` - The erased call.
/// * `held` - Freed when the call ends (its admission and call scope).
/// * `span` - The call's `plugin.call` span.
fn spawn_entrypoint_call<S: ?Sized + 'static>(
    stub: Result<Box<S>>,
    call: EntrypointCall<S>,
    held: impl Sized + 'static,
    span: tracing::Span,
) {
    let stub = stub.map_err(host_err_to_abi);
    bookclerk_config::task::spawn_local(tracing::Instrument::instrument(
        async move {
            let _held = held;
            call(stub).await;
        },
        span,
    ));
}

/// Starts one admitted database call beside the vat's loop.
///
/// # Arguments
///
/// * `admitted` - The call and the lanes its admission holds.
/// * `sessions` - The vat's open adapter sessions.
/// * `calls` - The vat's count of running calls.
/// * `scope` - The calls the plugin process is serving.
/// * `session_cancel` - The session's fence.
/// * `plugin` - The plugin key, named on the call's span.
fn dispatch_db_call(
    admitted: Admitted<DbWork>,
    sessions: &std::cell::RefCell<DbSessions>,
    calls: &DbCallsInFlight,
    scope: &crate::call_scope::CallScope,
    session_cancel: &Arc<AtomicBool>,
    plugin: &str,
) {
    let Admitted {
        work,
        admission,
        caller,
    } = admitted;
    // The call runs in the caller's trace, and stays in flight (so the
    // guest's stderr lines are filed under it) until its task ends.
    let call_span = tracing::info_span!(
        parent: &caller,
        "plugin.call",
        method = work.label(),
        plugin = %plugin,
        outcome = tracing::field::Empty
    );
    let in_flight = scope.begin(call_span.clone());
    // Entered only while the task is spawned, which carries the span into it.
    let _entered = call_span.enter();
    match work {
        DbWork::Execute {
            target,
            mode,
            request,
            cancel,
            reply,
        } => {
            let deadline = request.request.deadline_unix_ms;
            let (session, host) = {
                let open = sessions.borrow();
                (open.session(&target), open.host(&target))
            };
            let call = async move {
                let _in_flight = in_flight;
                match mode {
                    DbExecMode::Plain => match session {
                        Some(s) => s.execute(request).await.map_err(map_abi),
                        None => Err(target.not_open()),
                    },
                    DbExecMode::Envelope => match host {
                        Some(h) => h.execute(request).await.map_err(map_abi),
                        None => Err(target.not_open()),
                    },
                }
            };
            spawn_db_call(
                calls,
                admission,
                deadline,
                Arc::clone(session_cancel),
                cancel,
                reply,
                call,
            );
        }
        DbWork::OpenStream {
            target,
            request,
            cancel,
            reply,
        } => {
            let deadline = request.request.deadline_unix_ms;
            let session = sessions.borrow().session(&target);
            // Holds the call's lane only until the adapter opens its reply;
            // the frames then cross as the caller reads them, beside the
            // loop, under the stream slot the caller holds. The adapter
            // reads a small reply whole before answering, so the open is
            // bounded by the query's deadline, as each later read is; a
            // stream only reads, so leaving it changes nothing.
            let call = async move {
                let _in_flight = in_flight;
                tokio::select! {
                    biased;
                    () = crate::vat_admission::deadline_passes(deadline) => {
                        Err(crate::vat_admission::deadline_exceeded())
                    }
                    out = async {
                        match session {
                            Some(s) => s.execute_streamed(request).await.map_err(map_abi),
                            None => Err(target.not_open()),
                        }
                    } => out,
                }
            };
            spawn_db_call(
                calls,
                admission,
                deadline,
                Arc::clone(session_cancel),
                cancel,
                reply,
                call,
            );
        }
        DbWork::Handle {
            binding,
            kind,
            reply,
            adopted,
        } => {
            // Opening a read view and a batch on a view or staged unit run on
            // the adapter session, never on a vat-held transaction, so a
            // backup reading its view holds up nothing else, and a view
            // waiting for a guest connection never keeps another view's close
            // from the guest.
            let target = match binding {
                Some(name) => DbTarget::Binding(name),
                None => DbTarget::Library,
            };
            let session = sessions.borrow().session(&target);
            let deadline = kind.deadline_unix_ms();
            let end = handle_call_end(&kind, session.clone(), adopted);
            let call = async move {
                let _in_flight = in_flight;
                match session {
                    Some(s) => backup_on_session(s.as_ref(), kind).await,
                    None => Err(target.not_open()),
                }
            };
            spawn_db_call_ending(
                calls,
                admission,
                deadline,
                Arc::clone(session_cancel),
                Arc::new(AtomicBool::new(false)),
                reply,
                call,
                end,
            );
        }
    }
}

/// What a handle call does once its caller has gone: a commit or rollback
/// still runs, and a snapshot or transaction opened for nobody is closed.
fn handle_call_end(
    kind: &BackupKind,
    session: Option<std::rc::Rc<dyn bookclerk_plugin_sdk::AdapterDatabaseSession>>,
    adopted: Option<oneshot::Receiver<()>>,
) -> DbCallEnd<BackupOutcome> {
    match kind {
        BackupKind::CommitTransaction(_) | BackupKind::RollbackTransaction(_) => DbCallEnd {
            must_run: true,
            orphan: None,
            adopted: None,
        },
        BackupKind::OpenSnapshot(_) | BackupKind::BeginTransaction(_) => DbCallEnd {
            must_run: false,
            orphan: session.map(|session| {
                Box::new(move |out: &BackupOutcome| {
                    let BackupOutcome::Handle(handle) = out else {
                        return None;
                    };
                    let id = handle.id.clone();
                    Some(Box::new(move || close_unclaimed_handle(session, id)) as Undo)
                }) as OrphanUndo<BackupOutcome>
            }),
            adopted,
        },
        BackupKind::OpenReadView
        | BackupKind::OpenStagedUnit
        | BackupKind::ExecuteOnHandle { .. }
        | BackupKind::ExportHandleIdentity(_)
        | BackupKind::ImportHandleIdentity(..)
        | BackupKind::AssertHandleConstraints(_)
        | BackupKind::CommitStagedUnit(_)
        | BackupKind::CloseHandle(_)
        | BackupKind::Subscribe(_)
        | BackupKind::AwaitNotifications { .. }
        | BackupKind::Unsubscribe(_)
        | BackupKind::ExportIdentity
        | BackupKind::ImportIdentity(_)
        | BackupKind::ListUserRelations
        | BackupKind::PrepareUnitRestore
        | BackupKind::DropUserRelations(_)
        | BackupKind::AssertRestoreConstraints => DbCallEnd::default(),
    }
}

/// Closes a handle that was opened for a caller that left, in the
/// background on the vat.
fn close_unclaimed_handle(
    session: std::rc::Rc<dyn bookclerk_plugin_sdk::AdapterDatabaseSession>,
    id: String,
) {
    drop(bookclerk_config::task::spawn_local(async move {
        if let Err(err) = session.close_handle(&id).await {
            tracing::warn!(
                error = %err,
                "could not close a handle opened for a caller that left"
            );
        }
    }));
}

fn vat_thread(
    mut guard: SpawnGuard,
    manifest: PluginManifest,
    account_id: String,
    hooks: BindingHooks,
    queues: VatQueues,
    ready: oneshot::Sender<Result<(PluginDescribe, ScalarLimits, Vec<String>)>>,
) {
    let VatQueues {
        mut rx,
        mut db_rx,
        mut beside_rx,
        stop,
        admission,
    } = queues;
    let close_admission = CloseAdmission(admission);
    let Some(spawned) = guard.spawned.take() else {
        let _ = ready.send(Err(PluginError::message("plugin spawn already released")));
        return;
    };
    // Each call's span names the plugin, so observability destinations can
    // attribute the call and its invocation log.
    let plugin_label = spawned.id.clone();
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            abandon_spawned(spawned);
            let _ = ready.send(Err(PluginError::message(format!("plugin runtime: {err}"))));
            return;
        }
    };
    rt.block_on(async move {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async move {
                let grant = spawned.grant;
                // Packages and the journal must drop before `session_dir`.
                // `assert_hold_cleaned` reads DACLs once the directory is gone.
                let host_cleanup = VatHostCleanup {
                    #[cfg(windows)]
                    packages: Some(WindowsPackageCleanup {
                        _gateway: spawned.appcontainer,
                        _guest: spawned.guest_appcontainer,
                        _journal: spawned.acl_journal,
                    }),
                    #[cfg(target_os = "linux")]
                    cgroup: spawned.session_cgroup,
                    session_dir: spawned.session_dir.map(RemoveOnDrop::arm),
                };
                #[cfg(windows)]
                let _session_job = spawned.session_job;
                let session_cancel = Arc::clone(&spawned.cancel);
                let _proxy = spawned.proxy;
                let identities = spawned.identities.clone();
                let mut child = spawned.child;
                let mut guest = spawned.guest;
                let stderr_tail = spawned.stderr_tail;
                let calls = spawned.calls;
                let (client, rpc) =
                    connect_plugin(spawned.stdout, spawned.stdin, MAX_STREAM_WINDOW_BYTES);
                // Host work the guest asks for mid-call (a statement, a
                // fetch, an event) runs in the span of the call in flight.
                #[cfg_attr(not(windows), allow(unused_variables))]
                let rpc_task = bookclerk_config::task::spawn_local(
                    crate::call_scope::InCurrentCall::new(
                        rpc,
                        calls.clone(),
                        tracing::Span::current(),
                    ),
                );
                // A sibling that exits before describe completes must fail the
                // spawn. Cap'n Proto does not always surface that EOF (seen on
                // macOS), so the wait is raced with process exit.
                wait_test_hold(
                    "BOOKCLERK_TEST_DESCRIBE_HOLD_DIR",
                    Some(&session_cancel),
                )
                .await;
                if session_cancel.load(Ordering::SeqCst) {
                    #[cfg(windows)]
                    drop(_session_job);
                    reap_siblings(&mut child, &mut guest, &identities).await;
                    drop(host_cleanup);
                    let _ = ready.send(Err(crate::authority::fenced_error()));
                    return;
                }
                let described = tokio::select! {
                    biased;
                    () = wait_flag(Arc::clone(&session_cancel)) => {
                        Err(crate::authority::fenced_error())
                    }
                    // Callers send work only once `ready` answers, so what
                    // arrives now is a stop (the shutdown wave or a revoked
                    // grant) or the last sender going away. A database vat's
                    // stop raises no fence, so without these arms it would
                    // wait out the describe.
                    () = stop.requested() => {
                        Err(PluginError::unavailable("plugin stopped during startup"))
                    }
                    work = rx.recv() => {
                        drop(work);
                        Err(PluginError::unavailable("plugin stopped during startup"))
                    }
                    result = client.describe() => result.map_err(map_abi),
                    () = sibling_exit(&mut child, &mut guest) => {
                        Err(PluginError::unavailable(
                            "native guest RPC transport closed",
                        ))
                    }
                };
                let client = match described {
                    Ok(desc) => match negotiate_describe(&desc, &manifest, &grant) {
                        Ok((limits, features)) => {
                            let client = client.with_limits(limits);
                            if ready.send(Ok((desc, limits, features))).is_err() {
                                #[cfg(windows)]
                                drop(_session_job);
                                reap_siblings(&mut child, &mut guest, &identities).await;
                                drop(host_cleanup);
                                return;
                            }
                            client
                        }
                        Err(err) => {
                            #[cfg(windows)]
                            drop(_session_job);
                            reap_siblings(&mut child, &mut guest, &identities).await;
                            drop(host_cleanup);
                            let _ = ready.send(Err(err));
                            return;
                        }
                    },
                    Err(err) => {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        let extra = crate::spawn_stdio::spawn_failure_detail(
                            &mut child,
                            guest.as_mut(),
                            &stderr_tail,
                        );
                        #[cfg(windows)]
                        drop(_session_job);
                        reap_siblings(&mut child, &mut guest, &identities).await;
                        drop(host_cleanup);
                        let _ = ready.send(Err(crate::spawn_stdio::with_spawn_detail(err, extra)));
                        return;
                    }
                };
                let host_grants = hooks.host.clone();
                let mut primary = PrimaryState::new(hooks, Arc::clone(&session_cancel));
                // Requests that found no usable open go through the loop,
                // which opens the guest and then answers them.
                let (reopen_tx, mut reopen_rx) = mpsc::unbounded_channel::<Admitted<Work>>();
                // Shared with the database dispatcher, so autocommit
                // statements (library and bindings) run beside the loop (see
                // `spawn_db_call`) instead of one at a time, and never wait
                // behind a loop call in the queue.
                let db = std::rc::Rc::new(std::cell::RefCell::new(DbSessions::default()));
                let db_calls = DbCallsInFlight::default();
                let dispatcher = bookclerk_config::task::spawn_local({
                    let db = std::rc::Rc::clone(&db);
                    let db_calls = db_calls.clone();
                    let calls = calls.clone();
                    let session_cancel = Arc::clone(&session_cancel);
                    let stop = Arc::clone(&stop);
                    let plugin_label = plugin_label.clone();
                    let beside = primary.beside.clone();
                    async move {
                        loop {
                            let admitted = tokio::select! {
                                biased;
                                () = stop.requested() => break,
                                admitted = db_rx.recv() => admitted,
                                Some(admitted) = beside_rx.recv() => {
                                    dispatch_beside_call(
                                        admitted,
                                        &beside,
                                        host_grants.as_ref(),
                                        &reopen_tx,
                                        &calls,
                                        &session_cancel,
                                        &plugin_label,
                                    );
                                    continue;
                                }
                            };
                            let Some(admitted) = admitted else { break };
                            dispatch_db_call(
                                admitted,
                                &db,
                                &db_calls,
                                &calls,
                                &session_cancel,
                                &plugin_label,
                            );
                        }
                    }
                });
                // A stop closes admission at once, even while the loop is
                // busy with a call (a `begin` waiting on the writer, say), so
                // callers waiting for a slot are answered `unavailable`
                // instead of waiting for the loop to come round. Calls
                // already admitted keep their slots and run on.
                let stop_closes_admission = bookclerk_config::task::spawn_local({
                    let stop = Arc::clone(&stop);
                    let admission = Arc::clone(&close_admission.0);
                    async move {
                        stop.requested().await;
                        admission.close();
                    }
                });
                // Set when the vat was asked to stop (rather than finding its
                // guest gone or its session fenced): accepted database calls
                // then get to answer before the guest is asked to stop.
                let mut stop_requested = false;
                loop {
                    // Observe exit without reaping so the group kill still sees
                    // the leader start time. Tokio `Child::wait` is
                    // cancellation-safe; a cancelled wait does not drop zombie
                    // status.
                    if sibling_exited(&mut child, guest.as_mut()) {
                        tracing::info!("sibling exited; ending plugin vat");
                        break;
                    }
                    if session_cancel.load(Ordering::SeqCst) {
                        tracing::info!("session cancelled; ending plugin vat");
                        break;
                    }
                    // A stop is watched apart from the queue, so calls queued
                    // ahead of it never delay it; they are dropped and their
                    // callers answered unavailable.
                    let admitted = tokio::select! {
                        biased;
                        () = wait_flag(Arc::clone(&session_cancel)) => {
                            tracing::info!("session cancelled while idle; ending plugin vat");
                            break;
                        }
                        () = stop.requested() => {
                            stop_requested = true;
                            break;
                        }
                        () = sibling_exit(&mut child, &mut guest) => {
                            tracing::info!("sibling exited while idle; ending plugin vat");
                            break;
                        }
                        Some(admitted) = reopen_rx.recv() => Some(admitted),
                        admitted = rx.recv() => admitted,
                    };
                    let Some(Admitted {
                        work,
                        admission,
                        caller,
                    }) = admitted
                    else {
                        stop_requested = true;
                        break;
                    };
                    // The call runs in the caller's trace: the guest's
                    // stderr lines while it is in flight, and the host work
                    // it asks for, are filed under this span.
                    let call_span = tracing::info_span!(
                        parent: &caller,
                        "plugin.call",
                        method = work.label(),
                        plugin = %plugin_label,
                        outcome = tracing::field::Empty
                    );
                    let in_flight = calls.begin(call_span.clone());
                    // Held until the call ends; a call that keeps running
                    // beside the loop takes it along.
                    let mut admission = Some(admission);
                    match work {
                        Work::Describe { reply } => {
                            let described = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                result = client.describe() => result.map_err(map_abi),
                            };
                            let dead = described.is_err();
                            record_outcome(&call_span, &described);
                            let _ = reply.send(described);
                            if session_cancel.load(Ordering::SeqCst)
                                || (dead && sibling_exited(&mut child, guest.as_mut()))
                            {
                                break;
                            }
                        }
                        Work::Open { values, reply } => {
                            let out = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                result = primary_entrypoints(
                                    &client,
                                    &account_id,
                                    &mut primary,
                                    Some(values),
                                ) => result.map(|_| ()),
                            };
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                            if session_cancel.load(Ordering::SeqCst) {
                                break;
                            }
                        }
                        Work::Head { key, reply } => {
                            let out = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                result = async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => d.head(&key).await.map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                } => result,
                            };
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                            if session_cancel.load(Ordering::SeqCst) {
                                break;
                            }
                        }
                        Work::List { options, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => d.list(options).await.map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::GetStream { key, range, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => d.get(&key, range).await.map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::PutStream {
                            key,
                            body,
                            options,
                            reply,
                        } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => d.put(&key, body, options).await.map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::Copy { from, to, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => d
                                            .copy(&from, &to)
                                            .await
                                            .map(|r| r.bytes_copied)
                                            .map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::Delete { key, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => d.delete(&key).await.map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::StorageOp { op, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match storage(&client, &account_id, &mut primary).await {
                                        Ok(d) => crate::storage_intent::run_storage_op(d, op)
                                            .await
                                            .map_err(map_abi),
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::StreamCopy {
                            lease,
                            spec,
                            cancel,
                            progress,
                            reply,
                        } => {
                            let databases = primary
                                .databases
                                .bindings(&cancel, lease.deadline_unix_ms);
                            let dest = match with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                storage(&client, &account_id, &mut primary),
                            )
                            .await
                            {
                                Ok(d) => d.clone(),
                                Err(err) => {
                                    let out = Err(err);
                                    record_outcome(&call_span, &out);
                                    let _ = reply.send(out);
                                    continue;
                                }
                            };
                            let values = primary.values();
                            let job_invocation = new_invocation(
                                &account_id,
                                lease.job_id.clone(),
                                lease.deadline_unix_ms,
                            );
                            let events = primary.events_for(&job_invocation);
                            let queues = primary.queues_for(&job_invocation);
                            let kv = primary.kv_bindings();
                            let out = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                () = wait_flag(Arc::clone(&cancel)) => {
                                    Err(PluginError::from_abi(Some("cancelled"), "fence lost"))
                                }
                                out = run_stream_copy(
                                    &client,
                                    job_invocation,
                                    values,
                                    events,
                                    queues,
                                    kv,
                                    dest,
                                    lease,
                                    spec,
                                    cancel,
                                    progress,
                                    databases,
                                ) => out,
                            };
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::Storefront { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "storefront",
                                |eps| {
                                    eps.storefront.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::ContentSource>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::StorefrontDetached { call } => {
                            // Open the entrypoint in turn, then let the call
                            // run on the vat while the queue moves on. A
                            // sibling exit fails it through the dropped
                            // connection; a teardown drops it with the vat.
                            let opened = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                primary_entrypoints(&client, &account_id, &mut primary, None),
                            )
                            .await
                            .and_then(|eps| {
                                eps.storefront
                                    .clone()
                                    .map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::ContentSource>
                                    })
                                    .ok_or_else(|| missing_entrypoint("storefront"))
                            });
                            let held = (admission.take(), in_flight.clone());
                            spawn_entrypoint_call(opened, call, held, call_span.clone());
                        }
                        Work::Metadata { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "metadata",
                                |eps| {
                                    eps.metadata.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::MetadataProvider>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::MediaDownload { call } => {
                            // Only the open waits for its turn, as above.
                            let opened = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                primary_entrypoints(&client, &account_id, &mut primary, None),
                            )
                            .await
                            .and_then(|eps| {
                                eps.media_download
                                    .clone()
                                    .map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::MediaDownloader>
                                    })
                                    .ok_or_else(|| missing_entrypoint("mediaDownload"))
                            });
                            let held = (admission.take(), in_flight.clone());
                            spawn_entrypoint_call(opened, call, held, call_span.clone());
                        }
                        Work::MetadataFiles { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "metadataFiles",
                                |eps| {
                                    eps.metadata_files.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::MetadataFiles>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::Notifier { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "notifier",
                                |eps| {
                                    eps.notifier.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::Notifier>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::ObservabilityDestination { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "observabilityDestination",
                                |eps| {
                                    eps.observability_destination.clone().map(|stub| {
                                        Box::new(stub)
                                            as Box<dyn bookclerk_plugin_abi::ObservabilityDestination>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::Ai { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "ai",
                                |eps| {
                                    eps.ai.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_sdk::AiModels>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::Provisioning { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "provisioning",
                                |eps| {
                                    eps.provisioning.clone().map(|stub| {
                                        Box::new(stub)
                                            as Box<dyn bookclerk_plugin_abi::Provisioning>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::Ingress { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "ingress",
                                |eps| {
                                    eps.ingress.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_abi::Ingress>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::SocketHandler { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "socketHandler",
                                |eps| {
                                    eps.socket_handler.clone().map(|stub| {
                                        Box::new(stub) as Box<dyn bookclerk_plugin_abi::SocketHandler>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::WebhookHandler { call } => {
                            let open = run_entrypoint_call(
                                &call_span,
                                &client,
                                &account_id,
                                &mut primary,
                                "webhookHandler",
                                |eps| {
                                    eps.webhook_handler.clone().map(|stub| {
                                        Box::new(stub)
                                            as Box<dyn bookclerk_plugin_abi::WebhookHandler>
                                    })
                                },
                                call,
                            );
                            let _ = with_session(&session_cancel, &mut child, &mut guest, open)
                                .await;
                        }
                        Work::WebhookAnswer { ask } => {
                            let handler = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                primary_entrypoints(&client, &account_id, &mut primary, None),
                            )
                            .await
                            .and_then(|eps| webhook_responder(eps.webhook_handler.as_ref()));
                            spawn_webhook_answer(
                                handler,
                                ask,
                                (admission.take(), in_flight.clone()),
                                Arc::clone(&session_cancel),
                                call_span.clone(),
                            );
                        }
                        Work::RemoteLibrary { call, cancel } => {
                            tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    tracing::debug!("remoteLibrary call aborted: session fence");
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    tracing::debug!("remoteLibrary call aborted: sibling exited");
                                }
                                () = async {
                                    let stub = primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    .and_then(|eps| {
                                        eps.remote_library
                                            .clone()
                                            .ok_or_else(|| missing_entrypoint("remoteLibrary"))
                                    })
                                    .map(|stub| {
                                        Box::new(stub)
                                            as Box<dyn bookclerk_plugin_sdk::RemoteLibrary>
                                    })
                                    .map_err(host_err_to_abi);
                                    tokio::select! {
                                        biased;
                                        () = wait_flag(Arc::clone(&cancel)) => {
                                            call_span.record("outcome", "canceled");
                                            tracing::debug!(
                                                "remoteLibrary call aborted: fence lost"
                                            );
                                        }
                                        () = tracing::Instrument::instrument(
                                            call(stub),
                                            call_span.clone(),
                                        ) => {}
                                    }
                                } => {}
                            }
                        }
                        Work::DeliverEvents {
                            batch,
                            cancel,
                            reply,
                        } => {
                            let out = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                result = async {
                                    let consumer = primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    .and_then(|eps| {
                                        eps.event_consumer
                                            .clone()
                                            .ok_or_else(|| missing_entrypoint("eventConsumer"))
                                    });
                                    match consumer {
                                        Err(err) => Err(err),
                                        Ok(consumer) => tokio::select! {
                                            biased;
                                            () = wait_flag(Arc::clone(&cancel)) => {
                                                Err(PluginError::from_abi(
                                                    Some("cancelled"),
                                                    "fence lost",
                                                ))
                                            }
                                            out = consumer.event(batch) => out.map_err(map_abi),
                                        },
                                    }
                                } => result,
                            };
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DeliverQueue {
                            batch,
                            cancel,
                            reply,
                        } => {
                            let out = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                result = async {
                                    let consumer = primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    .and_then(|eps| {
                                        eps.queue_consumer
                                            .clone()
                                            .ok_or_else(|| missing_entrypoint("queueConsumer"))
                                    });
                                    match consumer {
                                        Err(err) => Err(err),
                                        Ok(consumer) => tokio::select! {
                                            biased;
                                            () = wait_flag(Arc::clone(&cancel)) => {
                                                Err(PluginError::from_abi(
                                                    Some("cancelled"),
                                                    "fence lost",
                                                ))
                                            }
                                            out = bookclerk_plugin_abi::QueueConsumer::queue(&consumer, batch) => out.map_err(map_abi),
                                        },
                                    }
                                } => result,
                            };
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::RunScheduled {
                            controller,
                            cancel,
                            reply,
                        } => {
                            // A fire may work for minutes, so it runs on the
                            // vat beside the queue, as `StorefrontDetached`
                            // does: only its open waits in turn.
                            let handler = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                primary_entrypoints(&client, &account_id, &mut primary, None),
                            )
                            .await
                            .and_then(|eps| {
                                eps.scheduled_handler
                                    .clone()
                                    .ok_or_else(|| missing_entrypoint("scheduledHandler"))
                            });
                            let held = (admission.take(), in_flight.clone());
                            let session_cancel = Arc::clone(&session_cancel);
                            bookclerk_config::task::spawn_local(tracing::Instrument::instrument(
                                async move {
                                    let _held = held;
                                    let out = match handler {
                                        Err(err) => Err(err),
                                        Ok(handler) => {
                                            run_scheduled_fire(
                                                &handler,
                                                controller,
                                                cancel,
                                                session_cancel,
                                            )
                                            .await
                                        }
                                    };
                                    record_outcome(&tracing::Span::current(), &out);
                                    let _ = reply.send(out);
                                },
                                call_span.clone(),
                            ));
                        }
                        Work::CliDescribe { reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    {
                                        Ok(eps) => match eps.cli.as_ref() {
                                            Some(cli) => cli.describe().await.map_err(map_abi),
                                            None => {
                                                Ok(bookclerk_plugin_sdk::CliSchema::default())
                                            }
                                        },
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::CliInvoke { params, reply } => {
                            let out = tokio::select! {
                                biased;
                                () = wait_flag(Arc::clone(&session_cancel)) => {
                                    Err(crate::authority::fenced_error())
                                }
                                () = sibling_exit(&mut child, &mut guest) => {
                                    Err(PluginError::unavailable("plugin process exited"))
                                }
                                result = async {
                                    match primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    {
                                        Ok(eps) => match eps.cli.as_ref() {
                                            Some(cli) => cli.invoke(params).await.map_err(map_abi),
                                            None => Err(missing_entrypoint("cli")),
                                        },
                                        Err(err) => Err(err),
                                    }
                                } => result,
                            };
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                            if session_cancel.load(Ordering::SeqCst) {
                                break;
                            }
                        }
                        Work::OidcClients { reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    {
                                        Ok(eps) => match eps.oidc.as_ref() {
                                            Some(oidc) => oidc.clients().await.map_err(map_abi),
                                            None => Ok(Vec::new()),
                                        },
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::OidcAuthenticate { params, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    match primary_entrypoints(
                                        &client,
                                        &account_id,
                                        &mut primary,
                                        None,
                                    )
                                    .await
                                    {
                                        Ok(eps) => match eps.oidc.as_ref() {
                                            Some(oidc) => {
                                                oidc.authenticate_user(params).await.map_err(map_abi)
                                            }
                                            None => Err(missing_entrypoint("oidc")),
                                        },
                                        Err(err) => Err(err),
                                    }
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DatabaseMigrations { binding, reply } => {
                            let out = with_session(
                                &session_cancel,
                                &mut child,
                                &mut guest,
                                async {
                                    client
                                        .database_migrations(&binding)
                                        .await
                                        .map_err(map_abi)
                                },
                            )
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DbOpen { values, reply } => {
                            let out = with_session(&session_cancel, &mut child, &mut guest, async {
                                let adapter = open_database_adapter(&client, &account_id, values).await?;
                                let handle = adapter.open_session_handle().await.map_err(map_abi)?;
                                let mut open = db.borrow_mut();
                                open.library = Some(std::rc::Rc::from(handle.session));
                                open.library_host = Some(std::rc::Rc::new(handle.host));
                                drop(open);
                                Ok(())
                            })
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DbDropUnit {
                            values,
                            unit_ref,
                            reply,
                        } => {
                            let out = with_session(&session_cancel, &mut child, &mut guest, async {
                                let db = open_database_adapter(&client, &account_id, values).await?;
                                db.drop_unit(&unit_ref).await.map_err(map_abi)
                            })
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DbCapabilities { reply } => {
                            let session = db.borrow().library.clone();
                            let out = with_session(&session_cancel, &mut child, &mut guest, async {
                                match session.as_deref() {
                                    Some(s) => s.capabilities().await.map_err(map_abi),
                                    None => Err(PluginError::message("database session not open")),
                                }
                            })
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DbBootstrap { reply } => {
                            let session = db.borrow().library.clone();
                            let out = with_session(&session_cancel, &mut child, &mut guest, async {
                                match session.as_deref() {
                                    Some(s) => s.bootstrap().await.map_err(map_abi),
                                    None => Err(PluginError::message("database session not open")),
                                }
                            })
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DbOpenBinding {
                            name,
                            values,
                            reply,
                        } => {
                            let out = with_session(&session_cancel, &mut child, &mut guest, async {
                                let adapter = open_database_adapter(&client, &account_id, values).await?;
                                let handle = adapter.open_session_handle().await.map_err(map_abi)?;
                                let caps = handle.session.capabilities().await.map_err(map_abi)?;
                                if !caps.meets_host_minimums() {
                                    return Err(PluginError::message(
                                        caps.capability_failure_reason(),
                                    ));
                                }
                                db.borrow_mut().bindings.insert(
                                    name,
                                    BindingOpen {
                                        session: std::rc::Rc::from(handle.session),
                                        host: std::rc::Rc::new(handle.host),
                                    },
                                );
                                Ok(caps)
                            })
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                        Work::DbBackup {
                            binding,
                            kind,
                            reply,
                        } => {
                            let library = db.borrow().library.clone();
                            let bound = binding
                                .as_deref()
                                .and_then(|name| db.borrow().bindings.get(name).map(|open| std::rc::Rc::clone(&open.session)));
                            let out = with_session(&session_cancel, &mut child, &mut guest, async {
                                match binding.as_deref() {
                                    None => match library.as_deref() {
                                        Some(session) => backup_on_session(session, kind).await,
                                        None => Err(PluginError::message("database session not open")),
                                    },
                                    Some(name) => match bound.as_deref() {
                                        Some(session) => backup_on_session(session, kind).await,
                                        None => Err(PluginError::message(format!(
                                            "database binding `{name}` session not open",
                                        ))),
                                    },
                                }
                            })
                            .await;
                            record_outcome(&call_span, &out);
                            let _ = reply.send(out);
                        }
                    }
                }
                // No new database call starts, every caller still waiting
                // for a slot is answered at once, and every call still queued
                // is dropped, so its caller is answered `unavailable` now
                // rather than after the drain below.
                dispatcher.abort();
                stop_closes_admission.abort();
                close_admission.0.close();
                drop(rx);
                if stop_requested {
                    let left = drain_db_calls(&db_calls, DB_CALL_DRAIN, &session_cancel).await;
                    if left > 0 {
                        tracing::warn!(
                            calls = left,
                            "database calls still running when the plugin vat stopped"
                        );
                    }
                }
                // Windows has no SIGTERM: closing the transport is the stop
                // request there. The guest's `serve` returns, the SQLite
                // guest checkpoints, and both siblings exit before the
                // session Job ends whatever is left (issue #1655).
                #[cfg(windows)]
                {
                    rpc_task.abort();
                    let _ = rpc_task.await;
                    wait_for_siblings_to_exit(&mut child, &mut guest, SIBLING_STOP_GRACE).await;
                    drop(_session_job);
                }
                reap_siblings(&mut child, &mut guest, &identities).await;
                drop(child);
                drop(guest);
                drop(host_cleanup);
            })
            .await;
    });
}

/// Features the host offers every guest: the scalar caps, streams, and each
/// optional storage operation.
fn host_offered_features() -> Vec<&'static str> {
    let mut offered = vec![FEATURE_SCALAR_LIMITS, FEATURE_STREAMS, FEATURE_STORAGE_COPY];
    offered.extend_from_slice(bookclerk_plugin_sdk::STORAGE_OPERATION_FEATURES);
    offered
}

/// `storage` entrypoint of the primary open, failing closed when absent.
async fn storage<'a>(
    client: &PluginClient,
    account_id: &str,
    primary: &'a mut PrimaryState,
) -> Result<&'a bookclerk_plugin_sdk::DestinationClient> {
    primary_entrypoints(client, account_id, primary, None)
        .await?
        .storage
        .as_ref()
        .ok_or_else(|| missing_entrypoint("storage"))
}

/// One job: a dedicated `PluginWorker.open` carrying the job's named database
/// bindings and cancel, then `JobRunner.job` with host-served input / output.
#[allow(clippy::too_many_arguments)]
async fn run_stream_copy(
    client: &PluginClient,
    invocation: Invocation,
    values: BindingValues,
    events: Option<Arc<dyn EventPublisher>>,
    queues: Vec<(String, String, Arc<dyn bookclerk_plugin_abi::QueueProducer>)>,
    kv: Vec<(String, String, Arc<dyn bookclerk_plugin_abi::KvNamespace>)>,
    dest: bookclerk_plugin_sdk::DestinationClient,
    lease: JobInvocationLease,
    spec: StreamCopySpec,
    cancel: Arc<AtomicBool>,
    progress: Option<(bookclerk_library::LibraryStore, bookclerk_library::JobFence)>,
    databases: Vec<(String, Arc<dyn bookclerk_plugin_sdk::GuestDatabase>)>,
) -> Result<bookclerk_plugin_sdk::JobOutcome> {
    // Plugins never receive the host library on `Bindings`. Durable plugin
    // state uses consented named `[[databases]]` bindings on physically
    // separate units.
    let opened = client
        .open(
            &invocation,
            HostBindings {
                values,
                events,
                databases,
                cancel: Arc::new(FlagCancel(Arc::clone(&cancel))),
                storage: None,
                queues,
                kv,
                // A stream copy moves objects between destinations the
                // host names; it gets no bucket of its own, nor writes
                // metrics.
                buckets: Vec::new(),
                metrics_datasets: Vec::new(),
                // The stream-copy job never needs a pushed socket; the
                // broker hands sockets only to a deployment's own open.
                sockets: None,
                webhooks: None,
                // Nor does it raise notifications or run models.
                notify: None,
                activity: None,
                patrons: None,
                library: None,
                discover: None,
                // Only the active relay ingress reaches the library.
                origin: None,
                ai: None,
            },
        )
        .await
        .map_err(map_abi)?;
    let runner = opened
        .job_runner
        .ok_or_else(|| missing_entrypoint("jobRunner"))?;
    let payload =
        serde_json::to_string(&spec).map_err(|err| PluginError::message(err.to_string()))?;
    let invocation = JobInvocation::stream_copy_from_lease(lease, payload);
    let input: Arc<dyn Source> = Arc::new(DestAsSource { dest: dest.clone() });
    let output: Arc<dyn Destination> = Arc::new(FencedDestination {
        inner: Arc::new(dest.clone()),
        cancel: Arc::clone(&cancel),
        library: progress.clone(),
        commit_hold: None,
    });
    let progress: Arc<dyn bookclerk_plugin_sdk::ProgressSink> = Arc::new(FencedProgress {
        cancel: Arc::clone(&cancel),
        library: progress,
    });
    let cancel: Arc<dyn Cancellation> = Arc::new(FlagCancel(cancel));
    runner
        .job(&invocation, input, output, progress, cancel)
        .await
        .map_err(map_abi)
}

struct FlagCancel(Arc<AtomicBool>);

#[async_trait(?Send)]
impl Cancellation for FlagCancel {
    async fn poll(&self) -> std::result::Result<bool, bookclerk_plugin_sdk::PluginError> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct DestAsSource {
    dest: bookclerk_plugin_sdk::DestinationClient,
}

#[async_trait(?Send)]
impl Source for DestAsSource {
    async fn open(
        &self,
        key: &str,
    ) -> std::result::Result<ReadResult, bookclerk_plugin_sdk::PluginError> {
        Destination::get(&self.dest, key, None).await
    }
}

/// Test-only pause between the live-fence check and `inner.commit()`.
///
/// Production commits pass [`None`]. Tests subscribe to [`Self::after_fence`],
/// reclaim the lease, then notify [`Self::release`] so a commit that observes
/// a lost fence returns cancelled without calling the inner destination.
struct CommitHold {
    /// Signalled after the first [`require_live_fence`] succeeds.
    after_fence: Notify,
    /// Test notifies this after reclaiming so commit may continue.
    release: Notify,
}

struct FencedDestination {
    inner: Arc<dyn Destination>,
    cancel: Arc<AtomicBool>,
    library: Option<(bookclerk_library::LibraryStore, bookclerk_library::JobFence)>,
    /// When set, [`Destination::commit`] waits here after the first fence check.
    commit_hold: Option<Arc<CommitHold>>,
}

async fn require_live_fence(
    cancel: &AtomicBool,
    library: &Option<(bookclerk_library::LibraryStore, bookclerk_library::JobFence)>,
) -> std::result::Result<(), bookclerk_plugin_sdk::PluginError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(bookclerk_plugin_sdk::PluginError::cancelled("fence lost"));
    }
    let Some((library, fence)) = library else {
        return Ok(());
    };
    match library.heartbeat_job(fence, 60, None).await {
        Ok(true) => Ok(()),
        Ok(false) => {
            cancel.store(true, Ordering::SeqCst);
            Err(bookclerk_plugin_sdk::PluginError::cancelled("fence lost"))
        }
        Err(err) => Err(bookclerk_plugin_sdk::PluginError::internal(err.to_string())),
    }
}

#[async_trait(?Send)]
impl Destination for FencedDestination {
    async fn head(
        &self,
        key: &str,
    ) -> std::result::Result<Option<ObjectMetadata>, bookclerk_plugin_sdk::PluginError> {
        self.inner.head(key).await
    }

    async fn list(
        &self,
        options: ListOptions,
    ) -> std::result::Result<bookclerk_plugin_sdk::ListPage, bookclerk_plugin_sdk::PluginError>
    {
        self.inner.list(options).await
    }

    async fn get(
        &self,
        key: &str,
        range: Option<bookclerk_plugin_sdk::ByteRange>,
    ) -> std::result::Result<ReadResult, bookclerk_plugin_sdk::PluginError> {
        self.inner.get(key, range).await
    }

    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> std::result::Result<PutResult, bookclerk_plugin_sdk::PluginError> {
        require_live_fence(&self.cancel, &self.library).await?;
        self.inner.put(key, body, options).await
    }

    async fn copy(
        &self,
        from: &str,
        to: &str,
    ) -> std::result::Result<CopyResult, bookclerk_plugin_sdk::PluginError> {
        require_live_fence(&self.cancel, &self.library).await?;
        self.inner.copy(from, to).await
    }

    async fn delete(
        &self,
        key: &str,
    ) -> std::result::Result<(), bookclerk_plugin_sdk::PluginError> {
        require_live_fence(&self.cancel, &self.library).await?;
        self.inner.delete(key).await
    }

    async fn commit(
        &self,
        key: &str,
        commit_token: &str,
    ) -> std::result::Result<PutResult, bookclerk_plugin_sdk::PluginError> {
        require_live_fence(&self.cancel, &self.library).await?;
        if let Some(hold) = &self.commit_hold {
            hold.after_fence.notify_waiters();
            hold.release.notified().await;
        }
        // Best-effort re-check shrinks the window. This is not a CAS at the
        // destination visibility boundary: library leases and object publish
        // cannot be committed atomically, so `inner.commit()` may still run
        // after a lost fence. Publication is at-least-once; retry-stable
        // commit tokens make a duplicate publish idempotent.
        require_live_fence(&self.cancel, &self.library).await?;
        self.inner.commit(key, commit_token).await
    }

    async fn abort_stage(
        &self,
        key: &str,
        commit_token: &str,
    ) -> std::result::Result<(), bookclerk_plugin_sdk::PluginError> {
        require_live_fence(&self.cancel, &self.library).await?;
        self.inner.abort_stage(key, commit_token).await
    }
}

struct FencedProgress {
    cancel: Arc<AtomicBool>,
    library: Option<(bookclerk_library::LibraryStore, bookclerk_library::JobFence)>,
}

#[async_trait(?Send)]
impl bookclerk_plugin_sdk::ProgressSink for FencedProgress {
    async fn report(
        &self,
        percent: f32,
        message: &str,
    ) -> std::result::Result<(), bookclerk_plugin_sdk::PluginError> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(bookclerk_plugin_sdk::PluginError::cancelled("fence lost"));
        }
        let Some((library, fence)) = &self.library else {
            return Ok(());
        };
        let text = format!("{percent:.0}% {message}");
        match library.set_job_progress(fence, &text).await {
            Ok(true) => Ok(()),
            Ok(false) => {
                self.cancel.store(true, Ordering::SeqCst);
                Err(bookclerk_plugin_sdk::PluginError::cancelled("fence lost"))
            }
            Err(err) => Err(bookclerk_plugin_sdk::PluginError::internal(err.to_string())),
        }
    }
}

/// [`StorageBackend`] over a plugin destination capability (streams, fail-closed scalars).
#[derive(Clone)]
pub struct PluginStorage {
    /// Vat session.
    session: Arc<PluginSession>,
}

impl PluginStorage {
    /// Wraps a connected session after [`PluginSession::open`] granted the
    /// `storage` entrypoint.
    #[must_use]
    pub fn new(session: Arc<PluginSession>) -> Self {
        Self { session }
    }

    /// Streamed write with optional `ifMatch` / `ifNoneMatch` conditions,
    /// which are sent only to a guest that declared
    /// `storage.conditionalWrite` or `storage.checkedWrite`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Conflict`] when the guest refused the
    /// condition, and transport or guest errors otherwise.
    async fn put_stream_with(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        meta: ObjectMeta,
        if_match: Option<String>,
        if_none_match: bool,
    ) -> bookclerk_storage::Result<PutStreamResult> {
        let (put, _checked_first) = self
            .put_stream_reporting(key, body, meta, if_match, if_none_match)
            .await?;
        Ok(put)
    }

    /// [`Self::put_stream_with`], also returning whether the guest kept a
    /// write condition with a probe before an unconditional write
    /// (`PutResult.conditionCheckedFirst`) instead of having the service
    /// enforce it.
    async fn put_stream_reporting(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        meta: ObjectMeta,
        if_match: Option<String>,
        if_none_match: bool,
    ) -> bookclerk_storage::Result<(PutStreamResult, bool)> {
        let sha256 = match meta.sha256_hex.as_deref() {
            Some(hex) => Some(bookclerk_storage::parse_sha256_hex(hex)?.to_vec()),
            None => None,
        };
        let put = self
            .session
            .call(|reply| Work::PutStream {
                key: key.into(),
                body,
                options: WriteOptions {
                    content_type: meta.content_type,
                    content_length: meta.content_length,
                    sha256,
                    commit_token: meta.commit_token,
                    stage_only: false,
                    if_match,
                    if_none_match,
                },
                reply,
            })
            .await
            .map_err(Self::map_err)?;
        let checked_first = put.condition_checked_first;
        Ok((
            PutStreamResult {
                bytes_written: put.bytes_written,
                etag: put.etag,
                sha256_hex: bookclerk_storage::sha256_field_from_raw(put.sha256.as_deref())?,
            },
            checked_first,
        ))
    }

    fn map_err(err: PluginError) -> StorageError {
        match err {
            PluginError::Abi { code, message, .. } if code == "not_found" => {
                StorageError::NotFound(message)
            }
            PluginError::Abi { code, message, .. } if code == "payload_too_large" => {
                StorageError::PayloadTooLarge(message)
            }
            PluginError::Abi { code, message, .. } if code == "invalid_cursor" => {
                StorageError::InvalidCursor(message)
            }
            PluginError::Abi { code, message, .. } if code == "conflict" => {
                StorageError::Conflict(message)
            }
            PluginError::Abi { code, message, .. } if code == "unsupported" => {
                StorageError::Unsupported(message)
            }
            PluginError::Abi { message, .. } if message.starts_with("integrity:") => {
                StorageError::Integrity(message)
            }
            other => StorageError::Other(anyhow!(other)),
        }
    }
}

#[async_trait]
impl StorageBackend for PluginStorage {
    fn name(&self) -> &'static str {
        "plugin"
    }

    fn instance_id(&self) -> String {
        format!(
            "plugin:{}:{}",
            self.session.instance_key(),
            self.session.session_key()
        )
    }

    fn scan_placement(&self) -> Option<String> {
        // A plugin session key is configuration identity, not a node. Local
        // bytes behind the guest cannot be proved portable, so scans restart
        // on another host.
        Some(bookclerk_storage::node_placement_id())
    }

    fn clone_box(&self) -> Box<dyn StorageBackend> {
        Box::new(self.clone())
    }

    async fn put(&self, key: &str, data: Bytes, meta: ObjectMeta) -> bookclerk_storage::Result<()> {
        let limit = u64::from(self.session.limits().max_scalar_bytes);
        bookclerk_storage::ensure_scalar_len(data.len(), limit)?;
        self.put_stream(key, Box::pin(std::io::Cursor::new(data)), meta)
            .await
            .map(|_| ())
    }

    async fn put_file(
        &self,
        key: &str,
        path: &std::path::Path,
        meta: ObjectMeta,
    ) -> bookclerk_storage::Result<()> {
        let file = tokio::fs::File::open(path).await?;
        self.put_stream(key, Box::pin(file), meta).await.map(|_| ())
    }

    async fn get(&self, key: &str) -> bookclerk_storage::Result<Bytes> {
        let limit = u64::from(self.session.limits().max_scalar_bytes);
        let probe = self.probe(key).await?;
        bookclerk_storage::reject_scalar_hint(probe.size, limit)?;
        let (opened, body) = self.get_stream(key, None).await?;
        reject_opened_above_cap(opened.size, limit)?;
        let data = bookclerk_storage::read_scalar_body(body, limit).await?;
        reject_scalar_length_mismatch(opened.size, data.len() as u64)?;
        Ok(data)
    }

    async fn exists(&self, key: &str) -> bookclerk_storage::Result<bool> {
        Ok(self.head(key).await?.is_some())
    }

    async fn probe(&self, key: &str) -> bookclerk_storage::Result<ObjectProbe> {
        match self.head(key).await? {
            Some(probe) => Ok(probe),
            None => Err(StorageError::NotFound(key.into())),
        }
    }

    async fn copy(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
        self.session
            .call(|reply| Work::Copy {
                from: from.into(),
                to: to.into(),
                reply,
            })
            .await
            .map(|_| ())
            .map_err(Self::map_err)
    }

    async fn delete(&self, key: &str) -> bookclerk_storage::Result<()> {
        self.session
            .call(|reply| Work::Delete {
                key: key.into(),
                reply,
            })
            .await
            .map_err(Self::map_err)
    }

    async fn list_page(
        &self,
        prefix: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> bookclerk_storage::Result<ListPage> {
        let page = self
            .session
            .call(|reply| Work::List {
                options: ListOptions {
                    prefix: prefix.into(),
                    cursor: cursor.map(str::to_string),
                    limit,
                    ..Default::default()
                },
                reply,
            })
            .await
            .map_err(Self::map_err)?;
        Ok(ListPage {
            objects: page
                .objects
                .into_iter()
                .map(crate::storage_intent::object_info)
                .collect(),
            next_cursor: page.next_cursor,
        })
    }

    async fn get_stream(
        &self,
        key: &str,
        range: Option<ByteRange>,
    ) -> bookclerk_storage::Result<(ObjectProbe, Pin<Box<dyn AsyncRead + Send>>)> {
        if let Some(range) = range {
            let _ = bookclerk_storage::normalize_range(Some(range), None)?;
        }
        let abi_range = range.map(|r| AbiByteRange {
            offset: r.offset,
            length: r.length,
        });
        let read = self
            .session
            .call(|reply| Work::GetStream {
                key: key.into(),
                range: abi_range,
                reply,
            })
            .await
            .map_err(Self::map_err)?;
        Ok((meta_to_probe(read.meta)?, read.body))
    }

    async fn put_stream(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        meta: ObjectMeta,
    ) -> bookclerk_storage::Result<PutStreamResult> {
        self.put_stream_with(key, body, meta, None, false).await
    }

    fn capabilities(&self) -> bookclerk_storage::StorageCapabilities {
        self.session.storage_capabilities()
    }

    async fn move_object(
        &self,
        from: &str,
        to: &str,
        options: &bookclerk_storage::MoveOptions,
    ) -> bookclerk_storage::Result<bookclerk_storage::MoveResult> {
        if !self.capabilities().move_object {
            return bookclerk_storage::intent::fallback_move(self, from, to, options).await;
        }
        let op = StorageOp::Move {
            from: from.into(),
            to: to.into(),
            options: options.clone(),
        };
        match self.session.storage_op(op).await.map_err(Self::map_err)? {
            StorageOpReply::Move(moved) => Ok(moved),
            other => Err(unexpected_reply("move", &other)),
        }
    }

    async fn move_many(
        &self,
        pairs: &[(String, String)],
        options: &bookclerk_storage::MoveOptions,
    ) -> bookclerk_storage::Result<Vec<bookclerk_storage::KeyResult>> {
        if !self.capabilities().move_many {
            return Ok(bookclerk_storage::intent::fallback_move_many(self, pairs, options).await);
        }
        let mut out = Vec::with_capacity(pairs.len());
        for batch in crate::storage_intent::batches(pairs) {
            let op = StorageOp::MoveMany(crate::storage_intent::pairs_request(batch, options));
            match self.session.storage_op(op).await.map_err(Self::map_err)? {
                StorageOpReply::MoveMany(page) => {
                    out.extend(crate::storage_intent::key_results(page.results));
                }
                other => return Err(unexpected_reply("moveMany", &other)),
            }
        }
        Ok(out)
    }

    async fn move_prefix(
        &self,
        from_prefix: &str,
        to_prefix: &str,
        cursor: Option<&str>,
        limit: u32,
        options: &bookclerk_storage::MoveOptions,
    ) -> bookclerk_storage::Result<bookclerk_storage::MovePrefixPage> {
        bookclerk_storage::intent::require_disjoint_prefixes(from_prefix, to_prefix)?;
        if !self.capabilities().move_many {
            return bookclerk_storage::intent::fallback_move_prefix(
                self,
                from_prefix,
                to_prefix,
                cursor,
                limit,
                options,
            )
            .await;
        }
        let op = StorageOp::MoveMany(crate::storage_intent::prefix_request(
            from_prefix,
            to_prefix,
            cursor,
            limit,
            options,
        ));
        match self.session.storage_op(op).await.map_err(Self::map_err)? {
            StorageOpReply::MoveMany(page) => Ok(crate::storage_intent::prefix_page(page)),
            other => Err(unexpected_reply("moveMany", &other)),
        }
    }

    async fn delete_if_match(&self, key: &str, etag: &str) -> bookclerk_storage::Result<()> {
        if !self.capabilities().delete_if_match || etag.is_empty() {
            return Err(StorageError::Conflict(format!(
                "cannot enforce source identity for {key}"
            )));
        }
        let op = StorageOp::DeleteIfMatch {
            key: key.into(),
            etag: etag.into(),
        };
        match self.session.storage_op(op).await.map_err(Self::map_err)? {
            StorageOpReply::DeletedIfMatch => Ok(()),
            other => Err(unexpected_reply("deleteIfMatch", &other)),
        }
    }

    async fn delete_many(
        &self,
        keys: &[String],
    ) -> bookclerk_storage::Result<Vec<bookclerk_storage::KeyResult>> {
        if !self.capabilities().delete_many {
            return Ok(bookclerk_storage::intent::fallback_delete_many(self, keys).await);
        }
        let mut out = Vec::with_capacity(keys.len());
        for batch in crate::storage_intent::batches(keys) {
            let op = StorageOp::DeleteMany(batch.to_vec());
            match self.session.storage_op(op).await.map_err(Self::map_err)? {
                StorageOpReply::DeleteMany(outcomes) => {
                    out.extend(crate::storage_intent::key_results(outcomes));
                }
                other => return Err(unexpected_reply("deleteMany", &other)),
            }
        }
        Ok(out)
    }

    async fn head_many(
        &self,
        keys: &[String],
    ) -> bookclerk_storage::Result<Vec<Option<ObjectProbe>>> {
        if !self.capabilities().head_many {
            return bookclerk_storage::intent::fallback_head_many(self, keys).await;
        }
        let mut out = Vec::with_capacity(keys.len());
        for batch in crate::storage_intent::batches(keys) {
            let op = StorageOp::HeadMany(batch.to_vec());
            match self.session.storage_op(op).await.map_err(Self::map_err)? {
                StorageOpReply::HeadMany(objects) => {
                    for meta in objects {
                        out.push(meta.map(meta_to_probe).transpose()?);
                    }
                }
                other => return Err(unexpected_reply("headMany", &other)),
            }
        }
        Ok(out)
    }

    /// Asks the guest to translate the host keys when it declared
    /// `storage.translateKeys`; otherwise each host key is stored as
    /// written.
    async fn translate_keys(
        &self,
        keys: &[bookclerk_storage::key_syntax::HostKey],
    ) -> bookclerk_storage::Result<Vec<String>> {
        let written: Vec<String> = keys.iter().map(|key| key.as_str().to_string()).collect();
        if !self.capabilities().translate_keys {
            return Ok(written);
        }
        let mut out = Vec::with_capacity(written.len());
        for batch in crate::storage_intent::batches(&written) {
            let op = StorageOp::TranslateKeys(batch.to_vec());
            match self.session.storage_op(op).await.map_err(Self::map_err)? {
                StorageOpReply::TranslateKeys(translated) => out.extend(translated),
                other => return Err(unexpected_reply("translateKeys", &other)),
            }
        }
        Ok(out)
    }

    async fn put_stream_conditional(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        meta: ObjectMeta,
        condition: &bookclerk_storage::WriteCondition,
    ) -> bookclerk_storage::Result<bookclerk_storage::ConditionalPutResult> {
        let capabilities = self.capabilities();
        // A guest that checks after writing enforces the condition, but a
        // reader may briefly see a losing write, so it is not atomic.
        if !capabilities.conditional_write && !capabilities.checked_write {
            return bookclerk_storage::intent::fallback_put_conditional(
                self, key, body, meta, condition,
            )
            .await;
        }
        let (if_match, if_none_match) = match condition {
            bookclerk_storage::WriteCondition::IfMatch(tag) => (Some(tag.clone()), false),
            bookclerk_storage::WriteCondition::IfNoneMatch => (None, true),
        };
        let (put, checked_first) = self
            .put_stream_reporting(key, body, meta, if_match, if_none_match)
            .await?;
        // A guest on a service that ignores write conditions keeps them with
        // a probe first and says so: that write is not atomic either.
        let atomic = capabilities.conditional_write && !checked_first;
        Ok(bookclerk_storage::ConditionalPutResult { put, atomic })
    }

    async fn list_hinted(
        &self,
        request: &bookclerk_storage::ListRequest,
    ) -> bookclerk_storage::Result<bookclerk_storage::HintedListPage> {
        let page = self
            .session
            .call(|reply| Work::List {
                options: ListOptions {
                    prefix: request.prefix.clone(),
                    cursor: request.cursor.clone(),
                    limit: request.limit,
                    with_signatures: request.with_signatures,
                    modified_since_ms: request.modified_since_ms,
                },
                reply,
            })
            .await
            .map_err(Self::map_err)?;
        Ok(bookclerk_storage::HintedListPage {
            signatures_included: page.signatures_included,
            modified_since_applied: page.modified_since_applied,
            page: ListPage {
                objects: page
                    .objects
                    .into_iter()
                    .map(crate::storage_intent::object_info)
                    .collect(),
                next_cursor: page.next_cursor,
            },
        })
    }

    async fn changes(
        &self,
        cursor: Option<&str>,
        limit: u32,
    ) -> bookclerk_storage::Result<Option<bookclerk_storage::ChangeFeedPage>> {
        if !self.capabilities().changes {
            return Ok(None);
        }
        let op = StorageOp::Changes(bookclerk_plugin_sdk::ChangesRequest {
            cursor: cursor.map(str::to_string),
            limit,
        });
        match self.session.storage_op(op).await.map_err(Self::map_err)? {
            StorageOpReply::Changes(page) => Ok(crate::storage_intent::change_feed_page(page)),
            other => Err(unexpected_reply("changes", &other)),
        }
    }

    async fn head(&self, key: &str) -> bookclerk_storage::Result<Option<ObjectProbe>> {
        let meta = self
            .session
            .call(|reply| Work::Head {
                key: key.into(),
                reply,
            })
            .await
            .map_err(Self::map_err)?;
        meta.map(meta_to_probe).transpose()
    }

    fn supports_server_copy(&self) -> bool {
        self.session.supports_server_copy()
    }
}

/// The error for a guest reply of the wrong kind (a vat bug, not a guest
/// choice: the vat answers each operation with its own reply).
fn unexpected_reply(op: &str, _reply: &StorageOpReply) -> StorageError {
    StorageError::Other(anyhow!("storage `{op}` got a reply for another operation"))
}

fn reject_opened_above_cap(opened: u64, limit: u64) -> bookclerk_storage::Result<()> {
    if opened > limit {
        return Err(StorageError::PayloadTooLarge(format!(
            "scalar get opened size {opened} exceeds {limit}"
        )));
    }
    Ok(())
}

fn reject_scalar_length_mismatch(opened: u64, actual: u64) -> bookclerk_storage::Result<()> {
    if actual != opened {
        return Err(StorageError::Integrity(format!(
            "scalar get read {actual} bytes after the opened size {opened}"
        )));
    }
    Ok(())
}

fn meta_to_probe(meta: ObjectMetadata) -> bookclerk_storage::Result<ObjectProbe> {
    let sha256_hex = bookclerk_storage::sha256_field_from_raw(meta.sha256.as_deref())?;
    Ok(ObjectProbe {
        key: meta.key.clone(),
        size: meta.size,
        content_type: meta.content_type.clone(),
        etag: meta.etag.clone(),
        modified_at_ms: meta.modified_at_ms,
        version_id: meta.version_id.clone(),
        signature: meta.signature.clone(),
        meta: ObjectMeta {
            content_type: meta.content_type,
            content_length: Some(meta.size),
            sha256_hex,
            ..Default::default()
        },
    })
}

#[cfg(test)]
mod tests {
    /// A commit the adapter answered keeps its code; a commit that lost its
    /// guest or its reply is an unknown outcome, never a plain failure.
    #[test]
    fn a_commit_without_a_typed_answer_is_outcome_unknown() {
        let aborted = super::commit_failure(super::PluginError::from_abi_error(
            bookclerk_plugin_abi::PluginError::transaction_aborted("serialization failure"),
        ));
        assert!(
            matches!(&aborted, super::PluginError::Abi { code, .. } if code == "transaction_aborted"),
            "{aborted:?}"
        );
        for lost in [
            super::PluginError::unavailable("guest exited"),
            super::PluginError::Message("call cut off".into()),
            super::PluginError::Io(std::io::Error::from(std::io::ErrorKind::BrokenPipe)),
        ] {
            let unknown = super::commit_failure(lost);
            assert!(
                matches!(&unknown, super::PluginError::Abi { code, .. } if code == "outcome_unknown"),
                "{unknown:?}"
            );
        }
    }

    /// A call's outcome names how it ended, in the names the invocation
    /// log and the built-in metrics use.
    #[test]
    fn a_calls_outcome_names_how_it_ended() {
        use crate::PluginError;
        assert_eq!(super::outcome_of(&Ok(())), "ok");
        assert_eq!(
            super::outcome_of::<()>(&Err(crate::vat_admission::deadline_exceeded())),
            "exceededDeadline"
        );
        assert_eq!(
            super::outcome_of::<()>(&Err(crate::vat_admission::cancelled())),
            "canceled"
        );
        assert_eq!(
            super::outcome_of::<()>(&Err(PluginError::from_abi(Some("not_found"), "gone"))),
            "exception"
        );
        assert_eq!(
            super::outcome_of::<()>(&Err(PluginError::message("broke"))),
            "exception"
        );
    }

    /// A database batch runs in a `db.batch` span that names its session,
    /// how it is sent and how many statements it holds, and never carries
    /// the SQL, a bound value or the operation id.
    #[test]
    fn a_batch_span_carries_only_its_shape() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        /// A writer that appends formatted log lines to a shared buffer.
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log buf").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::<u8>::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_span_list(true)
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        let _default = tracing::subscriber::set_default(subscriber);
        tracing::callsite::rebuild_interest_cache();
        let statement = |sql: &str| bookclerk_plugin_sdk::TypedDbStatement {
            sql: sql.into(),
            parameters: vec![bookclerk_plugin_abi::DbValue::Text("secret-value".into())],
            kind: bookclerk_plugin_sdk::DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: bookclerk_plugin_sdk::DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        };
        let request = bookclerk_plugin_sdk::ExecuteRequest {
            operation_id: "op-person-42".into(),
            request_hash: String::new(),
            statements: vec![
                statement("SELECT id FROM users WHERE email = 'who@example.com'"),
                statement("SELECT 1"),
            ],
            deadline_unix_ms: 0,
        };
        let batch = super::begin_batch(Some("cache"), "plain", &request, true);
        batch.span.in_scope(|| tracing::info!("inside-the-batch"));
        // A caller that gives up while the batch is in flight drops it: the
        // statement trace's `abandoned` event still lands inside the batch.
        let mut run = Box::pin(batch.run(std::future::pending()));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(std::future::Future::poll(run.as_mut(), &mut cx).is_pending());
        drop(run);
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8 log");
        let line = text
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|v| v["fields"]["message"].as_str() == Some("inside-the-batch"))
            .expect("the event inside the batch was written");
        let batch = &line["spans"][0];
        assert_eq!(batch["name"], "db.batch");
        assert_eq!(batch["binding"], "cache");
        assert_eq!(batch["mode"], "plain");
        assert_eq!(batch["statements"], 2);
        assert_eq!(batch["in_transaction"], true);
        let abandoned = text
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|v| v["fields"]["outcome"].as_str() == Some("abandoned"))
            .expect("the abandoned statement trace was written");
        assert_eq!(abandoned["spans"][0]["name"], "db.batch", "{abandoned}");
        for leaked in ["secret-value", "op-person-42", "who@example.com"] {
            assert!(!text.contains(leaked), "{leaked} reached the log: {text}");
        }
    }

    /// A reply channel whose receiver is already gone, for building calls
    /// that are never run.
    fn reply<T>() -> tokio::sync::oneshot::Sender<T> {
        tokio::sync::oneshot::channel().0
    }

    /// An entrypoint call that does nothing, for building calls that are
    /// never run.
    fn noop<S: ?Sized + 'static>() -> super::EntrypointCall<S> {
        Box::new(|_| Box::pin(async {}))
    }

    /// Every call names its `plugin.call` span with a distinct snake_case
    /// method, so traces tell the calls apart.
    #[test]
    fn each_call_has_its_own_method_label() {
        use super::{BackupKind, DbWork, Work};
        let name = || "n".to_owned();
        let items = vec![
            Work::Describe { reply: reply() },
            Work::Open {
                values: Default::default(),
                reply: reply(),
            },
            Work::Head {
                key: name(),
                reply: reply(),
            },
            Work::List {
                options: Default::default(),
                reply: reply(),
            },
            Work::GetStream {
                key: name(),
                range: None,
                reply: reply(),
            },
            Work::Copy {
                from: name(),
                to: name(),
                reply: reply(),
            },
            Work::Delete {
                key: name(),
                reply: reply(),
            },
            Work::Storefront { call: noop() },
            Work::StorefrontDetached { call: noop() },
            Work::Metadata { call: noop() },
            Work::MediaDownload { call: noop() },
            Work::MetadataFiles { call: noop() },
            Work::Notifier { call: noop() },
            Work::Ai { call: noop() },
            Work::ObservabilityDestination { call: noop() },
            Work::Provisioning { call: noop() },
            Work::Ingress { call: noop() },
            Work::SocketHandler { call: noop() },
            Work::WebhookHandler { call: noop() },
            Work::WebhookAnswer {
                ask: super::WebhookAsk {
                    request: Default::default(),
                    reply: reply(),
                },
            },
            Work::RemoteLibrary {
                call: Box::new(|_| Box::pin(async {})),
                cancel: Default::default(),
            },
            Work::DeliverEvents {
                batch: Vec::new(),
                cancel: Default::default(),
                reply: reply(),
            },
            Work::DeliverQueue {
                batch: Default::default(),
                cancel: Default::default(),
                reply: reply(),
            },
            Work::RunScheduled {
                controller: Default::default(),
                cancel: Default::default(),
                reply: reply(),
            },
            Work::CliDescribe { reply: reply() },
            Work::OidcClients { reply: reply() },
            Work::DatabaseMigrations {
                binding: name(),
                reply: reply(),
            },
            Work::DbOpen {
                values: Default::default(),
                reply: reply(),
            },
            Work::DbDropUnit {
                values: Default::default(),
                unit_ref: name(),
                reply: reply(),
            },
            Work::DbCapabilities { reply: reply() },
            Work::DbBootstrap { reply: reply() },
            Work::DbOpenBinding {
                name: name(),
                values: Default::default(),
                reply: reply(),
            },
        ];
        let mut labels: Vec<&str> = items.iter().map(Work::label).collect();
        let handle = DbWork::Handle {
            binding: None,
            kind: BackupKind::ListUserRelations,
            reply: reply(),
            adopted: None,
        };
        labels.push(handle.label());
        let distinct: std::collections::BTreeSet<&str> = labels.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            labels.len(),
            "duplicate labels in {labels:?}"
        );
        for label in labels {
            assert!(
                !label.is_empty() && label.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{label} is not snake_case"
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_stopping_vat_lets_running_database_calls_answer() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let calls = super::DbCallsInFlight::default();
                let fence = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let (reply, answer) = tokio::sync::oneshot::channel();
                super::spawn_db_call(
                    &calls,
                    crate::vat_admission::Admission::free(),
                    0,
                    std::sync::Arc::clone(&fence),
                    std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    reply,
                    async {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        Ok(bookclerk_plugin_sdk::ExecuteReply {
                            operation_id: "op".into(),
                            statements: Vec::new(),
                            timing: bookclerk_plugin_abi::DbTiming::default(),
                        })
                    },
                );
                assert_eq!(calls.running(), 1);
                let left =
                    super::drain_db_calls(&calls, std::time::Duration::from_secs(5), &fence).await;
                assert_eq!(left, 0);
                assert!(answer.await.is_ok_and(|out| out.is_ok()));
            })
            .await;
    }

    /// Runs `body` on a `LocalSet`, as a vat runs its calls.
    async fn on_vat<F: std::future::Future<Output = ()>>(body: F) {
        tokio::task::LocalSet::new().run_until(body).await;
    }

    fn unset() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))
    }

    fn raised() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true))
    }

    fn now_ms() -> u64 {
        u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_millis(),
        )
        .expect("ms")
    }

    /// Starts a call that records whether it ran, with the given deadline,
    /// fence and cancel flag, and answers its code.
    async fn refused_code(
        deadline_unix_ms: u64,
        fence: std::sync::Arc<std::sync::atomic::AtomicBool>,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> (String, bool) {
        let calls = super::DbCallsInFlight::default();
        let ran = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = std::rc::Rc::clone(&ran);
        let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
        super::spawn_db_call(
            &calls,
            crate::vat_admission::Admission::free(),
            deadline_unix_ms,
            fence,
            cancel,
            reply,
            async move {
                seen.set(true);
                Ok(())
            },
        );
        let err = answer.await.expect("answered").expect_err("refused");
        tokio::task::yield_now().await;
        (super::host_err_to_abi(err).code.to_string(), ran.get())
    }

    /// Runs an open-like call whose result a caller handles as `take` says,
    /// and answers whether the result was undone.
    ///
    /// * `take` - `None`: the caller leaves before the reply is sent;
    ///   `Some(false)`: it leaves after the reply is sent, without reading
    ///   it; `Some(true)`: it reads the reply and adopts it.
    async fn undone_when(take: Option<bool>) -> bool {
        let calls = super::DbCallsInFlight::default();
        let undone = std::rc::Rc::new(std::cell::Cell::new(false));
        let mark = std::rc::Rc::clone(&undone);
        let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<u32>>();
        let (adopt, adopted) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let end = super::DbCallEnd {
            must_run: false,
            orphan: Some(Box::new(move |_: &u32| {
                Some(Box::new(move || mark.set(true)) as super::Undo)
            }) as super::OrphanUndo<u32>),
            adopted: Some(adopted),
        };
        super::spawn_db_call_ending(
            &calls,
            crate::vat_admission::Admission::free(),
            0,
            unset(),
            unset(),
            reply,
            async move {
                let _ = gate.await;
                Ok(7)
            },
            end,
        );
        tokio::task::yield_now().await;
        match take {
            None => {
                drop(answer);
                drop(adopt);
                let _ = release.send(());
            }
            Some(read) => {
                let _ = release.send(());
                // Let the call finish and its reply land in the channel.
                for _ in 0..4 {
                    tokio::task::yield_now().await;
                }
                if read {
                    assert_eq!(answer.await.expect("answered").expect("ok"), 7);
                    adopt.send(()).expect("adopted");
                } else {
                    drop(answer);
                    drop(adopt);
                }
            }
        }
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        undone.get()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_open_nobody_takes_is_undone_even_after_its_reply_was_sent() {
        on_vat(async {
            assert!(undone_when(None).await, "the caller left before the reply");
            assert!(
                undone_when(Some(false)).await,
                "the caller left after the reply was sent but before reading it"
            );
            assert!(!undone_when(Some(true)).await, "the caller adopted it");
        })
        .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn queued_calls_that_expired_were_cancelled_or_fenced_never_reach_the_guest() {
        on_vat(async {
            let (code, ran) = refused_code(now_ms() - 1, unset(), unset()).await;
            assert_eq!(code, "deadline_exceeded");
            assert!(!ran, "an expired request is dropped before dispatch");
            let (code, ran) = refused_code(0, unset(), raised()).await;
            assert_eq!(code, "cancelled");
            assert!(!ran, "a cancelled request is dropped before dispatch");
            let (_, ran) = refused_code(0, raised(), unset()).await;
            assert!(!ran, "a fenced request is dropped before dispatch");
        })
        .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn every_way_a_database_call_ends_returns_its_lanes() {
        on_vat(async {
            let admission = crate::vat_admission::VatAdmission::new();
            let calls = super::DbCallsInFlight::default();
            let fence = std::sync::atomic::AtomicBool::new(false);
            let admit = |streamed: bool| {
                let cancel = std::sync::atomic::AtomicBool::new(false);
                let admission = &admission;
                let fence = &fence;
                async move {
                    admission
                        .admit(
                            crate::vat_admission::Ingress::DbCall {
                                binding: None,
                                request_bytes: 4096,
                                streamed,
                                deadline_unix_ms: 0,
                                cancel: &cancel,
                            },
                            fence,
                        )
                        .await
                        .expect("admitted")
                }
            };
            let mut answers = Vec::new();
            // Runs and answers.
            let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
            super::spawn_db_call(
                &calls,
                admit(true).await,
                0,
                unset(),
                unset(),
                reply,
                async { Ok(()) },
            );
            answers.push(answer);
            // Abandoned before it runs.
            let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
            drop(answer);
            super::spawn_db_call(
                &calls,
                admit(false).await,
                0,
                unset(),
                unset(),
                reply,
                async { Ok(()) },
            );
            // Abandoned between spawn and its first poll.
            let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
            super::spawn_db_call(
                &calls,
                admit(true).await,
                0,
                unset(),
                unset(),
                reply,
                async { Ok(()) },
            );
            drop(answer);
            // Refused before it runs: expired, cancelled, fenced.
            for (deadline, cancel, fenced) in [
                (1, unset(), unset()),
                (0, raised(), unset()),
                (0, unset(), raised()),
            ] {
                let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
                super::spawn_db_call(
                    &calls,
                    admit(false).await,
                    deadline,
                    fenced,
                    cancel,
                    reply,
                    async { Ok(()) },
                );
                answers.push(answer);
            }
            // Cancelled while it runs.
            let cancel = unset();
            let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
            super::spawn_db_call(
                &calls,
                admit(true).await,
                0,
                unset(),
                std::sync::Arc::clone(&cancel),
                reply,
                std::future::pending(),
            );
            tokio::task::yield_now().await;
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            answers.push(answer);
            for answer in answers {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(5), answer)
                    .await
                    .expect("answered");
            }
            let left = super::drain_db_calls(
                &calls,
                std::time::Duration::from_secs(5),
                &std::sync::atomic::AtomicBool::new(false),
            )
            .await;
            assert_eq!(left, 0);
            assert!(
                admission.is_idle(),
                "every lane, byte, stream and place came back"
            );
        })
        .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_call_whose_caller_left_is_dropped_before_it_runs_not_after() {
        on_vat(async {
            let calls = super::DbCallsInFlight::default();
            // Gone before dispatch: never runs.
            let ran = std::rc::Rc::new(std::cell::Cell::new(false));
            let seen = std::rc::Rc::clone(&ran);
            let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
            drop(answer);
            super::spawn_db_call(
                &calls,
                crate::vat_admission::Admission::free(),
                0,
                unset(),
                unset(),
                reply,
                async move {
                    seen.set(true);
                    Ok(())
                },
            );
            tokio::task::yield_now().await;
            assert!(!ran.get());
            assert_eq!(calls.running(), 0);
            // Gone while running: the statement still runs to its end.
            let finished = std::rc::Rc::new(std::cell::Cell::new(false));
            let done = std::rc::Rc::clone(&finished);
            let (reply, answer) = tokio::sync::oneshot::channel::<super::Result<()>>();
            super::spawn_db_call(
                &calls,
                crate::vat_admission::Admission::free(),
                0,
                unset(),
                unset(),
                reply,
                async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    done.set(true);
                    Ok(())
                },
            );
            assert_eq!(calls.running(), 1);
            // Let the call start, then leave.
            tokio::task::yield_now().await;
            drop(answer);
            let left = super::drain_db_calls(
                &calls,
                std::time::Duration::from_secs(5),
                &std::sync::atomic::AtomicBool::new(false),
            )
            .await;
            assert_eq!(left, 0);
            assert!(finished.get(), "a running statement is never cut off");
        })
        .await;
    }

    #[test]
    fn only_view_opens_and_handle_batches_run_beside_the_loop() {
        let batch = super::BackupKind::ExecuteOnHandle {
            handle: "h".into(),
            request: bookclerk_db_exec::stamp_adapter_execute(
                bookclerk_plugin_abi::ExecuteRequest {
                    operation_id: "op".into(),
                    request_hash: String::new(),
                    statements: vec![],
                    deadline_unix_ms: 42,
                },
                &bookclerk_plugin_abi::SqlTypeEnv::default(),
            )
            .expect("stamp"),
        };
        assert!(batch.beside_loop_ingress().is_some());
        assert_eq!(batch.deadline_unix_ms(), 42);
        assert!(super::BackupKind::OpenReadView
            .beside_loop_ingress()
            .is_some());
        for kind in [
            super::BackupKind::OpenStagedUnit,
            super::BackupKind::CloseHandle("h".into()),
            super::BackupKind::CommitStagedUnit("h".into()),
            super::BackupKind::ExportHandleIdentity("h".into()),
            super::BackupKind::ImportHandleIdentity("h".into(), vec![]),
            super::BackupKind::AssertHandleConstraints("h".into()),
            super::BackupKind::ExportIdentity,
            super::BackupKind::ImportIdentity(vec![]),
            super::BackupKind::ListUserRelations,
            super::BackupKind::PrepareUnitRestore,
            super::BackupKind::DropUserRelations(vec![]),
            super::BackupKind::AssertRestoreConstraints,
            super::BackupKind::OpenReadView,
        ] {
            assert_eq!(kind.deadline_unix_ms(), 0);
            if !matches!(kind, super::BackupKind::OpenReadView) {
                assert!(!kind.beside_loop_ingress().is_some());
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_drain_gives_up_after_its_budget_or_at_the_fence() {
        let calls = super::DbCallsInFlight::default();
        let _stuck = calls.start();
        let fence = std::sync::atomic::AtomicBool::new(false);
        let started = std::time::Instant::now();
        let left =
            super::drain_db_calls(&calls, std::time::Duration::from_millis(50), &fence).await;
        assert_eq!(left, 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        fence.store(true, std::sync::atomic::Ordering::SeqCst);
        let left = super::drain_db_calls(&calls, std::time::Duration::from_secs(60), &fence).await;
        assert_eq!(left, 1);
    }

    use super::*;

    #[test]
    fn a_refused_refresh_keeps_its_reason_across_the_session() {
        let abi = bookclerk_plugin_abi::PluginError::refresh_kept_elsewhere("expired");
        let host = map_abi(abi);
        assert!(
            matches!(&host, PluginError::RefreshKeptElsewhere(message) if message == "expired"),
            "{host:?}"
        );
        assert!(host_err_to_abi(host).is_refresh_kept_elsewhere());
        // A plain unauthorized stays a plain ABI error.
        let plain = map_abi(bookclerk_plugin_abi::PluginError::new(
            bookclerk_plugin_abi::PluginErrorCode::Unauthorized,
            "no",
        ));
        assert!(matches!(plain, PluginError::Abi { .. }), "{plain:?}");
    }

    #[tokio::test]
    async fn a_queued_call_whose_caller_stopped_waiting_is_skipped() {
        let ran = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&ran);
        let (reply, rx) = oneshot::channel::<Result<u32>>();
        let erased: EntrypointCall<str> = erase_entrypoint_call(
            move |_stub: Box<str>| async move {
                seen.store(true, Ordering::SeqCst);
                Ok(1)
            },
            reply,
        );
        // The caller gave up (deadline passed, future dropped) before the
        // call's turn came.
        drop(rx);
        erased(Ok(Box::from("ai"))).await;
        assert!(!ran.load(Ordering::SeqCst), "the guest method never ran");

        let (reply, rx) = oneshot::channel::<Result<u32>>();
        let erased: EntrypointCall<str> =
            erase_entrypoint_call(|_stub: Box<str>| async move { Ok(7) }, reply);
        erased(Ok(Box::from("ai"))).await;
        assert_eq!(rx.await.expect("reply").expect("value"), 7);
    }

    #[test]
    fn guest_error_details_survive_the_host_error_type() {
        let mut details = serde_json::Map::new();
        details.insert("engineCode".into(), serde_json::Value::from("SQLITE_BUSY"));
        let mut guest = bookclerk_sdk_error("conflict", "busy");
        guest.details = Some(details.clone());
        let host = map_abi(guest);
        assert!(matches!(
            &host,
            PluginError::Abi { code, details: Some(d), .. } if code == "conflict" && *d == details
        ));
        let back = host_err_to_abi(host);
        assert_eq!(back.wire_str(), "conflict");
        assert_eq!(back.message, "busy");
        assert_eq!(back.details, Some(details));
        let unknown = map_abi(bookclerk_sdk_error("brand_new_code", "later"));
        assert_eq!(host_err_to_abi(unknown).wire_str(), "brand_new_code");
    }

    /// Every detail-carrying shape survives the host error type and back,
    /// `unavailable` and `rate_limited` included.
    #[test]
    fn retryable_error_details_survive_the_host_error_type() {
        let mut details = serde_json::Map::new();
        details.insert("engineCode".into(), serde_json::Value::from("SQLITE_BUSY"));
        let mut guest = bookclerk_plugin_abi::PluginError::unavailable("busy");
        guest.details = Some(details.clone());
        let host = map_abi(guest);
        assert!(host.is_ambiguous_transport(), "{host:?}");
        let back = host_err_to_abi(host);
        assert_eq!(back.wire_str(), "unavailable");
        assert_eq!(back.message, "busy");
        assert_eq!(back.details, Some(details));

        let wait = std::time::Duration::from_secs(7);
        let mut guest = bookclerk_plugin_abi::PluginError::rate_limited("slow down", Some(wait));
        guest
            .details
            .get_or_insert_default()
            .insert("bucket".into(), serde_json::Value::from("reads"));
        let sent = guest.details.clone();
        let host = map_abi(guest);
        assert!(
            matches!(&host, PluginError::RateLimited { retry_after: Some(w), .. } if *w == wait),
            "{host:?}"
        );
        let back = host_err_to_abi(host);
        assert_eq!(back.wire_str(), "rate_limited");
        assert_eq!(back.retry_after(), Some(wait));
        assert_eq!(back.details, sent);

        // A host-made error has none to carry.
        assert_eq!(
            host_err_to_abi(PluginError::unavailable("down")).details,
            None
        );
        assert_eq!(
            host_err_to_abi(PluginError::message("odd")).wire_str(),
            "internal"
        );
    }

    #[test]
    fn a_storage_guests_unsupported_answer_is_not_an_outage() {
        let abi = bookclerk_sdk_error("unsupported", "no If-Match");
        assert!(matches!(
            super::PluginStorage::map_err(map_abi(abi)),
            bookclerk_storage::StorageError::Unsupported(message) if message.contains("no If-Match")
        ));
    }

    /// A guest ABI error with `code` and `message`.
    fn bookclerk_sdk_error(code: &str, message: &str) -> bookclerk_plugin_sdk::PluginError {
        bookclerk_plugin_sdk::PluginError::from_wire(code, message)
    }

    /// The `media` line a test manifest with `entrypoints` needs: storefronts
    /// and metadata providers must declare their media; other plugins must not.
    fn media_line(entrypoints: &str) -> &'static str {
        if entrypoints.contains("storefront") {
            "media = { works = [\"book\"], lists = [\"audio\"], fetches = [\"audio\"] }"
        } else if entrypoints.contains("metadata") {
            "media = { works = [\"book\"], lists = [\"audio\"] }"
        } else {
            ""
        }
    }
    use bookclerk_plugin_sdk::{
        PluginDescribe, ProgressSink, ScalarLimits, FEATURE_SCALAR_LIMITS, FEATURE_STREAMS,
        PRODUCT_API_VERSION,
    };
    use sea_orm::EntityTrait;
    use tokio::io::AsyncReadExt;

    #[test]
    fn release_session_dir_keeps_the_directory_when_revoke_fails() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-gate");
        std::fs::create_dir(&session).expect("session dir");
        release_session_dir(false, Some(RemoveOnDrop::arm(session.clone())));
        assert!(
            session.is_dir(),
            "a failed revoke must not remove the session directory"
        );
        release_session_dir(true, Some(RemoveOnDrop::arm(session.clone())));
        assert!(
            !session.exists(),
            "a successful revoke removes the session directory"
        );
    }

    #[cfg(windows)]
    #[test]
    fn acl_journal_vat_keeps_the_session_directory() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-vat");
        std::fs::create_dir(&session).expect("session dir");
        let journal = crate::spawn_stdio::AclJournal::from_entries_for_test(
            vec![bookclerk_sandbox::spawn::AclJournalEntry {
                path: std::path::PathBuf::from(r"C:\bookclerk-acl-test\files"),
                package_sid: "S-1-15-2-111-2-3-4-5-6-7".to_string(),
                is_dir: true,
                propagate: false,
            }],
            Some(session.clone()),
        );
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(Some(0));
        {
            let cleanup = VatHostCleanup {
                packages: Some(WindowsPackageCleanup {
                    _gateway: None,
                    _guest: None,
                    _journal: journal,
                }),
                session_dir: Some(RemoveOnDrop::arm(session.clone())),
            };
            drop(cleanup);
        }
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(None);
        assert!(
            session.is_dir(),
            "VatHostCleanup leaves the directory when revoke fails"
        );
        crate::spawn_stdio::retry_abandoned_session_journals(root.path());
        assert!(
            !session.exists(),
            "the sweep removes the directory once revoke succeeds"
        );
    }

    #[cfg(windows)]
    #[test]
    fn acl_journal_abandon_keeps_the_session_directory() {
        let root = tempfile::tempdir().expect("temp");
        let session = root.path().join("session-abandon");
        std::fs::create_dir(&session).expect("session dir");
        let mut journal = crate::spawn_stdio::AclJournal::from_entries_for_test(
            vec![bookclerk_sandbox::spawn::AclJournalEntry {
                path: std::path::PathBuf::from(r"C:\bookclerk-acl-test\files"),
                package_sid: "S-1-15-2-111-2-3-4-5-6-7".to_string(),
                is_dir: true,
                propagate: false,
            }],
            Some(session.clone()),
        );
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(Some(0));
        assert!(
            abandoned_revoke_failed(&mut journal, Some(&session)),
            "abandon keeps the directory when revoke fails"
        );
        assert!(session.is_dir());
        bookclerk_sandbox::spawn::set_test_fail_acl_revoke(None);
        assert!(
            !abandoned_revoke_failed(&mut journal, Some(&session)),
            "abandon reports the directory may be removed once revoke succeeds"
        );
    }

    #[test]
    fn instance_key_separates_accounts() {
        assert_ne!(
            plugin_instance_key("audible", "acct-a"),
            plugin_instance_key("audible", "acct-b")
        );
        assert_eq!(
            plugin_instance_key("audible", "acct-a"),
            plugin_instance_key("audible", "acct-a")
        );
        assert_ne!(
            plugin_instance_key("local", OPERATOR_ACCOUNT),
            plugin_instance_key("local", "acct-a")
        );
    }

    #[test]
    fn vat_thread_name_stays_short_and_uses_alias() {
        assert_eq!(
            super::vat_thread_name("path:file:///tmp/install#postgres"),
            "bc-postgres"
        );
        assert_eq!(super::vat_thread_name("sqlite").len(), 9);
        assert!(super::vat_thread_name("sqlite").len() <= 15);
    }

    fn manifest_with(entrypoint: &str) -> PluginManifest {
        PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "local"
runtime = "native"
command = "./guest"
entrypoints = ["{entrypoint}"]
{media}

[capabilities.network]
mode = "deny"
"#,
            media = media_line(entrypoint)
        ))
        .expect("manifest")
    }

    /// An ingress manifest of `kind`.
    fn ingress_manifest(kind: &str) -> PluginManifest {
        PluginManifest::parse(&format!(
            r#"
api_version = 3
id = "relay"
runtime = "native"
command = "./guest"
entrypoints = ["ingress"]

[ingress]
kind = "{kind}"

[capabilities.network]
mode = "deny"
"#
        ))
        .expect("manifest")
    }

    /// An `ORIGIN` that refuses everything; only its presence matters here.
    struct Refusing;

    #[async_trait::async_trait(?Send)]
    impl bookclerk_plugin_abi::Origin for Refusing {
        async fn fetch(
            &self,
            _request: bookclerk_plugin_abi::origin::CheckedOriginRequest,
            _body: Option<std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>>,
        ) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::OriginReply> {
            Err(bookclerk_plugin_abi::PluginError::unavailable("test"))
        }
    }

    #[async_trait::async_trait(?Send)]
    impl crate::LibraryOrigin for Refusing {
        async fn upgrade(
            &self,
            _request: bookclerk_plugin_abi::origin::CheckedOriginRequest,
        ) -> bookclerk_plugin_abi::Result<crate::OriginUpgrade> {
            Err(bookclerk_plugin_abi::PluginError::unavailable("test"))
        }
    }

    #[test]
    fn only_a_relay_ingress_gets_origin() {
        let origin = || Some(Arc::new(Refusing) as Arc<dyn crate::LibraryOrigin>);
        assert!(granted_origin(origin(), &ingress_manifest("relay")).is_some());
        assert!(granted_origin(None, &ingress_manifest("relay")).is_none());
        assert!(granted_origin(origin(), &ingress_manifest("direct")).is_none());
        assert!(granted_origin(origin(), &manifest_with("cli")).is_none());
    }

    fn output_describe() -> PluginDescribe {
        PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: "local".into(),
            capabilities: bookclerk_plugin_abi::PluginCapabilities {
                entrypoints: vec![crate::Entrypoint::Storage],
                ..Default::default()
            },
            display_name: None,
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into(), FEATURE_STREAMS.into()],
            scalar_limits: ScalarLimits::default().into(),
            ..PluginDescribe::default()
        }
    }

    #[test]
    fn account_bearing_families_reject_operator_isolate() {
        assert!(account_bearing_requires_non_operator(
            &manifest_with("storefront"),
            OPERATOR_ACCOUNT
        ));
        assert!(account_bearing_requires_non_operator(
            &manifest_with("remoteLibrary"),
            ""
        ));
        assert!(!account_bearing_requires_non_operator(
            &manifest_with("storefront"),
            "acct-a"
        ));
        assert!(!account_bearing_requires_non_operator(
            &manifest_with("storage"),
            OPERATOR_ACCOUNT
        ));
    }

    #[test]
    fn negotiate_rejects_id_mismatch_and_widened_entrypoints() {
        let manifest = manifest_with("storage");
        let grant = crate::consent_request_alias(&manifest);
        let desc = PluginDescribe {
            id: "other".into(),
            ..output_describe()
        };
        let err = negotiate_describe(&desc, &manifest, &grant).unwrap_err();
        assert!(err.to_string().contains("id mismatch"));

        let desc = PluginDescribe {
            capabilities: bookclerk_plugin_abi::PluginCapabilities {
                entrypoints: vec![crate::Entrypoint::Storage, crate::Entrypoint::Storefront],
                ..Default::default()
            },
            ..output_describe()
        };
        let err = negotiate_describe(&desc, &manifest, &grant).unwrap_err();
        assert!(err.to_string().contains("storefront"), "{err}");

        let narrower_grant = crate::PluginGrant {
            plugin_key: String::new(),
            entrypoints: Default::default(),
            ..grant.clone()
        };
        let err = negotiate_describe(&output_describe(), &manifest, &narrower_grant).unwrap_err();
        assert!(err.to_string().contains("grant lacks entrypoint"), "{err}");

        assert!(negotiate_describe(&output_describe(), &manifest, &grant).is_ok());
    }

    #[test]
    fn negotiate_rejects_missing_features_and_zero_limits() {
        let manifest = manifest_with("storage");
        let grant = crate::consent_request_alias(&manifest);
        let desc = PluginDescribe {
            rpc_features: vec![FEATURE_STREAMS.into()],
            ..output_describe()
        };
        assert!(negotiate_describe(&desc, &manifest, &grant).is_err());

        let desc = PluginDescribe {
            scalar_limits: ScalarLimits {
                max_scalar_bytes: 0,
                max_stream_window_bytes: 1024,
                max_list_page: 10,
            }
            .into(),
            ..output_describe()
        };
        assert!(negotiate_describe(&desc, &manifest, &grant).is_err());
    }

    #[tokio::test]
    async fn wait_flag_is_timeout_bounded() {
        let flag = Arc::new(AtomicBool::new(false));
        let wait = wait_flag(Arc::clone(&flag));
        bookclerk_config::task::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            flag.store(true, Ordering::SeqCst);
        });
        tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .expect("wait_flag hung");
    }

    /// A child that runs for about 30 seconds unless killed, on every OS.
    ///
    /// Windows has no `sleep` (a Git for Windows one may be on `PATH`), so it
    /// uses `ping`, which ships with the OS.
    fn long_running_child() -> tokio::process::Child {
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = tokio::process::Command::new("ping");
            cmd.args(["-n", "31", "127.0.0.1"]);
            cmd
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut cmd = tokio::process::Command::new("sleep");
            cmd.arg("30");
            cmd
        };
        cmd.stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn a long-running child")
    }

    /// Force-kills `pid` from outside the [`tokio::process::Child`] that owns it.
    fn kill_pid_externally(pid: u32) {
        #[cfg(windows)]
        let status = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .status();
        #[cfg(not(windows))]
        let status = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
        assert!(
            status.is_ok_and(|status| status.success()),
            "could not kill {pid}"
        );
    }

    #[tokio::test]
    async fn with_session_stops_a_stalled_guest_call() {
        let flag = Arc::new(AtomicBool::new(true));
        let mut gateway = long_running_child();
        let mut guest = None;
        let err = with_session(
            &flag,
            &mut gateway,
            &mut guest,
            std::future::pending::<Result<()>>(),
        )
        .await
        .expect_err("session fence");
        assert!(
            err.to_string().contains("fenced"),
            "storage/cli/oidc/database dispatch must surface the fence: {err}"
        );
        let _ = gateway.kill().await;

        let flag = Arc::new(AtomicBool::new(false));
        let mut gateway = long_running_child();
        let pid = gateway.id().expect("pid");
        let killer = bookclerk_config::task::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            bookclerk_config::task::spawn_blocking(move || kill_pid_externally(pid))
                .await
                .expect("external kill");
        });
        let mut guest = None;
        let err = tokio::time::timeout(
            Duration::from_secs(2),
            with_session(
                &flag,
                &mut gateway,
                &mut guest,
                std::future::pending::<Result<()>>(),
            ),
        )
        .await;
        // A failed kill surfaces as itself, not as a stalled call.
        killer.await.expect("external kill task");
        let err = err
            .expect("sibling exit did not unblock the stalled call")
            .expect_err("sibling");
        assert!(
            err.to_string().contains("exited"),
            "stalled dispatch must stop when a sibling exits: {err}"
        );
    }

    #[tokio::test]
    async fn fenced_progress_persists_and_rejects_stale_generation() {
        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let created = store
            .enqueue_job(bookclerk_library::EnqueueJobSpec {
                kind: bookclerk_library::JobKind::PluginCopy,
                payload: bookclerk_library::JobPayload {
                    plugin_id: Some("local".into()),
                    source_key: Some("from".into()),
                    dest_key: Some("to".into()),
                    trigger: bookclerk_library::JobTrigger::Api,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = created else {
            panic!("expected created");
        };
        let claimed = store
            .claim_next_job(
                bookclerk_library::JobResourceClass::Network,
                "worker-progress",
                60,
            )
            .await
            .unwrap()
            .expect("claim");
        let fence = claimed.fence().expect("fence");
        let cancel = Arc::new(AtomicBool::new(false));
        let sink = FencedProgress {
            cancel: Arc::clone(&cancel),
            library: Some((store.clone(), fence.clone())),
        };
        sink.report(10.0, "staging").await.unwrap();
        let row = store.get_job(&id).await.unwrap().unwrap();
        assert_eq!(row.progress.as_deref(), Some("10% staging"));

        let stale = bookclerk_library::JobFence {
            job_id: fence.job_id.clone(),
            owner: fence.owner.clone(),
            generation: fence.generation.saturating_sub(1),
        };
        let stale_sink = FencedProgress {
            cancel: Arc::clone(&cancel),
            library: Some((store.clone(), stale)),
        };
        let err = stale_sink.report(50.0, "lost").await.unwrap_err();
        assert_eq!(err.wire_str(), "cancelled");
        assert!(cancel.load(Ordering::SeqCst));
        let unchanged = store.get_job(&id).await.unwrap().unwrap();
        assert_eq!(unchanged.progress.as_deref(), Some("10% staging"));
    }

    struct RecordingDest {
        staged: std::sync::Mutex<std::collections::HashMap<(String, String), Vec<u8>>>,
        published: std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>,
    }

    impl RecordingDest {
        fn new() -> Self {
            Self {
                staged: std::sync::Mutex::new(std::collections::HashMap::new()),
                published: std::sync::Mutex::new(std::collections::HashMap::new()),
            }
        }
    }

    #[async_trait(?Send)]
    impl Destination for RecordingDest {
        async fn head(
            &self,
            _key: &str,
        ) -> std::result::Result<Option<ObjectMetadata>, bookclerk_plugin_sdk::PluginError>
        {
            Ok(None)
        }

        async fn list(
            &self,
            _options: ListOptions,
        ) -> std::result::Result<bookclerk_plugin_sdk::ListPage, bookclerk_plugin_sdk::PluginError>
        {
            Ok(bookclerk_plugin_sdk::ListPage::default())
        }

        async fn get(
            &self,
            key: &str,
            _range: Option<bookclerk_plugin_sdk::ByteRange>,
        ) -> std::result::Result<ReadResult, bookclerk_plugin_sdk::PluginError> {
            Err(bookclerk_plugin_sdk::PluginError::not_found(key))
        }

        async fn put(
            &self,
            key: &str,
            mut body: Pin<Box<dyn AsyncRead + Send>>,
            options: WriteOptions,
        ) -> std::result::Result<PutResult, bookclerk_plugin_sdk::PluginError> {
            let mut buf = Vec::new();
            body.read_to_end(&mut buf)
                .await
                .map_err(|err| bookclerk_plugin_sdk::PluginError::internal(err.to_string()))?;
            let bytes_written = buf.len() as u64;
            if options.stage_only {
                let token = options.commit_token.clone().unwrap_or_default();
                self.staged
                    .lock()
                    .expect("recording dest staged lock")
                    .insert((key.to_string(), token), buf);
            } else {
                self.published
                    .lock()
                    .expect("recording dest published lock")
                    .insert(key.to_string(), buf);
            }
            Ok(PutResult {
                key: key.to_string(),
                bytes_written,
                etag: None,
                sha256: None,
                ..Default::default()
            })
        }

        async fn copy(
            &self,
            _from: &str,
            _to: &str,
        ) -> std::result::Result<CopyResult, bookclerk_plugin_sdk::PluginError> {
            Err(bookclerk_plugin_sdk::PluginError::unsupported("copy"))
        }

        async fn delete(
            &self,
            key: &str,
        ) -> std::result::Result<(), bookclerk_plugin_sdk::PluginError> {
            self.published
                .lock()
                .expect("recording dest published lock")
                .remove(key);
            Ok(())
        }

        async fn commit(
            &self,
            key: &str,
            commit_token: &str,
        ) -> std::result::Result<PutResult, bookclerk_plugin_sdk::PluginError> {
            let staged = self
                .staged
                .lock()
                .expect("recording dest staged lock")
                .remove(&(key.to_string(), commit_token.to_string()))
                .ok_or_else(|| {
                    bookclerk_plugin_sdk::PluginError::not_found("staged object missing")
                })?;
            let bytes_written = staged.len() as u64;
            self.published
                .lock()
                .expect("recording dest published lock")
                .insert(key.to_string(), staged);
            Ok(PutResult {
                key: key.to_string(),
                bytes_written,
                etag: None,
                sha256: None,
                ..Default::default()
            })
        }

        async fn abort_stage(
            &self,
            key: &str,
            commit_token: &str,
        ) -> std::result::Result<(), bookclerk_plugin_sdk::PluginError> {
            self.staged
                .lock()
                .expect("recording dest staged lock")
                .remove(&(key.to_string(), commit_token.to_string()));
            Ok(())
        }
    }

    #[tokio::test]
    async fn lost_fence_cancels_commit_before_inner_publish() {
        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let created = store
            .enqueue_job(bookclerk_library::EnqueueJobSpec {
                kind: bookclerk_library::JobKind::PluginCopy,
                payload: bookclerk_library::JobPayload {
                    plugin_id: Some("local".into()),
                    source_key: Some("from".into()),
                    dest_key: Some("to".into()),
                    trigger: bookclerk_library::JobTrigger::Api,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = created else {
            panic!("expected created");
        };
        let claimed = store
            .claim_next_job(
                bookclerk_library::JobResourceClass::Network,
                "worker-commit",
                60,
            )
            .await
            .unwrap()
            .expect("claim");
        let fence = claimed.fence().expect("fence");
        let cancel = Arc::new(AtomicBool::new(false));
        let inner = Arc::new(RecordingDest::new());
        let dest = FencedDestination {
            inner: Arc::clone(&inner) as Arc<dyn Destination>,
            cancel: Arc::clone(&cancel),
            library: Some((store.clone(), fence.clone())),
            commit_hold: None,
        };
        dest.put(
            "library/title.m4b",
            Box::pin(std::io::Cursor::new(b"staged-bytes".to_vec())),
            WriteOptions {
                commit_token: Some("tok".into()),
                stage_only: true,
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();
        let sink = FencedProgress {
            cancel: Arc::clone(&cancel),
            library: Some((store.clone(), fence.clone())),
        };
        sink.report(90.0, "committing").await.unwrap();

        let model = bookclerk_library::entities::jobs::Entity::find_by_id(&id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let mut am: bookclerk_library::entities::jobs::ActiveModel = model.into();
        am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
            (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
        ));
        sea_orm::ActiveModelTrait::update(am, store.db())
            .await
            .unwrap();
        assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);
        let _next = store
            .claim_next_job(
                bookclerk_library::JobResourceClass::Network,
                "worker-new",
                60,
            )
            .await
            .unwrap()
            .expect("reclaim claim");

        let err = dest.commit("library/title.m4b", "tok").await.unwrap_err();
        assert_eq!(err.wire_str(), "cancelled");
        assert!(cancel.load(Ordering::SeqCst));
        assert!(
            inner
                .published
                .lock()
                .expect("recording dest published lock")
                .is_empty(),
            "commit that observes a lost fence must not call inner publish"
        );
        assert!(
            inner
                .staged
                .lock()
                .expect("recording dest staged lock")
                .contains_key(&("library/title.m4b".into(), "tok".into())),
            "staged object remains unpublished"
        );
    }

    #[tokio::test]
    async fn lost_fence_cancels_commit_after_post_check_barrier() {
        let store = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let created = store
            .enqueue_job(bookclerk_library::EnqueueJobSpec {
                kind: bookclerk_library::JobKind::PluginCopy,
                payload: bookclerk_library::JobPayload {
                    plugin_id: Some("local".into()),
                    source_key: Some("from".into()),
                    dest_key: Some("to".into()),
                    trigger: bookclerk_library::JobTrigger::Api,
                    ..Default::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        let bookclerk_library::EnqueueOutcome::Created { id } = created else {
            panic!("expected created");
        };
        let claimed = store
            .claim_next_job(
                bookclerk_library::JobResourceClass::Network,
                "worker-commit-barrier",
                60,
            )
            .await
            .unwrap()
            .expect("claim");
        let fence = claimed.fence().expect("fence");
        let cancel = Arc::new(AtomicBool::new(false));
        let inner = Arc::new(RecordingDest::new());
        let hold = Arc::new(CommitHold {
            after_fence: Notify::new(),
            release: Notify::new(),
        });
        let dest = FencedDestination {
            inner: Arc::clone(&inner) as Arc<dyn Destination>,
            cancel: Arc::clone(&cancel),
            library: Some((store.clone(), fence.clone())),
            commit_hold: Some(Arc::clone(&hold)),
        };
        dest.put(
            "library/title.m4b",
            Box::pin(std::io::Cursor::new(b"staged-bytes".to_vec())),
            WriteOptions {
                commit_token: Some("tok".into()),
                stage_only: true,
                ..WriteOptions::default()
            },
        )
        .await
        .unwrap();

        let mut commit = std::pin::pin!(dest.commit("library/title.m4b", "tok"));
        let mut passed_fence = std::pin::pin!(hold.after_fence.notified());
        tokio::select! {
            biased;
            () = &mut passed_fence => {}
            result = &mut commit => {
                panic!("commit finished before post-fence barrier: {result:?}");
            }
        }

        let model = bookclerk_library::entities::jobs::Entity::find_by_id(&id)
            .one(store.db())
            .await
            .unwrap()
            .unwrap();
        let mut am: bookclerk_library::entities::jobs::ActiveModel = model.into();
        am.lease_expires_at = sea_orm::ActiveValue::Set(Some(
            (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
        ));
        sea_orm::ActiveModelTrait::update(am, store.db())
            .await
            .unwrap();
        assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);
        let _next = store
            .claim_next_job(
                bookclerk_library::JobResourceClass::Network,
                "worker-new-barrier",
                60,
            )
            .await
            .unwrap()
            .expect("reclaim claim");

        hold.release.notify_waiters();
        let err = commit.await.unwrap_err();
        assert_eq!(err.wire_str(), "cancelled");
        assert!(cancel.load(Ordering::SeqCst));
        assert!(
            inner
                .published
                .lock()
                .expect("recording dest published lock")
                .is_empty(),
            "commit that observes a lost fence after the first check must not call inner publish"
        );
        assert!(
            inner
                .staged
                .lock()
                .expect("recording dest staged lock")
                .contains_key(&("library/title.m4b".into(), "tok".into())),
            "staged object remains unpublished"
        );
    }

    #[test]
    fn scalar_get_rejects_size_mismatches_before_trusting_the_body() {
        assert!(reject_opened_above_cap(0, 4).is_ok());
        assert!(reject_scalar_length_mismatch(0, 0).is_ok());
        assert!(matches!(
            reject_scalar_length_mismatch(0, 3),
            Err(StorageError::Integrity(_))
        ));
        assert!(matches!(
            reject_scalar_length_mismatch(4, 2),
            Err(StorageError::Integrity(_))
        ));
        assert!(matches!(
            reject_scalar_length_mismatch(4, 9),
            Err(StorageError::Integrity(_))
        ));
        assert!(matches!(
            reject_opened_above_cap(8, 4),
            Err(StorageError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn malformed_digest_is_not_downgraded_to_unknown() {
        let mut meta = ObjectMetadata {
            key: "book.m4b".into(),
            size: 4,
            ..ObjectMetadata::default()
        };
        assert!(meta_to_probe(meta.clone())
            .unwrap()
            .meta
            .sha256_hex
            .is_none());
        meta.sha256 = Some(Vec::new());
        assert!(meta_to_probe(meta.clone())
            .unwrap()
            .meta
            .sha256_hex
            .is_none());
        meta.sha256 = Some(vec![1, 2, 3]);
        assert!(meta_to_probe(meta.clone()).is_err());
        meta.sha256 = Some(vec![9u8; 32]);
        let probe = meta_to_probe(meta).unwrap();
        assert_eq!(probe.meta.sha256_hex.as_deref().map(str::len), Some(64));
        assert!(bookclerk_storage::sha256_field_from_raw(Some(&[1, 2, 3])).is_err());
        assert!(bookclerk_storage::sha256_field_from_raw(None)
            .unwrap()
            .is_none());
        assert!(bookclerk_storage::sha256_field_from_raw(Some(&[]))
            .unwrap()
            .is_none());
        let raw = [7u8; 32];
        assert!(bookclerk_storage::sha256_field_from_raw(Some(&raw))
            .unwrap()
            .is_some());
    }
}
