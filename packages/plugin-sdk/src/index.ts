/**
 * `@bookclerk/plugin-sdk` — ABI types + workerd author runtime + tools.
 *
 * Package root re-exports the workerd {@link BookclerkEntrypoint} base, the
 * named `*Entrypoint` bases, and the camelCase ABI types from `generated.ts`.
 * Prefer the dedicated subpath imports when writing guests:
 *
 * - Workerd: `import { BookclerkEntrypoint } from "@bookclerk/plugin-sdk/workerd"`
 * - Native:  Rust `serve` / `PluginWorker`
 * - Tools: `npx bookclerk-plugin check|fmt|types|package`
 * - Sparse workerd: `import { runSmoke } from "@bookclerk/plugin-sdk/sparse-workerd"`
 *
 * See `docs/plugins/README.md` and `docs/contributing/code-documentation.md`.
 *
 * @module plugin-sdk
 */

import "./cloudflare-workers.d.ts";

export {
  AdapterDatabaseSession,
  BookclerkEntrypoint,
  CliEntrypoint,
  DatabaseAdapterEntrypoint,
  Destination,
  ENTRYPOINT_BINDINGS,
  ENTRYPOINT_CLASSES,
  EventBatch,
  EventMessage,
  QueueBatch,
  QueueMessage,
  JobController,
  MediaDownloadEntrypoint,
  IngressEntrypoint,
  ProvisioningEntrypoint,
  provisioned,
  MetadataEntrypoint,
  MetadataFilesEntrypoint,
  NamedEntrypoint,
  AiEntrypoint,
  NotifierEntrypoint,
  ObservabilityDestinationEntrypoint,
  observabilityOutcome,
  packEmbeddingVectors,
  unpackEmbeddingVectors,
  OidcEntrypoint,
  PluginError,
  ProgressSink,
  RemoteLibraryEntrypoint,
  Source,
  StorageEntrypoint,
  StorefrontEntrypoint,
  cliArgs,
  decodeExtensibleConfig,
  jsonPayload,
  eventBatchResults,
  queueBatchResults,
  invocationOf,
  jobOutcomeFor,
  wrapPluginFromBinding,
  wrapPluginFromNative,
  allowedEntrypointFamilies,
  schemaMigrationOp,
  dataMigrationOp,
  requirePluginMigrationRegistration,
  requirePluginMigrationApplyFits,
  PLUGIN_MIGRATION_APPLY_OVERHEAD,
  HOST_MIN_STATEMENTS,
  toBridgeJson,
  PRODUCT_API_VERSION,
  MAX_SCALAR_BYTES,
  MAX_STREAM_WINDOW_BYTES,
  MAX_LIST_PAGE,
  MAX_PLUGIN_MIGRATION_OPS,
  MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES,
  MAX_PLUGIN_MIGRATION_TOTAL_OPS,
  FEATURE_SCALAR_LIMITS,
  FEATURE_STREAMS,
  FEATURE_STORAGE_COPY,
  FEATURE_STORAGE_MOVE,
  FEATURE_STORAGE_MOVE_MANY,
  FEATURE_STORAGE_CONDITIONED_MOVE,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STORAGE_DELETE_MANY,
  FEATURE_STORAGE_HEAD_MANY,
  FEATURE_STORAGE_CONDITIONAL_WRITE,
  FEATURE_STORAGE_CHECKED_WRITE,
  FEATURE_STORAGE_CHANGES,
  MAX_BATCH_KEYS,
  MAX_CHANGES_PAGE,
  MAX_CHANGES_CURSOR_BYTES,
} from "./plugin.js";
export { scanPage } from "./scan-page.js";
export {
  OTLP_JSON_CONTENT_TYPE,
  OTLP_PROTOBUF_CONTENT_TYPE,
  gzip,
  otlpOutcome,
  outcomeFromNetworkError,
  outcomeFromOtlpResponse,
  parsePartialSuccess,
  parseRetryAfter,
} from "./otlp.js";
export {
  SYSLOG_DEFAULT_MAX_BYTES,
  SYSLOG_DEFAULT_SD_ID,
  SYSLOG_MIN_MAX_BYTES,
  bodyText,
  epochSeconds,
  gelfFieldName,
  gelfMessage,
  hecBody,
  hecEvents,
  levelName,
  lokiLabelName,
  lokiPush,
  parseRecords,
  recordTime,
  syslogFrame,
  syslogLine,
  syslogSdName,
  syslogSeverity,
  syslogTimestamp,
  valueText,
} from "./records.js";
export {
  SCAN_DELTA_RETENTION_SECONDS,
  SCAN_STATE_BINDING,
  ScanDelta,
  parseScanDeltaToken,
  readKeyed,
  scanBookFingerprint,
  scanDeltaGeneration,
  scanDeltaKey,
  scanDeltaMigrations,
  scanDeltaMigrationsFor,
} from "./scan-delta.js";
export type { DeltaPage } from "./scan-delta.js";
export {
  DEFAULT_ENTITY_PAGE,
  DEFAULT_PREFERRED_LANGUAGE,
  MAX_ENTITY_PAGE,
  NAME_SEPARATOR,
  abridgementFromFlag,
  credit,
  creditsFromDisplay,
  creditsFromNames,
  decodeHtmlEntities,
  entityPageWindow,
  identifier,
  languageRank,
  normalizeIdentifier,
  normalizeLanguage,
  sampleUrl,
  seriesEntries,
  splitDisplayNames,
} from "./storefront.js";
export type { EntityPageWindow } from "./storefront.js";
export { HtmlElement, Selector, parseHtml, parseSelector } from "./html.js";
export type { HtmlNode, HtmlText } from "./html.js";
export {
  MAX_TCP_FRAME_PAYLOAD,
  MAX_TLS_FAILURE_REASON_BYTES,
  RelayFrameDecoder,
  STARTTLS_HOST_SUFFIX,
  createConnect,
  encodeDataFrames,
  encodeStartTlsFrame,
  parseTcpAddress,
} from "./tcp.js";
export type {
  RelayFrame,
  SecureTransport,
  TcpConnect,
  TcpDial,
  TcpSocket,
  TcpSocketAddress,
  TcpSocketInfo,
  TcpSocketOptions,
} from "./tcp.js";
export { STREAM_COPY_COMMAND, streamCopy, streamCopyCommitToken } from "./stream-copy.js";
export type { StreamCopySpec } from "./stream-copy.js";
export {
  FETCH_STREAM_TTL_MS,
  MAX_PENDING_FETCH_STREAMS,
  fetchResume,
  isValidFetchKey,
  responseValidator,
  resumableBody,
} from "./fetch-stream.js";
export type {
  FetchBodySource,
  FetchBodyValue,
  FetchedFile,
  StreamedFetch,
} from "./fetch-stream.js";
export {
  MAX_HOST_KEY_BYTES,
  MAX_OBJECT_KEY_BYTES,
  NO_FEED_CURSOR,
  ObjectStoreDestination,
  STAGE_FOLDER,
  checkByteRange,
  clampPageLimit,
  parseHostKey,
  requireDisjointPrefixes,
  stageKey,
  translateForObjectStore,
  writeCondition,
} from "./object-store.js";
export type {
  ChangeFeed,
  ObjectPage,
  ObjectStore,
  ObjectWrite,
  StoredObject,
  WriteCondition,
  WrittenObject,
} from "./object-store.js";
export {
  QUEUE_LEASE_MS,
  QueueFeed,
  orderChanges,
  parseQueueCursor,
  webhookQueue,
} from "./queue-feed.js";
export type {
  MessageParser,
  NotificationQueue,
  ParsedChange,
  LeasedMessage,
  QueueFeedOptions,
  Received,
} from "./queue-feed.js";
export type { FetchStorePage, StorePage } from "./scan-page.js";
export type { OtlpPartialSuccess } from "./otlp.js";
export { MAX_TAIL_ITEM_LOGS, TAIL_HOST_SCRIPT_NAME, parseTailItems } from "./tail.js";
export type {
  TailEvent,
  TailEventKind,
  TailException,
  TailItem,
  TailLog,
  TailOutcome,
  TailValue,
} from "./tail.js";
export type {
  GelfMessage,
  GelfOptions,
  HecEvent,
  HecOptions,
  LogRecordEntry,
  LokiOptions,
  LokiPush,
  LokiValue,
  RecordValue,
  RecordsDocument,
  SyslogOptions,
} from "./records.js";
export { decodeDbValue, encodeDbValue, parseDbValue } from "./db-value.js";
export type { DbType, DbValue } from "./db-value.js";
export { limitExceededMessage, parseLimitExceeded } from "./errors.js";
export type { LimitExceeded } from "./errors.js";
export {
  ExecuteStreamDecoder,
  collectExecuteStream,
  decodeExecuteStream,
  executeStreamLimits,
  rawStreamCeiling,
  streamsResults,
} from "./db-stream.js";
export type { ExecuteStreamLimits } from "./db-stream.js";
export {
  GUEST_READ_ONLY_REPLAY_PAYLOAD,
  GUEST_RECEIPT_CLAIM_LOST,
  GUEST_RECEIPT_RESULT_LOST,
  GUEST_RECEIPT_PRIOR_INDEX,
  GUEST_RECEIPT_STUB_SUFFIX,
  GUEST_RECEIPT_WRAP_PREFIX,
  GUEST_REPLAY_PAYLOAD_MAX_BYTES,
  STREAM_FRAME_TARGET_BYTES,
  encodeExecuteStream,
  executeAdapterBatch,
  executeAdapterBatchStreamed,
  guestBatchIsReadOnly,
  guestReceiptFinalizeStatements,
  guestReplayPayload,
  runAdapterBatch,
  shouldSkipRemainingGuestWork,
  streamsIncrementally,
} from "./db-adapter.js";
export type {
  AdapterBatchOptions,
  AdapterBatchStreamedOptions,
  AdapterBatchRequest,
  AdapterBatchStatement,
  AdapterTransaction,
  StreamedFrames,
  StreamedFramesSource,
  StreamedStatement,
} from "./db-adapter.js";
export {
  canonicalExecuteRequestHash,
  chunkIndexes,
  createDatabaseBinding,
  decodeDbCapabilitiesReply,
  decodeExecuteResultReply,
  decodeExecuteRequest,
  encodeDbCapabilitiesReply,
  encodeExecuteResultReply,
  encodeExecuteRequest,
  executeReplyToD1Results,
  MAX_WRITE_KEY_BYTES,
  statementResultToD1Result,
  WriteChunksError,
  writeChunksOperationId,
} from "./db-execute.js";
export type {
  AtomicTransport,
  DatabaseBinding,
  DatabaseBindingOptions,
  D1ExecResult,
  D1Meta,
  D1Result,
  DbColumn,
  DbResultSelection,
  DbRow,
  DbStatementKind,
  DbTiming,
  ExecuteReply,
  ExecuteRequest,
  PreparedStatement,
  RetryToken,
  StatementResult,
  TypedDbStatement,
  WriteChunksOptions,
  WriteProgress,
} from "./db-execute.js";
export type {
  AdapterEnv,
  AuthorStub,
  CancelWatchLike,
  ScheduledFire,
  Checkpoint,
  CopyResult,
  DeliveredCheckpoint,
  EntrypointName,
  EventOutcome,
  EventSuspendOptions,
  GrantedContext,
  GrantedDatabaseTransport,
  GrantedReply,
  SettledTransport,
  NamedDatabase,
  GrantedFetcher,
  GrantedJobCapabilities,
  Instant,
  JobCheckpoint,
  JobCompletion,
  JobOutcomeRecord,
  JobRetryOptions,
  JobRunnerContext,
  JobSuspendOptions,
  ChangesPage,
  ChangesRequest,
  KeyOutcome,
  ListOptions,
  ListPage,
  MoveManyPage,
  MoveManyRequest,
  MoveOptions,
  MoveResult,
  NamedStub,
  ObjectChange,
  ObjectInfo,
  ObjectMetadata,
  PluginDescribe,
  PutResult,
  ReadOptions,
  ByteRange,
  ReadResult,
  RetryOptions,
  ScalarLimits,
  NamedBucket,
  NamedKv,
  NamedQueue,
  QueueOutcome,
  QueueRetryOptions,
  WireEventBatch,
  PurchaseHintAnswer,
  WireQueueBatch,
  WriteOptions,
} from "./plugin.js";

// Every struct, union, and interface of `schema/plugin.capnp` — the single
// source of truth — projected with TSDoc by `scripts/gen-plugin-abi.py`.
// Star-exported so new ABI types appear automatically.
export * from "./generated.js";
export { MAX_CHECKPOINT_BYTES, OBSERVABILITY_DATA_POINT_EVENT } from "./abi.js";
export type {
  BookclerkEnv,
  EventPublisherBinding,
  EventReadOptions,
  JsonObject,
  KvListKeyBinding,
  KvListOptionsBinding,
  KvListResultBinding,
  KvNamespaceBinding,
  KvPutOptionsBinding,
  KvValueType,
  KvValueWithMetadata,
  AiBinding,
  AiTextEmbeddingsRequest,
  AiTextEmbeddingsResponse,
  NotifyBinding,
  NotifyRaise,
  PublishEvent,
  QueueBinding,
  QueueSendBatchEntry,
  QueueSendOptions,
  HostWebSocket,
  SocketAutoResponsePair,
  SocketConnectOptions,
  SocketMessageData,
  SocketSendData,
  SocketsBinding,
  StorageBinding,
  WebhookDeliveredEvent,
  WebhookMessage,
  WebhookPullOptions,
  WebhookPullResult,
  WebhooksBinding,
} from "./env.js";
export type {
  OriginBinding,
  OriginConnectOptions,
  OriginConnectResult,
  OriginConnectTransportReply,
  OriginFetchOptions,
  OriginTransport,
  OriginTransportReply,
  OriginTransportResponse,
} from "./origin.js";

export {
  metricsDatasetBinding,
  metricsWriteBodies,
  wireDataPoint,
  METRICS_WRITE_CHUNK_BYTES,
} from "./metrics-datasets.js";
export type {
  DataPointBudget,
  DataPointInput,
  DataPointValue as DataPointInputValue,
  MetricsDatasetBinding,
  WireDataPoint,
  WireDataPointValue,
} from "./metrics-datasets.js";
