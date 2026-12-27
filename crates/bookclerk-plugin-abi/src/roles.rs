//! Author-facing async traits for the plugin ABI: the `PluginWorker` root,
//! its exported entrypoints, and the host-served bindings.

use std::pin::Pin;

use tokio::io::AsyncRead;

use crate::generated::{
    ActivityChanged, ActivityEdit, ActivityPage, ActivityQuery, AiModelList, AiRunOk, AiRunParams,
    AuthenticateUserParams, BookLookup, BookPage, BookSearch, CatalogDetailParams, CatalogHit,
    CliInvokeParams, CliInvokeResult, CliSchema, DatabaseAdapterConfig, DeprovisionRequest,
    DownloadAsk, DownloadAsked, DownloadPage, DownloadQuery, DownloadResult, EntityListing,
    EventAckParams, EventPollParams, ExpandCandidatesParams, ExternalUser, FeedList, FeedPage,
    FetchTitleParams, FingerprintBytes, FingerprintPage, FingerprintQuery, FingerprintRead,
    HoldingPage, HoldingQuery, IngressHealth, Invocation, LibraryBook, ListContributorParams,
    ListDealsParams, ListSeriesParams, ListWantedTitlesParams, ListeningProgress,
    ListeningSessionsParams, ListeningSessionsResult, LoginCompleteParams, LoginParams,
    LoginResult, LoginStartResult, MediaDownloadParams, MetadataChapters, MetadataChaptersParams,
    MetadataEditions, MetadataEditionsParams, MetadataFileParseParams, MetadataFileParsed,
    MetadataFileRenderParams, MetadataFileRendered, MetadataLookupParams, MetadataPassages,
    MetadataPassagesParams, MetadataPerson, MetadataPersonParams, MetadataRecord,
    MetadataSearchParams, NamePage, NameQuery, NotifyRaiseParams, NotifyRaised, NotifyReportParams,
    NotifyReported, NotifySendParams, NotifySent, NotifyValidateParams, NotifyValidated,
    ObservabilityBatch, ObservabilityHotReply, ObservabilityHotRequest, ObservabilityOutcome,
    ObservabilityQuery, ObservabilityRows, OriginHeader, PatronLinkParams, PatronLinkUrl,
    PatronListParams, PatronPage, PluginEvent, ProvisionRequest, Provisioned, PublishOk,
    PurchaseHint, PurchaseHintParams, PurchaseHintResult, PurchaseHintsParams, QualityOffersParams,
    QualityOffersResult, ReadFeedParams, ReadPersonalStateParams, ReadPersonalStateResult,
    RefreshCredentialsParams, RefreshCredentialsResult, RevokeAccountParams, ScanLibraryParams,
    ScanPage, ScanParams, SearchCatalogParams, ShelfList, ShelfQuery, SignInRequest,
    SignInResponse, SocketClosed, SocketConnectRequest, SocketFrame, SocketHeartbeat, SocketInfo,
    SocketMessage, SocketMessageOk, SourceAccount, StoreBookPage, StoreSearch, WantedTitles,
    WebhookAckRequest, WebhookDelivered, WebhookPullPage, WebhookPullRequest, WebhookRequest,
    WebhookResponse, WritePersonalStateParams, WritePersonalStateResult,
};
use crate::rpc_types::{
    CopyResult, DomainEvent, EventResult, ExtensibleConfig, JobInvocation, JobOutcome, ListOptions,
    ListPage, ObjectMetadata, PluginDescribe, PutResult, WriteOptions,
};
use crate::PlainFetch;
use crate::{PluginError, Result};

/// How long the default [`ContentSource::purchase_hints`] keeps starting
/// one-title lookups before answering with what it has. Well under the
/// host's 10 s batch deadline, so even a slow last lookup lands before it
/// and a store without a bulk endpoint still returns the titles it priced.
pub const PURCHASE_HINTS_BUDGET: std::time::Duration = std::time::Duration::from_secs(4);

/// How many one-title lookups the default [`ContentSource::purchase_hints`]
/// keeps in flight at once. A store without a bulk endpoint answers a page
/// of cards in about a quarter of the time one lookup after another takes,
/// while staying a polite handful of requests rather than a burst.
pub const PURCHASE_HINTS_CONCURRENCY: usize = 4;

/// The default [`ContentSource::purchase_hints`]: asks
/// [`ContentSource::purchase_hint`] for each query,
/// [`PURCHASE_HINTS_CONCURRENCY`] at a time, those naming a product id
/// first, and starts no lookup once `budget` has passed (those answer
/// `None`).
///
/// # Errors
///
/// The first lookup error, which fails the whole batch.
async fn purchase_hints_one_by_one<S: ContentSource + ?Sized>(
    source: &S,
    params: PurchaseHintsParams,
    budget: std::time::Duration,
) -> Result<Vec<Option<PurchaseHint>>> {
    each_query_within(params, budget, |query| source.purchase_hint(query)).await
}

/// [`ContentSource::purchase_hints_results`] for a store without a bulk
/// endpoint: asks [`ContentSource::purchase_hint_result`] for each query,
/// with the same order, concurrency and [`PURCHASE_HINTS_BUDGET`] as the
/// default [`ContentSource::purchase_hints`]. A query not started within
/// the budget answers an empty result (`found = false`, no records).
///
/// A guest that overrides [`ContentSource::purchase_hint_result`] to
/// return title-search records, but has no bulk endpoint, calls this from
/// its `purchase_hints_results` so batches carry the records too.
///
/// # Arguments
///
/// * `source` - The store answering.
/// * `params` - The batch's queries.
///
/// # Returns
///
/// One result per query, in order.
///
/// # Errors
///
/// The first lookup error, which fails the whole batch.
pub async fn purchase_hint_results_one_by_one<S: ContentSource + ?Sized>(
    source: &S,
    params: PurchaseHintsParams,
) -> Result<Vec<PurchaseHintResult>> {
    each_query_within(params, PURCHASE_HINTS_BUDGET, |query| {
        source.purchase_hint_result(query)
    })
    .await
}

/// Runs `lookup` for each query, [`PURCHASE_HINTS_CONCURRENCY`] at a time,
/// queries naming a product id first, and starts none once `budget` has
/// passed; those answer `T::default()`.
///
/// # Errors
///
/// The first lookup error, which fails the whole batch.
async fn each_query_within<T, F, Fut>(
    params: PurchaseHintsParams,
    budget: std::time::Duration,
    lookup: F,
) -> Result<Vec<T>>
where
    T: Default,
    F: Fn(PurchaseHintParams) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    use futures::stream::{StreamExt, TryStreamExt};

    let started = std::time::Instant::now();
    let mut out: Vec<T> = std::iter::repeat_with(T::default)
        .take(params.queries.len())
        .collect();
    // Queries that already name a product id are one lookup each; title
    // searches come after, and nothing starts past the budget.
    let mut order: Vec<usize> = (0..params.queries.len()).collect();
    order.sort_by_key(|&i| {
        params.queries[i]
            .product_id
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
    });
    let queries = &params.queries;
    let lookup = &lookup;
    let answers: Vec<(usize, T)> = futures::stream::iter(order)
        .map(|i| async move {
            // Checked as each lookup is about to start, not when it was
            // queued, so a slow store stops taking on new titles.
            if started.elapsed() >= budget {
                return Ok((i, T::default()));
            }
            Ok::<_, PluginError>((i, lookup(queries[i].clone()).await?))
        })
        .buffer_unordered(PURCHASE_HINTS_CONCURRENCY)
        .try_collect()
        .await?;
    for (i, answer) in answers {
        out[i] = answer;
    }
    Ok(out)
}

/// A bare hint as a [`PurchaseHintResult`] with no records.
///
/// # Arguments
///
/// * `hint` - The store's answer; `None` when it did not find the title.
#[must_use]
pub fn hint_result(hint: Option<PurchaseHint>) -> PurchaseHintResult {
    PurchaseHintResult {
        found: hint.is_some(),
        hint: hint.unwrap_or_default(),
        records: Vec::new(),
    }
}

#[cfg(test)]
mod purchase_hints_tests {
    use super::*;

    /// Answers every lookup from its product id.
    struct EchoStore;

    #[async_trait::async_trait(?Send)]
    impl ContentSource for EchoStore {
        async fn purchase_hint(&self, params: PurchaseHintParams) -> Result<Option<PurchaseHint>> {
            Ok(params.product_id.map(|product_id| PurchaseHint {
                product_id,
                ..PurchaseHint::default()
            }))
        }
    }

    /// Within the budget each query is looked up; past it no lookup starts
    /// and every query answers `None`.
    ///
    /// # Panics
    ///
    /// When a batch fails or a lookup ran on the wrong side of the budget.
    #[tokio::test(flavor = "current_thread")]
    async fn nothing_starts_past_the_budget() {
        let params = PurchaseHintsParams {
            queries: vec![PurchaseHintParams {
                product_id: Some("p".into()),
                ..PurchaseHintParams::default()
            }],
        };
        let within =
            purchase_hints_one_by_one(&EchoStore, params.clone(), std::time::Duration::MAX)
                .await
                .expect("a batch");
        assert_eq!(within[0].as_ref().map(|h| h.product_id.as_str()), Some("p"));
        let past = purchase_hints_one_by_one(&EchoStore, params, std::time::Duration::ZERO)
            .await
            .expect("a batch");
        assert_eq!(past.len(), 1);
        assert!(past[0].is_none());
    }
}

/// Inclusive byte range for a streamed read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Starting offset.
    pub offset: u64,
    /// Number of bytes; `None` means to end of object.
    pub length: Option<u64>,
}

/// Streamed read result. `body` ownership is transferred to the caller.
pub struct ReadResult {
    /// Object metadata (size, type, checksums).
    pub meta: ObjectMetadata,
    /// Byte stream; drop/cancel aborts the read.
    pub body: Pin<Box<dyn AsyncRead + Send>>,
}

/// Destination capability (storage).
///
/// Cap'n Proto stubs are `!Send`; call these traits from a `LocalSet`.
#[async_trait::async_trait(?Send)]
pub trait Destination {
    /// Metadata without a body; `Ok(None)` when the key is missing.
    async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>>;

    /// One page of keys under `options.prefix`.
    async fn list(&self, options: ListOptions) -> Result<ListPage>;

    /// Streamed read. The body is a transferred stream, not a scalar.
    async fn get(&self, key: &str, range: Option<ByteRange>) -> Result<ReadResult>;

    /// Streamed write. `body` ownership is transferred to the destination.
    ///
    /// When [`WriteOptions::stage_only`] is true, bytes stream into
    /// destination-managed temporary/multipart storage and are not published
    /// until [`Self::commit`]. Hosts, adapters, brokers, and guests must not
    /// spool the complete object locally.
    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> Result<PutResult>;

    /// Server-side copy when the backend supports it.
    async fn copy(&self, from: &str, to: &str) -> Result<CopyResult>;

    /// Delete a key (no-op if missing).
    async fn delete(&self, key: &str) -> Result<()>;

    /// Remove only the object identified by this key and nonempty ETag.
    /// An unsupported guest must fail before issuing any delete.
    async fn delete_if_match(&self, _key: &str, _etag: &str) -> Result<()> {
        Err(PluginError::unsupported("deleteIfMatch"))
    }

    /// Finalize a destination-side staged object using `commit_token`.
    async fn commit(&self, _key: &str, _commit_token: &str) -> Result<PutResult> {
        Err(PluginError::unsupported("commit"))
    }

    /// Abort a destination-side staged object.
    async fn abort_stage(&self, _key: &str, _commit_token: &str) -> Result<()> {
        Err(PluginError::unsupported("abortStage"))
    }

    /// Move one object (`storage.move`). Repeating a finished move succeeds
    /// with [`crate::MoveResult::already_moved`].
    async fn move_object(
        &self,
        _from: &str,
        _to: &str,
        _options: crate::MoveOptions,
    ) -> Result<crate::MoveResult> {
        Err(PluginError::unsupported("move"))
    }

    /// Move a set of objects or a whole prefix (`storage.moveMany`), one
    /// page per call. Safe to repeat.
    async fn move_many(&self, _request: crate::MoveManyRequest) -> Result<crate::MoveManyPage> {
        Err(PluginError::unsupported("moveMany"))
    }

    /// Remove up to [`crate::MAX_BATCH_KEYS`] objects (`storage.deleteMany`),
    /// one outcome per key in order. A missing key succeeds.
    async fn delete_many(&self, _keys: Vec<String>) -> Result<Vec<crate::KeyOutcome>> {
        Err(PluginError::unsupported("deleteMany"))
    }

    /// Probe up to [`crate::MAX_BATCH_KEYS`] objects (`storage.headMany`),
    /// one entry per key in order; `None` when the key is missing.
    async fn head_many(&self, _keys: Vec<String>) -> Result<Vec<Option<ObjectMetadata>>> {
        Err(PluginError::unsupported("headMany"))
    }

    /// Keys changed since a cursor (`storage.changes`).
    async fn changes(&self, _request: crate::ChangesRequest) -> Result<crate::ChangesPage> {
        Err(PluginError::unsupported("changes"))
    }

    /// Translate up to [`crate::MAX_BATCH_KEYS`] host keys into the keys
    /// this destination stores them under (`storage.translateKeys`), one
    /// per host key in order. The same host key must always translate to
    /// the same key.
    async fn translate_keys(&self, _keys: Vec<String>) -> Result<Vec<String>> {
        Err(PluginError::unsupported("translateKeys"))
    }
}

/// Source capability that can open a named object as a stream.
#[async_trait::async_trait(?Send)]
pub trait Source {
    /// Opens `key` for streamed reading.
    async fn open(&self, key: &str) -> Result<ReadResult>;
}

/// Progress reports for a job invocation (never carries media).
#[async_trait::async_trait(?Send)]
pub trait ProgressSink {
    /// Reports `percent` in `0..=100` and an operator-facing `message`.
    async fn report(&self, percent: f32, message: &str) -> Result<()>;
}

/// Transport cancellation. SDKs project this into a locally created
/// `AbortSignal` (AbortSignal is not a serializable Workers RPC value).
#[async_trait::async_trait(?Send)]
pub trait Cancellation {
    /// Returns true when the host has cancelled this invocation.
    ///
    /// Transport or capability failures must surface as `Err`. Callers must
    /// fail closed (abort the invocation) rather than treating a failed poll as
    /// "not cancelled".
    async fn poll(&self) -> Result<bool>;
}

/// Everything one [`JobRunner::job`] invocation may touch.
///
/// Named database bindings are not per job: they arrive on
/// [`Bindings::databases`] at [`PluginWorker::open`].
pub struct JobController {
    /// Durable command envelope.
    pub invocation: JobInvocation,
    /// Input source capability.
    pub input: Box<dyn Source>,
    /// Output destination capability.
    pub output: Box<dyn Destination>,
    /// Progress sink (durable job row).
    pub progress: Box<dyn ProgressSink>,
    /// Cancellation capability (host fence / lease).
    pub cancel: Box<dyn Cancellation>,
}

/// `[triggers] jobs` handler ([`Entrypoints::job_runner`]).
#[async_trait::async_trait(?Send)]
pub trait JobRunner {
    /// Runs `controller.invocation` using the granted capabilities until
    /// completion, suspension, or cancellation.
    async fn job(&self, controller: JobController) -> Result<JobOutcome>;
}

/// `[[events.consumers]]` handler ([`Entrypoints::event_consumer`]).
///
/// Delivery is at-least-once; consume idempotently on
/// [`DomainEvent::deduplication_key`].
#[async_trait::async_trait(?Send)]
pub trait EventConsumer {
    /// Handles one ordered batch and returns exactly one [`EventResult`] per
    /// input event, in order. A short reply is a host-side error: the
    /// missing tail is redelivered.
    async fn event(&self, batch: Vec<DomainEvent>) -> Result<Vec<EventResult>>;
}

/// `EVENTS` binding: host-served outbox publisher ([`Bindings::events`]).
#[async_trait::async_trait(?Send)]
pub trait EventPublisher {
    /// Appends `event` to the host outbox. The host stamps `source` (this
    /// plugin id) and the invocation account; `event_type` must be listed in
    /// `[[events.producers]]`.
    async fn publish(&self, event: PluginEvent) -> Result<PublishOk>;

    /// Reads one page of past outbox events the instance subscribes to,
    /// oldest first, so a plugin can catch up after a gap.
    ///
    /// Only types the instance's consented `[[events.consumers]]` rows
    /// subscribe to come back, through the same schema-version and filter
    /// match as delivery, and only back to `[events].retention_days`.
    ///
    /// # Errors
    ///
    /// The default refuses with `unsupported`; the host publisher validates
    /// the request with [`crate::validate_event_read_request`].
    async fn read(&self, request: crate::EventReadRequest) -> Result<crate::EventReadPage> {
        let _ = request;
        Err(PluginError::unsupported("this EVENTS binding cannot read"))
    }
}

/// `NOTIFY` binding: raises the notification types the plugin declares in
/// `[[notifications.types]]` and takes a notifier's delivery reports
/// ([`Bindings::notify`]).
///
/// The host router applies the administrators' routing rules and each
/// patron's preferences; the raising plugin never learns where the
/// notification went.
#[async_trait::async_trait(?Send)]
pub trait NotificationRaiser {
    /// Raises one notification. The type must be one the plugin declared
    /// (without the plugin prefix the host adds); a patron-audience type
    /// names a patron inside the invocation's account scope. Raises are
    /// rate-limited per instance (`rate_limited`).
    async fn raise(&self, params: NotifyRaiseParams) -> Result<NotifyRaised>;

    /// Reports what became of messages this instance sent, as its service
    /// told it later (a signed webhook, a status poll). Only a notifier
    /// that lists the kind in `[notifier].delivery_reports` may call it
    /// (`forbidden`), and only its own instance's messages match; the rest
    /// come back in [`NotifyReported::unmatched`]. Rate-limited per
    /// instance.
    ///
    /// # Errors
    ///
    /// The default refuses with `unsupported`.
    async fn report(&self, params: NotifyReportParams) -> Result<NotifyReported> {
        let _ = params;
        Err(PluginError::unsupported(
            "this NOTIFY binding takes no delivery reports",
        ))
    }
}

/// `AI` binding: runs a model served by a deployed model plugin
/// ([`Bindings::ai`]).
///
/// The host routes the run to the plugin that serves the named model, or
/// to the model the library chose when the name is a task alias
/// (`@library/text-embeddings`). The caller must hold a grant for the
/// model's task. Each run has a deadline and counts against the calling
/// plugin's budget; work over many items belongs in a job.
#[async_trait::async_trait(?Send)]
pub trait AiRunner {
    /// Runs `params.model` on `params.input`. `not_found` when nothing
    /// deployed serves the model, `forbidden` without the grant for its
    /// task, `rate_limited` over budget, `unavailable` when the model
    /// plugin cannot answer in time.
    async fn run(&self, params: AiRunParams) -> Result<AiRunOk>;
}

/// `[[queues.consumers]]` handler ([`Entrypoints::queue_consumer`]).
///
/// Delivery is at-least-once; consume idempotently on
/// [`QueueMessage::id`](crate::QueueMessage::id).
#[async_trait::async_trait(?Send)]
pub trait QueueConsumer {
    /// Handles one ordered batch from one queue and returns exactly one
    /// [`QueueResult`](crate::QueueResult) per message, in order. A short
    /// reply is a host-side error: the missing tail is redelivered.
    async fn queue(&self, batch: crate::QueueBatch) -> Result<Vec<crate::QueueResult>>;
}

/// `[triggers] crons` handler ([`Entrypoints::scheduled_handler`]), the
/// Workers `scheduled(controller)` trigger.
///
/// Each fire is delivered at least once: an error is retried with backoff,
/// keeping [`ScheduledController::fire_id`](crate::ScheduledController::fire_id)
/// and `scheduled_time`, so dedupe on the fire id.
#[async_trait::async_trait(?Send)]
pub trait ScheduledHandler {
    /// Runs one cron fire to completion.
    ///
    /// # Arguments
    ///
    /// * `controller` - The fire being delivered.
    /// * `cancel` - Host cancellation probe for this fire; it reports
    ///   `true` once the host stops awaiting the fire (fence loss or
    ///   operator cancel), after which side effects should stop.
    async fn scheduled(
        &self,
        controller: crate::ScheduledController,
        cancel: Box<dyn Cancellation>,
    ) -> Result<()>;
}

/// Queue producer binding: host-served send into the queue a
/// `[[queues.producers]]` row names ([`Bindings::queues`]).
#[async_trait::async_trait(?Send)]
pub trait QueueProducer {
    /// Sends one message; the host stamps `source` and assigns the id.
    async fn send(&self, message: crate::QueueSendMessage) -> Result<crate::QueueSendOk>;
    /// Sends up to `MAX_LIST_PAGE` messages in order. `delay_seconds` applies
    /// to every message whose own delay is zero.
    async fn send_batch(
        &self,
        messages: Vec<crate::QueueSendMessage>,
        delay_seconds: u32,
    ) -> Result<crate::QueueSendOk>;
}

/// Durable key/value namespace: Workers `KVNamespace`-shaped binding the host
/// serves from the library database, scoped to the plugin and the namespace a
/// `[[kv_namespaces]]` row names. Values live in the library, so an instance
/// moved to another host reads its own keys.
#[async_trait::async_trait(?Send)]
pub trait KvNamespace {
    /// Reads one key; `found = false` when absent or expired.
    async fn get(&self, key: String) -> Result<crate::KvGetOk>;
    /// Writes one key, replacing any previous value and metadata.
    async fn put(
        &self,
        key: String,
        value: Vec<u8>,
        options: crate::KvPutOptions,
    ) -> Result<crate::KvPutOk>;
    /// Deletes one key; a missing key is not an error.
    async fn delete(&self, key: String) -> Result<crate::KvDeleteOk>;
    /// Lists keys in lexical order, one page at a time.
    async fn list(&self, options: crate::KvListOptions) -> Result<crate::KvListOk>;
}

/// One granted `[[kv_namespaces]]` binding on [`Bindings::kv`].
pub struct NamedKvBinding {
    /// Binding name on `env` (`[[kv_namespaces]] binding`).
    pub name: String,
    /// Namespace the binding is scoped to.
    pub namespace: String,
    /// Host-served namespace.
    pub kv: Box<dyn KvNamespace>,
}

/// One bucket binding delivered on [`Bindings::buckets`].
///
/// The objects of one storage destination under the prefix the operator
/// chose. Keys are relative to that prefix. Only `head`, `list`, `get`,
/// `put` (not staged) and `delete` are served; every other [`Destination`]
/// method fails with `unsupported`.
pub struct NamedBucketBinding {
    /// Binding name on `env` (`[[buckets]] binding`).
    pub name: String,
    /// Host-served bucket.
    pub bucket: Box<dyn Destination>,
}

/// `[[metrics.datasets]]` binding: writes custom metrics data points
/// ([`Bindings::metrics_datasets`]).
///
/// The call, its limits and its sampling are Workers Analytics Engine's
/// `writeDataPoint`; see [`crate::metrics_datasets`]. The host aggregates
/// kept points into OTLP metrics named `<dataset>.<double name>`.
#[async_trait::async_trait(?Send)]
pub trait MetricsDataset {
    /// Writes `points`, in order. A point past a per-point limit refuses
    /// the call (`invalid_params`) and writes none; points past the
    /// invocation's limit refuse it with `limit_exceeded`. Sampling never
    /// refuses a point.
    async fn write_data_points(
        &self,
        points: Vec<crate::DataPoint>,
    ) -> Result<crate::DataPointsWritten>;
}

/// One granted `[[metrics.datasets]]` binding on [`Bindings::metrics_datasets`].
pub struct NamedMetricsDatasetBinding {
    /// Binding name on `env` (`[[metrics.datasets]] binding`).
    pub name: String,
    /// Host-served dataset writer.
    pub dataset: Box<dyn MetricsDataset>,
}

/// Host-brokered outbound WebSockets granted on [`Bindings::sockets`].
///
/// A broker the host runs for the plugin instance holds each socket, so a
/// socket outlives the invocation that opened it and stays open while the
/// guest sleeps. Messages arrive on [`Entrypoints::socket_handler`].
#[async_trait::async_trait(?Send)]
pub trait Sockets {
    /// Opens a socket to `request.url`, which must be on the plugin's
    /// network grant, and returns it once the handshake finished.
    async fn connect(&self, request: SocketConnectRequest) -> Result<SocketInfo>;
    /// Sends one message on an open socket.
    async fn send(&self, socket: String, frame: SocketFrame) -> Result<()>;
    /// Closes a socket; closing an unknown or closed socket is not an error.
    /// A zero `code` sends 1000.
    async fn close(&self, socket: String, code: u16, reason: String) -> Result<()>;
    /// Replaces the attachment the host keeps for a socket.
    async fn set_attachment(&self, socket: String, attachment: Vec<u8>) -> Result<()>;
    /// The instance's open sockets, oldest first.
    async fn list(&self) -> Result<Vec<SocketInfo>>;
    /// Sets, replaces or (with a zero interval) stops the heartbeat the
    /// broker sends on a socket while the guest sleeps.
    async fn set_heartbeat(&self, socket: String, heartbeat: SocketHeartbeat) -> Result<()>;
}

/// `[sockets]` handler: what arrives on host-brokered sockets.
#[async_trait::async_trait(?Send)]
pub trait SocketHandler {
    /// One message arrived on an open socket.
    ///
    /// The reply may ask the host to poll the plugin's events now
    /// ([`SocketMessageOk::poll_events`]), when the message announced
    /// something the poll hands over.
    async fn message(&self, _event: SocketMessage) -> Result<SocketMessageOk> {
        Err(PluginError::unsupported("message"))
    }

    /// A socket closed. The default ignores it.
    async fn closed(&self, _event: SocketClosed) -> Result<()> {
        Ok(())
    }
}

/// The library's answer to one [`Origin::fetch`]: its response head and
/// streamed body.
pub struct OriginReply {
    /// HTTP status code, 100 to 599.
    pub status: u16,
    /// Response header fields in order; repeated names stay separate.
    pub headers: Vec<OriginHeader>,
    /// Response body; `None` when the response has none. Dropping it
    /// abandons the rest of the body.
    pub body: Option<Pin<Box<dyn AsyncRead + Send>>>,
}

/// The library as a relay `ingress` plugin reaches it, granted on
/// [`Bindings::origin`] (`ORIGIN` in the Workers idiom).
///
/// The host serves it and treats every request as the `tunnel` transport:
/// public `https`, never loopback, with the client address the plugin
/// reports. The guest calls it for each request its provider delivers.
#[async_trait::async_trait(?Send)]
pub trait Origin {
    /// Serves one request and answers once the response head is ready; the
    /// body streams after.
    ///
    /// # Arguments
    ///
    /// * `request` - The checked head ([`crate::origin::check_origin_request`]).
    /// * `body` - The request body; `None` when the request has none.
    ///
    /// # Errors
    ///
    /// `invalid_params` for a request refused before the library saw it;
    /// `unavailable` when the library cannot serve now. Any HTTP status,
    /// errors included, is an `Ok` answer.
    async fn fetch(
        &self,
        request: crate::origin::CheckedOriginRequest,
        body: Option<Pin<Box<dyn AsyncRead + Send>>>,
    ) -> Result<OriginReply>;

    /// Opens a WebSocket to the library for one upgrade request and makes
    /// it a socket of the plugin instance's `SOCKETS` binding.
    ///
    /// # Arguments
    ///
    /// * `request` - The checked head ([`crate::origin::check_origin_connect`]).
    /// * `attachment` - The socket's initial attachment.
    ///
    /// # Returns
    ///
    /// The open socket, or the library's answer when it did not upgrade.
    ///
    /// # Errors
    ///
    /// `invalid_params` for a request refused before the library saw it;
    /// `forbidden` when the instance has no `SOCKETS` binding;
    /// `limit_exceeded` when it holds its most sockets; `unavailable` when
    /// the library cannot serve now or does not carry upgrades (the default).
    async fn connect(
        &self,
        request: crate::origin::CheckedOriginRequest,
        attachment: Vec<u8>,
    ) -> Result<crate::generated::OriginConnected> {
        let _ = (request, attachment);
        Err(crate::PluginError::unavailable(
            "this library does not carry WebSocket upgrades",
        ))
    }
}

/// `ingress` entrypoint: a public address provider (a relay, or a dynamic
/// DNS name). The library runs at most one at a time.
#[async_trait::async_trait(?Send)]
pub trait Ingress {
    /// Brings the public address up and answers the origin it serves.
    async fn start(&self) -> Result<crate::generated::IngressStarted>;

    /// Whether the public address is serving now.
    async fn health(&self) -> Result<IngressHealth>;

    /// Takes the public address down; stopping a stopped one is not an
    /// error.
    async fn stop(&self) -> Result<()>;
}

/// `provisioning` entrypoint: guided setup at a cloud provider.
///
/// The host opens the instance with
/// [`InvocationPurpose::Provision`](crate::InvocationPurpose::Provision):
/// `CONFIG` and `SECRETS` hold what is stored so far, and required settings
/// may be missing. The host checks what [`Provisioning::provision`] returns
/// ([`crate::provision::check_provisioned`]) against the manifest's
/// `[provisioning] outputs` and the pinned settings schema before it writes
/// the settings and seals the credentials. The grant is dropped after the
/// call; a plugin that needs a lasting credential returns one it created.
#[async_trait::async_trait(?Send)]
pub trait Provisioning {
    /// Creates what the instance needs with `request.grant`, or updates and
    /// rotates what an earlier run created (its outputs are in `CONFIG` and
    /// `SECRETS`). `invalid_params` for a refused choice in
    /// `request.inputs_json`; `unauthorized` or `forbidden` when the grant
    /// cannot do what is needed.
    async fn provision(&self, request: ProvisionRequest) -> Result<Provisioned>;

    /// Removes what [`Self::provision`] created, with `request.grant` or,
    /// when its kind is `none`, the stored secrets. Removing what is already
    /// gone is not an error; `unauthorized` when no usable credential is at
    /// hand.
    async fn deprovision(&self, request: DeprovisionRequest) -> Result<()> {
        let _ = request;
        Err(crate::PluginError::unsupported("deprovision"))
    }
}

/// `observabilityDestination` entrypoint: sends one signal's batches to an
/// observability platform.
///
/// The host taps its own logs, traces and metrics after redaction, buffers
/// them in memory per destination and signal, and calls the handler for
/// each batch's signal. Each batch is one OTLP export request in the
/// encoding the manifest's `[observability] encoding` asked for. The host
/// owns retries ([`crate::observability::outcome_after_reply`]); a handler
/// the plugin does not implement answers `unsupported`, which the host
/// treats as a permanent failure of the batch.
#[async_trait::async_trait(?Send)]
pub trait ObservabilityDestination {
    /// Liveness / readiness probe: credentials and reachability.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Sends one batch of log records.
    async fn logs(&self, _batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        Err(PluginError::unsupported("logs"))
    }

    /// Sends one batch of spans.
    async fn traces(&self, _batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        Err(PluginError::unsupported("traces"))
    }

    /// Sends one batch of metric data points.
    async fn metrics(&self, _batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        Err(PluginError::unsupported("metrics"))
    }

    /// Answers a read-only query over what a local store keeps; a
    /// destination that is not a store keeps this default.
    async fn query(&self, _request: ObservabilityQuery) -> Result<ObservabilityRows> {
        Err(PluginError::unsupported("query"))
    }

    /// Hands over the rows a local store holds in memory, or writes them to
    /// its files and answers [`ObservabilityHotReply::PagedOutFiles`] when
    /// they do not fit `request.max_bytes`; a destination that is not a store
    /// keeps this default. An `Err` travels as
    /// [`ObservabilityHotReply::Err`].
    async fn hot_rows(&self, _request: ObservabilityHotRequest) -> Result<ObservabilityHotReply> {
        Err(PluginError::unsupported("hotRows"))
    }

    /// Keeps one batch of plugins' custom data points as written: an OTLP
    /// logs request in which every log record is one point
    /// ([`crate::observability::DATA_POINT_EVENT`]). Only a local store
    /// receives it; a destination that is not a store keeps this default.
    async fn data_points(&self, _batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        Err(PluginError::unsupported("dataPoints"))
    }

    /// Receives one batch of tail items: a JSON array in which each item is
    /// one finished unit of work (a request, job, event delivery, pass or
    /// plugin call) with the logs and exceptions recorded while it ran
    /// ([`crate::tail::TailItem`]). Only destinations the library's
    /// `tail_consumers` name receive it; others keep this default.
    async fn tail(&self, _batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        Err(PluginError::unsupported("tail"))
    }
}

/// Host-served inbound webhooks granted on [`Bindings::webhooks`].
///
/// The host serves each `[[webhooks]]` row at a secret URL under the
/// library's public origin, checks and stores each request, and keeps it
/// until the guest acknowledges it or it expires. The methods are shaped
/// like a pulled queue so a feed can treat webhook deliveries and queue
/// messages alike.
#[async_trait::async_trait(?Send)]
pub trait Webhooks {
    /// The URL an outside service should call for webhook `name`; `None`
    /// when the library cannot be reached from the Internet or webhooks are
    /// turned off.
    async fn url(&self, name: String) -> Result<Option<String>>;
    /// Leases up to `request.batch_size` waiting deliveries, oldest first.
    async fn pull(&self, request: WebhookPullRequest) -> Result<WebhookPullPage>;
    /// Deletes acknowledged deliveries and offers retried ones again.
    async fn ack(&self, request: WebhookAckRequest) -> Result<()>;
}

/// `[[webhooks]]` handler: told when the host stored deliveries, and asked
/// to answer requests to a row that sets `respond`.
#[async_trait::async_trait(?Send)]
pub trait WebhookHandler {
    /// The host stored deliveries for one webhook; the guest pulls them
    /// through [`Bindings::webhooks`]. The default ignores the call, and the
    /// plugin reads deliveries on its own schedule.
    async fn delivered(&self, _event: WebhookDelivered) -> Result<()> {
        Ok(())
    }

    /// Answers one checked request to a webhook whose row sets `respond`,
    /// before [`WebhookRequest::deadline_unix_ms`]. The host sends the
    /// response to the waiting caller and stores nothing.
    async fn respond(&self, _request: WebhookRequest) -> Result<WebhookResponse> {
        Err(PluginError::unsupported("respond"))
    }
}

/// What patrons do with books, granted on [`Bindings::activity`].
///
/// The host answers a call only when the operator approved its scope
/// ([`crate::activity::ActivityArea`] names them), and makes a change as the
/// patron it names would: within what that patron may see, and with the
/// event for it published with the plugin as its origin.
#[async_trait::async_trait(?Send)]
pub trait Activity {
    /// Looks up entries of one kind. Without the kind's `.identity` scope the
    /// entries name nobody, and a query for one patron is `forbidden`.
    async fn list(&self, query: ActivityQuery) -> Result<ActivityPage>;
    /// Makes one change for one patron. Repeating a change is safe: it
    /// answers `unchanged` and publishes nothing.
    async fn change(&self, edit: ActivityEdit) -> Result<ActivityChanged>;
}

/// The books the library knows, granted on [`Bindings::library`].
///
/// Each call needs the scope of its own part of the library
/// ([`crate::library::LibraryArea`] names them). A lookup for one patron
/// answers what that patron may see.
#[async_trait::async_trait(?Send)]
pub trait Library {
    /// Finds books by words, or walks all of them. Needs
    /// `library.books:read`.
    async fn search(&self, params: BookSearch) -> Result<BookPage>;
    /// One book with its editions, series and people. Needs
    /// `library.books:read`.
    async fn get(&self, params: BookLookup) -> Result<LibraryBook>;
    /// The series, authors or narrators of the library's books. Needs
    /// `library.books:read`.
    async fn names(&self, params: NameQuery) -> Result<NamePage>;
    /// How far downloads are. Needs `library.downloads:read`.
    async fn downloads(&self, params: DownloadQuery) -> Result<DownloadPage>;
    /// Asks for a download of a book an account holds. Needs
    /// `library.downloads:write`.
    async fn request_download(&self, params: DownloadAsk) -> Result<DownloadAsked>;
    /// Who has which editions. Without `library.holdings.identity:read` the
    /// entries name nobody. Needs `library.holdings:read`.
    async fn holdings(&self, params: HoldingQuery) -> Result<HoldingPage>;
    /// The stored copies whose every audio file has a fingerprint. Needs
    /// `library.fingerprints:read`.
    async fn fingerprints(&self, params: FingerprintQuery) -> Result<FingerprintPage>;
    /// One fingerprint's bytes, a stretch at a time. Needs
    /// `library.fingerprints:read`.
    async fn fingerprint(&self, params: FingerprintRead) -> Result<FingerprintBytes>;
}

/// Books in the stores and a patron's recommendations, granted on
/// [`Bindings::discover`]. No answer carries a price.
#[async_trait::async_trait(?Send)]
pub trait Discover {
    /// Searches the stores. Needs `discover.search:read`.
    async fn search(&self, params: StoreSearch) -> Result<StoreBookPage>;
    /// The shelves recommended to a patron. Needs `discover.shelves:read`.
    async fn shelves(&self, patron_id: String) -> Result<ShelfList>;
    /// The books on one of them. Needs `discover.shelves:read`.
    async fn shelf(&self, params: ShelfQuery) -> Result<StoreBookPage>;
}

/// The library's patrons, granted on [`Bindings::patrons`].
///
/// A link is made only by the patron: they open a one-time address, sign in
/// and confirm, so an outside account can never claim to be someone else.
#[async_trait::async_trait(?Send)]
pub trait Patrons {
    /// Active patrons by name. Needs `patrons:read`.
    async fn list(&self, params: PatronListParams) -> Result<PatronPage>;
    /// A one-time address that links an outside account to the patron who
    /// opens and confirms it. Needs `patrons:write`.
    async fn link_url(&self, params: PatronLinkParams) -> Result<PatronLinkUrl>;
    /// The patron one of the plugin's outside accounts is linked to. Needs
    /// `patrons:write`.
    async fn linked(&self, external_id: String) -> Result<Option<String>>;
    /// Removes a link; removing one that does not exist succeeds. Needs
    /// `patrons:write`.
    async fn unlink(&self, external_id: String) -> Result<()>;
}

/// One granted `[[queues.producers]]` binding on [`Bindings::queues`].
pub struct NamedQueueBinding {
    /// Binding name on `env` (`[[queues.producers]] binding`).
    pub name: String,
    /// Queue the binding sends to.
    pub queue: String,
    /// Host-served producer.
    pub producer: Box<dyn QueueProducer>,
}

/// Storefront content source (not byte [`Source`]).
///
/// Every method takes and returns the typed Cap'n Proto payload structs from
/// [`crate::generated`]; absent methods return
/// [`PluginError::unsupported`].
#[async_trait::async_trait(?Send)]
pub trait ContentSource {
    /// Password or one-shot OAuth login. The host seals
    /// [`LoginResult::credentials`] into `encrypted_secrets`.
    async fn login(&self, _params: LoginParams) -> Result<LoginResult> {
        Err(PluginError::unsupported("login"))
    }

    /// One page of one account's library scan pass; the host upserts
    /// [`ScanPage::books`] and drives the pass by `next_cursor`.
    async fn scan(&self, _params: ScanParams) -> Result<ScanPage> {
        Err(PluginError::unsupported("scan"))
    }

    /// Fetch one title into `params.cache_dir` and return plain media paths.
    async fn fetch_title(&self, _params: FetchTitleParams) -> Result<PlainFetch> {
        Err(PluginError::unsupported("fetchTitle"))
    }

    /// Accounts the guest knows about.
    async fn list_accounts(&self) -> Result<Vec<SourceAccount>> {
        Err(PluginError::unsupported("listAccounts"))
    }

    /// Begin an interactive OAuth login.
    async fn login_start(&self, _params: LoginParams) -> Result<LoginStartResult> {
        Err(PluginError::unsupported("loginStart"))
    }

    /// Finish an interactive OAuth login started by [`Self::login_start`].
    async fn login_complete(&self, _params: LoginCompleteParams) -> Result<LoginResult> {
        Err(PluginError::unsupported("loginComplete"))
    }

    /// Answers one browser request of a sign-in started by
    /// [`Self::login_start`]. The host serves
    /// [`crate::SignInOffer::path`] on the library's own origin and forwards
    /// every request under it here, in the manner of a Workers `fetch`
    /// handler.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; the host then answers the browser
    /// `502`.
    async fn login_request(&self, _params: SignInRequest) -> Result<SignInResponse> {
        Err(PluginError::unsupported("loginRequest"))
    }

    /// Free-text storefront catalog search.
    async fn search_catalog(&self, _params: SearchCatalogParams) -> Result<Vec<CatalogHit>> {
        Err(PluginError::unsupported("searchCatalog"))
    }

    /// Related-title expansion from a seed title.
    ///
    /// A store that declares `CatalogCapabilities.related_listing` answers a
    /// seed naming only one of its own product ids (no title, people or
    /// series) with that product's related list and nothing else; the
    /// host's catalog fill sends such seeds for the books the library holds
    /// or wishes for.
    async fn expand_candidates(&self, _params: ExpandCandidatesParams) -> Result<Vec<CatalogHit>> {
        Err(PluginError::unsupported("expandCandidates"))
    }

    /// Purchase link / price hint; `Ok(None)` when the title is unknown.
    async fn purchase_hint(&self, _params: PurchaseHintParams) -> Result<Option<PurchaseHint>> {
        Err(PluginError::unsupported("purchaseHint"))
    }

    /// Purchase links / price hints for several titles in one call, one
    /// answer per query in order.
    ///
    /// The default asks [`Self::purchase_hint`] for each query,
    /// [`PURCHASE_HINTS_CONCURRENCY`] at a time, queries that already name
    /// a product id first (one lookup each) and title searches after, and
    /// stops at the first error. It starts no lookup once
    /// [`PURCHASE_HINTS_BUDGET`] has passed and answers `None` for the rest,
    /// so the host's batch gets what the store managed instead of nothing.
    /// A guest whose backend prices many products per request overrides
    /// this to make one request. A `rate_limited` error applies to the
    /// whole batch.
    async fn purchase_hints(
        &self,
        params: PurchaseHintsParams,
    ) -> Result<Vec<Option<PurchaseHint>>> {
        purchase_hints_one_by_one(self, params, PURCHASE_HINTS_BUDGET).await
    }

    /// [`Self::purchase_hint`] with the priced records a title search
    /// matched (`PurchaseHintResult.records`), for a host that asked with
    /// `lookup = title`.
    ///
    /// The default wraps [`Self::purchase_hint`] and returns no records, so
    /// the host falls back to the bare hint. A guest that can tell its
    /// search results apart (identifiers, credits, kinds) overrides this
    /// and [`Self::purchase_hints_results`].
    async fn purchase_hint_result(&self, params: PurchaseHintParams) -> Result<PurchaseHintResult> {
        Ok(hint_result(self.purchase_hint(params).await?))
    }

    /// [`Self::purchase_hints`] with each query's priced records, as
    /// [`Self::purchase_hint_result`] gives them for one query.
    ///
    /// The default wraps [`Self::purchase_hints`] and returns no records.
    async fn purchase_hints_results(
        &self,
        params: PurchaseHintsParams,
    ) -> Result<Vec<PurchaseHintResult>> {
        Ok(self
            .purchase_hints(params)
            .await?
            .into_iter()
            .map(hint_result)
            .collect())
    }

    /// Current storefront deals.
    async fn list_deals(&self, _params: ListDealsParams) -> Result<Vec<CatalogHit>> {
        Err(PluginError::unsupported("listDeals"))
    }

    /// Full catalog record for one product; `Ok(None)` when unknown.
    async fn catalog_detail(&self, _params: CatalogDetailParams) -> Result<Option<CatalogHit>> {
        Err(PluginError::unsupported("catalogDetail"))
    }

    /// One page of the books of a series, by the store's own series id, with
    /// the store's text for the series. The host asks only when the guest
    /// declares `CatalogCapabilities.series_listing`.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`.
    async fn list_series(&self, _params: ListSeriesParams) -> Result<EntityListing> {
        Err(PluginError::unsupported("listSeries"))
    }

    /// One page of the books of a contributor, by the store's own id for
    /// them, with the store's biography and photo. The host asks only when
    /// the guest declares `CatalogCapabilities.contributor_listing`.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`.
    async fn list_contributor(&self, _params: ListContributorParams) -> Result<EntityListing> {
        Err(PluginError::unsupported("listContributor"))
    }

    /// The feeds this install offers, given its settings: ranked lists of
    /// books the host shows as Discover shelves. The host asks only when the
    /// guest declares `CatalogCapabilities.feeds`.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`.
    async fn list_feeds(&self) -> Result<FeedList> {
        Err(PluginError::unsupported("listFeeds"))
    }

    /// One page of one feed named by [`Self::list_feeds`], in list order.
    /// The host asks only when the guest declares `CatalogCapabilities.feeds`.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; an unknown `feed_id` answers
    /// `not_found`.
    async fn read_feed(&self, _params: ReadFeedParams) -> Result<FeedPage> {
        Err(PluginError::unsupported("readFeed"))
    }

    /// The account holder's own state on the store (listening position,
    /// finished flag, ratings, review) for `params.product_ids`, or every
    /// title that changed since `params.sync_token` when the list is empty.
    /// It must not download, license or change anything; the host asks only
    /// when the guest declares `CatalogCapabilities.personal_reads`. An
    /// entry without a position says the store has none and may get
    /// Bookclerk's: leave a title that could not be looked up out.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`.
    async fn read_personal_state(
        &self,
        _params: ReadPersonalStateParams,
    ) -> Result<ReadPersonalStateResult> {
        Err(PluginError::unsupported("readPersonalState"))
    }

    /// Save the account holder's own state on the store, one outcome per
    /// change. The host sends only fields the guest declares in
    /// `CatalogCapabilities.personal_writes`.
    ///
    /// A store that throttles or refuses the sign-in part-way answers the
    /// outcomes it has with `stop_code` (and `stop_message`,
    /// `stop_retry_after_ms`): the host keeps them and, after
    /// `rate_limited`, sends the other changes again.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; a failure of the whole call (bad
    /// sign-in, store down) before any change was answered is an error, a
    /// refusal of one title is its outcome.
    async fn write_personal_state(
        &self,
        _params: WritePersonalStateParams,
    ) -> Result<WritePersonalStateResult> {
        Err(PluginError::unsupported("writePersonalState"))
    }

    /// One page of the titles the account holder wants to read. The host
    /// keeps the list and that patron's wishlist the same,
    /// and asks only when the guest declares
    /// `CatalogCapabilities.wanted_titles`. Every page must be of one list:
    /// a title missing from all of them reads as no longer wanted.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`.
    async fn list_wanted_titles(&self, _params: ListWantedTitlesParams) -> Result<WantedTitles> {
        Err(PluginError::unsupported("listWantedTitles"))
    }

    /// The audio quality `params.account_id` would download for each title
    /// today, one answer per title id in order. It must not license or
    /// download anything; the host asks only when the guest declares
    /// `CatalogCapabilities.quality_offers`.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; a store's own error fails the
    /// whole batch.
    async fn quality_offers(&self, _params: QualityOffersParams) -> Result<QualityOffersResult> {
        Err(PluginError::unsupported("qualityOffers"))
    }

    /// Refreshes `params.account_id`'s sign-in when its access token
    /// expires within `params.refresh_within_ms`, and says until when the
    /// token it now holds is good. The install that keeps a single-keeper
    /// account calls this ahead of expiry; it must not download or license.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; the host then refreshes the
    /// account only as a side effect of its other calls.
    async fn refresh_credentials(
        &self,
        _params: RefreshCredentialsParams,
    ) -> Result<RefreshCredentialsResult> {
        Err(PluginError::unsupported("refreshCredentials"))
    }

    /// Undo store-side state for one account before the host deletes its
    /// stored credentials, such as deregistering the device registered at
    /// login.
    ///
    /// The default does nothing, which is right for stores that keep no
    /// per-login state.
    ///
    /// # Errors
    ///
    /// Returns an error when the store rejects the sign-out. The host logs it
    /// and revokes the account anyway.
    async fn revoke_account(&self, _params: RevokeAccountParams) -> Result<()> {
        Ok(())
    }

    /// Storefront health.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Operator-facing diagnostic lines.
    async fn diagnose(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// `remoteLibrary` entrypoint: long-running remote-library lifecycle.
///
/// Event delivery is [`EventConsumer`]; credential verification is [`Oidc`].
#[async_trait::async_trait(?Send)]
pub trait RemoteLibrary {
    /// Liveness.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Start long-running work after the host has granted bindings.
    async fn start(&self) -> Result<()> {
        Ok(())
    }

    /// Stop long-running work.
    async fn stop(&self) -> Result<()> {
        Ok(())
    }

    /// Operator-facing diagnostic lines.
    async fn diagnose(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Re-sync the remote library.
    async fn scan_library(&self, _params: ScanLibraryParams) -> Result<()> {
        Err(PluginError::unsupported("scanLibrary"))
    }

    /// Push / pull listening progress; the host upserts the rows.
    async fn sync_listening(&self) -> Result<Vec<ListeningProgress>> {
        Err(PluginError::unsupported("syncListening"))
    }

    /// External users observed and not yet acknowledged.
    ///
    /// With `params.ack_follows` the host acknowledges every user it passes
    /// on through [`Self::ack_events`]; keep returning a user until then, so
    /// a lost reply does not lose it. Without it (a host that predates
    /// `ackEvents`), a returned user counts as delivered.
    async fn poll_events(&self, _params: EventPollParams) -> Result<Vec<ExternalUser>> {
        Err(PluginError::unsupported("pollEvents"))
    }

    /// Acknowledges users a [`Self::poll_events`] reply handed over; stop
    /// returning them. The default does nothing, which suits a guest that
    /// treats every returned user as delivered.
    async fn ack_events(&self, _params: EventAckParams) -> Result<()> {
        Ok(())
    }

    /// One page of the listening sessions the remote library recorded: what
    /// is new or changed since `params.cursor`, which the host stores and
    /// sends back. A session sent again under its id replaces the stored
    /// one. Leave it out when the remote library keeps no sessions.
    async fn listening_sessions(
        &self,
        _params: ListeningSessionsParams,
    ) -> Result<ListeningSessionsResult> {
        Err(PluginError::unsupported("listeningSessions"))
    }
}

/// `oidc` entrypoint: relying-party client templates and credential
/// verification on behalf of the host authorization server.
#[async_trait::async_trait(?Send)]
pub trait Oidc {
    /// Plugin-provided OIDC authorization-server client templates. Empty when
    /// the guest only verifies credentials.
    async fn clients(&self) -> Result<Vec<crate::rpc_types::OidcClientTemplate>> {
        Ok(Vec::new())
    }

    /// Verify remote credentials on behalf of the host.
    async fn authenticate_user(&self, _params: AuthenticateUserParams) -> Result<ExternalUser> {
        Err(PluginError::unsupported("authenticateUser"))
    }
}

/// `metadata` entrypoint: bibliographic lookups against a public catalog.
///
/// A provider describes the editions it finds as [`MetadataRecord`]s; the host
/// decides identity. Methods a provider does not serve keep the default,
/// which returns typed `unsupported`.
#[async_trait::async_trait(?Send)]
pub trait MetadataProvider {
    /// Liveness / readiness probe.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Records for the editions `params.identifiers` name, in relevance order.
    async fn lookup(&self, _params: MetadataLookupParams) -> Result<Vec<MetadataRecord>> {
        Err(PluginError::unsupported("lookup"))
    }

    /// Records matching `params.title` (and `params.author` when set), in
    /// relevance order.
    async fn search(&self, _params: MetadataSearchParams) -> Result<Vec<MetadataRecord>> {
        Err(PluginError::unsupported("search"))
    }

    /// Chapter layout of the edition `params.identifiers` name; `found` is
    /// false when the provider has none.
    async fn chapters(&self, _params: MetadataChaptersParams) -> Result<MetadataChapters> {
        Err(PluginError::unsupported("chapters"))
    }

    /// For each identifier in `params`, the work it belongs to and that
    /// work's other editions, so the host can place a print or ebook ISBN
    /// under a work and find the work's audio editions.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; the host then treats the provider
    /// as knowing no editions.
    async fn editions(&self, _params: MetadataEditionsParams) -> Result<MetadataEditions> {
        Err(PluginError::unsupported("editions"))
    }

    /// Free-licensed text about the work `params.identifiers` name, such as
    /// an encyclopedia article's plot summary, in the asked languages. The
    /// host embeds it into the work's narrative vector and keeps the text
    /// with its title, source URL, revision and licence.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; the host then asks no further.
    async fn passages(&self, _params: MetadataPassagesParams) -> Result<MetadataPassages> {
        Err(PluginError::unsupported("passages"))
    }

    /// Biographies and pictures of the author or narrator `params` names,
    /// found by the person's own ids or through their works, each with the
    /// source and licence its credit line needs.
    ///
    /// # Errors
    ///
    /// The default answers `unsupported`; the host then treats the provider
    /// as knowing no people.
    async fn person(&self, _params: MetadataPersonParams) -> Result<MetadataPerson> {
        Err(PluginError::unsupported("person"))
    }
}

/// `mediaDownload` entrypoint: downloads cover images on the host's behalf.
///
/// The fetcher only transports bytes. Each body goes into `sink` under its
/// index in `params.urls` (`"0"`, `"1"`, ...), and the host sniffs, decodes and
/// re-encodes it before anything stores or serves it.
#[async_trait::async_trait(?Send)]
pub trait MediaDownloader {
    /// Liveness / readiness probe.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Fetches every URL in `params.urls` and puts each body into `sink` under
    /// its index. Returns one [`DownloadResult`] per URL, in request order; a URL
    /// that failed carries `error` and `stored = false` rather than failing the
    /// whole call.
    async fn download_media(
        &self,
        _params: MediaDownloadParams,
        _sink: Box<dyn Destination>,
    ) -> Result<Vec<DownloadResult>> {
        Err(PluginError::unsupported("downloadMedia"))
    }
}

/// `metadataFiles` entrypoint: converts metadata files (sidecars) next to an
/// edition's media to and from [`crate::MetadataFileRecord`]s.
///
/// The plugin only converts bytes; the host reads and writes every file and
/// checks every record it returns (see [`crate::metadata_files`]). Methods a
/// plugin does not serve keep the default, which returns typed
/// `unsupported`.
#[async_trait::async_trait(?Send)]
pub trait MetadataFiles {
    /// Liveness / readiness probe.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// What the file in `params.bytes` says, read as `params.dialect`. A file
    /// the dialect cannot read is an `invalid_params` error.
    async fn parse(&self, _params: MetadataFileParseParams) -> Result<MetadataFileParsed> {
        Err(PluginError::unsupported("parse"))
    }

    /// `params.existing` with the fields in `params.fields` set to the
    /// record's values, everything else kept.
    async fn render(&self, _params: MetadataFileRenderParams) -> Result<MetadataFileRendered> {
        Err(PluginError::unsupported("render"))
    }
}

/// `notifier` entrypoint: delivers one host-rendered notification to one
/// destination.
///
/// The host decides what is worth a notification, who gets it and which
/// instance carries it, renders the message, and checks it
/// ([`crate::notifications::check_send_params`]) before it reaches the
/// plugin. Each send is one claimed `notify.send` job, so the host owns
/// retries: answer `rate_limited` (with the service's `Retry-After`) or
/// `unavailable` to be retried; any other error fails that destination.
#[async_trait::async_trait(?Send)]
pub trait Notifier {
    /// Liveness / readiness probe: credentials and reachability.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Delivers `params.message` to `params.destination`.
    async fn send(&self, _params: NotifySendParams) -> Result<NotifySent> {
        Err(PluginError::unsupported("send"))
    }

    /// Normalises and checks a patron's address document before the host
    /// saves it; an address the plugin refuses is `invalid_params`. The
    /// default accepts the document unchanged.
    async fn validate_destination(&self, params: NotifyValidateParams) -> Result<NotifyValidated> {
        Ok(NotifyValidated {
            address_json: params.address_json,
            label: None,
        })
    }

    /// Runs the operator's deliverability check on `params.message`: sends
    /// it the way real messages go, asks checker services how it scores and
    /// merges their findings into advice. Only plugins that declare
    /// `[notifier].deliverability_check` implement it; the default is
    /// `unsupported`.
    async fn check_deliverability(
        &self,
        _params: crate::NotifyDeliverabilityParams,
    ) -> Result<crate::NotifyDeliverabilityReport> {
        Err(PluginError::unsupported("checkDeliverability"))
    }
}

/// `ai` entrypoint: serves models to the host and, through the `AI`
/// binding, to every plugin with the grant.
///
/// The host checks the listing ([`crate::ai::check_models`]), each run
/// before it reaches the plugin
/// ([`crate::ai::check_entrypoint_run_params`]) and each reply
/// ([`crate::ai::check_run_output`]). Outputs are comparable only while
/// the model's revision stays the same, so a plugin changes the revision
/// whenever weights, tokenizer or loaded language packs change.
#[async_trait::async_trait(?Send)]
pub trait AiModels {
    /// Liveness / readiness probe: model files present and loadable.
    async fn health(&self) -> Result<crate::rpc_types::HealthOk> {
        Ok(crate::rpc_types::HealthOk {
            ok: true,
            detail: String::new(),
        })
    }

    /// Lists the models this plugin serves now. Cheap: it must not load a
    /// model.
    async fn models(&self) -> Result<AiModelList> {
        Ok(AiModelList { models: Vec::new() })
    }

    /// Runs the plugin's model `params.model` on `params.input`.
    /// `not_found` for a model it does not serve, `invalid_params` for an
    /// input of another task.
    async fn run(&self, _params: AiRunParams) -> Result<AiRunOk> {
        Err(PluginError::unsupported("run"))
    }
}

/// `cli` entrypoint: guest commands under `bookclerk plugins <id> <command>`.
#[async_trait::async_trait(?Send)]
pub trait PluginCli {
    /// Declared CLI surface. Empty when the guest exposes no commands.
    async fn describe(&self) -> Result<CliSchema> {
        Ok(CliSchema::default())
    }

    /// Runs one plugin CLI command.
    async fn invoke(&self, _params: CliInvokeParams) -> Result<CliInvokeResult> {
        Err(PluginError::unsupported("invoke"))
    }
}

/// Database factory. Sessions cannot survive suspension.
#[async_trait::async_trait(?Send)]
pub trait Database {
    /// Opens an invocation-scoped adapter session.
    async fn open_session(&self) -> Result<Box<dyn AdapterDatabaseSession>>;

    /// Physically deletes one provisioned binding unit.
    ///
    /// `unit_ref` is the adapter-native identity recorded in
    /// `plugin_databases` (SQLite file path, PostgreSQL database name, D1
    /// database name, or a third-party instance id). Missing units are
    /// success so the host can remove the registry row. The default is
    /// unsupported: adapters that cannot prove deletion must fail closed.
    async fn drop_unit(&self, _unit_ref: &str) -> Result<()> {
        Err(PluginError::unsupported("dropUnit"))
    }

    /// Host-private view of the adapter connection (the envelope execute).
    ///
    /// First-party adapters override this. The default advertises no host
    /// machinery; hosts then fall back to the public typed `execute` plane.
    #[cfg(feature = "host")]
    fn host_session(&self) -> Option<Box<dyn crate::host_roles::HostAdapterDatabaseSession>> {
        None
    }
}

/// Host ↔ database adapter session (`capabilities` + typed `execute`).
#[async_trait::async_trait(?Send)]
pub trait AdapterDatabaseSession {
    /// Typed SQL-contract advertisement.
    async fn capabilities(&self) -> Result<crate::DbCapabilities>;

    /// Bootstrap-only SeaORM proxy metadata for the open session.
    async fn bootstrap(&self) -> Result<crate::DbBootstrap> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.bootstrap",
        ))
    }

    /// Typed atomic batch (`execute`). Canonical SQL plus required 1:1 proofs.
    async fn execute(
        &self,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::ExecuteReply>;

    /// `execute` whose reply is framed and counted against the streamed
    /// budget (`maxStreamedResultBytes` / `maxStreamedResultRows`) instead
    /// of the inline caps. One transaction, one snapshot.
    ///
    /// # Errors
    ///
    /// The default fails with `unsupported`; adapters that advertise a
    /// streamed budget answer with the framed reply.
    async fn execute_streamed(
        &self,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::db_stream::ExecuteStream> {
        let _ = request;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.executeStreamed",
        ))
    }

    /// Close the session.
    async fn close(&self) -> Result<()> {
        Ok(())
    }

    /// Identity high-water from adapter catalogs.
    async fn export_identity(&self) -> Result<Vec<crate::DbIdentityHighWater>> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.exportIdentity",
        ))
    }

    /// Restore identity high-water into adapter catalogs.
    async fn import_identity(&self, _rows: &[crate::DbIdentityHighWater]) -> Result<()> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.importIdentity",
        ))
    }

    /// User-visible relation names (excludes engine catalogs).
    async fn list_user_relations(&self) -> Result<Vec<String>> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.listUserRelations",
        ))
    }

    /// Prepare an open restore transaction (deferred FK checks).
    async fn prepare_unit_restore(&self) -> Result<()> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.prepareUnitRestore",
        ))
    }

    /// Drop named user relations (adapter-owned CASCADE / identity companions).
    async fn drop_user_relations(&self, _names: &[String]) -> Result<()> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.dropUserRelations",
        ))
    }

    /// Fail closed when the restore transaction still has FK violations.
    async fn assert_restore_constraints(&self) -> Result<()> {
        Err(crate::PluginError::unsupported(
            "AdapterDatabaseSession.assertRestoreConstraints",
        ))
    }

    /// Opens one consistent, read-only view of this unit for backup capture.
    ///
    /// Every read through [`Self::execute_on_handle`] and
    /// [`Self::export_handle_identity`] sees the same point in time. The
    /// adapter realizes it its own way (a read transaction, an exported
    /// copy); the host never holds a transaction across calls.
    ///
    /// # Errors
    ///
    /// The default fails with `unsupported`; adapters that advertise
    /// `consistentBackupRead` implement it.
    async fn open_read_view(&self) -> Result<crate::DbUnitHandle> {
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.openReadView",
        ))
    }

    /// Opens a fresh, empty staging unit beside the live one for restore.
    ///
    /// Writes through [`Self::execute_on_handle`] land only in the staging
    /// unit until [`Self::commit_staged_unit`]; the live unit is untouched.
    ///
    /// # Errors
    ///
    /// The default fails with `unsupported`; adapters that advertise
    /// `atomicUnitRestore` implement it.
    async fn open_staged_unit(&self) -> Result<crate::DbUnitHandle> {
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.openStagedUnit",
        ))
    }

    /// Runs one atomic batch on a read view (reads only) or a staged unit.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown handle, `invalid_params` for a write on a
    /// read view; the default fails with `unsupported`.
    async fn execute_on_handle(
        &self,
        handle: &str,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::ExecuteReply> {
        let _ = (handle, request);
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.executeOnHandle",
        ))
    }

    /// Identity high-water marks as the handle sees them.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown handle; the default fails with
    /// `unsupported`.
    async fn export_handle_identity(
        &self,
        handle: &str,
    ) -> Result<Vec<crate::DbIdentityHighWater>> {
        let _ = handle;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.exportHandleIdentity",
        ))
    }

    /// Applies identity high-water marks to a staged unit.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown handle; the default fails with
    /// `unsupported`.
    async fn import_handle_identity(
        &self,
        handle: &str,
        rows: &[crate::DbIdentityHighWater],
    ) -> Result<()> {
        let _ = (handle, rows);
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.importHandleIdentity",
        ))
    }

    /// Fails unless every constraint of the staged unit holds.
    ///
    /// # Errors
    ///
    /// `conflict` when a constraint is violated, `not_found` for an unknown
    /// handle; the default fails with `unsupported`.
    async fn assert_handle_constraints(&self, handle: &str) -> Result<()> {
        let _ = handle;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.assertHandleConstraints",
        ))
    }

    /// Atomically makes the staged unit the live unit and closes the handle.
    ///
    /// Afterwards either the whole restored unit is live or the old one
    /// still is.
    ///
    /// # Errors
    ///
    /// Fails when the swap cannot be made; the live unit is then unchanged.
    /// The default fails with `unsupported`.
    async fn commit_staged_unit(&self, handle: &str) -> Result<crate::StagedUnitCommit> {
        let _ = handle;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.commitStagedUnit",
        ))
    }

    /// Releases a read view, a snapshot or a transaction (rolling it back),
    /// or discards an uncommitted staged unit.
    ///
    /// Unknown or already-closed handles are success.
    ///
    /// # Errors
    ///
    /// Fails when the adapter cannot release the handle's resources.
    async fn close_handle(&self, handle: &str) -> Result<()> {
        let _ = handle;
        Ok(())
    }

    /// Starts listening for commit hints on `channels` of this unit.
    ///
    /// Answers once the listener is active, so a subscriber that reads the
    /// database afterwards misses no commit that follows its read
    /// ([`crate::db_notify`]).
    ///
    /// # Errors
    ///
    /// The default fails with `unsupported`; adapters that advertise
    /// `nativeSubscriptions` implement it.
    async fn subscribe(
        &self,
        channels: &[crate::SubscriptionChannel],
    ) -> Result<crate::DbSubscriptionId> {
        let _ = channels;
        Err(PluginError::unsupported("AdapterDatabaseSession.subscribe"))
    }

    /// Waits up to `wait_ms` (at most `maxNotificationWaitMs`) for hints on
    /// `subscription`, answering at once when some are pending.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown subscription; the default fails with
    /// `unsupported`.
    async fn await_notifications(
        &self,
        subscription: &crate::DbSubscriptionId,
        wait_ms: u32,
    ) -> Result<crate::DbNotifications> {
        let _ = (subscription, wait_ms);
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.awaitNotifications",
        ))
    }

    /// Stops a subscription. Unknown or already-stopped ids are success.
    ///
    /// # Errors
    ///
    /// Fails when the adapter cannot release the subscription.
    async fn unsubscribe(&self, subscription: &crate::DbSubscriptionId) -> Result<()> {
        let _ = subscription;
        Ok(())
    }

    /// Opens a read-only snapshot fixed at one point in time before this
    /// returns; batches on it through [`Self::execute_on_handle`] see that
    /// point, and anything but a `SELECT` is refused. The adapter closes it
    /// when its lifetime passes.
    ///
    /// # Arguments
    ///
    /// * `options` - Requested lifetime (clamped to `maxSnapshotMillis`).
    ///
    /// # Errors
    ///
    /// `unavailable` when the session or adapter handle budget stays full;
    /// the default fails with `unsupported` (adapters that advertise
    /// `maxSnapshotMillis` implement it).
    async fn open_snapshot(&self, options: crate::SnapshotOptions) -> Result<crate::DbUnitHandle> {
        let _ = options;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.openSnapshot",
        ))
    }

    /// Begins a serializable read-write transaction pinned to one
    /// connection. Batches through [`Self::execute_on_handle`] run in order
    /// inside it; nothing is visible to others until
    /// [`Self::commit_transaction`]. Past its lifetime, if commit was not
    /// yet sent, the adapter cancels running work, rolls back and refuses
    /// further calls; a commit sent before the lifetime ended may finish
    /// after it, so elapsed time alone does not prove a rollback.
    ///
    /// # Arguments
    ///
    /// * `options` - Requested lifetime (clamped to `maxTransactionMillis`)
    ///   and a label for logs.
    ///
    /// # Errors
    ///
    /// `unavailable` or `deadline_exceeded` when no connection or writer
    /// frees up within the lifetime; the default fails with `unsupported`
    /// (adapters that advertise `maxTransactionMillis` implement it).
    async fn begin_transaction(
        &self,
        options: crate::TransactionOptions,
    ) -> Result<crate::DbUnitHandle> {
        let _ = options;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.beginTransaction",
        ))
    }

    /// Commits a transaction and closes its handle.
    ///
    /// # Errors
    ///
    /// `outcome_unknown` when the commit was sent without a confirmation
    /// (also when the reply never arrives or its error carries no ABI error
    /// code); `transaction_aborted` for a retryable confirmed rollback
    /// (serialization failure, deadlock, busy); any other ABI error code is
    /// a confirmed rollback of this commit. A
    /// handle the adapter no longer holds answers `not_found`, which never
    /// resolves an earlier `outcome_unknown` for it: the caller reconciles
    /// that from its receipt. The default fails with `unsupported`.
    async fn commit_transaction(&self, handle: &str) -> Result<()> {
        let _ = handle;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.commitTransaction",
        ))
    }

    /// Rolls a transaction back and closes its handle. An unknown, expired
    /// or already-closed transaction is success.
    ///
    /// # Errors
    ///
    /// Fails when the adapter cannot confirm the rollback; it then never
    /// reuses the connection while the transaction may be open (it closes
    /// it, or keeps SQLite's single writer held). The default fails with
    /// `unsupported`.
    async fn rollback_transaction(&self, handle: &str) -> Result<()> {
        let _ = handle;
        Err(PluginError::unsupported(
            "AdapterDatabaseSession.rollbackTransaction",
        ))
    }
}

/// Host-granted SQL transport for job plugin authors (no `capabilities`).
#[async_trait::async_trait(?Send)]
pub trait GuestDatabase {
    /// Host-mediated typed batch (`execute`).
    async fn execute(&self, request: crate::ExecuteRequest) -> Result<crate::ExecuteReply>;

    /// Close the grant.
    async fn close(&self) -> Result<()> {
        Ok(())
    }

    /// Negotiated limits of this session (`DbCapabilities`), so a guest can
    /// size requests and reads before sending.
    ///
    /// # Errors
    ///
    /// Hosts answer with the adapter's advertisement; the default fails with
    /// `unsupported` for sessions that predate the method.
    async fn limits(&self) -> Result<crate::DbCapabilities> {
        Err(PluginError::unsupported("GuestDatabase.limits"))
    }

    /// `execute` whose reply is framed and counted against the session's
    /// streamed budget, so a result past the inline caps still arrives whole.
    ///
    /// # Errors
    ///
    /// The default fails with `unsupported` for sessions that predate the
    /// method or advertise no streamed budget.
    async fn execute_streamed(
        &self,
        request: crate::ExecuteRequest,
    ) -> Result<crate::db_stream::ExecuteStream> {
        let _ = request;
        Err(PluginError::unsupported("GuestDatabase.executeStreamed"))
    }
}

/// Whether `granted` approves the consent scope `scope`: by name, or for a
/// scope limited to one publisher (`plugins.price_dropped@<plugin key>:read`)
/// through the one for every publisher.
#[must_use]
pub fn scope_granted(granted: &[String], scope: &str) -> bool {
    let any_publisher = scope.split_once('@').and_then(|(area, rest)| {
        rest.rsplit_once(':')
            .map(|(_, access)| format!("{area}:{access}"))
    });
    granted
        .iter()
        .any(|name| name == scope || any_publisher.as_ref() == Some(name))
}

/// Plain-data portion of [`Bindings`]: every granted value that is not a
/// capability. Hosts build this off the vat thread and attach capabilities
/// when they call `open`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindingValues {
    /// `CONFIG`: granted plugin settings as `application/json`.
    #[serde(default)]
    pub config: ExtensibleConfig,
    /// `SECRETS`: granted secret values as `application/json`; empty payload
    /// when the manifest declares no `[secrets]`.
    #[serde(default)]
    pub secrets: ExtensibleConfig,
    /// Database-adapter bootstrap for the `databaseAdapter` entrypoint.
    /// First-party host-managed adapters receive host-private connect params
    /// in [`Self::config`]; third-party adapters receive this typed bootstrap
    /// (and an empty `config`). `plugin_data_dir` is empty when `config`
    /// carries host-private params instead.
    #[serde(default)]
    pub adapter: DatabaseAdapterConfig,
    /// `NETWORK`: the network grant in effect, with each network setting's
    /// destination and approval state. Read-only feedback for the guest.
    #[serde(default)]
    pub network: crate::NetworkGrant,
    /// `HOST_ENV`: approved `[capabilities.host_env]` values that are set,
    /// keyed by short name (see [`crate::host_values`]).
    #[serde(default)]
    pub host_env: crate::HostValues,
    /// `HOST_FILES`: approved `[capabilities.host_files]` contents keyed by
    /// manifest path (see [`crate::host_values`]).
    #[serde(default)]
    pub host_files: crate::HostValues,
    /// Consent scopes the operator approved, sorted (see [`scope_granted`]).
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Not a binding: why the host opens the entrypoints, carried to the
    /// guest as `Invocation.purpose`. A provision open may lack required
    /// settings and exports only `provisioning`.
    #[serde(default)]
    pub purpose: crate::InvocationPurpose,
}

impl BindingValues {
    /// Bindings carrying only `CONFIG`.
    #[must_use]
    pub fn config(config: ExtensibleConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }
}

/// Host-granted bindings for one [`PluginWorker::open`] (`env` in the
/// Workers idiom). Capability fields are `None` when the manifest does not
/// declare (or the operator did not grant) the binding.
pub struct Bindings {
    /// `CONFIG`: granted plugin settings as `application/json`.
    pub config: ExtensibleConfig,
    /// `SECRETS`: granted secret values; empty payload when none.
    pub secrets: ExtensibleConfig,
    /// Database-adapter bootstrap (see [`BindingValues::adapter`]).
    pub adapter: DatabaseAdapterConfig,
    /// `EVENTS`: outbox publisher; `None` unless `[[events.producers]]` is
    /// granted.
    pub events: Option<Box<dyn EventPublisher>>,
    /// Named plugin-owned `[[databases]]` bindings: isolated databases
    /// separate from the Bookclerk library and from every other plugin.
    pub databases: Vec<(String, Box<dyn GuestDatabase>)>,
    /// Host cancellation for the whole invocation (fence / lease loss).
    pub cancel: Box<dyn Cancellation>,
    /// `WORK_FS`: host-granted object storage for durable plugin files;
    /// `None` unless `[work_fs]` is granted. Job input/output travel on
    /// [`JobController`], never here.
    pub storage: Option<Box<dyn Destination>>,
    /// Named `[[queues.producers]]` bindings; empty when none is granted.
    pub queues: Vec<NamedQueueBinding>,
    /// Named `[[kv_namespaces]]` bindings; empty when none is granted.
    pub kv: Vec<NamedKvBinding>,
    /// Named `[[buckets]]` bindings; empty when none is granted or mapped.
    pub buckets: Vec<NamedBucketBinding>,
    /// Named `[[metrics.datasets]]` bindings; empty when none is granted.
    pub metrics_datasets: Vec<NamedMetricsDatasetBinding>,
    /// `SOCKETS`: host-brokered WebSockets; `None` unless `[sockets]` is
    /// granted.
    pub sockets: Option<Box<dyn Sockets>>,
    /// `WEBHOOKS`: the instance's inbound webhooks; `None` unless the
    /// manifest declares `[[webhooks]]`.
    pub webhooks: Option<Box<dyn Webhooks>>,
    /// `NETWORK`: the network grant in effect (see
    /// [`BindingValues::network`]).
    pub network: crate::NetworkGrant,
    /// `HOST_ENV`: approved host variables (see [`BindingValues::host_env`]).
    pub host_env: crate::HostValues,
    /// `HOST_FILES`: approved host files (see [`BindingValues::host_files`]).
    pub host_files: crate::HostValues,
    /// Consent scopes the operator approved (see [`Self::granted`]).
    pub scopes: Vec<String>,
    /// `NOTIFY`: raises declared notification types; `None` unless the
    /// manifest declares `[[notifications.types]]`.
    pub notify: Option<Box<dyn NotificationRaiser>>,
    /// `ORIGIN`: the library, for the active relay `ingress` plugin; `None`
    /// for every other plugin.
    pub origin: Option<Box<dyn Origin>>,
    /// `AI`: runs models served by model plugins; `None` unless the
    /// manifest declares `[ai] calls` and the operator approved it.
    pub ai: Option<Box<dyn AiRunner>>,
    /// `ACTIVITY`: what patrons do with books; `None` unless a scope of
    /// `[bindings.activity.*]` was approved.
    pub activity: Option<Box<dyn Activity>>,
    /// `PATRONS`: the library's patrons and their links; `None` unless a
    /// scope of `[bindings.patrons]` was approved.
    pub patrons: Option<Box<dyn Patrons>>,
    /// `LIBRARY`: the books the library knows; `None` unless a scope of
    /// `[bindings.library.*]` was approved.
    pub library: Option<Box<dyn Library>>,
    /// `DISCOVER`: the stores and a patron's shelves; `None` unless a scope
    /// of `[bindings.discover.*]` was approved.
    pub discover: Option<Box<dyn Discover>>,
}

impl Bindings {
    /// Bindings with only plain values (no capabilities); tests and
    /// in-process hosts.
    #[must_use]
    pub fn from_values(values: BindingValues) -> Self {
        Self {
            config: values.config,
            secrets: values.secrets,
            adapter: values.adapter,
            network: values.network,
            host_env: values.host_env,
            host_files: values.host_files,
            scopes: values.scopes,
            events: None,
            databases: Vec::new(),
            cancel: Box::new(NeverCancel),
            storage: None,
            queues: Vec::new(),
            kv: Vec::new(),
            buckets: Vec::new(),
            metrics_datasets: Vec::new(),
            sockets: None,
            webhooks: None,
            notify: None,
            origin: None,
            ai: None,
            activity: None,
            patrons: None,
            library: None,
            discover: None,
        }
    }

    /// Whether the operator approved the consent scope `scope`, such as
    /// `activity.progress.identity:read`. The host enforces the scopes
    /// either way; this lets a guest turn off what it cannot do.
    #[must_use]
    pub fn granted(&self, scope: &str) -> bool {
        scope_granted(&self.scopes, scope)
    }

    /// Takes the named queue producer binding `name`, if granted.
    #[must_use]
    pub fn take_named_queue(&mut self, name: &str) -> Option<NamedQueueBinding> {
        let idx = self.queues.iter().position(|q| q.name == name)?;
        Some(self.queues.swap_remove(idx))
    }

    /// Takes the named KV namespace binding `name`, if granted.
    #[must_use]
    pub fn take_named_kv(&mut self, name: &str) -> Option<NamedKvBinding> {
        let idx = self.kv.iter().position(|k| k.name == name)?;
        Some(self.kv.swap_remove(idx))
    }

    /// Takes the bucket binding `name`, if granted and mapped.
    #[must_use]
    pub fn take_named_bucket(&mut self, name: &str) -> Option<NamedBucketBinding> {
        let idx = self.buckets.iter().position(|b| b.name == name)?;
        Some(self.buckets.swap_remove(idx))
    }

    /// Takes the metrics dataset binding `name`, if granted.
    #[must_use]
    pub fn take_named_metrics_dataset(&mut self, name: &str) -> Option<NamedMetricsDatasetBinding> {
        let idx = self.metrics_datasets.iter().position(|d| d.name == name)?;
        Some(self.metrics_datasets.swap_remove(idx))
    }

    /// Plain-data view (`config` / `secrets` / `adapter`).
    #[must_use]
    pub fn values(&self) -> BindingValues {
        BindingValues {
            config: self.config.clone(),
            secrets: self.secrets.clone(),
            adapter: self.adapter.clone(),
            network: self.network.clone(),
            host_env: self.host_env.clone(),
            host_files: self.host_files.clone(),
            scopes: self.scopes.clone(),
            // The guest learns the purpose from `Invocation.purpose`.
            purpose: crate::InvocationPurpose::Serve,
        }
    }

    /// Takes the named plugin database binding `name`, if granted.
    #[must_use]
    pub fn take_named_database(&mut self, name: &str) -> Option<Box<dyn GuestDatabase>> {
        let idx = self.databases.iter().position(|(n, _)| n == name)?;
        Some(self.databases.swap_remove(idx).1)
    }
}

/// Exported entrypoints returned by [`PluginWorker::open`]: one capability
/// per `plugin.toml` `entrypoints` entry / trigger, `None` when not exported.
///
/// The host refuses an entrypoint the manifest or operator grant did not
/// allow, so a guest cannot widen its surface here.
#[derive(Default)]
pub struct Entrypoints {
    /// `[[events.consumers]]` trigger.
    pub event_consumer: Option<Box<dyn EventConsumer>>,
    /// `[triggers] jobs` trigger.
    pub job_runner: Option<Box<dyn JobRunner>>,
    /// `storefront` entrypoint.
    pub storefront: Option<Box<dyn ContentSource>>,
    /// `storage` entrypoint.
    pub storage: Option<Box<dyn Destination>>,
    /// `databaseAdapter` entrypoint.
    pub database_adapter: Option<Box<dyn Database>>,
    /// `remoteLibrary` entrypoint.
    pub remote_library: Option<Box<dyn RemoteLibrary>>,
    /// `cli` entrypoint.
    pub cli: Option<Box<dyn PluginCli>>,
    /// `oidc` entrypoint.
    pub oidc: Option<Box<dyn Oidc>>,
    /// `[[queues.consumers]]` trigger.
    pub queue_consumer: Option<Box<dyn QueueConsumer>>,
    /// `[triggers] crons` trigger.
    pub scheduled_handler: Option<Box<dyn ScheduledHandler>>,
    /// `metadata` entrypoint.
    pub metadata: Option<Box<dyn MetadataProvider>>,
    /// `mediaDownload` entrypoint.
    pub media_download: Option<Box<dyn MediaDownloader>>,
    /// `[sockets]` handler.
    pub socket_handler: Option<Box<dyn SocketHandler>>,
    /// `[[webhooks]]` handler.
    pub webhook_handler: Option<Box<dyn WebhookHandler>>,
    /// `metadataFiles` entrypoint.
    pub metadata_files: Option<Box<dyn MetadataFiles>>,
    /// `notifier` entrypoint.
    pub notifier: Option<Box<dyn Notifier>>,
    /// `ingress` entrypoint.
    pub ingress: Option<Box<dyn Ingress>>,
    /// `ai` entrypoint.
    pub ai: Option<Box<dyn AiModels>>,
    /// `provisioning` entrypoint.
    pub provisioning: Option<Box<dyn Provisioning>>,
    /// `observabilityDestination` entrypoint.
    pub observability_destination: Option<Box<dyn ObservabilityDestination>>,
}

/// Root `PluginWorker` capability (`describe` / `open` / `shutdown`).
///
/// `describe()` advertises typed capabilities; the verified install receipt plus the
/// operator grant is the host allowlist. `open()` returns the exported
/// [`Entrypoints`] for one invocation.
#[async_trait::async_trait(?Send)]
pub trait PluginWorker: 'static {
    /// Advertises identity, features, and scalar limits.
    async fn describe(&self) -> Result<PluginDescribe>;

    /// Opens the exported entrypoints for `invocation` with the granted
    /// `bindings`.
    async fn open(&self, invocation: Invocation, bindings: Bindings) -> Result<Entrypoints>;

    /// Complete ordered plugin-owned migration sequence for one named binding.
    ///
    /// Called while the host provisions `[[databases]]`, before the binding
    /// session is handed out on [`Bindings::databases`]. Empty means the
    /// binding has no plugin-owned migrations. `id` values are opaque
    /// plugin-chosen identities; registration order is the forward sequence.
    async fn database_migrations(&self, _binding: &str) -> Result<Vec<crate::PluginMigration>> {
        Ok(Vec::new())
    }

    /// Releases guest resources.
    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }
}

/// Cancellation that never fires (tests / hosts without a fence).
pub struct NeverCancel;

#[async_trait::async_trait(?Send)]
impl Cancellation for NeverCancel {
    async fn poll(&self) -> Result<bool> {
        Ok(false)
    }
}
