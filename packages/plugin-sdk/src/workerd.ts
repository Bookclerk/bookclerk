/**
 * Workerd / Workers RPC guest entry — re-exports {@link BookclerkEntrypoint}
 * and the named `*Entrypoint` bases.
 *
 * Import from `@bookclerk/plugin-sdk/workerd` inside Cloudflare workerd
 * isolates. The host (`bookclerk-workerd`) injects this module at serve time.
 *
 * @example
 * ```ts
 * import {
 *   BookclerkEntrypoint,
 *   CliEntrypoint,
 *   cliArgs,
 *   jsonPayload,
 *   type CliInvokeParams,
 *   type EventBatch,
 *   type JobController,
 * } from "@bookclerk/plugin-sdk/workerd";
 * import type { Env } from "./bookclerk-configuration.js";
 *
 * export class Cli extends CliEntrypoint<Env> {
 *   async describe() {
 *     return { commands: [{ name: "ping", about: "Probe", args: [] }] };
 *   }
 *   async invoke(params: CliInvokeParams) {
 *     const { message = "hi" } = cliArgs(params);
 *     return { exitCode: 0, stdout: `pong ${message}\n`, stderr: "", payload: jsonPayload({ message }) };
 *   }
 * }
 *
 * export default class MyPlugin extends BookclerkEntrypoint<Env> {
 *   async event(batch: EventBatch) {
 *     for (const msg of batch.messages) msg.ack();
 *   }
 *   async job(job: JobController) {
 *     await job.progress(100, "done");
 *     return { message: "ok" };
 *   }
 * }
 * ```
 */

import "./cloudflare-workers.d.ts";
import { connect as workersConnect } from "cloudflare:sockets";
import { createConnect, type TcpConnect } from "./tcp.js";

/**
 * Opens a TCP socket, as Workers `connect()` from `cloudflare:sockets`, with
 * `startTls()` and `secureTransport: "on"` that work under Bookclerk: the
 * launcher's egress relay does the TLS (see the `tcp` module). The host
 * must be in the plugin's `[capabilities.network] tcp` grant.
 *
 * @param address - `"host:port"` or `{ hostname, port }`.
 * @param options - `secureTransport` and `allowHalfOpen`, as on Workers.
 * @returns The socket.
 */
export const connect: TcpConnect = createConnect(workersConnect);

export {
  AdapterDatabaseSession,
  BookclerkEntrypoint,
  CliEntrypoint,
  DatabaseAdapterEntrypoint,
  Destination,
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
  wrapPluginFromBinding,
  wrapPluginFromNative,
  allowedEntrypointFamilies,
  ENTRYPOINT_BINDINGS,
  ENTRYPOINT_CLASSES,
  TRIGGER_FAMILIES,
  cliArgs,
  decodeExtensibleConfig,
  jsonPayload,
  eventBatchResults,
  queueBatchResults,
  invocationOf,
  jobOutcomeFor,
  fromBridgeJson,
  toBridgeJson,
  schemaMigrationOp,
  dataMigrationOp,
  requirePluginMigrationRegistration,
  requirePluginMigrationApplyFits,
  PLUGIN_MIGRATION_APPLY_OVERHEAD,
  HOST_MIN_STATEMENTS,
  PRODUCT_API_VERSION,
  MAX_SCALAR_BYTES,
  MAX_STREAM_WINDOW_BYTES,
  MAX_LIST_PAGE,
  MAX_CHECKPOINT_BYTES,
  MAX_EVENT_PAYLOAD_BYTES,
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
export type {
  AdapterEnv,
  ChangesPage,
  ChangesRequest,
  KeyOutcome,
  MoveManyPage,
  MoveManyRequest,
  MoveOptions,
  MoveResult,
  ObjectChange,
  Checkpoint,
  CopyResult,
  DeliveredCheckpoint,
  DomainEvent,
  EntrypointName,
  EventOutcome,
  EventSuspendOptions,
  GrantedContext,
  GrantedDatabaseTransport,
  NamedDatabase,
  Instant,
  Invocation,
  JobCheckpoint,
  JobCompletion,
  JobInvocation,
  JobOutcomeRecord,
  JobRetryOptions,
  JobRunnerContext,
  JobSuspendOptions,
  ListOptions,
  ListPage,
  ObjectInfo,
  ObjectMetadata,
  OidcClientTemplate,
  PluginCapabilities,
  PluginDescribe,
  PluginMigration,
  PluginMigrationOp,
  PurchaseHintAnswer,
  PutResult,
  ReadOptions,
  ByteRange,
  ReadResult,
  RetryOptions,
  ScheduledFire,
  NamedBucket,
  NamedKv,
  NamedQueue,
  NamedSockets,
  QueueOutcome,
  QueueRetryOptions,
  WireQueueBatch,
  WriteOptions,
} from "./plugin.js";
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
export { InvokeError, dispatchInvoke } from "./invoke.js";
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
export type {
  CapDescriptor,
  InvokeFailure,
  InvokeHost,
  InvokeOutcome,
  InvokeReply,
} from "./invoke.js";
export type {
  AuthenticateUserParams,
  CliSchema,
  CliInvokeParams,
  CliInvokeResult,
  Credit,
  ExtensibleConfig,
  MediaDownloadParams,
  DownloadResult,
  DownloadResults,
  ExternalUser,
  HealthOk,
  Identifier,
  IngressHealth,
  IngressStarted,
  ListeningProgress,
  MetadataAudioFile,
  MetadataChapter,
  MetadataChapters,
  MetadataChaptersParams,
  MetadataEditionGroup,
  MetadataEditions,
  MetadataEditionsParams,
  MetadataPassage,
  MetadataPassages,
  MetadataPassagesParams,
  PassageKind,
  MetadataFileParseParams,
  MetadataFileRecord,
  MetadataFileRenderParams,
  MetadataLookupParams,
  MetadataRecord,
  MetadataSearchParams,
  AiEmbedText,
  AiInput,
  AiModel,
  AiModelList,
  AiOutput,
  AiRunOk,
  AiRunParams,
  AiTextEmbeddingsInput,
  AiTextEmbeddingsOutput,
  NetworkGrant,
  SettingNetworkGrant,
  NotificationField,
  NotificationMessage,
  NotifyDeliverabilityAdvice,
  NotifyDeliverabilityCheck,
  NotifyDeliverabilityParams,
  NotifyDeliverabilityReport,
  NotifyDestination,
  NotifyRaised,
  NotifySendParams,
  NotifySent,
  NotifyValidateParams,
  NotifyValidated,
  ObservabilityBatch,
  ObservabilityOutcome,
  ObservabilityQuery,
  ObservabilityRows,
  ObservabilityPartial,
  ObservabilityRetry,
  DeprovisionRequest,
  ProvisionGrant,
  Provisioned,
  ProvisionedSecret,
  ProvisionRequest,
  EventAckParams,
  EventPollParams,
  ScanLibraryParams,
  SeriesEntry,
  GenreLabel,
  GenreLabelPiece,
  SocketMessageOk,
  Brand,
  CatalogCapabilities,
  CatalogDetailParams,
  CatalogHit,
  ExpandCandidatesParams,
  FetchTitleParams,
  ListDealsParams,
  LoginCompleteParams,
  LoginParams,
  LoginResult,
  LoginStartResult,
  PricedRecord,
  PurchaseHint,
  PurchaseHintParams,
  PurchaseHintsParams,
  QualityOffersParams,
  QualityOffersResult,
  ListSeriesParams,
  ListContributorParams,
  EntityListing,
  EntityProfile,
  FeedAttribution,
  FeedDescriptor,
  FeedEntry,
  FeedList,
  FeedPage,
  ReadFeedParams,
  RefreshCredentialsParams,
  RefreshCredentialsResult,
  RevokeAccountParams,
  ScanBook,
  ScanPage,
  ScanParams,
  SearchCatalogParams,
  SourceAccount,
} from "./generated.js";
export type {
  Abridgement,
  CreditLevel,
  CreditRole,
  ExpressionKind,
  FeedKind,
  IdentifierScheme,
  MediaKind,
  MetadataField,
  AiTask,
  AiTextRole,
  NotificationAlertAction,
  NotificationAudience,
  ProvisionGrantKind,
  NotificationSeverity,
  NotifyCheckOutcome,
  NotifyDestinationKind,
  WorkKind,
} from "./abi.js";
export { OBSERVABILITY_DATA_POINT_EVENT } from "./abi.js";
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
  decodeExecuteResultReply,
  decodeExecuteRequest,
  encodeExecuteResultReply,
  encodeExecuteRequest,
  executeReplyToD1Results,
  MAX_WRITE_KEY_BYTES,
  statementResultToD1Result,
  WriteChunksError,
  writeChunksOperationId,
} from "./db-execute.js";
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
export type { OtlpPartialSuccess } from "./otlp.js";
export {
  SCAN_DELTA_RETENTION_SECONDS,
  SCAN_STATE_BINDING,
  ScanDelta,
  readKeyed,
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
export { decodeDbValue, encodeDbValue, parseDbValue } from "./db-value.js";
export type { DbType, DbValue } from "./db-value.js";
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
