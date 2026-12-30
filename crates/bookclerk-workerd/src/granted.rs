//! Host-granted HTTP reverse channel for workerd isolates: `JobRunner.job`
//! streams (`Source` / `Destination` / `ProgressSink`), the job's
//! `Cancellation` long poll (`/cancel`), named database sessions
//! (`/db/execute`, `/db/execute-streamed`), and the `EVENTS` outbox binding
//! (`/events/publish`, `/events/read`), the `NOTIFY` binding
//! (`/notify/raise`), `[[metrics.datasets]]` bindings (`/metrics/write`,
//! parsed in [`crate::granted_metrics`]), the `AI` binding (`/ai/run`), and the `SOCKETS` broker binding
//! (`/sockets/*`, parsed in [`crate::granted_sockets`]).
//!
//! HTTP accept/read/write runs on the multi-thread runtime (`tokio::spawn`) so
//! it is not starved by the Cap'n Proto vat `LocalSet`. Stub calls stay on the
//! vat thread via a command channel.

#![allow(clippy::missing_docs_in_private_items)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use anyhow::{bail, Context as _, Result};
use bookclerk_plugin_abi::decode_execute_request_bytes;
use bookclerk_plugin_abi::{
    authorize_guest_sql_policy, canonical_execute_request_hash, encoded_execute_request_bytes,
    guest_statement_kind, validate_guest_execute_request, GuestSqlPolicy, LimitExceeded,
    PluginError,
};
use bookclerk_plugin_abi::{
    encode_execute_stream_error, encoded_db_capabilities_reply_bytes,
    encoded_execute_result_reply_bytes, AiRunOk, AiRunParams, AiRunner, Cancellation, Destination,
    EventPublisher, EventReadPage, EventReadRequest, ExecuteStream, ExecuteStreamLimits,
    GuestDatabase, KvDeleteOk, KvGetOk, KvListOk, KvListOptions, KvNamespace, KvPutOk,
    KvPutOptions, MetricsDataset, NotificationRaiser, NotifyRaiseParams, NotifyRaised,
    NotifyReportParams, NotifyReported, ObjectMetadata, Origin, PluginEvent, ProgressSink,
    PublishOk, QueueProducer, QueueSendMessage, QueueSendOk, Sockets, Source, Webhooks,
    WriteOptions, MAX_EVENT_PAYLOAD_BYTES, MAX_LIST_PAGE, MAX_SCALAR_BYTES,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::granted_activity::MAX_ACTIVITY_ROUTE_BODY_BYTES;
use crate::granted_library::{
    is_binding_path, parse_binding_call, run_binding_call, BindingCall, BindingGrant,
};
use crate::granted_sockets::{
    parse_socket_call, socket_reply_json, SocketCall, SocketReply, MAX_SOCKET_ROUTE_BODY_BYTES,
    SOCKET_ROUTE_OPS,
};
use crate::granted_webhooks::{
    parse_webhook_call, webhook_reply_json, WebhookCall, WebhookReply,
    MAX_WEBHOOK_ROUTE_BODY_BYTES, WEBHOOK_ROUTE_OPS,
};

use crate::granted_http::{
    body_framing, declared_content_length_over_cap, declared_content_length_past_cap,
    parse_request_head, query_param, transfer_encoding_is_chunked, BodyError, BodyReader,
    FramingError, HeadError, HeadParse, RequestHead, MAX_HEAD_BYTES,
};

/// Largest `/events/publish` request body: a base64 payload at
/// [`MAX_EVENT_PAYLOAD_BYTES`] plus the envelope fields.
pub const MAX_EVENT_PUBLISH_BODY_BYTES: u32 = MAX_EVENT_PAYLOAD_BYTES * 2 + 8 * 1024;

/// Largest `/notify/raise` request body: a raise of up to
/// `maxNotificationFields` fields at their caps with every character
/// JSON-escaped to two bytes (about 70 KiB), plus the envelope.
pub const MAX_NOTIFY_RAISE_BODY_BYTES: u32 = 128 * 1024;

/// Largest `/notify/report` request body: `maxNotifyReports` reports with
/// ids of ordinary length. Longer ids fit in several calls.
pub const MAX_NOTIFY_REPORT_BODY_BYTES: u32 = 256 * 1024;

/// Largest `/ai/run` request body. The largest ordinary run is speech to
/// text: `maxAiSpeechAudioBytes` of audio is 2.56 MB as base64, plus its
/// hints. `maxAiEmbedTexts` texts at `maxAiEmbedTextBytes` each is 1 MiB
/// of text, and ordinary prose grows little as JSON; a run made mostly of
/// characters that JSON escapes to several bytes can pass the cap and is
/// refused with 413; split it.
pub const MAX_AI_RUN_BODY_BYTES: u32 = 3 * 1024 * 1024;

/// Largest `/events/read` request body: a cursor plus up to `maxListPage`
/// event types.
pub const MAX_EVENT_READ_BODY_BYTES: u32 = 64 * 1024;

/// Largest `/kv/*` request body: one base64 value at `maxKvValueBytes` plus
/// key, metadata, and framing.
const MAX_KV_BODY_BYTES: u32 = (bookclerk_plugin_abi::MAX_KV_VALUE_BYTES * 4).div_ceil(3)
    + bookclerk_plugin_abi::MAX_KV_KEY_BYTES
    + bookclerk_plugin_abi::MAX_KV_METADATA_BYTES
    + 1024;

/// Largest `/queues/send` request body: a `sendBatch` of base64 bodies. The
/// host producer still caps every message at [`MAX_EVENT_PAYLOAD_BYTES`] and
/// every batch at `maxListPage`; this only bounds the read.
pub const MAX_QUEUE_SEND_BODY_BYTES: u32 = 4 * 1024 * 1024;

/// How long one `GET /cancel` long poll waits before answering `204` so the
/// isolate re-arms; short enough that a dropped isolate cannot pin the
/// cancellation stub for long.
pub const CANCEL_POLL_WINDOW: std::time::Duration = std::time::Duration::from_secs(20);

/// Interval at which the `/cancel` long poll re-checks the host stub.
const CANCEL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// One grant token's host stubs (vat-thread only): a `JobRunner.job`
/// invocation, a `MediaDownloader.downloadMedia` sink, a named database binding,
/// or an `EVENTS` publisher.
pub struct GrantedSlot {
    /// Host-granted input source.
    pub input: Option<Box<dyn Source>>,
    /// Host-granted output destination. Shared, so several `PUT /put`
    /// requests on one grant may stream at once (a media downloader puts each
    /// image as it arrives).
    pub output: Option<Rc<dyn Destination>>,
    /// Progress sink.
    pub progress: Option<Box<dyn ProgressSink>>,
    /// Host cancellation stub behind the `/cancel` long poll.
    pub cancel: Option<Box<dyn Cancellation>>,
    /// Absolute expiry; dispatch fails closed after this instant.
    pub expires: std::time::Instant,
    /// Whether `open` is permitted on this grant.
    pub allow_open: bool,
    /// Whether `put` is permitted on this grant.
    pub allow_put: bool,
    /// Whether `progress` is permitted on this grant.
    pub allow_progress: bool,
    /// Host-mediated typed SQL session, when this invocation is granted one.
    pub database: Option<Rc<dyn GuestDatabase>>,
    /// Whether `execute` is permitted on this grant.
    pub allow_database: bool,
    /// Host-issued table/column/function allowlist for guest SQL.
    pub sql_policy: GuestSqlPolicy,
    /// Negotiated `maxRequestBytes`. Zero is fail-closed (empty body
    /// only), never unlimited; grants with a database must store `1..=MAX_SCALAR_BYTES`.
    pub max_request_bytes: u32,
    /// Host outbox publisher, when this grant carries the `EVENTS` binding.
    pub events: Option<Rc<dyn EventPublisher>>,
    /// Host queue producer, when this grant is one `[[queues.producers]]`
    /// binding.
    pub queue: Option<Rc<dyn QueueProducer>>,
    /// Host KV namespace, when this grant is one `[[kv_namespaces]]` binding.
    pub kv: Option<Rc<dyn KvNamespace>>,
    /// Host bucket, when this grant is one `[[buckets]]` binding. The host
    /// already confines it to the operator's prefix.
    pub bucket: Option<Rc<dyn Destination>>,
    /// Host dataset, when this grant is one `[[metrics.datasets]]` binding.
    pub metrics_dataset: Option<Rc<dyn MetricsDataset>>,
    /// Host socket broker, when this grant is the `SOCKETS` binding.
    pub sockets: Option<Rc<dyn Sockets>>,
    /// Host webhook store, when this grant is the `WEBHOOKS` binding.
    pub webhooks: Option<Rc<dyn Webhooks>>,
    /// Host stubs of the `LIBRARY`, `ACTIVITY`, `DISCOVER` and `PATRONS`
    /// bindings, when this grant is theirs.
    pub bindings: Option<BindingGrant>,
    /// Host notification router entry, when this grant is the `NOTIFY`
    /// binding.
    pub notify: Option<Rc<dyn NotificationRaiser>>,
    /// The library, when this grant is a relay ingress plugin's `ORIGIN`
    /// binding.
    pub origin: Option<Rc<dyn Origin>>,
    /// Host model router entry, when this grant is the `AI` binding.
    pub ai: Option<Rc<dyn AiRunner>>,
}

impl GrantedSlot {
    /// A grant that only reaches the library over `/origin/fetch` (no
    /// streams, no database, no events, no KV, no sockets).
    #[must_use]
    pub fn origin_only(origin: Rc<dyn Origin>, expires: std::time::Instant) -> Self {
        Self {
            origin: Some(origin),
            ..Self::sockets_free(expires)
        }
    }

    /// A grant that only reaches the `[bindings]` calls: `/library/*`,
    /// `/activity/*`, `/discover/*` and `/patrons/*` (no streams, no database, no events, no KV, no sockets).
    #[must_use]
    pub fn bindings_only(bindings: BindingGrant, expires: std::time::Instant) -> Self {
        Self {
            bindings: Some(bindings),
            ..Self::sockets_free(expires)
        }
    }

    /// A grant that reaches nothing: the base the narrow constructors fill.
    fn sockets_free(expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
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
        }
    }

    /// A grant that only reaches the instance's socket broker over
    /// `/sockets/*` (no streams, no database, no events, no KV).
    #[must_use]
    pub fn sockets_only(sockets: Rc<dyn Sockets>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: None,
            kv: None,
            bucket: None,
            metrics_dataset: None,
            sockets: Some(sockets),
            webhooks: None,
            bindings: None,
            notify: None,
            origin: None,
            ai: None,
        }
    }

    /// A grant that only reaches the instance's webhook store over
    /// `/webhooks/*` (no streams, no database, no events, no KV).
    #[must_use]
    pub fn webhooks_only(webhooks: Rc<dyn Webhooks>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: None,
            kv: None,
            bucket: None,
            metrics_dataset: None,
            sockets: None,
            webhooks: Some(webhooks),
            bindings: None,
            notify: None,
            origin: None,
            ai: None,
        }
    }

    /// A grant that only reaches one KV namespace over `/kv/*` (no streams,
    /// no database, no events).
    #[must_use]
    pub fn kv_only(kv: Rc<dyn KvNamespace>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: None,
            kv: Some(kv),
            bucket: None,
            metrics_dataset: None,
            sockets: None,
            webhooks: None,
            bindings: None,
            notify: None,
            origin: None,
            ai: None,
        }
    }

    /// A grant that only reaches one bucket over `/bucket/*` (no source,
    /// progress, database, events or KV).
    #[must_use]
    pub fn bucket_only(bucket: Rc<dyn Destination>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: None,
            kv: None,
            bucket: Some(bucket),
            metrics_dataset: None,
            sockets: None,
            webhooks: None,
            bindings: None,
            notify: None,
            origin: None,
            ai: None,
        }
    }

    /// A grant that only writes data points to one dataset over
    /// `/metrics/write` (no source, progress, database, events or KV).
    #[must_use]
    pub fn metrics_only(dataset: Rc<dyn MetricsDataset>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: None,
            kv: None,
            bucket: None,
            metrics_dataset: Some(dataset),
            sockets: None,
            webhooks: None,
            bindings: None,
            notify: None,
            origin: None,
            ai: None,
        }
    }

    /// A grant that only streams bodies into one host destination over
    /// `PUT /put` (no source, progress, database, events or KV).
    #[must_use]
    pub fn output_only(output: Rc<dyn Destination>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: Some(output),
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: true,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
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
        }
    }

    /// A grant that only answers the `GET /cancel` long poll for one host
    /// cancellation probe (a cron fire's).
    #[must_use]
    pub fn cancel_only(cancel: Box<dyn Cancellation>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: Some(cancel),
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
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
        }
    }

    /// A grant that only sends into one queue (no streams, no database).
    #[must_use]
    pub fn queue_only(producer: Rc<dyn QueueProducer>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: Some(producer),
            kv: None,
            bucket: None,
            metrics_dataset: None,
            sockets: None,
            origin: None,
            webhooks: None,
            bindings: None,
            notify: None,
            ai: None,
        }
    }

    /// A grant that only raises notifications over `/notify/raise` (no
    /// streams, no database, no events).
    #[must_use]
    pub fn notify_only(notify: Rc<dyn NotificationRaiser>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: None,
            queue: None,
            kv: None,
            bucket: None,
            metrics_dataset: None,
            sockets: None,
            webhooks: None,
            bindings: None,
            notify: Some(notify),
            origin: None,
            ai: None,
        }
    }

    /// A grant that only runs models over `/ai/run` (no streams, no
    /// database, no events).
    #[must_use]
    pub fn ai_only(ai: Rc<dyn AiRunner>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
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
            ai: Some(ai),
        }
    }

    /// A copy of a binding-only grant for one invocation, sharing its host
    /// bindings, so the copy can be revoked on its own (a cron fire's
    /// bindings end with the fire, or when the host cancels it).
    ///
    /// # Arguments
    ///
    /// * `expires` - Expiry of the copy; the earlier of this and the
    ///   original's expiry applies.
    ///
    /// # Returns
    ///
    /// `None` for a grant that holds per-invocation capabilities (a source,
    /// a progress sink or a cancellation probe), which are never shared.
    #[must_use]
    pub fn invocation_copy(&self, expires: std::time::Instant) -> Option<Self> {
        if self.input.is_some() || self.progress.is_some() || self.cancel.is_some() {
            return None;
        }
        Some(Self {
            input: None,
            output: self.output.clone(),
            progress: None,
            cancel: None,
            expires: expires.min(self.expires),
            allow_open: self.allow_open,
            allow_put: self.allow_put,
            allow_progress: self.allow_progress,
            database: self.database.clone(),
            allow_database: self.allow_database,
            sql_policy: self.sql_policy.clone(),
            max_request_bytes: self.max_request_bytes,
            events: self.events.clone(),
            queue: self.queue.clone(),
            kv: self.kv.clone(),
            bucket: self.bucket.clone(),
            metrics_dataset: self.metrics_dataset.clone(),
            sockets: self.sockets.clone(),
            webhooks: self.webhooks.clone(),
            bindings: self.bindings.clone(),
            notify: self.notify.clone(),
            origin: self.origin.clone(),
            ai: self.ai.clone(),
        })
    }

    /// A grant that only publishes events (no streams, no database).
    #[must_use]
    pub fn events_only(events: Rc<dyn EventPublisher>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: 0,
            events: Some(events),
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
        }
    }

    /// A grant that only reaches one named plugin database over
    /// `/db/execute` (no streams, no events). The host-side binding session
    /// enforces the binding-owned scope; the broker defers to it.
    #[must_use]
    pub fn database_only(database: Rc<dyn GuestDatabase>, expires: std::time::Instant) -> Self {
        Self {
            input: None,
            output: None,
            progress: None,
            cancel: None,
            expires,
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: Some(database),
            allow_database: true,
            sql_policy: GuestSqlPolicy::host_authoritative(),
            max_request_bytes: MAX_SCALAR_BYTES,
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
        }
    }
}

/// Invocation-id → granted stubs.
pub type GrantedTable = Rc<RefCell<HashMap<String, GrantedSlot>>>;

enum GrantedCmd {
    Open {
        invocation: String,
        key: String,
        resp: oneshot::Sender<Result<OpenOk, String>>,
    },
    Put {
        invocation: String,
        key: String,
        options: WriteOptions,
        /// Body chunks; an `Err` means the guest's body broke mid-stream and
        /// the destination must discard the partial write.
        body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
        resp: oneshot::Sender<Result<PutOk, String>>,
    },
    Progress {
        invocation: String,
        percent: f32,
        message: String,
        resp: oneshot::Sender<Result<(), String>>,
    },
    /// Long poll: resolves `Ok(true)` once the host cancels, `Ok(false)` when
    /// the window elapses first.
    CancelPoll {
        invocation: String,
        resp: oneshot::Sender<Result<bool, String>>,
    },
    Execute {
        invocation: String,
        request_bytes: Vec<u8>,
        resp: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    /// `POST /db/execute-streamed`: the same typed batch answered as
    /// `ExecuteStreamFrame`s, so a result may grow to the session's streamed
    /// budget instead of one inline reply.
    ExecuteStreamed {
        invocation: String,
        request_bytes: Vec<u8>,
        /// The frames, read by the connection as the guest takes them.
        resp: oneshot::Sender<Result<ExecuteStream, String>>,
    },
    /// `env.<QUEUE>.send` / `sendBatch`: every message with its own delay
    /// applied, `delay_seconds` for the rest.
    QueueSend {
        invocation: String,
        messages: Vec<QueueSendMessage>,
        delay_seconds: u32,
        resp: oneshot::Sender<Result<QueueSendOk, PluginError>>,
    },
    AtomicBudget {
        invocation: String,
        resp: oneshot::Sender<Result<u32, String>>,
    },
    /// `GET /db/limits`: the granted session's negotiated `DbCapabilities`
    /// as an encoded `DbCapabilitiesReply`.
    Limits {
        invocation: String,
        resp: oneshot::Sender<Result<Vec<u8>, (u16, String)>>,
    },
    /// `env.ORIGIN.fetch` through the grant: the checked head and the
    /// request body as it arrives.
    OriginFetch {
        invocation: String,
        request: bookclerk_plugin_abi::origin::CheckedOriginRequest,
        body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
        resp: oneshot::Sender<Result<origin_route::OriginOpened, PluginError>>,
    },
    /// `env.ORIGIN.connect` through the grant: the checked upgrade head and
    /// the socket's initial attachment.
    OriginConnect {
        invocation: String,
        request: bookclerk_plugin_abi::origin::CheckedOriginRequest,
        attachment: Vec<u8>,
        resp: oneshot::Sender<Result<bookclerk_plugin_abi::OriginConnected, PluginError>>,
    },
    /// `env.SOCKETS` calls through the grant.
    Sockets {
        invocation: String,
        call: SocketCall,
        resp: oneshot::Sender<Result<SocketReply, PluginError>>,
    },
    /// `env.WEBHOOKS` calls through the grant.
    Webhooks {
        invocation: String,
        call: WebhookCall,
        resp: oneshot::Sender<Result<WebhookReply, PluginError>>,
    },
    /// A `[bindings]` call through the grant.
    Binding {
        /// Grant the isolate presented.
        invocation: String,
        /// The checked call.
        call: BindingCall,
        /// Where the host's answer goes.
        resp: oneshot::Sender<Result<Vec<u8>, PluginError>>,
    },
    /// `POST /bucket/{head,list,delete}` through a bucket grant.
    BucketCall {
        /// Grant the isolate presented.
        invocation: String,
        /// The checked call.
        call: crate::granted_bucket::BucketCall,
        /// The reply as JSON, or the typed error.
        resp: oneshot::Sender<Result<serde_json::Value, PluginError>>,
    },
    /// `GET /bucket/get` through a bucket grant.
    BucketGet {
        /// Grant the isolate presented.
        invocation: String,
        /// Checked key inside the bucket.
        key: bookclerk_plugin_abi::bucket::BucketKey,
        /// Byte range, when the guest asked for one.
        range: Option<bookclerk_plugin_abi::ByteRange>,
        /// The metadata and streamed body, or the typed error.
        resp: oneshot::Sender<Result<OpenOk, PluginError>>,
    },
    /// `PUT /bucket/put` through a bucket grant.
    BucketPut {
        /// Grant the isolate presented.
        invocation: String,
        /// Checked key inside the bucket.
        key: bookclerk_plugin_abi::bucket::BucketKey,
        /// Content type and declared length.
        options: WriteOptions,
        /// Body chunks; an `Err` means the guest's body broke mid-stream.
        body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
        /// The written object, or the typed error.
        resp: oneshot::Sender<Result<PutOk, PluginError>>,
    },
    /// `env.<KV>.get` / `put` / `delete` / `list` through the grant.
    Kv {
        invocation: String,
        call: KvCall,
        resp: oneshot::Sender<Result<KvReply, PluginError>>,
    },
    Publish {
        invocation: String,
        event: PluginEvent,
        resp: oneshot::Sender<Result<PublishOk, PluginError>>,
    },
    /// `env.NOTIFY.raise` through the grant.
    Notify {
        /// Grant the isolate presented.
        invocation: String,
        /// The raise, parsed but not yet checked.
        params: NotifyRaiseParams,
        /// Where the raised id or the typed error goes.
        resp: oneshot::Sender<Result<NotifyRaised, PluginError>>,
    },
    /// `env.NOTIFY.report` through the grant.
    NotifyReport {
        /// Grant the isolate presented.
        invocation: String,
        /// The delivery reports, parsed but not yet checked.
        params: NotifyReportParams,
        /// Where the tally or the typed error goes.
        resp: oneshot::Sender<Result<NotifyReported, PluginError>>,
    },
    /// `env.<BINDING>.writeDataPoint` through a dataset grant.
    MetricsWrite {
        /// Grant the isolate presented.
        invocation: String,
        /// The points, parsed and checked.
        points: Vec<bookclerk_plugin_abi::DataPoint>,
        /// Where the count or the typed error goes.
        resp: oneshot::Sender<Result<bookclerk_plugin_abi::DataPointsWritten, PluginError>>,
    },
    /// `env.AI.run` through the grant.
    Ai {
        /// Grant the isolate presented.
        invocation: String,
        /// The run, parsed but not yet checked.
        params: Box<AiRunParams>,
        /// Where the output or the typed error goes.
        resp: oneshot::Sender<Result<AiRunOk, PluginError>>,
    },
    /// `env.EVENTS.read` through the grant.
    ReadEvents {
        /// Grant the isolate presented.
        invocation: String,
        /// The guest's read request, parsed but not yet validated.
        request: EventReadRequest,
        /// Where the page or the typed error goes.
        resp: oneshot::Sender<Result<EventReadPage, PluginError>>,
    },
}

/// One KV call carried on `POST /kv/<op>`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum KvCall {
    /// `POST /kv/get`.
    Get {
        /// Key to read.
        key: String,
    },
    /// `POST /kv/put`; `value` is base64.
    Put {
        /// Key to write.
        key: String,
        /// Value bytes.
        #[serde(default, with = "bookclerk_plugin_abi::json_bytes::b64")]
        value: Vec<u8>,
        /// Expiration and metadata.
        #[serde(default)]
        options: KvPutOptions,
    },
    /// `POST /kv/delete`.
    Delete {
        /// Key to delete.
        key: String,
    },
    /// `POST /kv/list`.
    List {
        /// Prefix, cursor, and page size.
        #[serde(default)]
        options: KvListOptions,
    },
}

/// Success payload of one [`KvCall`], serialized as the route's JSON body.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum KvReply {
    /// `get` result.
    Get(KvGetOk),
    /// `put` result.
    Put(KvPutOk),
    /// `delete` result.
    Delete(KvDeleteOk),
    /// `list` result.
    List(KvListOk),
}

struct OpenOk {
    meta: ObjectMetadata,
    body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
}

struct PutOk {
    key: String,
    bytes_written: u64,
    etag: Option<String>,
}

/// Starts the Send HTTP accept loop and the vat-thread command dispatcher.
///
/// Must be called from a `LocalSet` (dispatcher is `spawn_local`).
pub fn spawn_granted<L>(listener: L, token: String, table: GrantedTable)
where
    L: GrantedListener + Send + 'static,
    L::Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (tx, rx) = mpsc::channel(32);
    tokio::task::spawn_local(dispatch_granted(rx, table));
    tokio::spawn(async move {
        if let Err(err) = serve_granted_http(listener, token, tx).await {
            tracing::warn!(error = %err, "granted server exited");
        }
    });
}

async fn dispatch_granted(mut rx: mpsc::Receiver<GrantedCmd>, table: GrantedTable) {
    while let Some(cmd) = rx.recv().await {
        let table = Rc::clone(&table);
        tokio::task::spawn_local(async move {
            match cmd {
                GrantedCmd::Open {
                    invocation,
                    key,
                    resp,
                } => {
                    let _ = resp.send(dispatch_open(&table, invocation, key).await);
                }
                GrantedCmd::Put {
                    invocation,
                    key,
                    options,
                    body_rx,
                    resp,
                } => {
                    let _ =
                        resp.send(dispatch_put(&table, invocation, key, options, body_rx).await);
                }
                GrantedCmd::Progress {
                    invocation,
                    percent,
                    message,
                    resp,
                } => {
                    let _ =
                        resp.send(dispatch_progress(&table, invocation, percent, message).await);
                }
                GrantedCmd::CancelPoll { invocation, resp } => {
                    let _ = resp
                        .send(dispatch_cancel_poll(&table, invocation, CANCEL_POLL_WINDOW).await);
                }
                GrantedCmd::Execute {
                    invocation,
                    request_bytes,
                    resp,
                } => {
                    let _ = resp.send(dispatch_execute(&table, invocation, request_bytes).await);
                }
                GrantedCmd::ExecuteStreamed {
                    invocation,
                    request_bytes,
                    resp,
                } => {
                    let _ =
                        resp.send(open_execute_streamed(&table, invocation, request_bytes).await);
                }
                GrantedCmd::AtomicBudget { invocation, resp } => {
                    let _ = resp.send(dispatch_atomic_budget(&table, invocation));
                }
                GrantedCmd::Limits { invocation, resp } => {
                    let _ = resp.send(dispatch_limits(&table, invocation).await);
                }
                GrantedCmd::Publish {
                    invocation,
                    event,
                    resp,
                } => {
                    let _ = resp.send(dispatch_publish(&table, invocation, event).await);
                }
                GrantedCmd::Notify {
                    invocation,
                    params,
                    resp,
                } => {
                    let _ = resp.send(dispatch_notify(&table, invocation, params).await);
                }
                GrantedCmd::NotifyReport {
                    invocation,
                    params,
                    resp,
                } => {
                    let _ = resp.send(dispatch_notify_report(&table, invocation, params).await);
                }
                GrantedCmd::MetricsWrite {
                    invocation,
                    points,
                    resp,
                } => {
                    let _ = resp.send(dispatch_metrics_write(&table, invocation, points).await);
                }
                GrantedCmd::Ai {
                    invocation,
                    params,
                    resp,
                } => {
                    let _ = resp.send(dispatch_ai(&table, invocation, *params).await);
                }
                GrantedCmd::ReadEvents {
                    invocation,
                    request,
                    resp,
                } => {
                    let _ = resp.send(dispatch_read_events(&table, invocation, request).await);
                }
                GrantedCmd::QueueSend {
                    invocation,
                    messages,
                    delay_seconds,
                    resp,
                } => {
                    let _ = resp.send(
                        dispatch_queue_send(&table, invocation, messages, delay_seconds).await,
                    );
                }
                GrantedCmd::Kv {
                    invocation,
                    call,
                    resp,
                } => {
                    let _ = resp.send(dispatch_kv(&table, invocation, call).await);
                }
                GrantedCmd::BucketCall {
                    invocation,
                    call,
                    resp,
                } => {
                    let _ = resp.send(dispatch_bucket_call(&table, invocation, call).await);
                }
                GrantedCmd::BucketGet {
                    invocation,
                    key,
                    range,
                    resp,
                } => {
                    let _ = resp.send(dispatch_bucket_get(&table, invocation, key, range).await);
                }
                GrantedCmd::BucketPut {
                    invocation,
                    key,
                    options,
                    body_rx,
                    resp,
                } => {
                    let _ = resp
                        .send(dispatch_bucket_put(&table, invocation, key, options, body_rx).await);
                }
                GrantedCmd::Sockets {
                    invocation,
                    call,
                    resp,
                } => {
                    let _ = resp.send(dispatch_sockets(&table, invocation, call).await);
                }
                GrantedCmd::OriginFetch {
                    invocation,
                    request,
                    body_rx,
                    resp,
                } => {
                    // The library may take a while to answer; serve other
                    // grants meanwhile.
                    let table = Rc::clone(&table);
                    tokio::task::spawn_local(async move {
                        let _ = resp.send(
                            origin_route::dispatch(&table, invocation, request, body_rx).await,
                        );
                    });
                }
                GrantedCmd::OriginConnect {
                    invocation,
                    request,
                    attachment,
                    resp,
                } => {
                    let table = Rc::clone(&table);
                    tokio::task::spawn_local(async move {
                        let _ = resp.send(
                            origin_route::dispatch_connect(&table, invocation, request, attachment)
                                .await,
                        );
                    });
                }
                GrantedCmd::Webhooks {
                    invocation,
                    call,
                    resp,
                } => {
                    let _ = resp.send(dispatch_webhooks(&table, invocation, call).await);
                }
                GrantedCmd::Binding {
                    invocation,
                    call,
                    resp,
                } => {
                    // A change waits for the library; other grants go on.
                    let table = Rc::clone(&table);
                    tokio::task::spawn_local(async move {
                        let _ = resp.send(dispatch_binding(&table, invocation, call).await);
                    });
                }
            }
        });
    }
}

/// `env.<QUEUE>.send` / `sendBatch` through the grant: the slot must carry a
/// producer; the host producer applies the per-message size cap and stamps
/// `source`.
async fn dispatch_queue_send(
    table: &GrantedTable,
    invocation: String,
    messages: Vec<QueueSendMessage>,
    delay_seconds: u32,
) -> Result<QueueSendOk, PluginError> {
    let producer = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.queue
            .clone()
            .ok_or_else(|| PluginError::forbidden("queue not granted"))?
    };
    if messages.is_empty() {
        return Err(PluginError::invalid_params(
            "send requires at least one message",
        ));
    }
    if messages.len() > MAX_LIST_PAGE as usize {
        return Err(PluginError::payload_too_large(format!(
            "queue send batch of {} exceeds {MAX_LIST_PAGE}",
            messages.len()
        )));
    }
    if let Some(len) = messages
        .iter()
        .map(|m| m.body.len())
        .find(|len| *len > MAX_EVENT_PAYLOAD_BYTES as usize)
    {
        return Err(PluginError::payload_too_large(format!(
            "queue message body of {len} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}"
        )));
    }
    producer.send_batch(messages, delay_seconds).await
}

/// `env.<KV>.*` through the grant: the slot must carry a namespace. The ABI
/// client applies the key / value / metadata caps; the host store applies
/// the namespace's own limits.
async fn dispatch_kv(
    table: &GrantedTable,
    invocation: String,
    call: KvCall,
) -> Result<KvReply, PluginError> {
    let kv = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.kv
            .clone()
            .ok_or_else(|| PluginError::forbidden("kv not granted"))?
    };
    Ok(match call {
        KvCall::Get { key } => KvReply::Get(kv.get(key).await?),
        KvCall::Put {
            key,
            value,
            options,
        } => KvReply::Put(kv.put(key, value, options).await?),
        KvCall::Delete { key } => KvReply::Delete(kv.delete(key).await?),
        KvCall::List { options } => KvReply::List(kv.list(options).await?),
    })
}

/// The bucket a grant carries, after the same revocation and expiry checks
/// every granted route makes.
fn granted_bucket(
    table: &GrantedTable,
    invocation: &str,
) -> Result<Rc<dyn Destination>, PluginError> {
    let mut table = table.borrow_mut();
    let slot = table
        .get_mut(invocation)
        .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
    if slot.expires <= std::time::Instant::now() {
        table.remove(invocation);
        return Err(PluginError::forbidden("grant expired"));
    }
    slot.bucket
        .clone()
        .ok_or_else(|| PluginError::forbidden("bucket not granted"))
}

/// `env.<BUCKET>.head` / `list` / `delete` through the grant. The key was
/// checked when it was parsed; the host checks it again before it joins
/// the operator's prefix.
async fn dispatch_bucket_call(
    table: &GrantedTable,
    invocation: String,
    call: crate::granted_bucket::BucketCall,
) -> Result<serde_json::Value, PluginError> {
    use crate::granted_bucket::BucketCall;
    let bucket = granted_bucket(table, &invocation)?;
    let encode = |value: Result<serde_json::Value, serde_json::Error>| {
        value.map_err(|err| PluginError::internal(format!("bucket reply: {err}")))
    };
    match call {
        BucketCall::Head(key) => {
            let object = bucket.head(key.as_str()).await?;
            encode(serde_json::to_value(object))
                .map(|object| serde_json::json!({ "object": object }))
        }
        BucketCall::List(options) => encode(serde_json::to_value(bucket.list(options).await?)),
        BucketCall::Delete(key) => {
            bucket.delete(key.as_str()).await?;
            Ok(serde_json::json!({}))
        }
    }
}

/// `env.<BUCKET>.get` through the grant: the object's metadata and its
/// body streamed in 64 KiB chunks.
async fn dispatch_bucket_get(
    table: &GrantedTable,
    invocation: String,
    key: bookclerk_plugin_abi::bucket::BucketKey,
    range: Option<bookclerk_plugin_abi::ByteRange>,
) -> Result<OpenOk, PluginError> {
    let bucket = granted_bucket(table, &invocation)?;
    let read = bucket.get(key.as_str(), range).await?;
    let (tx, rx) = mpsc::channel(4);
    let mut body = read.body;
    tokio::task::spawn_local(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match body.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(buf[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err.to_string())).await;
                    break;
                }
            }
        }
    });
    Ok(OpenOk {
        meta: read.meta,
        body_rx: rx,
    })
}

/// `env.<BUCKET>.put` through the grant: the body streams to the host as
/// it arrives; nothing is spooled here.
async fn dispatch_bucket_put(
    table: &GrantedTable,
    invocation: String,
    key: bookclerk_plugin_abi::bucket::BucketKey,
    options: WriteOptions,
    body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
) -> Result<PutOk, PluginError> {
    let bucket = granted_bucket(table, &invocation)?;
    let body: Pin<Box<dyn AsyncRead + Send>> = Box::pin(ChannelReader {
        rx: body_rx,
        buf: Vec::new(),
    });
    let put = bucket.put(key.as_str(), body, options).await?;
    Ok(PutOk {
        key: put.key,
        bytes_written: put.bytes_written,
        etag: put.etag,
    })
}

/// `env.SOCKETS` through the grant: the slot must carry the instance's socket
/// broker. The call was checked when it was parsed; the host checks it again.
async fn dispatch_sockets(
    table: &GrantedTable,
    invocation: String,
    call: SocketCall,
) -> Result<SocketReply, PluginError> {
    let sockets = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.sockets
            .clone()
            .ok_or_else(|| PluginError::forbidden("sockets not granted"))?
    };
    Ok(match call {
        SocketCall::Connect(request) => SocketReply::Connected(sockets.connect(request).await?),
        SocketCall::Send { socket, frame } => {
            sockets.send(socket, frame).await?;
            SocketReply::Done
        }
        SocketCall::Close {
            socket,
            code,
            reason,
        } => {
            sockets.close(socket, code, reason).await?;
            SocketReply::Done
        }
        SocketCall::SetAttachment { socket, attachment } => {
            sockets.set_attachment(socket, attachment).await?;
            SocketReply::Done
        }
        SocketCall::List => SocketReply::Listed(sockets.list().await?),
        SocketCall::SetHeartbeat { socket, heartbeat } => {
            sockets.set_heartbeat(socket, heartbeat).await?;
            SocketReply::Done
        }
    })
}

/// `env.WEBHOOKS` through the grant: the slot must carry the instance's
/// webhook store. The call was checked when it was parsed; the host checks it
/// again.
async fn dispatch_webhooks(
    table: &GrantedTable,
    invocation: String,
    call: WebhookCall,
) -> Result<WebhookReply, PluginError> {
    let webhooks = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.webhooks
            .clone()
            .ok_or_else(|| PluginError::forbidden("webhooks not granted"))?
    };
    Ok(match call {
        WebhookCall::Url(name) => WebhookReply::Url(webhooks.url(name).await?),
        WebhookCall::Pull(request) => WebhookReply::Pulled(webhooks.pull(request).await?),
        WebhookCall::Ack(request) => {
            webhooks.ack(request).await?;
            WebhookReply::Done
        }
    })
}

/// A `[bindings]` call through the grant: the slot must carry
/// the binding the call is for. The call was checked when it was parsed; the
/// host checks it again, and its scope.
async fn dispatch_binding(
    table: &GrantedTable,
    invocation: String,
    call: BindingCall,
) -> Result<Vec<u8>, PluginError> {
    let grant = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.bindings
            .clone()
            .ok_or_else(|| PluginError::forbidden("bindings not granted"))?
    };
    run_binding_call(&grant, call).await
}

/// `EVENTS.publish` through the grant: the slot must carry a publisher and
/// the payload must fit `maxEventPayloadBytes`; the host publisher applies the
/// producer allowlist and forces `source` / `accountId`.
async fn dispatch_publish(
    table: &GrantedTable,
    invocation: String,
    event: PluginEvent,
) -> Result<PublishOk, PluginError> {
    let events = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.events
            .clone()
            .ok_or_else(|| PluginError::forbidden("events not granted"))?
    };
    if event.payload.len() > MAX_EVENT_PAYLOAD_BYTES as usize {
        return Err(PluginError::payload_too_large(format!(
            "event payload of {} bytes exceeds {MAX_EVENT_PAYLOAD_BYTES}",
            event.payload.len()
        )));
    }
    events.publish(event).await
}

/// The `NOTIFY` binding of a live grant.
///
/// # Errors
///
/// `forbidden` when the grant is unknown, expired or carries no `NOTIFY`.
fn granted_notify(
    table: &GrantedTable,
    invocation: &str,
) -> Result<Rc<dyn NotificationRaiser>, PluginError> {
    let mut table = table.borrow_mut();
    let slot = table
        .get_mut(invocation)
        .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
    if slot.expires <= std::time::Instant::now() {
        table.remove(invocation);
        return Err(PluginError::forbidden("grant expired"));
    }
    slot.notify
        .clone()
        .ok_or_else(|| PluginError::forbidden("notify not granted"))
}

/// `NOTIFY.raise` through the grant: the slot must carry the `NOTIFY`
/// binding, and the raise must pass
/// [`bookclerk_plugin_abi::notifications::check_raise_params`] before the
/// host's router sees it.
async fn dispatch_notify(
    table: &GrantedTable,
    invocation: String,
    params: NotifyRaiseParams,
) -> Result<NotifyRaised, PluginError> {
    let notify = granted_notify(table, &invocation)?;
    bookclerk_plugin_abi::notifications::check_raise_params(&params)?;
    notify.raise(params).await
}

/// `NOTIFY.report` through the grant: the slot must carry the `NOTIFY`
/// binding, and the reports must pass
/// [`bookclerk_plugin_abi::notifications::check_report_params`] before the
/// host's delivery log sees them.
async fn dispatch_notify_report(
    table: &GrantedTable,
    invocation: String,
    params: NotifyReportParams,
) -> Result<NotifyReported, PluginError> {
    let notify = granted_notify(table, &invocation)?;
    bookclerk_plugin_abi::notifications::check_report_params(&params)?;
    notify.report(params).await
}

/// `writeDataPoints` through the grant: the slot must carry one dataset
/// binding, live and unexpired.
async fn dispatch_metrics_write(
    table: &GrantedTable,
    invocation: String,
    points: Vec<bookclerk_plugin_abi::DataPoint>,
) -> Result<bookclerk_plugin_abi::DataPointsWritten, PluginError> {
    let dataset = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.metrics_dataset
            .clone()
            .ok_or_else(|| PluginError::forbidden("metrics dataset not granted"))?
    };
    dataset.write_data_points(points).await
}

/// `AI.run` through the grant: the slot must carry the `AI` binding, and
/// the run must pass
/// [`bookclerk_plugin_abi::ai::check_binding_run_params`] before the
/// host's model router sees it.
async fn dispatch_ai(
    table: &GrantedTable,
    invocation: String,
    params: AiRunParams,
) -> Result<AiRunOk, PluginError> {
    let ai = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.ai
            .clone()
            .ok_or_else(|| PluginError::forbidden("ai not granted"))?
    };
    bookclerk_plugin_abi::ai::check_binding_run_params(&params)?;
    ai.run(params).await
}

/// `EVENTS.read` through the grant: the slot must carry an `EVENTS`
/// binding; the host publisher validates the request and scopes the read.
async fn dispatch_read_events(
    table: &GrantedTable,
    invocation: String,
    request: EventReadRequest,
) -> Result<EventReadPage, PluginError> {
    let events = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| PluginError::forbidden("unknown or revoked grant"))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err(PluginError::forbidden("grant expired"));
        }
        slot.events
            .clone()
            .ok_or_else(|| PluginError::forbidden("events not granted"))?
    };
    events.read(request).await
}

/// Parses a `/events/read` body: the JSON form of [`EventReadRequest`]
/// ([`bookclerk_plugin_abi::parse_event_read_json`]). Bounds and consent are
/// checked later by the host publisher
/// ([`bookclerk_plugin_abi::validate_event_read_request`]).
///
/// # Errors
///
/// Returns `invalid_params` when the body is not that JSON object.
pub fn parse_event_read_body(body: &[u8]) -> Result<EventReadRequest, PluginError> {
    bookclerk_plugin_abi::parse_event_read_json(body)
}

fn take_slot_source(table: &GrantedTable, invocation: &str) -> Result<Box<dyn Source>, String> {
    let mut table = table.borrow_mut();
    let slot = table
        .get_mut(invocation)
        .ok_or_else(|| "unknown or revoked grant".to_string())?;
    if slot.expires <= std::time::Instant::now() {
        table.remove(invocation);
        return Err("grant expired".into());
    }
    if !slot.allow_open {
        return Err("open not permitted on this grant".into());
    }
    slot.input
        .take()
        .ok_or_else(|| "source already in use".to_string())
}

async fn dispatch_open(
    table: &GrantedTable,
    invocation: String,
    key: String,
) -> Result<OpenOk, String> {
    let input = take_slot_source(table, &invocation)?;
    let opened = input.open(&key).await.map_err(|err| err.to_string())?;
    {
        let mut table = table.borrow_mut();
        if let Some(slot) = table.get_mut(&invocation) {
            slot.input = Some(input);
        }
    }
    let (tx, rx) = mpsc::channel(4);
    let mut body = opened.body;
    tokio::task::spawn_local(async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match body.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(buf[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err.to_string())).await;
                    break;
                }
            }
        }
    });
    Ok(OpenOk {
        meta: opened.meta,
        body_rx: rx,
    })
}

async fn dispatch_put(
    table: &GrantedTable,
    invocation: String,
    key: String,
    options: WriteOptions,
    body_rx: mpsc::Receiver<Result<Vec<u8>, String>>,
) -> Result<PutOk, String> {
    let output = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| "unknown or revoked grant".to_string())?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err("grant expired".into());
        }
        if !slot.allow_put {
            return Err("put not permitted on this grant".into());
        }
        slot.output
            .clone()
            .ok_or_else(|| "put not permitted on this grant".to_string())?
    };
    let body: Pin<Box<dyn AsyncRead + Send>> = Box::pin(ChannelReader {
        rx: body_rx,
        buf: Vec::new(),
    });
    let put = output
        .put(&key, body, options)
        .await
        .map_err(|err| err.to_string())?;
    Ok(PutOk {
        key: put.key,
        bytes_written: put.bytes_written,
        etag: put.etag,
    })
}

async fn dispatch_progress(
    table: &GrantedTable,
    invocation: String,
    percent: f32,
    message: String,
) -> Result<(), String> {
    let progress = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| "unknown or revoked grant".to_string())?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err("grant expired".into());
        }
        if !slot.allow_progress {
            return Err("progress not permitted on this grant".into());
        }
        slot.progress
            .take()
            .ok_or_else(|| "progress already in use".to_string())?
    };
    progress
        .report(percent, &message)
        .await
        .map_err(|err| err.to_string())?;
    {
        let mut table = table.borrow_mut();
        if let Some(slot) = table.get_mut(&invocation) {
            slot.progress = Some(progress);
        }
    }
    Ok(())
}

/// Polls the host `Cancellation` stub until it fires or the window elapses.
/// A failed poll is an error (never "not cancelled"), matching the fail-closed
/// contract of [`Cancellation::poll`].
async fn dispatch_cancel_poll(
    table: &GrantedTable,
    invocation: String,
    window: std::time::Duration,
) -> Result<bool, String> {
    let cancel = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| "unknown or revoked grant".to_string())?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err("grant expired".into());
        }
        slot.cancel
            .take()
            .ok_or_else(|| "cancellation not granted or already being polled".to_string())?
    };
    let deadline = tokio::time::Instant::now() + window;
    let outcome = loop {
        match cancel.poll().await {
            Err(err) => break Err(err.to_string()),
            Ok(true) => break Ok(true),
            Ok(false) => {}
        }
        if tokio::time::Instant::now() >= deadline {
            break Ok(false);
        }
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    };
    {
        let mut table = table.borrow_mut();
        if let Some(slot) = table.get_mut(&invocation) {
            slot.cancel = Some(cancel);
        }
    }
    outcome
}

fn dispatch_atomic_budget(table: &GrantedTable, invocation: String) -> Result<u32, String> {
    let mut table = table.borrow_mut();
    let slot = table
        .get_mut(&invocation)
        .ok_or_else(|| "unknown or revoked grant".to_string())?;
    if slot.expires <= std::time::Instant::now() {
        table.remove(&invocation);
        return Err("grant expired".into());
    }
    if !slot.allow_database {
        return Err("database not permitted on this grant".into());
    }
    if slot.database.is_none() {
        return Err("database not granted".into());
    }
    Ok(slot.max_request_bytes)
}

/// Answers `GET /db/limits` with the granted session's `DbCapabilities`.
///
/// Authorization failures (unknown grant, no database) are `401` with the
/// same strings `dispatch_execute` uses; a session that cannot answer
/// `limits` encodes its `PluginError` in the reply so the guest sees the
/// typed code, and a reply the channel cannot encode is `500`.
async fn dispatch_limits(
    table: &GrantedTable,
    invocation: String,
) -> Result<Vec<u8>, (u16, String)> {
    let db = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| (401, "unknown or revoked grant".to_string()))?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err((401, "grant expired".into()));
        }
        if !slot.allow_database {
            return Err((401, "database not permitted on this grant".into()));
        }
        slot.database
            .clone()
            .ok_or_else(|| (401, "database not granted".to_string()))?
    };
    let outcome = db.limits().await;
    encoded_db_capabilities_reply_bytes(outcome).map_err(|err| (500, err.to_string()))
}

/// Authorizes a guest typed batch on the granted HTTP path.
///
/// # Errors
///
/// Returns [`PluginError::invalid_params`] when the SQL is outside the guest
/// grammar and [`PluginError::limit_exceeded`] (`maxRequestBytes`) when the
/// encoded request exceeds `max_bytes`.
fn authorize_granted_request(
    req: &mut bookclerk_plugin_abi::ExecuteRequest,
    max_bytes: u32,
    policy: &GuestSqlPolicy,
) -> Result<(), PluginError> {
    validate_guest_execute_request(req)?;
    authorize_guest_sql_policy(req, policy)?;
    // The host session desugars before it stamps and checks the canonical
    // hash, so the broker hashes the same request: hashed as written, a
    // statement the desugaring rewrites (`ORDER BY` null placement, `/` and
    // `%` by zero) would reach the session with a hash it cannot reproduce.
    // A retry token the SDK minted over the request as it sent it is still
    // accepted: that form names the same desugared request.
    let as_sent = if req.request_hash.is_empty() {
        None
    } else {
        canonical_execute_request_hash(req).ok()
    };
    bookclerk_plugin_abi::desugar_execute_request(req);
    for stmt in &mut req.statements {
        stmt.kind = guest_statement_kind(&stmt.sql);
    }
    if req.operation_id.is_empty() {
        req.operation_id = format!("{:032x}", rand::random::<u128>());
    }
    let computed = canonical_execute_request_hash(req)?;
    if !req.request_hash.is_empty()
        && req.request_hash != computed
        && as_sent.as_deref() != Some(req.request_hash.as_str())
    {
        return Err(PluginError::invalid_params(
            "retry token requestHash does not match the canonical request",
        ));
    }
    req.request_hash = computed;
    if max_bytes > 0 {
        let n = encoded_execute_request_bytes(req)?.len();
        if n > max_bytes as usize {
            return Err(PluginError::limit_exceeded(LimitExceeded::new(
                "maxRequestBytes",
                u64::from(max_bytes),
                u64::try_from(n).unwrap_or(u64::MAX),
            )));
        }
    }
    Ok(())
}

async fn dispatch_execute(
    table: &GrantedTable,
    invocation: String,
    request_bytes: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let mut req = decode_execute_request_bytes(&request_bytes).map_err(|err| err.to_string())?;
    let (db, cap, policy) = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| "unknown or revoked grant".to_string())?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err("grant expired".into());
        }
        if !slot.allow_database {
            return Err("database not permitted on this grant".into());
        }
        let db = slot
            .database
            .clone()
            .ok_or_else(|| "database not granted".to_string())?;
        (db, slot.max_request_bytes, slot.sql_policy.clone())
    };
    if let Err(err) = authorize_granted_request(&mut req, cap, &policy) {
        return encoded_execute_result_reply_bytes(Err(err)).map_err(|err| err.to_string());
    }
    let outcome = db.execute(req).await;
    encoded_execute_result_reply_bytes(outcome).map_err(|err| err.to_string())
}

/// Authorizes and runs one typed batch as `GuestDatabase.executeStreamed`.
///
/// Every outcome is answered as stream frames: the session's frames when it
/// streams, or an `err` frame carrying its refusal, an authorization
/// failure, or `unsupported` from a session that does not stream. The
/// frames are collected in memory (they are bounded by the session's
/// streamed budget) so the HTTP reply can carry a content length.
///
/// # Errors
///
/// Returns the reason when the grant is unknown, expired or has no
/// database, when the request bytes do not decode, or when a frame cannot
/// be encoded.
/// Opens `POST /db/execute-streamed` on the grant's database: the frames
/// as the adapter produces them, validated frame by frame
/// ([`ExecuteStream::validated`]), so the connection relays a read as it
/// arrives instead of collecting it. A refusal before the stream opens is
/// one `Err` frame.
///
/// # Errors
///
/// A grant that is unknown, revoked, expired or without its database.
async fn open_execute_streamed(
    table: &GrantedTable,
    invocation: String,
    request_bytes: Vec<u8>,
) -> Result<ExecuteStream, String> {
    let error_frame = |err: &PluginError| {
        encode_execute_stream_error(err)
            .map(ExecuteStream::inline)
            .map_err(|err| err.to_string())
    };
    let mut req = decode_execute_request_bytes(&request_bytes).map_err(|err| err.to_string())?;
    let (db, cap, policy) = {
        let mut table = table.borrow_mut();
        let slot = table
            .get_mut(&invocation)
            .ok_or_else(|| "unknown or revoked grant".to_string())?;
        if slot.expires <= std::time::Instant::now() {
            table.remove(&invocation);
            return Err("grant expired".into());
        }
        if !slot.allow_database {
            return Err("database not permitted on this grant".into());
        }
        let db = slot
            .database
            .clone()
            .ok_or_else(|| "database not granted".to_string())?;
        (db, slot.max_request_bytes, slot.sql_policy.clone())
    };
    if let Err(err) = authorize_granted_request(&mut req, cap, &policy) {
        return error_frame(&err);
    }
    let limits = match db.limits().await {
        Ok(caps) => ExecuteStreamLimits::from_capabilities(&caps),
        Err(err) => return error_frame(&err),
    };
    match db.execute_streamed(req).await {
        Ok(stream) => Ok(stream.validated(limits)),
        Err(err) => error_frame(&err),
    }
}

/// Relays `stream` as a chunked HTTP body, one chunk per read, so the guest
/// receives each frame as it arrives and a guest that stops reading stops
/// the adapter through the socket's backpressure.
///
/// # Errors
///
/// A write to the guest failed, or the stream broke; either way the
/// connection closes and the guest's decoder sees a truncated stream.
async fn write_stream_chunked<W>(writer: &mut W, stream: ExecuteStream) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer
        .write_all(
            b"HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\n\
              transfer-encoding: chunked\r\nconnection: close\r\n\r\n",
        )
        .await?;
    match stream.into_body() {
        bookclerk_plugin_abi::ExecuteStreamBody::Inline(bytes) => {
            write_chunk(writer, &bytes).await?;
        }
        bookclerk_plugin_abi::ExecuteStreamBody::Reader(mut reader) => {
            let mut buf = vec![0_u8; STREAM_RELAY_CHUNK_BYTES];
            loop {
                let n = reader.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                write_chunk(writer, &buf[..n]).await?;
                writer.flush().await?;
            }
        }
    }
    writer.write_all(b"0\r\n\r\n").await?;
    writer.flush().await?;
    Ok(())
}

/// Largest chunk [`write_stream_chunked`] reads at once.
const STREAM_RELAY_CHUNK_BYTES: usize = 64 * 1024;

/// Writes one HTTP chunk (nothing for an empty slice, which would end the
/// body).
async fn write_chunk<W>(writer: &mut W, bytes: &[u8]) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    if bytes.is_empty() {
        return Ok(());
    }
    writer
        .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
        .await?;
    writer.write_all(bytes).await?;
    writer.write_all(b"\r\n").await?;
    Ok(())
}

/// [`open_execute_streamed`] read to the end, for tests that check the
/// frames whole.
#[cfg(test)]
async fn dispatch_execute_streamed(
    table: &GrantedTable,
    invocation: String,
    request_bytes: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let stream = open_execute_streamed(table, invocation, request_bytes).await?;
    match stream.into_body() {
        bookclerk_plugin_abi::ExecuteStreamBody::Inline(bytes) => Ok(bytes),
        bookclerk_plugin_abi::ExecuteStreamBody::Reader(mut reader) => {
            let mut out = Vec::new();
            reader
                .read_to_end(&mut out)
                .await
                .map_err(|err| err.to_string())?;
            Ok(out)
        }
    }
}

/// Adapts the granted `/put` body channel to `AsyncRead` for the destination.
///
/// A closed channel is end of body; an `Err` chunk (the HTTP pump hit a
/// framing or chunk error, or the guest hung up early) becomes a read error so
/// the destination fails the write instead of publishing a truncated object.
struct ChannelReader {
    /// Body chunks from the HTTP side, or the reason the body broke.
    rx: mpsc::Receiver<Result<Vec<u8>, String>>,
    /// Bytes of the current chunk not yet handed to the reader.
    buf: Vec<u8>,
}

impl AsyncRead for ChannelReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.buf.is_empty() {
            match self.rx.poll_recv(cx) {
                Poll::Ready(Some(Ok(chunk))) => self.buf = chunk,
                Poll::Ready(Some(Err(reason))) => {
                    return Poll::Ready(Err(std::io::Error::other(reason)));
                }
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
        let n = self.buf.len().min(buf.remaining());
        buf.put_slice(&self.buf[..n]);
        self.buf.drain(..n);
        Poll::Ready(Ok(()))
    }
}

async fn serve_granted_http<L>(
    listener: L,
    token: String,
    cmds: mpsc::Sender<GrantedCmd>,
) -> Result<()>
where
    L: GrantedListener,
    L::Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    tracing::info!("granted HTTP reverse channel listening");
    loop {
        let stream = match listener.accept().await {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(error = %err, "granted accept failed");
                continue;
            }
        };
        let token = token.clone();
        let cmds = cmds.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_conn(stream, &token, cmds).await {
                tracing::warn!(error = %err, "granted HTTP request failed");
            }
        });
    }
}

/// Accept loop abstraction (unix or tcp).
pub trait GrantedListener {
    /// Accepted connection type.
    type Stream;
    /// Accept one connection.
    fn accept(&self) -> impl std::future::Future<Output = Result<Self::Stream>> + Send;
}

#[cfg(unix)]
impl GrantedListener for tokio::net::UnixListener {
    type Stream = tokio::net::UnixStream;
    async fn accept(&self) -> Result<Self::Stream> {
        Ok(self.accept().await?.0)
    }
}

#[cfg(unix)]
impl GrantedListener for crate::workerd_peer::WorkerdListener {
    type Stream = tokio::net::UnixStream;
    async fn accept(&self) -> Result<Self::Stream> {
        Ok(self.accept().await?)
    }
}

impl GrantedListener for tokio::net::TcpListener {
    type Stream = tokio::net::TcpStream;
    async fn accept(&self) -> Result<Self::Stream> {
        Ok(self.accept().await?.0)
    }
}

/// Isolate-wide `BRIDGE_TOKEN` must not claim a per-invocation grant slot.
fn grant_bearer_is_unusable(provided: &str, bridge_token: &str) -> bool {
    provided.is_empty() || provided == bridge_token
}

async fn handle_conn<S>(stream: S, token: &str, cmds: mpsc::Sender<GrantedCmd>) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = reader;
    let (method, path, headers, prefix) = match read_request_head(&mut reader).await {
        Ok(head) => head,
        Err(err) => {
            // A malformed head is the guest's mistake, not a host fault:
            // answer 400 so the isolate sees a response instead of a reset.
            if let Some(head_err) = err.downcast_ref::<HeadError>() {
                write_status(&mut writer, 400, &format!("malformed request: {head_err}")).await?;
                return Ok(());
            }
            return Err(err);
        }
    };
    tracing::debug!(method = %method, path = %path, "granted HTTP request");
    let auth = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    let (path_only, query) = path.split_once('?').unwrap_or((path.as_str(), ""));
    let key = query_param(query, "key").unwrap_or_default();
    let provided = auth
        .strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .unwrap_or("");
    // Per-invocation grant tokens are the capability. An isolate-wide
    // BRIDGE_TOKEN cannot claim another principal's live slot.
    if grant_bearer_is_unusable(provided, token) {
        write_status(&mut writer, 401, "unauthorized").await?;
        return Ok(());
    }
    let invocation = provided.to_string();

    if method == "GET" && path_only == "/open" {
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Open {
            invocation,
            key: key.clone(),
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let opened = resp_rx
            .await
            .context("granted open dropped")?
            .map_err(anyhow::Error::msg)?;
        let mut head = format!(
            "HTTP/1.1 200 OK\r\nconnection: close\r\nx-bookclerk-key: {}\r\nx-bookclerk-size: {}\r\ntransfer-encoding: chunked\r\n",
            opened.meta.key, opened.meta.size
        );
        if let Some(ct) = &opened.meta.content_type {
            head.push_str(&format!(
                "x-bookclerk-content-type: {ct}\r\ncontent-type: {ct}\r\n"
            ));
        }
        head.push_str("\r\n");
        writer.write_all(head.as_bytes()).await?;
        let mut body_rx = opened.body_rx;
        while let Some(chunk) = body_rx.recv().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(err) => {
                    tracing::warn!(error = %err, "granted source body failed; aborting HTTP body");
                    return Err(anyhow::anyhow!("granted source body failed: {err}"));
                }
            };
            if chunk.is_empty() {
                continue;
            }
            let hdr = format!("{:x}\r\n", chunk.len());
            writer.write_all(hdr.as_bytes()).await?;
            writer.write_all(&chunk).await?;
            writer.write_all(b"\r\n").await?;
        }
        writer.write_all(b"0\r\n\r\n").await?;
        writer.flush().await?;
        return Ok(());
    }

    if method == "PUT" && path_only == "/put" {
        // Refuse a body the channel cannot frame before the destination is
        // opened for it, so a bad request never costs a partial write.
        if let Err(err) = body_framing(&headers) {
            write_status(&mut writer, 400, &format!("malformed body: {err}")).await?;
            return Ok(());
        }
        let content_type = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone());
        let content_length = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse().ok());
        let (body_tx, body_rx) = mpsc::channel::<Result<Vec<u8>, String>>(4);
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Put {
            invocation,
            key,
            options: WriteOptions {
                content_type,
                content_length,
                sha256: None,
                commit_token: None,
                stage_only: false,
                ..Default::default()
            },
            body_rx,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let pumped = pump_http_body(&mut reader, &headers, prefix, &body_tx).await;
        if let Err(err) = &pumped {
            // Tell the destination the body broke so it discards the partial
            // write; a plain close would read as a clean end of body.
            let _ = body_tx.send(Err(err.to_string())).await;
        }
        drop(body_tx);
        let put = resp_rx.await.context("granted put dropped")?;
        if let Err(err) = pumped {
            let Some((status, reason)) = body_error_response(&err) else {
                return Err(err);
            };
            write_status(&mut writer, status, &reason).await?;
            return Ok(());
        }
        let put = put.map_err(anyhow::Error::msg)?;
        let json = serde_json::json!({
            "key": put.key,
            "bytesWritten": put.bytes_written,
            "etag": put.etag,
        });
        let payload = serde_json::to_vec(&json)?;
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            payload.len()
        );
        writer.write_all(resp.as_bytes()).await?;
        writer.write_all(&payload).await?;
        writer.flush().await?;
        return Ok(());
    }

    if method == "POST" && path_only == "/progress" {
        let rest = match read_content(&mut reader, &headers, prefix, 64 * 1024).await {
            Ok(body) => body,
            Err(err) => {
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        let value: serde_json::Value = serde_json::from_slice(&rest).unwrap_or_default();
        let percent = value
            .get("percent")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0) as f32;
        let message = value
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Progress {
            invocation,
            percent,
            message,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        resp_rx
            .await
            .context("granted progress dropped")?
            .map_err(anyhow::Error::msg)?;
        write_status(&mut writer, 200, "ok").await?;
        return Ok(());
    }

    if method == "GET" && path_only == "/cancel" {
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::CancelPoll {
            invocation,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted cancel poll dropped")? {
            Ok(true) => {
                let payload = br#"{"cancelled":true}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(payload).await?;
                writer.flush().await?;
            }
            Ok(false) => {
                writer
                    .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n")
                    .await?;
                writer.flush().await?;
            }
            Err(err) => {
                write_plugin_error(&mut writer, &PluginError::forbidden(err)).await?;
            }
        }
        return Ok(());
    }

    if method == "GET" && path_only == "/db/limits" {
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Limits {
            invocation,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let payload = match resp_rx.await.context("granted limits dropped")? {
            Ok(payload) => payload,
            Err((status, reason)) => {
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            payload.len()
        );
        writer.write_all(resp.as_bytes()).await?;
        writer.write_all(&payload).await?;
        writer.flush().await?;
        return Ok(());
    }

    if method == "POST" && (path_only == "/db/execute" || path_only == "/db/execute-streamed") {
        let streamed = path_only == "/db/execute-streamed";
        let (budget_tx, budget_rx) = oneshot::channel();
        cmds.send(GrantedCmd::AtomicBudget {
            invocation: invocation.clone(),
            resp: budget_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let cap = match budget_rx.await.context("granted budget dropped")? {
            Ok(cap) => cap,
            Err(_) => {
                write_status(&mut writer, 401, "unauthorized").await?;
                return Ok(());
            }
        };
        if let Some(declared) = declared_content_length_past_cap(&headers, cap) {
            write_status(&mut writer, 413, &request_too_large(cap, declared)).await?;
            return Ok(());
        }
        if transfer_encoding_is_chunked(&headers) {
            write_status(&mut writer, 400, "chunked execute bodies are not supported").await?;
            return Ok(());
        }
        let rest = match read_content(&mut reader, &headers, prefix, cap).await {
            Ok(body) => body,
            Err(err) => {
                if let Some(BodyError::TooLarge { used, .. }) = err.downcast_ref::<BodyError>() {
                    write_status(&mut writer, 413, &request_too_large(cap, *used)).await?;
                    return Ok(());
                }
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        if streamed {
            let (resp_tx, resp_rx) = oneshot::channel();
            cmds.send(GrantedCmd::ExecuteStreamed {
                invocation,
                request_bytes: rest,
                resp: resp_tx,
            })
            .await
            .context("granted dispatch closed")?;
            let stream = resp_rx
                .await
                .context("granted execute dropped")?
                .map_err(anyhow::Error::msg)?;
            return write_stream_chunked(&mut writer, stream).await;
        }
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Execute {
            invocation,
            request_bytes: rest,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let payload = resp_rx
            .await
            .context("granted execute dropped")?
            .map_err(anyhow::Error::msg)?;
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            payload.len()
        );
        writer.write_all(resp.as_bytes()).await?;
        writer.write_all(&payload).await?;
        writer.flush().await?;
        return Ok(());
    }

    if method == "POST" && path_only == "/events/publish" {
        if declared_content_length_over_cap(&headers, MAX_EVENT_PUBLISH_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_EVENT_PUBLISH_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let event: PluginEvent = match serde_json::from_slice(&rest) {
            Ok(event) => event,
            Err(err) => {
                write_plugin_error(
                    &mut writer,
                    &PluginError::invalid_params(format!("malformed event: {err}")),
                )
                .await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Publish {
            invocation,
            event,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted publish dropped")? {
            Ok(ok) => {
                let payload = serde_json::to_vec(&ok)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/ai/run" {
        if declared_content_length_over_cap(&headers, MAX_AI_RUN_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest = match read_content(&mut reader, &headers, prefix, MAX_AI_RUN_BODY_BYTES).await {
            Ok(body) => body,
            Err(err) => {
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        let params: AiRunParams = match serde_json::from_slice(&rest) {
            Ok(params) => params,
            Err(err) => {
                write_plugin_error(
                    &mut writer,
                    &PluginError::invalid_params(format!("malformed run: {err}")),
                )
                .await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Ai {
            invocation,
            params: Box::new(params),
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted ai dropped")? {
            Ok(ok) => {
                let payload = serde_json::to_vec(&ok)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/notify/raise" {
        if declared_content_length_over_cap(&headers, MAX_NOTIFY_RAISE_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_NOTIFY_RAISE_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let params: NotifyRaiseParams = match serde_json::from_slice(&rest) {
            Ok(params) => params,
            Err(err) => {
                write_plugin_error(
                    &mut writer,
                    &PluginError::invalid_params(format!("malformed raise: {err}")),
                )
                .await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Notify {
            invocation,
            params,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted notify dropped")? {
            Ok(ok) => {
                let payload = serde_json::to_vec(&ok)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/notify/report" {
        if declared_content_length_over_cap(&headers, MAX_NOTIFY_REPORT_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_NOTIFY_REPORT_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let params: NotifyReportParams = match serde_json::from_slice(&rest) {
            Ok(params) => params,
            Err(err) => {
                let err = PluginError::invalid_params(format!("malformed reports: {err}"));
                write_plugin_error(&mut writer, &err).await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::NotifyReport {
            invocation,
            params,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted notify dropped")? {
            Ok(ok) => write_json(&mut writer, &serde_json::to_value(&ok)?).await?,
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/metrics/write" {
        use crate::granted_metrics::{parse_data_points, MAX_METRICS_WRITE_BODY_BYTES};
        if declared_content_length_over_cap(&headers, MAX_METRICS_WRITE_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_METRICS_WRITE_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let points = match parse_data_points(&rest) {
            Ok(points) => points,
            Err(err) => {
                write_plugin_error(&mut writer, &err).await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::MetricsWrite {
            invocation,
            points,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted metrics write dropped")? {
            Ok(ok) => {
                let payload = serde_json::to_vec(&ok)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/events/read" {
        if declared_content_length_over_cap(&headers, MAX_EVENT_READ_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_EVENT_READ_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let request = match parse_event_read_body(&rest) {
            Ok(request) => request,
            Err(err) => {
                write_plugin_error(&mut writer, &err).await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::ReadEvents {
            invocation,
            request,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted event read dropped")? {
            Ok(page) => {
                let payload = serde_json::to_vec(&page)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/queues/send" {
        if declared_content_length_over_cap(&headers, MAX_QUEUE_SEND_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_QUEUE_SEND_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let send: QueueSendRequest = match serde_json::from_slice(&rest) {
            Ok(send) => send,
            Err(err) => {
                write_plugin_error(
                    &mut writer,
                    &PluginError::invalid_params(format!("malformed queue send: {err}")),
                )
                .await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::QueueSend {
            invocation,
            messages: send.messages,
            delay_seconds: send.delay_seconds,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted queue send dropped")? {
            Ok(ok) => {
                let payload = serde_json::to_vec(&ok)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if let Some(op) = path_only.strip_prefix("/bucket/") {
        return bucket_route(
            &mut reader,
            &mut writer,
            (&method, op, query),
            &headers,
            prefix,
            invocation,
            &cmds,
        )
        .await;
    }

    if method == "POST" && path_only.starts_with("/kv/") {
        let op = &path_only["/kv/".len()..];
        if !matches!(op, "get" | "put" | "delete" | "list") {
            write_status(&mut writer, 404, "not found").await?;
            return Ok(());
        }
        if declared_content_length_over_cap(&headers, MAX_KV_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest = match read_content(&mut reader, &headers, prefix, MAX_KV_BODY_BYTES).await {
            Ok(body) => body,
            Err(err) => {
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        // The op is the path; the body carries only that op's fields.
        let call: Result<KvCall, serde_json::Error> =
            serde_json::from_slice::<serde_json::Value>(&rest)
                .map(|body| serde_json::json!({ op: body }))
                .and_then(serde_json::from_value);
        let call = match call {
            Ok(call) => call,
            Err(err) => {
                write_plugin_error(
                    &mut writer,
                    &PluginError::invalid_params(format!("malformed kv {op}: {err}")),
                )
                .await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Kv {
            invocation,
            call,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted kv call dropped")? {
            Ok(ok) => {
                let payload = serde_json::to_vec(&ok)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only.starts_with("/sockets/") {
        let op = &path_only["/sockets/".len()..];
        if !SOCKET_ROUTE_OPS.contains(&op) {
            write_status(&mut writer, 404, "not found").await?;
            return Ok(());
        }
        if declared_content_length_over_cap(&headers, MAX_SOCKET_ROUTE_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_SOCKET_ROUTE_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let call = match parse_socket_call(op, &rest) {
            Ok(call) => call,
            Err(err) => {
                write_plugin_error(&mut writer, &err).await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Sockets {
            invocation,
            call,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted sockets call dropped")? {
            Ok(reply) => {
                let payload = socket_reply_json(&reply)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && path_only == "/origin/fetch" {
        return origin_route::serve(reader, &mut writer, headers, prefix, invocation, cmds).await;
    }
    if method == "POST" && path_only == "/origin/connect" {
        let cap = u32::try_from(bookclerk_plugin_abi::origin::MAX_ORIGIN_CONNECT_BODY_BYTES)
            .unwrap_or(u32::MAX);
        if declared_content_length_over_cap(&headers, cap) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let body = match read_content(&mut reader, &headers, prefix, cap).await {
            Ok(body) => body,
            Err(err) => {
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        return origin_route::serve_connect(&mut writer, &body, invocation, cmds).await;
    }
    if method == "POST" && path_only.starts_with("/webhooks/") {
        let op = &path_only["/webhooks/".len()..];
        if !WEBHOOK_ROUTE_OPS.contains(&op) {
            write_status(&mut writer, 404, "not found").await?;
            return Ok(());
        }
        if declared_content_length_over_cap(&headers, MAX_WEBHOOK_ROUTE_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let rest =
            match read_content(&mut reader, &headers, prefix, MAX_WEBHOOK_ROUTE_BODY_BYTES).await {
                Ok(body) => body,
                Err(err) => {
                    let Some((status, reason)) = body_error_response(&err) else {
                        return Err(err);
                    };
                    write_status(&mut writer, status, &reason).await?;
                    return Ok(());
                }
            };
        let call = match parse_webhook_call(op, &rest) {
            Ok(call) => call,
            Err(err) => {
                write_plugin_error(&mut writer, &err).await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Webhooks {
            invocation,
            call,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted webhooks call dropped")? {
            Ok(reply) => {
                let payload = webhook_reply_json(&reply)?;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    if method == "POST" && is_binding_path(path_only) {
        if declared_content_length_over_cap(&headers, MAX_ACTIVITY_ROUTE_BODY_BYTES) {
            write_status(&mut writer, 413, "payload too large").await?;
            return Ok(());
        }
        let cap = MAX_ACTIVITY_ROUTE_BODY_BYTES;
        let body = match read_content(&mut reader, &headers, prefix, cap).await {
            Ok(body) => body,
            Err(err) => {
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(&mut writer, status, &reason).await?;
                return Ok(());
            }
        };
        let call = match parse_binding_call(path_only, &body) {
            Some(Ok(call)) => call,
            None => {
                write_status(&mut writer, 404, "not found").await?;
                return Ok(());
            }
            Some(Err(err)) => {
                write_plugin_error(&mut writer, &err).await?;
                return Ok(());
            }
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::Binding {
            invocation,
            call,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        match resp_rx.await.context("granted binding call dropped")? {
            Ok(payload) => {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    payload.len()
                );
                writer.write_all(resp.as_bytes()).await?;
                writer.write_all(&payload).await?;
                writer.flush().await?;
            }
            Err(err) => write_plugin_error(&mut writer, &err).await?,
        }
        return Ok(());
    }

    write_status(&mut writer, 404, "not found").await?;
    Ok(())
}

/// A header value the channel may echo: visible ASCII and spaces only, so a
/// stored content type or etag can never split the response head.
fn echoable_header(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
}

/// Writes a `200` with a JSON body.
async fn write_json<S: AsyncWrite + Unpin>(
    stream: &mut S,
    value: &serde_json::Value,
) -> Result<()> {
    let payload = serde_json::to_vec(value)?;
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;
    Ok(())
}

/// Serves `/bucket/<op>` for a bucket grant: `POST` head, list and delete
/// with JSON bodies, `GET get` streaming the object out and `PUT put`
/// streaming the body in. Parsing lives in [`crate::granted_bucket`].
///
/// # Arguments
///
/// * `reader` / `writer` - The connection's halves.
/// * `(method, op, query)` - The request method, the path after
///   `/bucket/`, and the query text.
/// * `headers` / `prefix` - The parsed head and any body bytes read with it.
/// * `invocation` - The grant token the isolate presented.
/// * `cmds` - The vat-thread dispatcher.
///
/// # Errors
///
/// Socket failures and a closed dispatcher; guest mistakes are answered on
/// the connection instead.
async fn bucket_route<R, W>(
    reader: &mut R,
    writer: &mut W,
    (method, op, query): (&str, &str, &str),
    headers: &[(String, String)],
    prefix: Vec<u8>,
    invocation: String,
    cmds: &mpsc::Sender<GrantedCmd>,
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    use crate::granted_bucket::{
        parse_bucket_call, parse_bucket_query, BUCKET_JSON_OPS, MAX_BUCKET_ROUTE_BODY_BYTES,
    };
    if method == "POST" && BUCKET_JSON_OPS.contains(&op) {
        if declared_content_length_over_cap(headers, MAX_BUCKET_ROUTE_BODY_BYTES) {
            write_status(writer, 413, "payload too large").await?;
            return Ok(());
        }
        let body = match read_content(reader, headers, prefix, MAX_BUCKET_ROUTE_BODY_BYTES).await {
            Ok(body) => body,
            Err(err) => {
                let Some((status, reason)) = body_error_response(&err) else {
                    return Err(err);
                };
                write_status(writer, status, &reason).await?;
                return Ok(());
            }
        };
        let call = match parse_bucket_call(op, &body) {
            Ok(call) => call,
            Err(err) => return write_plugin_error(writer, &err).await,
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::BucketCall {
            invocation,
            call,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        return match resp_rx.await.context("granted bucket call dropped")? {
            Ok(value) => write_json(writer, &value).await,
            Err(err) => write_plugin_error(writer, &err).await,
        };
    }
    if method == "GET" && op == "get" {
        let (key, range) = match parse_bucket_query(query, true) {
            Ok(parsed) => parsed,
            Err(err) => return write_plugin_error(writer, &err).await,
        };
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::BucketGet {
            invocation,
            key,
            range,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let opened = match resp_rx.await.context("granted bucket get dropped")? {
            Ok(opened) => opened,
            Err(err) => return write_plugin_error(writer, &err).await,
        };
        let mut head = format!(
            "HTTP/1.1 200 OK\r\nconnection: close\r\nx-bookclerk-size: {}\r\ntransfer-encoding: chunked\r\n",
            opened.meta.size
        );
        if let Some(ct) = opened
            .meta
            .content_type
            .as_deref()
            .filter(|v| echoable_header(v))
        {
            head.push_str(&format!("x-bookclerk-content-type: {ct}\r\n"));
        }
        if let Some(etag) = opened.meta.etag.as_deref().filter(|v| echoable_header(v)) {
            head.push_str(&format!("x-bookclerk-etag: {etag}\r\n"));
        }
        if let Some(ms) = opened.meta.modified_at_ms {
            head.push_str(&format!("x-bookclerk-modified-at-ms: {ms}\r\n"));
        }
        head.push_str("\r\n");
        writer.write_all(head.as_bytes()).await?;
        let mut body_rx = opened.body_rx;
        while let Some(chunk) = body_rx.recv().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(err) => {
                    tracing::warn!(error = %err, "granted bucket body failed; aborting HTTP body");
                    return Err(anyhow::anyhow!("granted bucket body failed: {err}"));
                }
            };
            if chunk.is_empty() {
                continue;
            }
            writer
                .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                .await?;
            writer.write_all(&chunk).await?;
            writer.write_all(b"\r\n").await?;
        }
        writer.write_all(b"0\r\n\r\n").await?;
        writer.flush().await?;
        return Ok(());
    }
    if method == "PUT" && op == "put" {
        let key = match parse_bucket_query(query, false) {
            Ok((key, _)) => key,
            Err(err) => return write_plugin_error(writer, &err).await,
        };
        if let Err(err) = body_framing(headers) {
            write_status(writer, 400, &format!("malformed body: {err}")).await?;
            return Ok(());
        }
        let content_type = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone());
        let content_length = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse().ok());
        let (body_tx, body_rx) = mpsc::channel::<Result<Vec<u8>, String>>(4);
        let (resp_tx, resp_rx) = oneshot::channel();
        cmds.send(GrantedCmd::BucketPut {
            invocation,
            key,
            options: WriteOptions {
                content_type,
                content_length,
                ..Default::default()
            },
            body_rx,
            resp: resp_tx,
        })
        .await
        .context("granted dispatch closed")?;
        let mut resp_rx = resp_rx;
        // Watch the destination's reply while the body streams: one that
        // refuses early (not deployed, too large) is the answer at once,
        // without waiting for upload bytes that may be slow to come.
        let (pumped, early) = {
            let pump = pump_http_body(reader, headers, prefix, &body_tx);
            tokio::pin!(pump);
            tokio::select! {
                pumped = &mut pump => (pumped, None),
                reply = &mut resp_rx => match reply {
                    Ok(Err(refusal)) => return write_plugin_error(writer, &refusal).await,
                    // A write that finished before its body did: let the
                    // body run out, then answer with that result.
                    other => (pump.await, Some(other)),
                },
            }
        };
        if let Err(err) = &pumped {
            let _ = body_tx.send(Err(err.to_string())).await;
        }
        drop(body_tx);
        let put = match early {
            Some(reply) => reply,
            None => resp_rx.await,
        }
        .context("granted bucket put dropped")?;
        if let Err(err) = pumped {
            if let Some((status, reason)) = body_error_response(&err) {
                write_status(writer, status, &reason).await?;
                return Ok(());
            }
            // The destination refused before reading the whole body and
            // dropped its receiver: its typed refusal is the answer, not
            // the closed channel.
            return match put {
                Err(refusal) => write_plugin_error(writer, &refusal).await,
                Ok(_) => Err(err),
            };
        }
        return match put {
            Ok(put) => {
                write_json(
                    writer,
                    &serde_json::json!({
                        "key": put.key,
                        "bytesWritten": put.bytes_written,
                        "etag": put.etag,
                    }),
                )
                .await
            }
            Err(err) => write_plugin_error(writer, &err).await,
        };
    }
    write_status(writer, 404, "not found").await?;
    Ok(())
}

#[path = "granted_origin.rs"]
mod origin_route;

/// `POST /queues/send` body: one or more messages plus the batch delay.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueSendRequest {
    /// Messages in send order (base64 `body`, `contentType`, `delaySeconds`).
    messages: Vec<QueueSendMessage>,
    /// Delay for messages that carry none of their own.
    #[serde(default)]
    delay_seconds: u32,
}

/// HTTP status for a wire error code on the granted channel.
fn plugin_error_status(err: &PluginError) -> u16 {
    use bookclerk_plugin_abi::PluginErrorCode as C;
    match err.code {
        C::InvalidParams | C::InvalidCursor => 400,
        C::Unauthorized => 401,
        C::Forbidden | C::NetworkNotGranted => 403,
        C::NotFound => 404,
        C::Conflict | C::TransactionAborted => 409,
        C::PayloadTooLarge | C::LimitExceeded => 413,
        C::RateLimited => 429,
        C::Unsupported => 501,
        C::Unavailable | C::DeadlineExceeded | C::Cancelled => 503,
        C::Internal | C::OutcomeUnknown | C::Unknown => 500,
    }
}

/// `{ "error": { "code", "message", "details"? } }` with the matching HTTP
/// status; `details` is the error's detail object as JSON text, present only
/// when the error carries one.
async fn write_plugin_error<S: AsyncWrite + Unpin>(
    stream: &mut S,
    err: &PluginError,
) -> Result<()> {
    let payload = serde_json::to_vec(&plugin_error_body(err))?;
    let resp = format!(
        "HTTP/1.1 {} Error\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        plugin_error_status(err),
        payload.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;
    Ok(())
}

/// The JSON body [`write_plugin_error`] sends for `err`.
///
/// # Arguments
///
/// * `err` - The failure to report.
///
/// # Returns
///
/// `{ "error": { "code", "message" } }`, plus `details` (the detail object
/// as JSON text, the form the SDKs parse) when `err` carries one.
fn plugin_error_body(err: &PluginError) -> serde_json::Value {
    let mut error = serde_json::json!({ "code": err.wire_str(), "message": err.message });
    if let Some(details) = err.details.as_ref().filter(|d| !d.is_empty()) {
        if let (Some(obj), Ok(text)) = (error.as_object_mut(), serde_json::to_string(details)) {
            obj.insert("details".into(), serde_json::Value::String(text));
        }
    }
    serde_json::json!({ "error": error })
}

/// The `413` body for a `/db/execute` request past the grant's
/// `maxRequestBytes`: the canonical `limit_exceeded` message, so the SDKs
/// recover the typed record from the status line alone.
fn request_too_large(cap: u32, used: usize) -> String {
    LimitExceeded::new(
        "maxRequestBytes",
        u64::from(cap),
        u64::try_from(used).unwrap_or(u64::MAX),
    )
    .to_message()
}

/// The HTTP status a failed body read owes the guest, when the failure is the
/// guest's: `413` for a body over the route's cap, `400` for a body the channel
/// cannot frame or decode or that ended early. Host-side failures (socket
/// errors, a closed destination) return `None` and propagate.
fn body_error_response(err: &anyhow::Error) -> Option<(u16, String)> {
    if let Some(err) = err.downcast_ref::<BodyError>() {
        return Some(match err {
            BodyError::TooLarge { .. } => (413, "payload too large".to_string()),
            BodyError::Framing(_) | BodyError::Chunked(_) | BodyError::Truncated => {
                (400, format!("malformed body: {err}"))
            }
        });
    }
    err.downcast_ref::<FramingError>()
        .map(|err| (400, format!("malformed body: {err}")))
}

/// Streams a request body to the `/put` destination as framed by `headers`,
/// driving the sans-IO [`BodyReader`] from the socket.
///
/// # Errors
///
/// Returns the [`BodyError`] (downcastable) for a body the guest framed,
/// encoded or ended wrongly, or the I/O error from `stream`; the caller
/// reports the former to the guest via [`body_error_response`] and to the
/// destination as an `Err` chunk.
pub(crate) async fn pump_http_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    headers: &[(String, String)],
    prefix: Vec<u8>,
    body_tx: &mpsc::Sender<Result<Vec<u8>, String>>,
) -> Result<()> {
    let mut reader = BodyReader::new(headers)?;
    let mut input = prefix;
    let mut tmp = vec![0u8; 64 * 1024];
    loop {
        let mut out = Vec::new();
        let done = reader.push(&input, &mut out)?;
        if !out.is_empty() {
            body_tx
                .send(Ok(out))
                .await
                .context("granted put body closed")?;
        }
        if done {
            return Ok(());
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            reader.finish()?;
            return Ok(());
        }
        input = tmp[..n].to_vec();
    }
}

/// Reads the request head, returning it with whatever body bytes arrived in
/// the same reads.
///
/// The buffer is scanned for the terminating blank line only over bytes not
/// yet scanned, so a head arriving in small reads costs linear work; it is
/// parsed once, when terminated or once it exceeds [`MAX_HEAD_BYTES`].
///
/// # Errors
///
/// Returns a [`HeadError`] (downcastable) for a malformed or oversized head,
/// and an I/O or EOF error when the stream ends first.
async fn read_request_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<(String, String, Vec<(String, String)>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let mut scan_from = 0usize;
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            bail!("eof before request headers");
        }
        buf.extend_from_slice(&tmp[..n]);
        let terminated = buf[scan_from..].windows(4).any(|w| w == b"\r\n\r\n");
        if !terminated && buf.len() <= MAX_HEAD_BYTES {
            // Back up so a terminator split across reads is still seen.
            scan_from = buf.len().saturating_sub(3);
            continue;
        }
        match parse_request_head(&buf)? {
            HeadParse::Complete { head, consumed } => {
                let RequestHead {
                    method,
                    path,
                    headers,
                } = head;
                return Ok((method, path, headers, buf[consumed..].to_vec()));
            }
            HeadParse::Incomplete => bail!("request head exceeded {MAX_HEAD_BYTES} bytes"),
        }
    }
}

/// Reads a whole request body of at most `max_bytes` decoded bytes, driving
/// the sans-IO [`BodyReader`] from the socket.
///
/// # Errors
///
/// Returns the [`BodyError`] (downcastable; `TooLarge` past the cap) or the
/// I/O error from `stream`.
async fn read_content<S: AsyncRead + Unpin>(
    stream: &mut S,
    headers: &[(String, String)],
    prefix: Vec<u8>,
    max_bytes: u32,
) -> Result<Vec<u8>> {
    let cap = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let mut reader = BodyReader::new(headers)?.with_cap(cap);
    let mut body = Vec::new();
    let mut input = prefix;
    let mut tmp = vec![0u8; 64 * 1024];
    loop {
        if reader.push(&input, &mut body)? {
            return Ok(body);
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            reader.finish()?;
            return Ok(body);
        }
        input = tmp[..n].to_vec();
    }
}

async fn write_status<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    body: &str,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
#[path = "granted_bucket_tests.rs"]
mod bucket_tests;

#[cfg(test)]
#[path = "granted_metrics_route_tests.rs"]
mod metrics_route_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn expired_grant_is_revoked() {
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g1".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() - Duration::from_secs(1),
                allow_open: true,
                allow_put: true,
                allow_progress: true,
                database: None,
                allow_database: false,
                sql_policy: GuestSqlPolicy::deny_all(),
                max_request_bytes: 0,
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
        let err = match take_slot_source(&table, "g1") {
            Ok(_) => panic!("expired grant must fail"),
            Err(err) => err,
        };
        assert!(err.contains("expired") || err.contains("revoked") || err.contains("unknown"));
        assert!(table.borrow().get("g1").is_none());
    }

    #[test]
    fn unknown_grant_fails_closed() {
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        let err = match take_slot_source(&table, "missing") {
            Ok(_) => panic!("missing grant must fail"),
            Err(err) => err,
        };
        assert!(err.contains("unknown") || err.contains("revoked"));
    }

    #[test]
    fn bridge_token_cannot_claim_a_grant_slot() {
        assert!(grant_bearer_is_unusable("", "bridge"));
        assert!(grant_bearer_is_unusable("bridge", "bridge"));
        assert!(!grant_bearer_is_unusable("grant-abc", "bridge"));
    }

    #[test]
    fn retained_grant_fails_after_teardown() {
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-live".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() + Duration::from_secs(60),
                allow_open: true,
                allow_put: true,
                allow_progress: true,
                database: None,
                allow_database: false,
                sql_policy: GuestSqlPolicy::deny_all(),
                max_request_bytes: 0,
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
        table.borrow_mut().remove("g-live");
        let err = match take_slot_source(&table, "g-live") {
            Ok(_) => panic!("revoked grant must fail"),
            Err(err) => err,
        };
        assert!(err.contains("unknown") || err.contains("revoked"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn database_grant_is_required_for_execute() {
        use bookclerk_plugin_abi::{
            encoded_execute_request_bytes, DbPlanStatementKind, DbResultSelection, ExecuteRequest,
            TypedDbStatement,
        };
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-db".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() + Duration::from_secs(60),
                allow_open: true,
                allow_put: true,
                allow_progress: true,
                database: None,
                allow_database: false,
                sql_policy: GuestSqlPolicy::deny_all(),
                max_request_bytes: 0,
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
        let req = ExecuteRequest {
            operation_id: "op-db".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: "SELECT 1".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let bytes = encoded_execute_request_bytes(&req).expect("encode");
        let err = dispatch_execute(&table, "g-db".into(), bytes)
            .await
            .expect_err("missing database grant must fail");
        assert!(
            err.contains("not permitted") || err.contains("not granted"),
            "{err}"
        );
    }

    /// A granted session that does not implement `executeStreamed` answers
    /// the streamed route with an `unsupported` error frame, never a
    /// transport failure.
    #[tokio::test]
    async fn streamed_execute_on_an_inline_only_session_is_an_error_frame() {
        use bookclerk_plugin_abi::{
            decode_execute_stream, encoded_execute_request_bytes, DbCapabilities,
            DbPlanStatementKind, DbResultSelection, ExecuteRequest, ExecuteStreamLimits,
            PluginErrorCode, TypedDbStatement,
        };

        struct InlineOnly;

        #[async_trait::async_trait(?Send)]
        impl GuestDatabase for InlineOnly {
            async fn execute(
                &self,
                _request: ExecuteRequest,
            ) -> Result<bookclerk_plugin_abi::ExecuteReply, PluginError> {
                unreachable!("the streamed route never falls back to execute")
            }

            async fn limits(&self) -> Result<DbCapabilities, PluginError> {
                Ok(DbCapabilities::advertised_sqlite())
            }
        }

        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-db".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() + Duration::from_secs(60),
                allow_open: false,
                allow_put: false,
                allow_progress: false,
                database: Some(Rc::new(InlineOnly)),
                allow_database: true,
                sql_policy: GuestSqlPolicy::allow_tables(["t"]),
                max_request_bytes: 0,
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
        let req = ExecuteRequest {
            operation_id: "op-stream".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: "SELECT id FROM t".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let bytes = encoded_execute_request_bytes(&req).expect("encode");
        let frames = dispatch_execute_streamed(&table, "g-db".into(), bytes)
            .await
            .expect("frames");
        let limits = ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite());
        let err = decode_execute_stream(&frames, limits).expect_err("error frame");
        assert_eq!(err.code, PluginErrorCode::Unsupported);
    }

    /// A streaming session's frames come back whole, and a request the
    /// policy refuses is an `invalid_params` frame.
    #[tokio::test]
    async fn streamed_execute_returns_the_session_frames() {
        use bookclerk_plugin_abi::{
            decode_execute_stream, encoded_execute_request_bytes, DbCapabilities, DbColumn,
            DbPlanStatementKind, DbResultSelection, DbRow, DbTiming, DbType, DbValue, ExecuteReply,
            ExecuteRequest, ExecuteStream, ExecuteStreamLimits, PluginErrorCode, StatementResult,
            TypedDbStatement,
        };

        struct Streaming;

        #[async_trait::async_trait(?Send)]
        impl GuestDatabase for Streaming {
            async fn execute(&self, _request: ExecuteRequest) -> Result<ExecuteReply, PluginError> {
                unreachable!("the streamed route never falls back to execute")
            }

            async fn execute_streamed(
                &self,
                request: ExecuteRequest,
            ) -> Result<ExecuteStream, PluginError> {
                let reply = ExecuteReply {
                    operation_id: request.operation_id,
                    statements: vec![StatementResult::from_rows(
                        vec![DbColumn {
                            name: "id".into(),
                            db_type: DbType::Int64,
                        }],
                        (0..3)
                            .map(|i| DbRow {
                                values: vec![DbValue::Int64(i)],
                            })
                            .collect(),
                    )
                    .expect("rows")],
                    timing: DbTiming {
                        attempt_elapsed_us: 1,
                        db_execution_us: 1,
                        db_timing_source: "sqlite_txn".into(),
                    },
                };
                ExecuteStream::from_reply(&reply)
            }

            async fn limits(&self) -> Result<DbCapabilities, PluginError> {
                Ok(DbCapabilities::advertised_sqlite())
            }
        }

        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-db".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() + Duration::from_secs(60),
                allow_open: false,
                allow_put: false,
                allow_progress: false,
                database: Some(Rc::new(Streaming)),
                allow_database: true,
                sql_policy: GuestSqlPolicy::allow_tables(["t"]),
                max_request_bytes: 0,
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
        let request = |sql: &str| ExecuteRequest {
            operation_id: "op-stream".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        let limits = ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite());

        let bytes = encoded_execute_request_bytes(&request("SELECT id FROM t")).expect("encode");
        let frames = dispatch_execute_streamed(&table, "g-db".into(), bytes)
            .await
            .expect("frames");
        let reply = decode_execute_stream(&frames, limits).expect("reply");
        assert_eq!(reply.operation_id, "op-stream");
        assert_eq!(reply.statements[0].rows.len(), 3);

        let bytes =
            encoded_execute_request_bytes(&request("SELECT id FROM secrets")).expect("encode");
        let frames = dispatch_execute_streamed(&table, "g-db".into(), bytes)
            .await
            .expect("frames");
        let err = decode_execute_stream(&frames, limits).expect_err("policy refusal");
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }

    /// A grant slot whose database answers streamed reads with `session`.
    fn grant_streamed_slot(
        session: Rc<dyn GuestDatabase>,
        expires: Instant,
        allow_database: bool,
    ) -> GrantedTable {
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-db".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires,
                allow_open: false,
                allow_put: false,
                allow_progress: false,
                database: Some(session),
                allow_database,
                sql_policy: GuestSqlPolicy::allow_tables(["t"]),
                max_request_bytes: 0,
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
        table
    }

    /// Session whose streamed reply is `bytes` behind a reader, so the relay
    /// has to count the frames against the raw ceiling as they arrive.
    struct ReaderSession(usize);

    #[async_trait::async_trait(?Send)]
    impl GuestDatabase for ReaderSession {
        async fn execute(
            &self,
            _request: bookclerk_plugin_abi::ExecuteRequest,
        ) -> Result<bookclerk_plugin_abi::ExecuteReply, PluginError> {
            unreachable!("the streamed route never falls back to execute")
        }

        async fn execute_streamed(
            &self,
            _request: bookclerk_plugin_abi::ExecuteRequest,
        ) -> Result<bookclerk_plugin_abi::ExecuteStream, PluginError> {
            Ok(bookclerk_plugin_abi::ExecuteStream::reader(Box::pin(
                std::io::Cursor::new(vec![0u8; self.0]),
            )))
        }

        async fn limits(&self) -> Result<bookclerk_plugin_abi::DbCapabilities, PluginError> {
            // An inline-only budget: the raw ceiling is one scalar plus an
            // eighth plus one window, well under the 4 MiB reader below.
            let mut caps = bookclerk_plugin_abi::DbCapabilities::advertised_sqlite();
            caps.max_streamed_result_bytes = 0;
            caps.max_streamed_result_rows = 0;
            Ok(caps)
        }
    }

    /// A session whose streamed reads answer with these exact frame bytes,
    /// under the inline-only budget of [`ReaderSession`].
    struct BytesSession(Vec<u8>);

    #[async_trait::async_trait(?Send)]
    impl GuestDatabase for BytesSession {
        async fn execute(
            &self,
            _request: bookclerk_plugin_abi::ExecuteRequest,
        ) -> Result<bookclerk_plugin_abi::ExecuteReply, PluginError> {
            unreachable!("the streamed route never falls back to execute")
        }

        async fn execute_streamed(
            &self,
            _request: bookclerk_plugin_abi::ExecuteRequest,
        ) -> Result<bookclerk_plugin_abi::ExecuteStream, PluginError> {
            Ok(bookclerk_plugin_abi::ExecuteStream::reader(Box::pin(
                std::io::Cursor::new(self.0.clone()),
            )))
        }

        async fn limits(&self) -> Result<bookclerk_plugin_abi::DbCapabilities, PluginError> {
            ReaderSession(0).limits().await
        }
    }

    /// The streamed route fails closed on an expired grant and on a grant
    /// without database access, before any adapter call.
    #[tokio::test]
    async fn streamed_dispatch_refuses_expired_and_unpermitted_grants() {
        let bytes = guest_sql_bytes(
            "SELECT id FROM t",
            vec![],
            bookclerk_plugin_abi::DbPlanStatementKind::Select,
            bookclerk_plugin_abi::DbResultSelection::Rows,
            0,
        );
        let expired = grant_streamed_slot(
            Rc::new(ReaderSession(8)),
            Instant::now() - Duration::from_secs(1),
            true,
        );
        let err = dispatch_execute_streamed(&expired, "g-db".into(), bytes.clone())
            .await
            .expect_err("expired grant");
        assert!(err.contains("expired"), "{err}");
        assert!(
            expired.borrow().get("g-db").is_none(),
            "an expired grant is revoked on use"
        );

        let unpermitted = grant_streamed_slot(
            Rc::new(ReaderSession(8)),
            Instant::now() + Duration::from_secs(60),
            false,
        );
        let err = dispatch_execute_streamed(&unpermitted, "g-db".into(), bytes.clone())
            .await
            .expect_err("database not permitted");
        assert!(err.contains("not permitted"), "{err}");

        let err = dispatch_execute_streamed(&unpermitted, "missing".into(), bytes)
            .await
            .expect_err("unknown grant");
        assert!(err.contains("unknown or revoked"), "{err}");
    }

    /// Frames past the receiver's budget become a typed `limit_exceeded`
    /// error frame instead of an oversized relay.
    #[tokio::test(flavor = "current_thread")]
    async fn streamed_frames_past_the_raw_ceiling_are_a_limit_error_frame() {
        use bookclerk_plugin_abi::{
            decode_execute_stream, encode_execute_stream, DbCapabilities, DbColumn, DbRow,
            DbTiming, DbType, DbValue, ExecuteReply, ExecuteStreamLimits, PluginErrorCode,
            StatementResult,
        };
        // About 2 MiB of well-formed frames, past the raw ceiling of a
        // one-scalar budget (the budget, an eighth, and one window).
        let big = ExecuteReply {
            operation_id: "op".into(),
            statements: vec![StatementResult {
                columns: vec![DbColumn {
                    name: "v".into(),
                    db_type: DbType::Text,
                }],
                rows: (0..512)
                    .map(|_| DbRow {
                        values: vec![DbValue::Text("x".repeat(4096))],
                    })
                    .collect(),
                rows_affected: 0,
            }],
            timing: DbTiming::default(),
        };
        let table = grant_streamed_slot(
            Rc::new(BytesSession(encode_execute_stream(&big).expect("encode"))),
            Instant::now() + Duration::from_secs(60),
            true,
        );
        let bytes = guest_sql_bytes(
            "SELECT id FROM t",
            vec![],
            bookclerk_plugin_abi::DbPlanStatementKind::Select,
            bookclerk_plugin_abi::DbResultSelection::Rows,
            0,
        );
        let frames = dispatch_execute_streamed(&table, "g-db".into(), bytes)
            .await
            .expect("an error frame, not a transport failure");
        let limits = ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite());
        let err = decode_execute_stream(&frames, limits).expect_err("limit error frame");
        assert_eq!(err.code, PluginErrorCode::LimitExceeded);
        let limit = err.limit().expect("typed limit record");
        assert_eq!(limit.limit, "maxAtomicResultBytes");
    }

    /// The dispatch loop routes `ExecuteStreamed` commands to the streamed
    /// dispatcher and answers on the command's reply channel.
    #[tokio::test(flavor = "current_thread")]
    async fn dispatch_loop_answers_streamed_commands() {
        use bookclerk_plugin_abi::{
            decode_execute_stream, DbCapabilities, ExecuteStreamLimits, PluginErrorCode,
        };
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let table = grant_streamed_slot(
                    Rc::new(ReaderSession(8)),
                    Instant::now() + Duration::from_secs(60),
                    true,
                );
                let (cmds_tx, cmds_rx) = mpsc::channel(4);
                tokio::task::spawn_local(dispatch_granted(cmds_rx, Rc::clone(&table)));
                let (resp_tx, resp_rx) = oneshot::channel();
                cmds_tx
                    .send(GrantedCmd::ExecuteStreamed {
                        invocation: "g-db".into(),
                        request_bytes: guest_sql_bytes(
                            "SELECT id FROM t",
                            vec![],
                            bookclerk_plugin_abi::DbPlanStatementKind::Select,
                            bookclerk_plugin_abi::DbResultSelection::Rows,
                            0,
                        ),
                        resp: resp_tx,
                    })
                    .await
                    .expect("dispatch loop alive");
                let stream = resp_rx
                    .await
                    .expect("reply sent")
                    .expect("the stream opens");
                let mut frames = Vec::new();
                match stream.into_body() {
                    bookclerk_plugin_abi::ExecuteStreamBody::Inline(bytes) => frames = bytes,
                    bookclerk_plugin_abi::ExecuteStreamBody::Reader(mut reader) => {
                        reader.read_to_end(&mut frames).await.expect("read frames");
                    }
                }
                // Eight zero bytes are no frame: the relay forwards none of
                // them and ends the stream with its own error frame.
                assert_ne!(frames, vec![0u8; 8]);
                let limits =
                    ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite());
                let err = decode_execute_stream(&frames, limits).expect_err("an error frame");
                assert_ne!(err.code, PluginErrorCode::LimitExceeded, "{err}");
            })
            .await;
    }

    /// `POST /db/execute-streamed` reads the body under the atomic budget and
    /// relays the dispatcher's frames as a chunked octet-stream reply, each
    /// read as it arrives.
    #[tokio::test]
    async fn streamed_route_relays_frames_over_http() {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                match cmd {
                    GrantedCmd::AtomicBudget { resp, .. } => {
                        let _ = resp.send(Ok(4096));
                    }
                    GrantedCmd::ExecuteStreamed {
                        invocation,
                        request_bytes,
                        resp,
                    } => {
                        assert_eq!(invocation, "grant-1");
                        assert_eq!(request_bytes, b"request-bytes");
                        let _ = resp.send(Ok(ExecuteStream::reader(Box::pin(
                            std::io::Cursor::new(vec![7_u8, 8, 9]),
                        ))));
                    }
                    GrantedCmd::Execute { .. } => {
                        panic!("the streamed route never dispatches execute")
                    }
                    _ => {}
                }
            }
        });
        let (client, server) = tokio::io::duplex(4096);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let body = "request-bytes";
        let req = format!(
            "POST /db/execute-streamed HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (mut reader, mut writer) = tokio::io::split(client);
        writer
            .write_all(req.as_bytes())
            .await
            .expect("write request");
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut out))
            .await
            .expect("http response")
            .expect("read response");
        drop(writer);
        serve.await.expect("serve task").expect("handled");
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(
            text.contains("content-type: application/octet-stream\r\n"),
            "{text}"
        );
        assert!(text.contains("transfer-encoding: chunked\r\n"), "{text}");
        assert!(
            out.ends_with(b"3\r\n\x07\x08\x09\r\n0\r\n\r\n"),
            "the frames arrive as chunks: {text}"
        );
    }

    /// `POST /db/execute` dispatches the plain execute command and relays
    /// the dispatcher's reply the same way.
    #[tokio::test]
    async fn execute_route_dispatches_execute_over_http() {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                match cmd {
                    GrantedCmd::AtomicBudget { resp, .. } => {
                        let _ = resp.send(Ok(4096));
                    }
                    GrantedCmd::Execute {
                        invocation,
                        request_bytes,
                        resp,
                    } => {
                        assert_eq!(invocation, "grant-1");
                        assert_eq!(request_bytes, b"request-bytes");
                        let _ = resp.send(Ok(vec![1, 2]));
                    }
                    GrantedCmd::ExecuteStreamed { .. } => {
                        panic!("the execute route never dispatches the streamed command")
                    }
                    _ => {}
                }
            }
        });
        let (client, server) = tokio::io::duplex(4096);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let body = "request-bytes";
        let req = format!(
            "POST /db/execute HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (mut reader, mut writer) = tokio::io::split(client);
        writer
            .write_all(req.as_bytes())
            .await
            .expect("write request");
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut out))
            .await
            .expect("http response")
            .expect("read response");
        drop(writer);
        serve.await.expect("serve task").expect("handled");
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(text.contains("content-length: 2\r\n"), "{text}");
        assert!(out.ends_with(&[1, 2]), "{text}");
    }

    #[test]
    fn declared_content_length_over_cap_is_rejected_before_read() {
        assert!(declared_content_length_over_cap(
            &[("content-length".into(), "16".into())],
            0
        ));
        assert!(!declared_content_length_over_cap(
            &[("content-length".into(), "0".into())],
            0
        ));
        assert!(!declared_content_length_over_cap(
            &[("content-length".into(), "16".into())],
            16
        ));
        assert!(declared_content_length_over_cap(
            &[("Content-Length".into(), "17".into())],
            16
        ));
    }

    struct CountingPublisher {
        published: std::cell::Cell<u32>,
    }

    #[async_trait::async_trait(?Send)]
    impl EventPublisher for CountingPublisher {
        async fn publish(&self, event: PluginEvent) -> bookclerk_plugin_abi::Result<PublishOk> {
            self.published.set(self.published.get() + 1);
            Ok(PublishOk {
                event_id: format!("evt-{}", event.event_type),
                duplicate: false,
            })
        }

        async fn read(
            &self,
            request: EventReadRequest,
        ) -> bookclerk_plugin_abi::Result<EventReadPage> {
            self.published.set(self.published.get() + 1);
            Ok(EventReadPage {
                cursor: format!("{}:{}", request.after, request.limit),
                ..EventReadPage::default()
            })
        }
    }

    #[test]
    fn event_read_bodies_parse_strictly() {
        use bookclerk_plugin_abi::PluginErrorCode;
        assert_eq!(
            parse_event_read_body(b"{}").expect("defaults"),
            EventReadRequest::default()
        );
        let full =
            parse_event_read_body(br#"{"after":"v1.a","sinceUnixMs":5,"types":["t"],"limit":3}"#)
                .expect("every field");
        assert_eq!(full.after, "v1.a");
        assert_eq!(full.since_unix_ms, 5);
        assert_eq!(full.types, vec!["t".to_string()]);
        assert_eq!(full.limit, 3);
        for body in [
            &b""[..],
            b"[]",
            b"null",
            br#"{"limit":-1}"#,
            br#"{"types":"t"}"#,
            br#"{"cursor":"x"}"#,
            br#"{"after":1}"#,
        ] {
            let err = parse_event_read_body(body).expect_err("rejected");
            assert_eq!(err.code, PluginErrorCode::InvalidParams, "{body:?}");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn read_requires_a_live_events_grant() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let publisher = Rc::new(CountingPublisher {
            published: std::cell::Cell::new(0),
        });
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-events".into(),
            GrantedSlot::events_only(publisher.clone(), Instant::now() + Duration::from_secs(60)),
        );
        table.borrow_mut().insert(
            "g-expired".into(),
            GrantedSlot::events_only(publisher.clone(), Instant::now()),
        );
        let request = EventReadRequest {
            after: "v1.a".into(),
            limit: 4,
            ..EventReadRequest::default()
        };
        let page = dispatch_read_events(&table, "g-events".into(), request.clone())
            .await
            .expect("granted read");
        assert_eq!(page.cursor, "v1.a:4", "the request reaches the host");
        let unknown = dispatch_read_events(&table, "nope".into(), request.clone())
            .await
            .expect_err("unknown grant");
        assert_eq!(unknown.code, PluginErrorCode::Forbidden);
        let expired = dispatch_read_events(&table, "g-expired".into(), request)
            .await
            .expect_err("expired grant");
        assert_eq!(expired.code, PluginErrorCode::Forbidden);
        assert!(!table.borrow().contains_key("g-expired"));
        assert_eq!(publisher.published.get(), 1, "only the granted read ran");
    }

    fn pinged(payload_len: usize) -> PluginEvent {
        PluginEvent {
            event_type: "pinged".into(),
            payload: vec![b'{'; payload_len],
            ..PluginEvent::default()
        }
    }

    /// Host model runner that counts runs and answers one zero vector per
    /// text.
    struct CountingRunner(std::cell::Cell<usize>);

    #[async_trait::async_trait(?Send)]
    impl AiRunner for CountingRunner {
        async fn run(&self, params: AiRunParams) -> Result<AiRunOk, PluginError> {
            self.0.set(self.0.get() + 1);
            let texts = params.input.text_embeddings.texts.len();
            Ok(AiRunOk {
                output: bookclerk_plugin_abi::AiOutput {
                    text_embeddings: bookclerk_plugin_abi::AiTextEmbeddingsOutput {
                        dimensions: 2,
                        vectors: vec![0; texts * 8],
                        revision: "r1".into(),
                        fallbacks: Vec::new(),
                    },
                    speech_to_text: Default::default(),
                },
                model: Some("@embedder/tiny".into()),
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn run_requires_a_live_ai_grant_and_a_valid_run() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let runner = Rc::new(CountingRunner(std::cell::Cell::new(0)));
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-ai".into(),
            GrantedSlot::ai_only(runner.clone(), Instant::now() + Duration::from_secs(60)),
        );
        table.borrow_mut().insert(
            "g-expired".into(),
            GrantedSlot::ai_only(runner.clone(), Instant::now()),
        );
        table.borrow_mut().insert(
            "g-events".into(),
            GrantedSlot::events_only(
                Rc::new(CountingPublisher {
                    published: std::cell::Cell::new(0),
                }),
                Instant::now() + Duration::from_secs(60),
            ),
        );
        let run = |model: &str, texts: &[&str]| AiRunParams {
            model: model.into(),
            input: bookclerk_plugin_abi::AiInput {
                text_embeddings: bookclerk_plugin_abi::AiTextEmbeddingsInput {
                    texts: texts
                        .iter()
                        .map(|text| bookclerk_plugin_abi::AiEmbedText {
                            text: (*text).to_string(),
                            role: bookclerk_plugin_abi::AiTextRole::Query,
                        })
                        .collect(),
                },
                speech_to_text: Default::default(),
            },
        };
        let ok = dispatch_ai(
            &table,
            "g-ai".into(),
            run("@library/text-embeddings", &["a"]),
        )
        .await
        .expect("granted run");
        assert_eq!(ok.output.text_embeddings.vectors.len(), 8);
        for bad in [run("tiny", &["a"]), run("@embedder/tiny", &[])] {
            let err = dispatch_ai(&table, "g-ai".into(), bad)
                .await
                .expect_err("a malformed run");
            assert_eq!(err.code, PluginErrorCode::InvalidParams);
        }
        for (grant, code) in [
            ("g-expired", PluginErrorCode::Forbidden),
            ("g-events", PluginErrorCode::Forbidden),
            ("g-missing", PluginErrorCode::Forbidden),
        ] {
            let err = dispatch_ai(&table, grant.into(), run("@embedder/tiny", &["a"]))
                .await
                .expect_err(grant);
            assert_eq!(err.code, code, "{grant}");
        }
        assert_eq!(runner.0.get(), 1);
    }

    /// Host raiser that counts raises.
    struct CountingRaiser(std::cell::Cell<usize>);

    #[async_trait::async_trait(?Send)]
    impl NotificationRaiser for CountingRaiser {
        async fn raise(&self, params: NotifyRaiseParams) -> Result<NotifyRaised, PluginError> {
            self.0.set(self.0.get() + 1);
            Ok(NotifyRaised {
                notification_id: format!("n:{}", params.notification_type),
            })
        }

        async fn report(&self, params: NotifyReportParams) -> Result<NotifyReported, PluginError> {
            self.0.set(self.0.get() + params.reports.len());
            Ok(NotifyReported {
                recorded: 1,
                ..NotifyReported::default()
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn report_requires_a_live_notify_grant_and_valid_reports() {
        use bookclerk_plugin_abi::{NotifyDeliveryReport, PluginErrorCode};
        let raiser = Rc::new(CountingRaiser(std::cell::Cell::new(0)));
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        for (grant, expires) in [
            ("g-notify", Instant::now() + Duration::from_secs(60)),
            ("g-expired", Instant::now()),
        ] {
            table.borrow_mut().insert(
                grant.into(),
                GrantedSlot::notify_only(raiser.clone(), expires),
            );
        }
        let report = |event_id: &str| NotifyReportParams {
            reports: vec![NotifyDeliveryReport {
                event_id: event_id.into(),
                message: "m_1".into(),
                ..NotifyDeliveryReport::default()
            }],
        };
        let ok = dispatch_notify_report(&table, "g-notify".into(), report("e_1"))
            .await
            .expect("granted report");
        assert_eq!(ok.recorded, 1);
        for (grant, event, code) in [
            ("g-notify", "", PluginErrorCode::InvalidParams),
            ("g-expired", "e_1", PluginErrorCode::Forbidden),
            ("g-missing", "e_1", PluginErrorCode::Forbidden),
        ] {
            let err = dispatch_notify_report(&table, grant.into(), report(event))
                .await
                .expect_err(grant);
            assert_eq!(err.code, code, "{grant}");
        }
        assert_eq!(raiser.0.get(), 1, "refused reports never reach the host");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn raise_requires_a_live_notify_grant_and_a_valid_raise() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let raiser = Rc::new(CountingRaiser(std::cell::Cell::new(0)));
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-notify".into(),
            GrantedSlot::notify_only(raiser.clone(), Instant::now() + Duration::from_secs(60)),
        );
        table.borrow_mut().insert(
            "g-expired".into(),
            GrantedSlot::notify_only(raiser.clone(), Instant::now()),
        );
        table.borrow_mut().insert(
            "g-events".into(),
            GrantedSlot::events_only(
                Rc::new(CountingPublisher {
                    published: std::cell::Cell::new(0),
                }),
                Instant::now() + Duration::from_secs(60),
            ),
        );
        let raise = |notification_type: &str| NotifyRaiseParams {
            notification_type: notification_type.into(),
            ..NotifyRaiseParams::default()
        };
        let ok = dispatch_notify(&table, "g-notify".into(), raise("sync_failed"))
            .await
            .expect("granted raise");
        assert_eq!(ok.notification_id, "n:sync_failed");
        let bad = dispatch_notify(&table, "g-notify".into(), raise("other:sync_failed"))
            .await
            .expect_err("a qualified type");
        assert_eq!(bad.code, PluginErrorCode::InvalidParams);
        for (grant, code) in [
            ("g-expired", PluginErrorCode::Forbidden),
            ("g-events", PluginErrorCode::Forbidden),
            ("g-missing", PluginErrorCode::Forbidden),
        ] {
            let err = dispatch_notify(&table, grant.into(), raise("sync_failed"))
                .await
                .expect_err(grant);
            assert_eq!(err.code, code, "{grant}");
        }
        assert_eq!(raiser.0.get(), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn publish_requires_a_live_events_grant_and_bounded_payload() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let publisher = Rc::new(CountingPublisher {
            published: std::cell::Cell::new(0),
        });
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-events".into(),
            GrantedSlot::events_only(publisher.clone(), Instant::now() + Duration::from_secs(60)),
        );
        table.borrow_mut().insert(
            "g-expired".into(),
            GrantedSlot::events_only(publisher.clone(), Instant::now()),
        );
        table.borrow_mut().insert(
            "g-db".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() + Duration::from_secs(60),
                allow_open: false,
                allow_put: false,
                allow_progress: false,
                database: None,
                allow_database: true,
                sql_policy: GuestSqlPolicy::deny_all(),
                max_request_bytes: 0,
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

        let ok = dispatch_publish(&table, "g-events".into(), pinged(2))
            .await
            .expect("granted publish");
        assert_eq!(ok.event_id, "evt-pinged");
        assert_eq!(publisher.published.get(), 1);

        let oversized = dispatch_publish(
            &table,
            "g-events".into(),
            pinged(MAX_EVENT_PAYLOAD_BYTES as usize + 1),
        )
        .await
        .expect_err("oversized payload");
        assert_eq!(oversized.code, PluginErrorCode::PayloadTooLarge);

        let no_events = dispatch_publish(&table, "g-db".into(), pinged(2))
            .await
            .expect_err("database-only grant");
        assert_eq!(no_events.code, PluginErrorCode::Forbidden);

        let unknown = dispatch_publish(&table, "nope".into(), pinged(2))
            .await
            .expect_err("unknown grant");
        assert_eq!(unknown.code, PluginErrorCode::Forbidden);

        let expired = dispatch_publish(&table, "g-expired".into(), pinged(2))
            .await
            .expect_err("expired grant");
        assert_eq!(expired.code, PluginErrorCode::Forbidden);
        assert!(
            !table.borrow().contains_key("g-expired"),
            "expired grants are revoked on use"
        );
        assert_eq!(publisher.published.get(), 1, "only the granted publish ran");

        assert_eq!(plugin_error_status(&oversized), 413);
        assert_eq!(plugin_error_status(&no_events), 403);
    }

    struct CountingQueueProducer {
        sent: std::cell::Cell<u32>,
        last_delay: std::cell::Cell<u32>,
    }

    #[async_trait::async_trait(?Send)]
    impl QueueProducer for CountingQueueProducer {
        async fn send(
            &self,
            message: QueueSendMessage,
        ) -> bookclerk_plugin_abi::Result<QueueSendOk> {
            self.send_batch(vec![message], 0).await
        }

        async fn send_batch(
            &self,
            messages: Vec<QueueSendMessage>,
            delay_seconds: u32,
        ) -> bookclerk_plugin_abi::Result<QueueSendOk> {
            self.sent.set(self.sent.get() + messages.len() as u32);
            self.last_delay.set(delay_seconds);
            Ok(QueueSendOk {
                message_ids: (0..messages.len()).map(|i| format!("msg-{i}")).collect(),
            })
        }
    }

    fn queue_message(body_len: usize) -> QueueSendMessage {
        QueueSendMessage {
            body: vec![b'{'; body_len],
            content_type: "json".into(),
            delay_seconds: 0,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn queue_send_requires_a_live_queue_grant_and_bounded_batch() {
        use bookclerk_plugin_abi::PluginErrorCode;
        let producer = Rc::new(CountingQueueProducer {
            sent: std::cell::Cell::new(0),
            last_delay: std::cell::Cell::new(0),
        });
        let publisher = Rc::new(CountingPublisher {
            published: std::cell::Cell::new(0),
        });
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-queue".into(),
            GrantedSlot::queue_only(producer.clone(), Instant::now() + Duration::from_secs(60)),
        );
        table.borrow_mut().insert(
            "g-expired".into(),
            GrantedSlot::queue_only(producer.clone(), Instant::now()),
        );
        table.borrow_mut().insert(
            "g-events".into(),
            GrantedSlot::events_only(publisher.clone(), Instant::now() + Duration::from_secs(60)),
        );

        let ok = dispatch_queue_send(
            &table,
            "g-queue".into(),
            vec![queue_message(2), queue_message(3)],
            7,
        )
        .await
        .expect("granted send");
        assert_eq!(
            ok.message_ids,
            vec!["msg-0".to_string(), "msg-1".to_string()]
        );
        assert_eq!(producer.sent.get(), 2);
        assert_eq!(
            producer.last_delay.get(),
            7,
            "batch delay reaches the producer"
        );

        let empty = dispatch_queue_send(&table, "g-queue".into(), Vec::new(), 0)
            .await
            .expect_err("empty batch");
        assert_eq!(empty.code, PluginErrorCode::InvalidParams);

        let oversized = dispatch_queue_send(
            &table,
            "g-queue".into(),
            vec![queue_message(MAX_EVENT_PAYLOAD_BYTES as usize + 1)],
            0,
        )
        .await
        .expect_err("oversized body");
        assert_eq!(oversized.code, PluginErrorCode::PayloadTooLarge);

        let too_many = dispatch_queue_send(
            &table,
            "g-queue".into(),
            (0..=MAX_LIST_PAGE).map(|_| queue_message(1)).collect(),
            0,
        )
        .await
        .expect_err("batch over MAX_LIST_PAGE");
        assert_eq!(too_many.code, PluginErrorCode::PayloadTooLarge);

        let events_only = dispatch_queue_send(&table, "g-events".into(), vec![queue_message(1)], 0)
            .await
            .expect_err("events-only grant");
        assert_eq!(events_only.code, PluginErrorCode::Forbidden);

        let unknown = dispatch_queue_send(&table, "nope".into(), vec![queue_message(1)], 0)
            .await
            .expect_err("unknown grant");
        assert_eq!(unknown.code, PluginErrorCode::Forbidden);

        let expired = dispatch_queue_send(&table, "g-expired".into(), vec![queue_message(1)], 0)
            .await
            .expect_err("expired grant");
        assert_eq!(expired.code, PluginErrorCode::Forbidden);
        assert!(
            !table.borrow().contains_key("g-expired"),
            "expired grants are revoked on use"
        );
        assert_eq!(producer.sent.get(), 2, "only the granted send ran");
        assert_eq!(publisher.published.get(), 0);
        assert_eq!(plugin_error_status(&oversized), 413);
        assert_eq!(plugin_error_status(&events_only), 403);
    }

    struct FlagCancel {
        cancelled: Rc<std::cell::Cell<bool>>,
        fail: bool,
    }

    #[async_trait::async_trait(?Send)]
    impl Cancellation for FlagCancel {
        async fn poll(&self) -> bookclerk_plugin_abi::Result<bool> {
            if self.fail {
                return Err(PluginError::unavailable("lease lost"));
            }
            Ok(self.cancelled.get())
        }
    }

    fn cancel_slot(cancel: Option<Box<dyn Cancellation>>) -> GrantedSlot {
        GrantedSlot {
            input: None,
            output: None,
            progress: None,
            cancel,
            expires: Instant::now() + Duration::from_secs(60),
            allow_open: false,
            allow_put: false,
            allow_progress: false,
            database: None,
            allow_database: false,
            sql_policy: GuestSqlPolicy::deny_all(),
            max_request_bytes: 0,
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
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_poll_fires_times_out_and_fails_closed() {
        let window = CANCEL_POLL_INTERVAL * 3;
        let flag = Rc::new(std::cell::Cell::new(false));
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-job".into(),
            cancel_slot(Some(Box::new(FlagCancel {
                cancelled: Rc::clone(&flag),
                fail: false,
            }))),
        );
        table.borrow_mut().insert(
            "g-broken".into(),
            cancel_slot(Some(Box::new(FlagCancel {
                cancelled: Rc::new(std::cell::Cell::new(false)),
                fail: true,
            }))),
        );
        table
            .borrow_mut()
            .insert("g-nocancel".into(), cancel_slot(None));

        // Window elapses first.
        let timed_out = dispatch_cancel_poll(&table, "g-job".into(), window)
            .await
            .expect("poll ok");
        assert!(!timed_out, "no cancellation within the window → 204");
        assert!(
            table.borrow()["g-job"].cancel.is_some(),
            "stub is returned to the slot after the poll"
        );

        // The host fences the job while a poll is armed.
        let (fired, ()) = tokio::join!(
            dispatch_cancel_poll(&table, "g-job".into(), window * 10),
            async {
                tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
                flag.set(true);
            }
        );
        assert!(
            fired.expect("poll ok"),
            "cancellation surfaces as 200 {{cancelled:true}}"
        );

        let broken = dispatch_cancel_poll(&table, "g-broken".into(), window)
            .await
            .expect_err("failed poll is an error, never 'not cancelled'");
        assert!(broken.contains("lease lost"), "{broken}");

        let missing = dispatch_cancel_poll(&table, "g-nocancel".into(), window)
            .await
            .expect_err("no cancellation on this grant");
        assert!(missing.contains("not granted"), "{missing}");

        let unknown = dispatch_cancel_poll(&table, "nope".into(), window)
            .await
            .expect_err("unknown grant");
        assert!(unknown.contains("unknown or revoked"), "{unknown}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_only_grant_answers_the_cancel_poll_and_nothing_else() {
        let flag = Rc::new(std::cell::Cell::new(true));
        let slot = GrantedSlot::cancel_only(
            Box::new(FlagCancel {
                cancelled: Rc::clone(&flag),
                fail: false,
            }),
            Instant::now() + Duration::from_secs(60),
        );
        assert!(slot.input.is_none() && slot.output.is_none() && slot.progress.is_none());
        assert!(!slot.allow_open && !slot.allow_put && !slot.allow_progress);
        assert!(!slot.allow_database && slot.database.is_none());
        assert_eq!(slot.max_request_bytes, 0);
        assert!(slot.events.is_none() && slot.queue.is_none() && slot.kv.is_none());
        assert!(slot.sockets.is_none() && slot.webhooks.is_none() && slot.notify.is_none());
        assert!(slot.origin.is_none() && slot.ai.is_none());
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert("g-cron".into(), slot);
        let fired = dispatch_cancel_poll(&table, "g-cron".into(), CANCEL_POLL_INTERVAL * 3)
            .await
            .expect("poll ok");
        assert!(fired, "a cancelled fire surfaces on the cron grant's poll");
    }

    struct FlagSession {
        called: std::cell::Cell<bool>,
    }

    #[async_trait::async_trait(?Send)]
    impl GuestDatabase for FlagSession {
        async fn execute(
            &self,
            _request: bookclerk_plugin_abi::ExecuteRequest,
        ) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::ExecuteReply> {
            self.called.set(true);
            Err(PluginError::internal("execute must not run"))
        }

        async fn limits(
            &self,
        ) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::DbCapabilities> {
            let mut caps = bookclerk_plugin_abi::DbCapabilities::advertised_sqlite();
            caps.max_request_bytes = 4096;
            Ok(caps)
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn limits_route_answers_with_the_session_capabilities() {
        use bookclerk_plugin_abi::decode_db_capabilities_reply_bytes;
        let (table, session) = grant_flag_session();
        let payload = dispatch_limits(&table, "g-db".into())
            .await
            .expect("limits reply");
        let caps = decode_db_capabilities_reply_bytes(&payload).expect("ok member");
        assert_eq!(caps.max_request_bytes, 4096);
        assert_eq!(
            caps.max_result_bytes,
            bookclerk_plugin_abi::DbCapabilities::advertised_sqlite().max_result_bytes
        );
        assert!(!session.called.get(), "limits never runs execute");

        let (status, unknown) = dispatch_limits(&table, "nope".into())
            .await
            .expect_err("unknown grant");
        assert_eq!(status, 401);
        assert!(unknown.contains("unknown or revoked"), "{unknown}");

        let no_db: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        no_db
            .borrow_mut()
            .insert("g-nodb".into(), cancel_slot(None));
        let (status, refused) = dispatch_limits(&no_db, "g-nodb".into())
            .await
            .expect_err("no database on the grant");
        assert_eq!(status, 401);
        assert!(
            refused.contains("not permitted") || refused.contains("not granted"),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn limits_route_serves_the_reply_bytes_over_http() {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                if let GrantedCmd::Limits { invocation, resp } = cmd {
                    assert_eq!(invocation, "grant-1");
                    let _ = resp.send(Ok(vec![7, 8, 9]));
                }
            }
        });
        let (client, server) = tokio::io::duplex(4096);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let (mut reader, mut writer) = tokio::io::split(client);
        writer
            .write_all(b"GET /db/limits HTTP/1.1\r\nAuthorization: Bearer grant-1\r\n\r\n")
            .await
            .expect("write request");
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut out))
            .await
            .expect("http response")
            .expect("read response");
        drop(writer);
        serve.await.expect("serve task").expect("handled");
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "{text}");
        assert!(
            text.contains("content-type: application/octet-stream\r\n"),
            "{text}"
        );
        assert!(out.ends_with(&[7, 8, 9]), "{text}");
    }

    #[test]
    fn limit_exceeded_is_a_413_on_the_granted_channel() {
        let err = PluginError::limit_exceeded(LimitExceeded::new("maxRequestBytes", 16, 32));
        assert_eq!(plugin_error_status(&err), 413);
        assert_eq!(
            plugin_error_status(&PluginError::payload_too_large("x")),
            413
        );
        assert_eq!(plugin_error_status(&PluginError::invalid_params("x")), 400);
    }

    #[test]
    fn error_body_carries_details_as_json_text_only_when_present() {
        let limit = PluginError::limit_exceeded(LimitExceeded::new("maxRequestBytes", 16, 32));
        let body = plugin_error_body(&limit);
        let details = body["error"]["details"]
            .as_str()
            .expect("details travel as JSON text");
        let parsed: serde_json::Value = serde_json::from_str(details).expect("details JSON");
        assert_eq!(
            parsed,
            serde_json::json!({ "limit": "maxRequestBytes", "cap": 16, "used": 32 })
        );
        assert_eq!(body["error"]["code"], "limit_exceeded");
        let plain = plugin_error_body(&PluginError::forbidden("no"));
        assert_eq!(
            plain,
            serde_json::json!({ "error": { "code": "forbidden", "message": "no" } })
        );
    }

    #[test]
    fn granted_request_is_hashed_after_desugaring() {
        use bookclerk_plugin_abi::{
            canonical_execute_request_hash, desugar_canonical_sql, DbPlanStatementKind,
            DbResultSelection,
        };
        // Trailing trivia before the comma and the end of the statement: the
        // session desugars the stamped SQL once more before it checks the
        // hash, so the rewrite has to be a fixed point on its own output.
        let raw = "SELECT id FROM notes ORDER BY id , body ";
        let mut req = bookclerk_plugin_abi::decode_execute_request_bytes(&guest_sql_bytes(
            raw,
            vec![],
            DbPlanStatementKind::Select,
            DbResultSelection::Rows,
            10,
        ))
        .expect("decode");
        authorize_granted_request(&mut req, 0, &GuestSqlPolicy::host_authoritative())
            .expect("authorized");
        let desugared = desugar_canonical_sql(raw);
        assert_ne!(desugared, raw, "ORDER BY is rewritten by the desugaring");
        assert_eq!(req.statements[0].sql, desugared);
        assert_eq!(
            desugar_canonical_sql(&req.statements[0].sql),
            req.statements[0].sql,
            "the session's second desugaring leaves the stamped SQL unchanged"
        );
        // The session recomputes the hash over the request it receives; the
        // broker's stamp must be that hash.
        assert_eq!(
            req.request_hash,
            canonical_execute_request_hash(&req).expect("hash"),
        );
        // A retry token computed over the desugared request is accepted.
        let mut retry = bookclerk_plugin_abi::decode_execute_request_bytes(&guest_sql_bytes(
            raw,
            vec![],
            DbPlanStatementKind::Select,
            DbResultSelection::Rows,
            10,
        ))
        .expect("decode");
        retry.request_hash = req.request_hash.clone();
        authorize_granted_request(&mut retry, 0, &GuestSqlPolicy::host_authoritative())
            .expect("retry token matches the desugared request");
        // So is one an SDK computed over the request as it sent it.
        let mut as_sent = bookclerk_plugin_abi::decode_execute_request_bytes(&guest_sql_bytes(
            raw,
            vec![],
            DbPlanStatementKind::Select,
            DbResultSelection::Rows,
            10,
        ))
        .expect("decode");
        as_sent.request_hash = canonical_execute_request_hash(&as_sent).expect("hash");
        authorize_granted_request(&mut as_sent, 0, &GuestSqlPolicy::host_authoritative())
            .expect("retry token matches the request as sent");
        assert_eq!(
            as_sent.request_hash, req.request_hash,
            "stamps the canonical hash"
        );
        // A token naming neither form is refused.
        let mut forged = bookclerk_plugin_abi::decode_execute_request_bytes(&guest_sql_bytes(
            raw,
            vec![],
            DbPlanStatementKind::Select,
            DbResultSelection::Rows,
            10,
        ))
        .expect("decode");
        forged.request_hash = "0".repeat(64);
        authorize_granted_request(&mut forged, 0, &GuestSqlPolicy::host_authoritative())
            .expect_err("a token over another request is refused");
    }

    #[test]
    fn over_cap_request_is_a_typed_limit_error() {
        let mut req = bookclerk_plugin_abi::decode_execute_request_bytes(&guest_sql_bytes(
            "SELECT title FROM books",
            vec![],
            bookclerk_plugin_abi::DbPlanStatementKind::Select,
            bookclerk_plugin_abi::DbResultSelection::Rows,
            10,
        ))
        .expect("decode");
        let err = authorize_granted_request(&mut req, 16, &GuestSqlPolicy::allow_tables(["books"]))
            .expect_err("16 bytes cannot hold the request");
        assert_eq!(
            err.code,
            bookclerk_plugin_abi::PluginErrorCode::LimitExceeded
        );
        let limit = err.limit().expect("typed limit");
        assert_eq!(limit.limit, "maxRequestBytes");
        assert_eq!(limit.cap, 16);
        assert!(limit.used > 16);
    }

    fn guest_sql_bytes(
        sql: &str,
        parameters: Vec<bookclerk_plugin_abi::DbValue>,
        kind: bookclerk_plugin_abi::DbPlanStatementKind,
        result_selection: bookclerk_plugin_abi::DbResultSelection,
        max_rows: u32,
    ) -> Vec<u8> {
        use bookclerk_plugin_abi::{
            encoded_execute_request_bytes, ExecuteRequest, TypedDbStatement,
        };
        encoded_execute_request_bytes(&ExecuteRequest {
            operation_id: "op-policy".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters,
                kind,
                max_rows,
                result_selection,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        })
        .expect("encode")
    }

    fn grant_flag_session() -> (GrantedTable, Rc<FlagSession>) {
        grant_flag_session_with_policy(GuestSqlPolicy::allow_tables(["books"]))
    }

    fn grant_flag_session_with_policy(policy: GuestSqlPolicy) -> (GrantedTable, Rc<FlagSession>) {
        let session = Rc::new(FlagSession {
            called: std::cell::Cell::new(false),
        });
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        table.borrow_mut().insert(
            "g-db".into(),
            GrantedSlot {
                input: None,
                output: None,
                progress: None,
                cancel: None,
                expires: Instant::now() + Duration::from_secs(60),
                allow_open: true,
                allow_put: true,
                allow_progress: true,
                database: Some(session.clone()),
                allow_database: true,
                sql_policy: policy,
                max_request_bytes: 0,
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
        (table, session)
    }

    async fn assert_granted_policy_rejects(bytes: Vec<u8>, needle: &str) {
        use bookclerk_plugin_abi::decode_execute_result_reply_bytes;
        let (table, session) = grant_flag_session();
        let payload = dispatch_execute(&table, "g-db".into(), bytes)
            .await
            .expect("policy rejection is a Cap'n err reply");
        let err = decode_execute_result_reply_bytes(&payload).expect_err("must fail closed");
        assert!(err.to_string().contains(needle), "{err}");
        assert!(
            !session.called.get(),
            "execute must not run for unauthorized SQL"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn guest_sql_policy_never_dispatches_execute() {
        use bookclerk_plugin_abi::{DbPlanStatementKind, DbResultSelection, DbValue};
        assert_granted_policy_rejects(
            guest_sql_bytes(
                "DROP TABLE books",
                vec![],
                DbPlanStatementKind::Execute,
                DbResultSelection::AffectedRows,
                0,
            ),
            "disallowed",
        )
        .await;
        assert_granted_policy_rejects(
            guest_sql_bytes(
                "SELECT token FROM encrypted_secrets",
                vec![],
                DbPlanStatementKind::Select,
                DbResultSelection::Rows,
                0,
            ),
            "unauthorized",
        )
        .await;
        assert_granted_policy_rejects(
            guest_sql_bytes(
                "SELECT ? FROM books WHERE id = ?",
                vec![DbValue::Int64(1)],
                DbPlanStatementKind::Select,
                DbResultSelection::Rows,
                1,
            ),
            "placeholder",
        )
        .await;
        assert_granted_policy_rejects(
            guest_sql_bytes(
                "SELECT id FROM jobs",
                vec![],
                DbPlanStatementKind::Select,
                DbResultSelection::Rows,
                1,
            ),
            "unauthorized table",
        )
        .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn host_authoritative_policy_defers_table_scope_to_session() {
        use bookclerk_plugin_abi::{
            decode_execute_result_reply_bytes, DbPlanStatementKind, DbResultSelection,
        };
        let (table, session) = grant_flag_session_with_policy(GuestSqlPolicy::host_authoritative());
        let payload = dispatch_execute(
            &table,
            "g-db".into(),
            guest_sql_bytes(
                "SELECT id FROM jobs",
                vec![],
                DbPlanStatementKind::Select,
                DbResultSelection::Rows,
                1,
            ),
        )
        .await
        .expect("broker defers table scope to the host session");
        decode_execute_result_reply_bytes(&payload)
            .expect_err("FlagSession still returns an error");
        assert!(
            session.called.get(),
            "host-authoritative grants must dispatch execute"
        );
        let (table, session) = grant_flag_session_with_policy(GuestSqlPolicy::host_authoritative());
        let payload = dispatch_execute(
            &table,
            "g-db".into(),
            guest_sql_bytes(
                "DROP TABLE books",
                vec![],
                DbPlanStatementKind::Execute,
                DbResultSelection::AffectedRows,
                0,
            ),
        )
        .await
        .expect("grammar rejection is a Cap'n err reply");
        let err = decode_execute_result_reply_bytes(&payload).expect_err("DDL must fail closed");
        assert!(err.to_string().contains("disallowed"), "{err}");
        assert!(
            !session.called.get(),
            "DDL must not dispatch even when the broker defers table scope"
        );
    }

    #[tokio::test]
    async fn over_cap_content_length_never_dispatches_execute() {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        let dispatched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&dispatched);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                match cmd {
                    GrantedCmd::AtomicBudget { resp, .. } => {
                        let _ = resp.send(Ok(16));
                    }
                    GrantedCmd::Execute { resp, .. } => {
                        flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        let _ = resp.send(Err("must not dispatch".into()));
                    }
                    _ => {}
                }
            }
        });
        let (client, server) = tokio::io::duplex(4096);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let body = "x".repeat(32);
        let req = format!(
            "POST /db/execute HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (mut reader, mut writer) = tokio::io::split(client);
        writer.write_all(req.as_bytes()).await.unwrap();
        let mut buf = vec![0u8; 256];
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read(&mut buf))
            .await
            .expect("http response")
            .unwrap();
        let head = String::from_utf8_lossy(&buf[..n]);
        assert!(head.contains("413"), "{head}");
        let body = head.rsplit("\r\n\r\n").next().unwrap_or_default();
        assert_eq!(
            LimitExceeded::from_message(body),
            Some(LimitExceeded::new("maxRequestBytes", 16, 32)),
            "the 413 body carries the typed record: {head}"
        );
        drop(writer);
        let _ = serve.await;
        assert!(
            !dispatched.load(std::sync::atomic::Ordering::SeqCst),
            "execute must not be dispatched for an over-cap Content-Length"
        );
    }

    #[tokio::test]
    async fn chunked_execute_is_rejected_before_dispatch() {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        let dispatched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&dispatched);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                match cmd {
                    GrantedCmd::AtomicBudget { resp, .. } => {
                        let _ = resp.send(Ok(4096));
                    }
                    GrantedCmd::Execute { resp, .. } => {
                        flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        let _ = resp.send(Err("must not dispatch".into()));
                    }
                    _ => {}
                }
            }
        });
        let (client, server) = tokio::io::duplex(4096);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        // Real HTTP chunk framing. Concatenating these bytes as a Cap'n payload
        // would be accepted by a decoder that never dechunks.
        let req = "POST /db/execute HTTP/1.1\r\n\
Authorization: Bearer grant-1\r\n\
Transfer-Encoding: chunked\r\n\
\r\n\
5\r\nhello\r\n0\r\n\r\n";
        let (mut reader, mut writer) = tokio::io::split(client);
        writer.write_all(req.as_bytes()).await.unwrap();
        let mut buf = vec![0u8; 256];
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read(&mut buf))
            .await
            .expect("http response")
            .unwrap();
        let head = String::from_utf8_lossy(&buf[..n]);
        assert!(head.contains("400"), "{head}");
        drop(writer);
        let _ = serve.await;
        assert!(
            !dispatched.load(std::sync::atomic::Ordering::SeqCst),
            "execute must not be dispatched for a chunked body"
        );
    }

    /// Sends one raw request to `handle_conn` and returns the whole response.
    /// `/events/read` commands are answered by `answer`; the returned flag
    /// says whether any reached it.
    async fn events_read_exchange(
        request: String,
        answer: fn(EventReadRequest) -> Result<EventReadPage, PluginError>,
    ) -> (String, bool) {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        let dispatched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&dispatched);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                if let GrantedCmd::ReadEvents {
                    invocation,
                    request,
                    resp,
                } = cmd
                {
                    assert_eq!(invocation, "grant-1");
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = resp.send(answer(request));
                }
            }
        });
        let (client, server) = tokio::io::duplex(1 << 16);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let (mut reader, mut writer) = tokio::io::split(client);
        writer.write_all(request.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut out))
            .await
            .expect("http response")
            .unwrap();
        drop(writer);
        let _ = serve.await;
        (
            String::from_utf8_lossy(&out).into_owned(),
            dispatched.load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    /// `POST /events/read` with `body` under the test grant.
    fn events_read_request(body: &str) -> String {
        format!(
            "POST /events/read HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn events_read_route_answers_with_the_page_json() {
        let (response, dispatched) = events_read_exchange(
            events_read_request(r#"{"after":"v1.a","types":["t"],"limit":2}"#),
            |request| {
                assert_eq!(request.after, "v1.a");
                assert_eq!(request.types, vec!["t".to_string()]);
                assert_eq!(request.limit, 2);
                Ok(EventReadPage {
                    cursor: "v1.b".into(),
                    more: true,
                    ..EventReadPage::default()
                })
            },
        )
        .await;
        assert!(dispatched);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let body = response.rsplit("\r\n\r\n").next().unwrap_or_default();
        let page: EventReadPage = serde_json::from_str(body).expect("page json");
        assert_eq!(page.cursor, "v1.b");
        assert!(page.more);
    }

    #[tokio::test]
    async fn events_read_route_carries_host_refusals() {
        let (response, dispatched) = events_read_exchange(events_read_request("{}"), |_| {
            Err(PluginError::forbidden("not a consented subscription"))
        })
        .await;
        assert!(dispatched);
        assert!(!response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("forbidden"), "{response}");
    }

    #[tokio::test]
    async fn events_read_route_checks_the_body_before_dispatch() {
        let never = |_| Ok(EventReadPage::default());
        let (response, dispatched) =
            events_read_exchange(events_read_request(r#"{"bogus":1}"#), never).await;
        assert!(!dispatched, "{response}");
        assert!(response.contains("invalid_params"), "{response}");

        let oversized = format!(
            "POST /events/read HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n",
            MAX_EVENT_READ_BODY_BYTES + 1
        );
        let (response, dispatched) = events_read_exchange(oversized, never).await;
        assert!(!dispatched);
        assert!(response.contains("413"), "{response}");

        let chunked = "POST /events/read HTTP/1.1\r\n\
Authorization: Bearer grant-1\r\n\
Transfer-Encoding: chunked\r\n\
\r\n\
2\r\n{}\r\n0\r\n\r\n"
            .to_string();
        let (response, dispatched) = events_read_exchange(chunked, never).await;
        assert!(dispatched, "a chunked body is read whole: {response}");
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }

    /// Sends one raw request to `handle_conn` and returns the whole response.
    /// `/sockets/*` commands are answered by `answer`; the returned flag says
    /// whether any reached it.
    async fn sockets_exchange(
        request: String,
        answer: fn(SocketCall) -> Result<SocketReply, PluginError>,
    ) -> (String, bool) {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        let dispatched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&dispatched);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                if let GrantedCmd::Sockets {
                    invocation,
                    call,
                    resp,
                } = cmd
                {
                    assert_eq!(invocation, "grant-1");
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = resp.send(answer(call));
                }
            }
        });
        let (client, server) = tokio::io::duplex(1 << 16);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let (mut reader, mut writer) = tokio::io::split(client);
        writer.write_all(request.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut out))
            .await
            .expect("http response")
            .unwrap();
        drop(writer);
        let _ = serve.await;
        (
            String::from_utf8_lossy(&out).into_owned(),
            dispatched.load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    /// `POST /sockets/<op>` with `body` under the test grant.
    fn sockets_request(op: &str, body: &str) -> String {
        format!(
            "POST /sockets/{op} HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn sockets_route_answers_connect_with_the_socket_json() {
        let (response, dispatched) = sockets_exchange(
            sockets_request(
                "connect",
                r#"{"url":"wss://abs.example/","attachment":"aGk="}"#,
            ),
            |call| {
                let SocketCall::Connect(request) = call else {
                    panic!("expected connect");
                };
                assert_eq!(request.url, "wss://abs.example/");
                Ok(SocketReply::Connected(bookclerk_plugin_abi::SocketInfo {
                    socket: "g1_a".into(),
                    url: request.url,
                    protocol: None,
                    attachment: request.attachment,
                }))
            },
        )
        .await;
        assert!(dispatched);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let body = response.rsplit("\r\n\r\n").next().unwrap_or_default();
        let info: serde_json::Value = serde_json::from_str(body).expect("socket json");
        assert_eq!(info["socket"], "g1_a");
        assert_eq!(info["attachment"], "aGk=");
    }

    #[tokio::test]
    async fn sockets_route_reads_a_largest_escaped_text_frame() {
        let body = serde_json::to_string(&crate::granted_sockets::RouteSend {
            socket: "g1_a".into(),
            frame: crate::granted_sockets::RouteFrame::Text(
                "\0".repeat(bookclerk_plugin_abi::MAX_SOCKET_FRAME_BYTES as usize),
            ),
        })
        .expect("send json");
        let (response, dispatched) = sockets_exchange(sockets_request("send", &body), |call| {
            assert!(matches!(call, SocketCall::Send { .. }));
            Ok(SocketReply::Done)
        })
        .await;
        assert!(dispatched, "{response}");
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }

    #[tokio::test]
    async fn sockets_route_carries_host_refusals() {
        let (response, dispatched) = sockets_exchange(
            sockets_request("send", r#"{"socket":"g1_a","frame":{"text":"hi"}}"#),
            |_| Err(PluginError::not_found("socket closed")),
        )
        .await;
        assert!(dispatched);
        assert!(response.contains("not_found"), "{response}");
    }

    #[tokio::test]
    async fn sockets_route_checks_the_call_before_dispatch() {
        let never = |_| Ok(SocketReply::Done);
        let (response, dispatched) = sockets_exchange(
            sockets_request("send", r#"{"socket":"../x","frame":{"text":"hi"}}"#),
            never,
        )
        .await;
        assert!(!dispatched, "{response}");
        assert!(response.contains("invalid_params"), "{response}");

        let (response, dispatched) = sockets_exchange(sockets_request("open", "{}"), never).await;
        assert!(!dispatched);
        assert!(response.starts_with("HTTP/1.1 404"), "{response}");

        let oversized = format!(
            "POST /sockets/send HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n",
            MAX_SOCKET_ROUTE_BODY_BYTES + 1
        );
        let (response, dispatched) = sockets_exchange(oversized, never).await;
        assert!(!dispatched);
        assert!(response.contains("413"), "{response}");

        let (response, dispatched) = sockets_exchange(sockets_request("list", "{}"), |call| {
            assert_eq!(call, SocketCall::List);
            Ok(SocketReply::Listed(Vec::new()))
        })
        .await;
        assert!(dispatched);
        assert!(response.ends_with(r#"{"sockets":[]}"#), "{response}");
    }

    /// Records every `Sockets` call it serves.
    #[derive(Default)]
    struct RecordingSockets {
        /// Calls served, in order, as `op socket`.
        calls: RefCell<Vec<String>>,
    }

    #[async_trait::async_trait(?Send)]
    impl Sockets for RecordingSockets {
        async fn connect(
            &self,
            request: bookclerk_plugin_abi::SocketConnectRequest,
        ) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::SocketInfo> {
            self.calls
                .borrow_mut()
                .push(format!("connect {}", request.url));
            Ok(bookclerk_plugin_abi::SocketInfo {
                socket: "g1_a".into(),
                url: request.url,
                protocol: None,
                attachment: Vec::new(),
            })
        }
        async fn send(
            &self,
            socket: String,
            _frame: bookclerk_plugin_abi::SocketFrame,
        ) -> bookclerk_plugin_abi::Result<()> {
            self.calls.borrow_mut().push(format!("send {socket}"));
            Ok(())
        }
        async fn close(
            &self,
            socket: String,
            code: u16,
            _reason: String,
        ) -> bookclerk_plugin_abi::Result<()> {
            self.calls
                .borrow_mut()
                .push(format!("close {socket} {code}"));
            Ok(())
        }
        async fn set_attachment(
            &self,
            socket: String,
            _attachment: Vec<u8>,
        ) -> bookclerk_plugin_abi::Result<()> {
            self.calls.borrow_mut().push(format!("attachment {socket}"));
            Ok(())
        }
        async fn list(
            &self,
        ) -> bookclerk_plugin_abi::Result<Vec<bookclerk_plugin_abi::SocketInfo>> {
            self.calls.borrow_mut().push("list".into());
            Ok(Vec::new())
        }
        async fn set_heartbeat(
            &self,
            socket: String,
            heartbeat: bookclerk_plugin_abi::SocketHeartbeat,
        ) -> bookclerk_plugin_abi::Result<()> {
            self.calls
                .borrow_mut()
                .push(format!("heartbeat {socket} {}", heartbeat.interval_ms));
            Ok(())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sockets_dispatch_forwards_to_the_granted_broker_only() {
        let broker = Rc::new(RecordingSockets::default());
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        let far = std::time::Instant::now() + Duration::from_secs(60);
        table.borrow_mut().insert(
            "sock".into(),
            GrantedSlot::sockets_only(Rc::clone(&broker) as Rc<dyn Sockets>, far),
        );
        let calls = [
            SocketCall::Connect(bookclerk_plugin_abi::SocketConnectRequest {
                url: "wss://abs.example/".into(),
                ..Default::default()
            }),
            SocketCall::Send {
                socket: "g1_a".into(),
                frame: bookclerk_plugin_abi::SocketFrame::Text("x".into()),
            },
            SocketCall::Close {
                socket: "g1_a".into(),
                code: 1000,
                reason: String::new(),
            },
            SocketCall::SetAttachment {
                socket: "g1_a".into(),
                attachment: Vec::new(),
            },
            SocketCall::List,
            SocketCall::SetHeartbeat {
                socket: "g1_a".into(),
                heartbeat: bookclerk_plugin_abi::SocketHeartbeat::default(),
            },
        ];
        for call in calls {
            dispatch_sockets(&table, "sock".into(), call).await.unwrap();
        }
        assert_eq!(
            *broker.calls.borrow(),
            [
                "connect wss://abs.example/",
                "send g1_a",
                "close g1_a 1000",
                "attachment g1_a",
                "list",
                "heartbeat g1_a 0"
            ]
        );

        // Another binding's grant does not reach the broker.
        table.borrow_mut().insert(
            "events".into(),
            GrantedSlot::events_only(Rc::new(NoEvents) as Rc<dyn EventPublisher>, far),
        );
        let err = dispatch_sockets(&table, "events".into(), SocketCall::List)
            .await
            .unwrap_err();
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Forbidden);
        let err = dispatch_sockets(&table, "missing".into(), SocketCall::List)
            .await
            .unwrap_err();
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Forbidden);

        // An expired grant is refused and dropped.
        let past = std::time::Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        table.borrow_mut().insert(
            "old".into(),
            GrantedSlot::sockets_only(Rc::clone(&broker) as Rc<dyn Sockets>, past),
        );
        let err = dispatch_sockets(&table, "old".into(), SocketCall::List)
            .await
            .unwrap_err();
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Forbidden);
        assert!(!table.borrow().contains_key("old"));
    }

    /// An `EVENTS` publisher that is never called.
    struct NoEvents;

    #[async_trait::async_trait(?Send)]
    impl EventPublisher for NoEvents {
        async fn publish(&self, _event: PluginEvent) -> bookclerk_plugin_abi::Result<PublishOk> {
            Err(PluginError::unsupported("publish"))
        }
    }

    /// Records each `Webhooks` call the granted route reaches.
    #[derive(Default)]
    struct RecordingWebhooks {
        /// One line per call, in order.
        calls: RefCell<Vec<String>>,
    }

    #[async_trait::async_trait(?Send)]
    impl Webhooks for RecordingWebhooks {
        async fn url(&self, name: String) -> bookclerk_plugin_abi::Result<Option<String>> {
            self.calls.borrow_mut().push(format!("url {name}"));
            Ok(Some(format!("https://lib.example.org/hooks/t/{name}")))
        }
        async fn pull(
            &self,
            request: bookclerk_plugin_abi::WebhookPullRequest,
        ) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::WebhookPullPage> {
            self.calls
                .borrow_mut()
                .push(format!("pull {} {}", request.name, request.batch_size));
            Ok(bookclerk_plugin_abi::WebhookPullPage::default())
        }
        async fn ack(
            &self,
            request: bookclerk_plugin_abi::WebhookAckRequest,
        ) -> bookclerk_plugin_abi::Result<()> {
            self.calls
                .borrow_mut()
                .push(format!("ack {} {}", request.name, request.acks.len()));
            Ok(())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn webhooks_dispatch_forwards_to_the_granted_store_only() {
        let store = Rc::new(RecordingWebhooks::default());
        let table: GrantedTable = Rc::new(RefCell::new(HashMap::new()));
        let far = std::time::Instant::now() + Duration::from_secs(60);
        table.borrow_mut().insert(
            "hooks".into(),
            GrantedSlot::webhooks_only(Rc::clone(&store) as Rc<dyn Webhooks>, far),
        );
        let url = dispatch_webhooks(&table, "hooks".into(), WebhookCall::Url("events".into()))
            .await
            .unwrap();
        assert!(matches!(url, WebhookReply::Url(Some(_))));
        let pulled = dispatch_webhooks(
            &table,
            "hooks".into(),
            WebhookCall::Pull(bookclerk_plugin_abi::WebhookPullRequest {
                name: "events".into(),
                batch_size: 5,
                visibility_timeout_ms: 0,
            }),
        )
        .await
        .unwrap();
        assert!(matches!(pulled, WebhookReply::Pulled(_)));
        let acked = dispatch_webhooks(
            &table,
            "hooks".into(),
            WebhookCall::Ack(bookclerk_plugin_abi::WebhookAckRequest {
                name: "events".into(),
                acks: vec!["l1".into()],
                retries: Vec::new(),
            }),
        )
        .await
        .unwrap();
        assert!(matches!(acked, WebhookReply::Done));
        assert_eq!(
            *store.calls.borrow(),
            ["url events", "pull events 5", "ack events 1"]
        );

        // Another binding's grant, an unknown grant and an expired one are
        // refused.
        table.borrow_mut().insert(
            "events".into(),
            GrantedSlot::events_only(Rc::new(NoEvents) as Rc<dyn EventPublisher>, far),
        );
        for invocation in ["events", "missing"] {
            let err =
                dispatch_webhooks(&table, invocation.into(), WebhookCall::Url("events".into()))
                    .await
                    .unwrap_err();
            assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Forbidden);
        }
        let past = std::time::Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        table.borrow_mut().insert(
            "old".into(),
            GrantedSlot::webhooks_only(Rc::clone(&store) as Rc<dyn Webhooks>, past),
        );
        let err = dispatch_webhooks(&table, "old".into(), WebhookCall::Url("events".into()))
            .await
            .unwrap_err();
        assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Forbidden);
        assert!(!table.borrow().contains_key("old"));
    }

    /// Sends one raw `/webhooks/*` request to `handle_conn`; commands are
    /// answered by `answer`. Returns the response and whether any reached it.
    async fn webhooks_exchange(
        request: String,
        answer: fn(WebhookCall) -> Result<WebhookReply, PluginError>,
    ) -> (String, bool) {
        let (cmds_tx, mut cmds_rx) = mpsc::channel(8);
        let dispatched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&dispatched);
        tokio::spawn(async move {
            while let Some(cmd) = cmds_rx.recv().await {
                if let GrantedCmd::Webhooks {
                    invocation,
                    call,
                    resp,
                } = cmd
                {
                    assert_eq!(invocation, "grant-1");
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = resp.send(answer(call));
                }
            }
        });
        let (client, server) = tokio::io::duplex(1 << 16);
        let serve = tokio::spawn(async move { handle_conn(server, "bridge", cmds_tx).await });
        let (mut reader, mut writer) = tokio::io::split(client);
        writer.write_all(request.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_to_end(&mut out))
            .await
            .expect("http response")
            .unwrap();
        drop(writer);
        let _ = serve.await;
        (
            String::from_utf8_lossy(&out).into_owned(),
            dispatched.load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    /// `POST /webhooks/<op>` with `body` under the test grant.
    fn webhooks_request(op: &str, body: &str) -> String {
        format!(
            "POST /webhooks/{op} HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn webhooks_route_answers_and_checks_calls() {
        let (response, dispatched) =
            webhooks_exchange(webhooks_request("url", r#"{"name":"events"}"#), |call| {
                assert!(matches!(call, WebhookCall::Url(ref name) if name == "events"));
                Ok(WebhookReply::Url(Some(
                    "https://lib.example.org/hooks/t/events".into(),
                )))
            })
            .await;
        assert!(dispatched);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("lib.example.org"), "{response}");

        let (response, dispatched) = webhooks_exchange(
            webhooks_request("ack", r#"{"name":"events","acks":["l1"]}"#),
            |_| Err(PluginError::unavailable("store down")),
        )
        .await;
        assert!(dispatched);
        assert!(response.contains("unavailable"), "{response}");

        let never = |_| Ok(WebhookReply::Done);
        let (response, dispatched) =
            webhooks_exchange(webhooks_request("url", r#"{"name":"Bad Name"}"#), never).await;
        assert!(!dispatched, "{response}");
        assert!(response.contains("invalid_params"), "{response}");

        let (response, dispatched) = webhooks_exchange(webhooks_request("open", "{}"), never).await;
        assert!(!dispatched);
        assert!(response.starts_with("HTTP/1.1 404"), "{response}");

        let oversized = format!(
            "POST /webhooks/pull HTTP/1.1\r\nAuthorization: Bearer grant-1\r\nContent-Length: {}\r\n\r\n",
            MAX_WEBHOOK_ROUTE_BODY_BYTES + 1
        );
        let (response, dispatched) = webhooks_exchange(oversized, never).await;
        assert!(!dispatched);
        assert!(response.contains("413"), "{response}");
    }
}
