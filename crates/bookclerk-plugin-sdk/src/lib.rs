//! Guest-only Bookclerk plugin SDK.
//!
//! For third-party Rust plugin authors of native and workerd plugins
//! (`api_version = 3`). Depend on this crate from a standalone plugin
//! workspace, not on the host `bookclerk-plugin-host` crate. The Rust SDK
//! guide (`docs/plugins/sdk/rust/README.md`, published with this reference)
//! covers the author model, the socket proxy and the author CLI; the entry
//! points are:
//!
//! | Need | Entry point |
//! | --- | --- |
//! | Native guest (`runtime = "native"`) | [`PluginWorker`] / [`serve`] (`api_version = 3`) |
//! | Streamed `fetchTitle` files from a scratch folder | [`fetch::FetchScratch`] |
//! | Legacy upload path | [`upload_file_path`] |
//! | Mediated TCP sockets | [`connect_socket`] / [`net`] (Workers `connect()` equivalent) |
//! | Host-held WebSockets that let the plugin sleep (`[sockets]`) | [`sockets`] / [`HostWebSocket`] |
//! | Native HTTPS through the socket proxy | feature `http` → `http::Client` |
//! | Reading a store's HTML pages | [`html::parse_html`] and its selectors |
//! | Resumable large downloads (store audio, archives) | feature `http` → `download::Download`; decisions in [`resume`] |
//! | Browser sign-in the host serves on the library's origin | `ContentSource::login_request` (see [`protocol::SignInOffer`]) |
//! | Workerd / Wasm guests | [`workerd`] + npm `@bookclerk/plugin-sdk` |
//! | ABI DTOs / method names | [`protocol`] (re-exports `bookclerk-plugin-abi`) |
//! | Database guest session / atomic execution | feature `db` → [`database_adapter`] |
//! | In-memory `[[buckets]]` bindings for a plugin's tests | [`testkit::TestBucket`] |
//! | Author CLI (`check` / `fmt` / `sync-embed` / `package` / `smoke`) | separate crate `bookclerk-plugin-tools` (`cargo plugin`) |
//!
//! Crate-root `pub use` items are the stable import surface for guests
//! (describe-metadata DTOs, [`PluginError`], fetch scratch helpers, tunnel
//! types). Prefer `use bookclerk_plugin_sdk::…` over reaching into
//! submodules unless you need module-level docs.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

#[cfg(feature = "db")]
pub mod database_adapter;
#[cfg(feature = "db")]
mod db;
mod db_binding;
#[cfg(feature = "http")]
pub mod download;
mod error;
pub mod fetch;
mod fetch_dir;
pub mod html;
#[cfg(feature = "http")]
pub mod http;
mod json;
mod manifest_caps;
pub mod mux;
pub mod net;
pub mod otlp;
mod pass_fd;
pub mod protocol;
pub mod records;
pub mod resume;
mod scan_page;
pub mod sockets;
pub mod tail;
pub mod testkit;
pub mod workerd;

/// Resolves links as [`std::fs::canonicalize`] does, and also works in the
/// Windows jail, where the standard function fails for every path. A native
/// plugin that checks a path stays in its folder uses this one.
pub use bookclerk_paths::canonicalize;
pub use bookclerk_plugin_abi::genre_labels;
pub use bookclerk_plugin_abi::{GenreLabel, GenreLabelPiece};
#[cfg(feature = "db")]
pub use db::{db_value_from_sea, proxy_rows_from_typed};
pub use db_binding::{
    chunk_indexes, execute_reply_to_d1_results, statement_result_to_d1_result,
    write_chunks_operation_id, ChunkCaps, D1ExecResult, D1Meta, D1Result, DatabaseBinding,
    DatabaseBindingOptions, PreparedStatement, RetryToken, RowStream, WriteChunksError,
    WriteProgress, MAX_WRITE_KEY_BYTES,
};
pub use error::{Result, SdkError};
pub use fetch::FetchScratch;
pub use fetch_dir::{upload_file_path, UploadFile};
pub use json::{decode as decode_json, encode as encode_json, encode_atomic_result, page_rows};
pub use manifest_caps::{manifest_capabilities, manifest_media};
pub use net::{
    connect as connect_socket, nested_native_jail_requested, ConnectOptions, PluginSocket,
    SecureTransport, SocketAddress, GUEST_IPC_DIR_ENV, NESTED_NATIVE_JAIL_ENV,
    OWN_USER_AGENT_HOSTS_ENV, SESSION_CHALLENGE_ENV, SESSION_CHALLENGE_LEN,
    SOCKET_PROXY_ABSTRACT_PREFIX, SOCKET_PROXY_ENV, SOCKET_PROXY_WRITE_ENV,
    TEST_EXTRA_CANDIDATE_ENV, TEST_EXTRA_CANDIDATE_WRITE_ENV, TEST_EXTRA_ENDPOINT_ENV,
    TEST_EXTRA_ENDPOINT_WRITE_ENV, USER_AGENT_ENV,
};
pub use pass_fd::{fd_proc_path, recv_passed_fd, PLUGIN_FD_CHANNEL, PLUGIN_FD_CHANNEL_ENV};
pub use protocol::{
    methods, Abridgement, AccountCredential, AccountPermissionGrant, AuthenticateUserParams, Brand,
    CatalogCapabilities, CatalogDetail, CatalogDetailParams, CatalogField, CatalogHit, CatalogHits,
    CatalogSort, ChapterKind, ChapterMarker, CliArg, CliArgKind, CliArgSpec, CliCommandSpec,
    CliInvokeParams, CliInvokeResult, CliSchema, ConfigOption, ConfigOptionValue, Credit,
    CreditLevel, CreditRole, CreditSale, CustomerReview, CustomerReviewSort, CustomerReviews,
    EntityListing, EntityProfile, EventPollResult, ExpandCandidatesParams, Explicitness,
    ExpressionKind, ExternalUser, FeedAttribution, FeedDescriptor, FeedEntry, FeedKind, FeedList,
    FeedPage, FetchBody, FetchOptions, FetchReader, FetchResume, FetchTitleParams, FetchedFileRole,
    FetchedStream, FinishedState, HoldingAccess, Identifier, IdentifierScheme,
    ListContributorParams, ListDealsParams, ListReviewsParams, ListSeriesParams,
    ListWantedTitlesParams, ListeningProgress, ListeningSession, ListeningSessionsParams,
    ListeningSessionsResult, LoginCompleteParams, LoginParams, LoginResult, LoginStartResult,
    MediaKind, MediaSupport, OfferedAacProfile, OfferedCodec, OriginHeader, OutputLocalContextDto,
    PersonalFields, PersonalMatch, PersonalStateChange, PersonalStateEntry, PersonalTitleRef,
    PersonalWriteOutcome, PersonalWriteStatus, PlainFetch, PortalAuthMode, PurchaseHint,
    PurchaseHintParams, PurchaseHintResult, PurchaseHintsParams, PurchaseHintsResult, QualityOffer,
    QualityOffersParams, QualityOffersResult, RatingScale, RatingScaleKind, ReadFeedParams,
    ReadPersonalStateParams, ReadPersonalStateResult, ReadingStatus, RefreshCredentialsParams,
    RefreshCredentialsResult, RevokeAccountParams, ScanBook, ScanEntitlement, ScanLibraryParams,
    ScanPage, ScanParams, SearchCatalogParams, SeriesEntry, SignInField, SignInFieldKind,
    SignInFieldOption, SignInForm, SignInOffer, SignInRequest, SignInResponse, SourceAccount,
    SourceAccounts, SyncListeningResult, TitleQualityOffer, WantedTitle, WantedTitles, WorkKind,
    WritePersonalStateParams, WritePersonalStateResult, MAX_RPC_LINE_BYTES, PROTOCOL_NAME,
};
pub use scan_page::{scan_page, StorePage};
pub use sockets::{
    HostWebSocket, SocketAutoResponse, SocketClosed, SocketConnectRequest, SocketFrame,
    SocketFrameMatch, SocketHandler, SocketHeader, SocketHeartbeat, SocketInfo, SocketMessage,
    Sockets,
};

pub use bookclerk_plugin_abi::ai;
pub use bookclerk_plugin_abi::metrics_datasets;
pub use bookclerk_plugin_abi::observability::{
    DATA_POINT_EVENT, EXTRA_ROWS_REFUSED, HOT_ROWS_AFTER_PREFIX,
    MAX_OBSERVABILITY_QUERY_COLUMN_BYTES,
};
pub use bookclerk_plugin_abi::provision;
pub use bookclerk_plugin_abi::sign_in;
pub use bookclerk_plugin_abi::{
    activity::{parse_patron_id, ActivityArea},
    Activity, ActivityChange, ActivityChanged, ActivityEdit, ActivityEntry, ActivityFollowKind,
    ActivityFollowRef, ActivityKind, ActivityOutcome, ActivityPage, ActivityQuery, ActivityRemove,
    BookRef, CodeRedeemed, FinishedSet, FollowEntry, LinkCodeKind, LinkCodeMade, PatronEntry,
    PatronLinkParams, PatronLinkUrl, PatronListParams, PatronPage, Patrons, PositionSet,
    ProgressEntry, RatingEntry, RatingSet, ReadingStatusEntry, ReadingStatusSet, RedeemCodeParams,
    ReviewEntry, ReviewSet, WishAdd, WishEntry, LINK_CODE_CHARS, LINK_CODE_LIFETIME_MS,
    MAX_ACTIVITY_PAGE, MAX_PATRON_EXTERNAL_ID_BYTES, MAX_PATRON_LINK_LABEL_BYTES,
};
pub use bookclerk_plugin_abi::{
    byte_source_from_async_read, canonical_execute_request_hash, connect_plugin,
    database_adapter_config_from_bindings, decode_db_value_bytes, decode_execute_request_bytes,
    decode_execute_result_reply_bytes, encoded_db_value_bytes, encoded_execute_reply_bytes,
    encoded_execute_request_bytes, encoded_execute_result_reply_bytes,
    encoded_statement_result_bytes, hint_result, negotiate_rpc_features,
    pull_byte_source_to_writer, require_plugin_migration_apply_fits,
    require_plugin_migration_registration, serve_plugin, serve_plugin_stdio, sql_payload_bytes,
    sql_payload_exceeds, stream_copy_keys, untried_result, AdapterBackupOps,
    AdapterDatabaseSession, AdapterExecuteRequest, BindingValues, Bindings, ByteRange,
    Cancellation, ChangesPage, ChangesRequest, ContentSource, ContentSourceClient, CopyResult,
    Database, DatabaseAdapterConfig, DatabaseClient, DbBootstrap, DbCapabilities, DbColumn,
    DbIdentityHighWater, DbNotifications, DbPlanStatementKind, DbResultSelection, DbRow,
    DbSubscriptionId, DbTiming, DbType, DbUnitHandle, DbValue, Destination, DestinationClient,
    DestinationServer, DiagnoseResult, DomainEvent, DownloadResult, DownloadResults, Entrypoints,
    EventConsumer, EventConsumerClient, EventPublisher, EventPublisherClient, EventReadPage,
    EventReadRequest, EventResult, ExecuteReply, ExecuteRequest, ExecuteStream,
    ExecuteStreamLimits, ExtensibleConfig, GuestDatabase, HealthOk, HostBindings, Invocation,
    IsolationReq, JobCheckpoint, JobController, JobInvocation, JobInvocationLease, JobOutcome,
    JobRunner, JobRunnerClient, KeyOutcome, KeyPair, KvDeleteOk, KvGetOk, KvListKey, KvListOk,
    KvListOptions, KvNamespace, KvNamespaceClient, KvPutOk, KvPutOptions, LimitExceeded,
    ListOptions, ListPage, MediaDownloadParams, MediaDownloader, MediaDownloaderClient,
    MessageTheme, MessageThemeLogo, MetadataChapter, MetadataChapters, MetadataChaptersParams,
    MetadataEditionGroup, MetadataEditions, MetadataEditionsParams, MetadataField,
    MetadataFileParseParams, MetadataFileParsed, MetadataFileRecord, MetadataFileRenderParams,
    MetadataFileRendered, MetadataFiles, MetadataFilesClient, MetadataLookupParams,
    MetadataPassage, MetadataPassages, MetadataPassagesParams, MetadataPerson,
    MetadataPersonParams, MetadataProvider, MetadataProviderClient, MetadataRecord,
    MetadataSearchParams, MoveManyPage, MoveManyRequest, MoveManyTarget, MoveOptions, MoveResult,
    NamedBucketBinding, NamedKvBinding, NamedQueueBinding, NeverCancel, NotificationAlertAction,
    NotificationAudience, NotificationField, NotificationMessage, NotificationRaiser,
    NotificationRaiserClient, NotificationSeverity, Notifier, NotifierClient, NotifyCheckOutcome,
    NotifyDeliverabilityAdvice, NotifyDeliverabilityCheck, NotifyDeliverabilityParams,
    NotifyDeliverabilityReport, NotifyDeliveryReport, NotifyDestination, NotifyDestinationKind,
    NotifyRaiseParams, NotifyRaised, NotifyRecipientResult, NotifyReportKind, NotifyReportParams,
    NotifyReported, NotifySendParams, NotifySendState, NotifySent, NotifyValidateParams,
    NotifyValidated, ObjectChange, ObjectChangeKind, ObjectInfo, ObjectMetadata, Oidc, OidcClient,
    OidcClientTemplate, OpenedEntrypoints, PassageKind, PersonBiography, PersonId, PersonPicture,
    PluginCli, PluginCliClient, PluginClient, PluginDescribe, PluginError, PluginErrorCode,
    PluginEvent, PluginMigration, PluginMigrationOp, PluginServer, PluginWorker, ProgressSink,
    PublishOk, PutResult, QueryPage, QueueBatch, QueueConsumer, QueueConsumerClient, QueueMessage,
    QueueProducer, QueueResult, QueueRetry, QueueSendMessage, QueueSendOk, ReadResult,
    RemoteLibrary, RemoteLibraryClient, ScalarLimits, Source, SourceClient, SourceServer,
    StagedUnitCommit, StatementResult, StreamCopyHandler, StreamCopySpec, SubscriptionChannel,
    TypedDbStatement, WriteOptions, FEATURE_SCALAR_LIMITS, FEATURE_STORAGE_CHANGES,
    FEATURE_STORAGE_CHECKED_WRITE, FEATURE_STORAGE_CONDITIONAL_WRITE,
    FEATURE_STORAGE_CONDITIONED_MOVE, FEATURE_STORAGE_COPY, FEATURE_STORAGE_DELETE_IF_MATCH,
    FEATURE_STORAGE_DELETE_MANY, FEATURE_STORAGE_HEAD_MANY, FEATURE_STORAGE_MOVE,
    FEATURE_STORAGE_MOVE_MANY, FEATURE_STORAGE_TRANSLATE_KEYS, FEATURE_STREAMS, MAX_BATCH_KEYS,
    MAX_CHANGES_CURSOR_BYTES, MAX_CHANGES_PAGE, MAX_CUSTOMER_REVIEWS,
    MAX_CUSTOMER_REVIEW_FIELD_BYTES, MAX_CUSTOMER_REVIEW_TEXT_BYTES, MAX_DELIVERABILITY_ADVICE,
    MAX_DELIVERABILITY_CHECKS, MAX_ENTITY_DESCRIPTION_BYTES, MAX_ENTITY_NAME_BYTES,
    MAX_ENTITY_PAGE, MAX_ENTITY_URL_BYTES, MAX_EVENT_CURSOR_BYTES, MAX_KV_KEY_BYTES,
    MAX_KV_METADATA_BYTES, MAX_KV_VALUE_BYTES, MAX_LIST_PAGE, MAX_MESSAGE_THEME_LOGO_BYTES,
    MAX_METADATA_FILE_BYTES, MAX_METADATA_FILE_CHAPTERS, MAX_METADATA_FILE_DESCRIPTION_BYTES,
    MAX_METADATA_FILE_LIST_ENTRIES, MAX_METADATA_FILE_TEXT_BYTES, MAX_NOTIFICATION_FIELDS,
    MAX_NOTIFICATION_FIELD_BYTES, MAX_NOTIFICATION_HTML_BYTES, MAX_NOTIFICATION_TEXT_BYTES,
    MAX_NOTIFICATION_TITLE_BYTES, MAX_NOTIFIER_ADDRESS_BYTES, MAX_NOTIFY_CODE_BYTES,
    MAX_NOTIFY_RECIPIENTS, MAX_NOTIFY_RECIPIENT_KEY_BYTES, MAX_NOTIFY_REPORTS,
    MAX_PLUGIN_MIGRATION_OPS, MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES,
    MAX_PLUGIN_MIGRATION_TOTAL_OPS, MAX_REFRESHED_CREDENTIAL_BYTES, MAX_SCALAR_BYTES,
    MAX_SCAN_CURSOR_BYTES, MAX_SCAN_PAGE_BOOKS, MAX_SIGN_IN_FORM_TEXT_BYTES, MAX_STAR_RATING,
    MAX_STREAM_WINDOW_BYTES, PRODUCT_API_VERSION, SQL_CONTRACT_VERSION, STORAGE_OPERATION_FEATURES,
};
pub use bookclerk_plugin_abi::{
    library::{LibraryArea, DOWNLOAD_WRITE_SCOPE, HOLDING_IDENTITY_SCOPE},
    AudioFingerprint, BookLookup, BookPage, BookSearch, BookSummary, Discover, DownloadAsk,
    DownloadAskOutcome, DownloadAsked, DownloadEntry, DownloadFilter, DownloadPage, DownloadQuery,
    DownloadState, EditionListing, FingerprintBytes, FingerprintPage, FingerprintQuery,
    FingerprintRead, FingerprintedCopy, HoldingEntry, HoldingPage, HoldingQuery, Library,
    LibraryBook, LibraryEdition, LibraryName, ListingPage, ListingQuery, NamePage, NameQuery,
    ShelfInfo, ShelfList, ShelfQuery, StoreBook, StoreBookPage, StoreListing, StoreSearch,
    MAX_FINGERPRINT_FILES, MAX_FINGERPRINT_READ_BYTES, MAX_STORE_BOOK_PAGE,
};
pub use bookclerk_plugin_abi::{AccountPermission, PermissionKey, ServiceName};
pub use bookclerk_plugin_abi::{
    AiEmbedText, AiInput, AiModel, AiModelList, AiModels, AiModelsClient, AiOutput, AiRunOk,
    AiRunParams, AiRunner, AiRunnerClient, AiSpeechToTextInput, AiSpeechToTextOutput, AiSpeechWord,
    AiTask, AiTextEmbeddingsInput, AiTextEmbeddingsOutput, AiTextRole, AI_SPEECH_SAMPLE_RATE_HZ,
    MAX_AI_EMBED_DIMENSIONS, MAX_AI_EMBED_TEXTS, MAX_AI_EMBED_TEXT_BYTES, MAX_AI_LANGUAGES,
    MAX_AI_MODELS, MAX_AI_MODEL_NAME_BYTES, MAX_AI_SPEECH_AUDIO_BYTES, MAX_AI_SPEECH_HINTS,
    MAX_AI_SPEECH_HINT_BYTES, MAX_AI_SPEECH_TEXT_BYTES, MAX_AI_SPEECH_WORDS,
    MAX_AI_SPEECH_WORD_BYTES,
};
pub use bookclerk_plugin_abi::{
    DataPoint, DataPointValue, DataPointsWritten, MetricsDataset, MetricsDatasetClient,
    NamedMetricsDatasetBinding,
};
pub use bookclerk_plugin_abi::{
    DeprovisionRequest, InvocationPurpose, ProvisionGrant, ProvisionGrantKind, ProvisionRequest,
    Provisioned, ProvisionedSecret, Provisioning, ProvisioningClient, MAX_PROVISION_SECRETS,
    MAX_PROVISION_SECRET_BYTES, MAX_PROVISION_SETTINGS_BYTES, MAX_PROVISION_SUMMARY_LINES,
    MAX_PROVISION_SUMMARY_LINE_BYTES, MAX_PROVISION_TOKEN_BYTES,
};
pub use bookclerk_plugin_abi::{
    HostValues, MAX_HOST_ENV_ENTRIES, MAX_HOST_ENV_VALUE_BYTES, MAX_HOST_FILES_TOTAL_BYTES,
    MAX_HOST_FILE_BYTES, MAX_HOST_FILE_ENTRIES,
};
pub use bookclerk_plugin_abi::{
    MetricsTemporality, ObservabilityBatch, ObservabilityDestination,
    ObservabilityDestinationClient, ObservabilityEncoding, ObservabilityHotReply,
    ObservabilityHotRequest, ObservabilityHotRows, ObservabilityHotTable, ObservabilityOutcome,
    ObservabilityPagedOutFiles, ObservabilityPartial, ObservabilityQuery, ObservabilityRetry,
    ObservabilityRows, ObservabilitySignal, MAX_OBSERVABILITY_BATCH_BYTES,
    MAX_OBSERVABILITY_HOT_ROWS_BYTES, MAX_OBSERVABILITY_HOT_SKIP_KEYS,
    MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_QUERY_COLUMNS,
    MAX_OBSERVABILITY_QUERY_EXTRA_TABLES, MAX_OBSERVABILITY_QUERY_PAGED_OUT_KEYS,
    MAX_OBSERVABILITY_QUERY_REPLY_BYTES, MAX_OBSERVABILITY_QUERY_ROWS,
    MAX_OBSERVABILITY_QUERY_SKIP_KEYS, MAX_OBSERVABILITY_QUERY_SQL_BYTES,
    MAX_OBSERVABILITY_RETRY_AFTER_MS, OBSERVABILITY_CALL_DEADLINE_MS,
};
pub use bookclerk_plugin_abi::{
    NetworkGrant, SettingGrantState, SettingNetwork, SettingNetworkGrant, MAX_NETWORK_GRANT_ENTRIES,
};
pub use bookclerk_plugin_abi::{
    WebhookAckRequest, WebhookDelivered, WebhookDelivery, WebhookHandler, WebhookHeader,
    WebhookPullPage, WebhookPullRequest, WebhookRequest, WebhookResponse, Webhooks,
    MAX_WEBHOOK_PULL_BATCH, MAX_WEBHOOK_RESPONSE_BYTES, MAX_WEBHOOK_VISIBILITY_MS,
};
pub use otlp::{
    otlp_outcome, outcome_from_network_error, parse_partial_success, parse_retry_after,
    OtlpPartialSuccess,
};

/// Serves a [`PluginWorker`] on stdin/stdout (Cap'n Proto RPC).
///
/// Must run on a current-thread tokio runtime inside a `LocalSet` (this helper
/// creates the `LocalSet`). Abort is capability drop / stream cancel.
///
/// # Errors
///
/// Returns [`SdkError`] when the vat fails.
pub async fn serve(plugin: impl PluginWorker) -> Result<()> {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(serve_plugin_stdio(
            std::sync::Arc::new(plugin),
            MAX_STREAM_WINDOW_BYTES,
        ))
        .await
        .map_err(|err| SdkError::message(err.to_string()))
}
