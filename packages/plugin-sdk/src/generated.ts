/**
 * GENERATED FILE - do not edit. Run `python3 scripts/gen-plugin-abi.py --write` after changing crates/bookclerk-plugin-abi/schema/plugin.capnp.
 *
 * Author-facing TypeScript projection of every struct, union, and
 * interface in `crates/bookclerk-plugin-abi/schema/plugin.capnp`. Field
 * names are the schema names (camelCase). Cap'n Proto unions become
 * discriminated `{ kind, value }` unions; `Void` members carry no
 * `value`. `Int64` is `bigint` (exact SQL integers); `UInt64` counters,
 * sizes, and unix-millisecond timestamps are `number`, and the ones
 * marked `$exact` (nanosecond timestamps) `bigint`. `Data` is
 * `Uint8Array`. Interfaces are capabilities: their methods return
 * promises and the wire codecs carry them through a transport cap table.
 *
 * @module
 */

import type {
  ObjectChangeKind,
  SettingNetworkKind,
  SettingGrantState,
  PluginErrorCode,
  Entrypoint,
  PersonalMatch,
  RatingScaleKind,
  ReadingStatus,
  PortalAuthMode,
  CliArgKind,
  SignInFieldKind,
  WorkKind,
  ExpressionKind,
  MediaKind,
  IdentifierScheme,
  CreditRole,
  CreditLevel,
  ScanEntitlement,
  HoldingAccess,
  FetchedFileRole,
  ChapterKind,
  CatalogSort,
  CatalogField,
  PriceLookup,
  Abridgement,
  CreditSale,
  Explicitness,
  FeedKind,
  OfferedCodec,
  OfferedAacProfile,
  InvocationPurpose,
  PassageKind,
  RemoteMedia,
  MetadataField,
  NotificationSeverity,
  NotificationAudience,
  NotificationAlertAction,
  NotifyDestinationKind,
  NotifySendState,
  NotifyReportKind,
  NotifyCheckOutcome,
  AiTask,
  AiTextRole,
  ActivityKind,
  ActivityFollowKind,
  ActivityOutcome,
  LinkCodeKind,
  ProvisionGrantKind,
  ObservabilitySignal,
  ObservabilityEncoding,
  MetricsTemporality,
  FinishedState,
  EpisodeKind,
  PersonalWriteStatus,
  LibraryNameKind,
  DownloadState,
  DownloadFilter,
  DownloadAskOutcome,
  DbType,
  DbStatementKind,
  DbResultSelection,
  IsolationReq,
  ResolvedSqlType,
  IntegerArithKind,
} from "./abi.js";

export type {
  ObjectChangeKind,
  SettingNetworkKind,
  SettingGrantState,
  PluginErrorCode,
  Entrypoint,
  PersonalMatch,
  RatingScaleKind,
  ReadingStatus,
  PortalAuthMode,
  CliArgKind,
  SignInFieldKind,
  WorkKind,
  ExpressionKind,
  MediaKind,
  IdentifierScheme,
  CreditRole,
  CreditLevel,
  ScanEntitlement,
  HoldingAccess,
  FetchedFileRole,
  ChapterKind,
  CatalogSort,
  CatalogField,
  PriceLookup,
  Abridgement,
  CreditSale,
  Explicitness,
  FeedKind,
  OfferedCodec,
  OfferedAacProfile,
  InvocationPurpose,
  PassageKind,
  RemoteMedia,
  MetadataField,
  NotificationSeverity,
  NotificationAudience,
  NotificationAlertAction,
  NotifyDestinationKind,
  NotifySendState,
  NotifyReportKind,
  NotifyCheckOutcome,
  AiTask,
  AiTextRole,
  ActivityKind,
  ActivityFollowKind,
  ActivityOutcome,
  LinkCodeKind,
  ProvisionGrantKind,
  ObservabilitySignal,
  ObservabilityEncoding,
  MetricsTemporality,
  FinishedState,
  EpisodeKind,
  PersonalWriteStatus,
  LibraryNameKind,
  DownloadState,
  DownloadFilter,
  DownloadAskOutcome,
  DbType,
  DbStatementKind,
  DbResultSelection,
  IsolationReq,
  ResolvedSqlType,
  IntegerArithKind,
};

/** Guest-advertised caps for `rpc.scalarLimits`; never above the file constants. */
export interface ScalarLimits {
  /** Largest scalar the guest accepts; at most `maxScalarBytes`. */
  maxScalarBytes: number;
  /** Largest `ByteSource.pull` window; at most `maxStreamWindowBytes`. */
  maxStreamWindowBytes: number;
  /** Largest list page; at most `maxListPage`. */
  maxListPage: number;
}

/**
 * `code` is a snake_case string (`not_found`, `invalid_cursor`, …). Unknown
 * codes are forwarded as-is; SDKs surface them as PluginErrorCode.unknown
 * while retaining the raw wire code.
 */
export interface PluginError {
  /** Stable snake_case error code (see `PluginErrorCode`). */
  code: string;
  /** Human-readable detail; never contains secrets. */
  message: string;
  /**
   * Structured extras as one JSON object (`limitExceeded` carries `limit`,
   * `cap` and `used`; engine failures carry `engineCode`). Empty when none.
   */
  details: string;
}

/** Full metadata of one stored object. */
export interface ObjectMetadata {
  /** Object key. */
  key: string;
  /** Object size in bytes. */
  size: number;
  /** MIME type; empty when unknown. */
  contentType: string;
  /** Backend entity tag; empty when unsupported. */
  etag: string;
  /** Raw SHA-256 digest (32 bytes) or empty when unknown. */
  sha256: Uint8Array;
  /** Last modification time, UTC unix milliseconds; zero when unknown. */
  modifiedAtMs: number;
  /** Backend object version id (versioned buckets); empty when none. */
  versionId: string;
  /**
   * Opaque change signature: an unchanged value means the object has not
   * changed. Backend-defined (a local file's inode, size, mtime and ctime;
   * an S3 ETag and version id). Empty when the backend has none.
   */
  signature: string;
}

/** Compact object entry in a list page. */
export interface ObjectInfo {
  /** Object key. */
  key: string;
  /** Object size in bytes. */
  size: number;
  /**
   * Backend entity tag; empty when unsupported or not requested
   * (`ListOptions.withSignatures`).
   */
  etag: string;
  /**
   * Last modification time, UTC unix milliseconds; zero when unknown or not
   * requested.
   */
  modifiedAtMs: number;
  /** Backend object version id; empty when none or not requested. */
  versionId: string;
  /**
   * Opaque change signature, as `ObjectMetadata.signature`; empty when
   * unsupported or not requested.
   */
  signature: string;
}

/** Paging options for `Destination.list`. */
export interface ListOptions {
  /** Only keys starting with this prefix; empty lists everything. */
  prefix: string;
  /** Opaque cursor from a previous `ListPage.nextCursor`; empty starts over. */
  cursor: string;
  /** Requested page size; clamped to `maxListPage`. `0` means guest default. */
  limit: number;
  /**
   * Hint: fill `etag`, `modifiedAtMs`, `versionId` and `signature` on each
   * entry. `ListPage.signaturesIncluded` says whether the guest did.
   */
  withSignatures: boolean;
  /**
   * Hint: only objects modified at or after this time (UTC unix
   * milliseconds); zero lists everything. `ListPage.modifiedSinceApplied`
   * says whether the guest filtered; when it did not, the page is unfiltered.
   */
  modifiedSinceMs: number;
}

/** One page of `Destination.list` results. */
export interface ListPage {
  /** Objects in this page, in backend order. */
  objects: ObjectInfo[];
  /** Cursor for the next page; empty when exhausted. */
  nextCursor: string;
  /**
   * True when every entry carries the signature fields the backend has
   * (`ListOptions.withSignatures` honoured).
   */
  signaturesIncluded: boolean;
  /**
   * True when the guest left out objects modified before
   * `ListOptions.modifiedSinceMs`. False means the page is unfiltered.
   */
  modifiedSinceApplied: boolean;
}

/** Half-open byte window `[offset, offset + length)`. */
export interface ByteRange {
  /** First byte offset. */
  offset: number;
  /** Number of bytes; `0` reads to the end. */
  length: number;
}

/** Options for `Destination.get`. */
export interface ReadOptions {
  /** Byte range to read; an all-zero range reads the whole object. */
  range: ByteRange;
}

/** Options for `Destination.put`. */
export interface WriteOptions {
  /** MIME type to record; empty when unknown. */
  contentType: string;
  /** Expected body length in bytes; `0` when unknown (chunked). */
  contentLength: number;
  /** Expected raw SHA-256 digest; empty skips verification. */
  sha256: Uint8Array;
  /** Destination-side stage-and-publish. Empty means a one-shot put. */
  commitToken: string;
  /** When true, `put` stages remotely and does not publish until `commit`. */
  stageOnly: boolean;
  /**
   * Conditional write (`storage.conditionalWrite`): publish only while the
   * stored object's `etag` equals this value, else fail with `conflict`.
   * Empty means unconditional. A staged put checks it at `commit`.
   */
  ifMatch: string;
  /**
   * Conditional write (`storage.conditionalWrite`): publish only when no
   * object exists at the key, else fail with `conflict`.
   */
  ifNoneMatch: boolean;
}

/** Summary of a stored (or committed) object. */
export interface PutResult {
  /** Object key written. */
  key: string;
  /** Bytes persisted. */
  bytesWritten: number;
  /** Backend entity tag; empty when unsupported. */
  etag: string;
  /** Raw SHA-256 digest of the stored bytes; empty when not computed. */
  sha256: Uint8Array;
  /**
   * Modification time of the stored object, UTC unix milliseconds; zero when
   * unknown.
   */
  modifiedAtMs: number;
  /** Version id of the stored object; empty when none. */
  versionId: string;
  /**
   * Change signature of the stored object (`ObjectMetadata.signature`), so
   * the host can recognise its own write in a later listing; empty when none.
   */
  signature: string;
  /**
   * True when a conditional write (`ifMatch` / `ifNoneMatch`) was kept by a
   * probe before an unconditional write rather than enforced by the service,
   * as on an S3-compatible endpoint that ignores write conditions. A writer
   * between the probe and the write can be overwritten, so the host reports
   * the write as not atomic. False for plain writes and enforced conditions.
   */
  conditionCheckedFirst: boolean;
}

/** Summary of a server-side copy. */
export interface CopyResult {
  /** Bytes copied. */
  bytesCopied: number;
}

/**
 * Options for `Destination.move` and `Destination.moveMany`. Fields are only
 * ever appended.
 */
export interface MoveOptions {
  /** Fail with `conflict` instead of replacing an object at the target key. */
  noOverwrite: boolean;
  /**
   * `move` only: move only while the source's `etag` equals this value,
   * else fail with `conflict`. Empty skips the check.
   */
  ifSourceMatch: string;
}

/** Summary of `Destination.move`. */
export interface MoveResult {
  /**
   * True when the backend moved atomically (a rename): no reader saw the
   * object at both keys or at neither.
   */
  atomic: boolean;
  /**
   * True when the source was already gone and the target present, as when
   * a move is repeated after a restart. The move counts as done.
   */
  alreadyMoved: boolean;
}

/** One source and target key. */
export interface KeyPair {
  /** Source object key (or source prefix). */
  from: string;
  /** Target object key (or target prefix). */
  to: string;
}

/** What `Destination.moveMany` moves. */
export type MoveManyTarget =
  | { kind: "pairs"; value: KeyPair[] } // Explicit moves, at most `maxBatchKeys`. Each is independent.
  | { kind: "prefix"; value: KeyPair }; // Every object under `prefix.from` moves under `prefix.to`, keeping the rest of its key. Paged through `MoveManyRequest.cursor`.

/** Argument of `Destination.moveMany`. Fields are only ever appended. */
export interface MoveManyRequest {
  /** Explicit pairs or a prefix. */
  target: MoveManyTarget;
  /**
   * Prefix form: `MoveManyPage.nextCursor` from the previous call; empty
   * starts. Ignored for `pairs`.
   */
  cursor: string;
  /**
   * Prefix form: objects to move in this call, clamped to `maxBatchKeys`;
   * zero means guest default.
   */
  limit: number;
  /** Overwrite rule applied to every move (`ifSourceMatch` is ignored). */
  options: MoveOptions;
}

/** Outcome for one key of a batch call. */
export interface KeyOutcome {
  /** The key this outcome is for (the source key for moves). */
  key: string;
  /** Failure for this key; an empty `code` means it succeeded. */
  error: PluginError;
}

/** One page of `Destination.moveMany` progress. */
export interface MoveManyPage {
  /**
   * Outcomes in request order. A prefix move done in one step (a folder
   * rename) may report a single outcome keyed by the source prefix.
   */
  results: KeyOutcome[];
  /** Prefix form: cursor for the next call; empty when every object moved. */
  nextCursor: string;
  /** True when every move in this page was atomic. */
  atomic: boolean;
  /**
   * Objects moved in this page (a folder rename counts what it carried
   * when known, else the outcomes).
   */
  objectsMoved: number;
}

/** Result of `Destination.deleteMany`. */
export interface DeleteManyResult {
  /** One outcome per requested key, in request order. A missing key succeeds. */
  results: KeyOutcome[];
}

/** Result of `Destination.headMany`. */
export interface HeadManyResult {
  /** One probe per requested key, in request order. */
  objects: HeadOk[];
}

/** Success payload of `Destination.translateKeys`. */
export interface TranslateKeysResult {
  /**
   * One translated key per requested host key, in request order: the key
   * the guest stores that host key under. Each is a relative key with no
   * empty, `.` or `..` segment.
   */
  keys: string[];
}

/** Argument of `Destination.changes`. Fields are only ever appended. */
export interface ChangesRequest {
  /**
   * `ChangesPage.cursor` from the previous call. Empty asks for the current
   * position: the page carries a cursor and no changes.
   */
  cursor: string;
  /**
   * Requested changes per page, clamped to `maxChangesPage`; zero means
   * guest default.
   */
  limit: number;
}

/** One entry of a change feed. */
export interface ObjectChange {
  /** Object key, relative to the destination root. */
  key: string;
  /** What happened to it. */
  kind: ObjectChangeKind;
  /**
   * Listing fields after the change when the feed carries them (signature
   * fields may be empty); empty for `removed`.
   */
  info: ObjectInfo;
}

/** One page of `Destination.changes`. */
export interface ChangesPage {
  /** Changes since the request's cursor, oldest first. A key may repeat. */
  changes: ObjectChange[];
  /** Cursor for the next call; never empty. */
  cursor: string;
  /** True when more changes are ready now; call again with `cursor`. */
  more: boolean;
  /**
   * False when the feed may have missed changes since the request's cursor
   * (an overflowed watcher, expired queue retention, a restart): the host
   * backs it with a full listing. True means these are all the changes.
   */
  complete: boolean;
  /**
   * True when this running guest produces the feed itself (a filesystem
   * watcher) and stopping it would lose changes, so the host keeps it awake
   * while `complete` stays true. Durable feeds (a notification queue) leave
   * it false. The host honours it only from the first-party storage plugins
   * it starts on demand.
   */
  liveWatch: boolean;
  /**
   * True when the destination has no change feed, or its feed is off (an
   * object store without a notification queue, a `local` instance with
   * `watch` off). The page then carries no changes and `complete` is false;
   * the host lists the destination on its regular schedule instead of
   * treating the page as a gap that needs a listing at once.
   */
  feedOff: boolean;
}

/** Guest identity and negotiation surface returned by `describe()`. */
export interface PluginDescribe {
  /** ABI version the guest speaks; must equal `apiVersion`. */
  apiVersion: number;
  /** Stable plugin id (`[a-z][a-z0-9_]{0,63}`). */
  id: string;
  /** Human-readable name for UI lists. */
  displayName: string;
  /** Negotiable feature names the guest supports (see `feature*` constants). */
  rpcFeatures: string[];
  /** Guest caps when `rpc.scalarLimits` is advertised. */
  scalarLimits: ScalarLimits;
  /**
   * Exported entrypoints, triggers, and bindings the guest implements. The
   * host rejects anything wider than the manifest and the operator grant.
   */
  capabilities: PluginCapabilities;
  /** Portal Accounts connect mode for storefronts. */
  portalAuthMode: PortalAuthMode;
  /**
   * Env var name operators may set for password helpers; never required for
   * Accounts UI connect. Empty when the guest accepts none.
   * Omitted when absent (wire zero value).
   */
  passwordEnvVar?: string;
  /** Alternate ids accepted for config / CLI targeting. */
  aliases: string[];
  /** UI sort weight among peers of the same family; lower sorts first. */
  sortKey: number;
  /**
   * Portal brand colors and icon URL; `brand.id` is empty when the guest has
   * no brand and the host renders a neutral fallback.
   */
  brand: Brand;
  /** Discoverable config option groups for source UIs. */
  configOptions: ConfigOption[];
  /** Embedded CLI schema (same shape as `PluginCli.describe`); empty when unused. */
  cli: CliSchema;
  /**
   * Catalog behaviours a storefront declares so the host can use any store
   * for catalog search without naming it; all false for other kinds.
   */
  catalog: CatalogCapabilities;
  /**
   * Work kinds and edition carriers the plugin lists and fetches; required
   * for storefronts and metadata providers, empty lists for every other
   * kind (see `MediaSupport`).
   */
  media: MediaSupport;
}

/**
 * Bookclerk-as-IdP relying-party template. Plugins declare callback path and
 * client id; the host materializes `oidc_clients` rows and remains the AS.
 * `originConfigKey` is a dotted config path (e.g. integrations.audiobookshelf.base_url).
 */
export interface OidcClientTemplate {
  /** OIDC client id the host materializes. */
  clientId: string;
  /** Name shown on consent / admin screens. */
  displayName: string;
  /** Redirect URI path relative to the integration origin. */
  callbackPath: string;
  /** When true, the client uses PKCE without a client secret. */
  publicClient: boolean;
  /** Scopes granted by default. */
  defaultScopes: string[];
  /** When true, the AS issues refresh tokens to this client. */
  issueRefreshToken: boolean;
  /** Dotted config path holding the client's origin URL. */
  originConfigKey: string;
}

/** Success payload of `Oidc.clients`. */
export interface OidcClientsOk {
  /** Client templates; empty when the plugin is not a relying party. */
  clients: OidcClientTemplate[];
}

/** Result union of `Oidc.clients`. */
export type OidcClientsReply =
  | { kind: "ok"; value: OidcClientsOk } // Success: OIDC client templates.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Plugin-specific extensible config. Not a substitute for typed ABI fields. */
export interface ExtensibleConfig {
  /** Version of `payload`'s schema, owned by the plugin. */
  schemaVersion: number;
  /** Media type of `payload` (e.g. `application/json`). */
  mediaType: string;
  /** Bounded encoded payload; at most `maxConfigPayloadBytes`. */
  payload: Uint8Array;
}

/**
 * Host-granted bindings for one `PluginWorker.open` (`env` in the Workers
 * idiom). OS paths, FDs, and sockets are transport-private. Capability fields
 * are null when the manifest does not declare (or the operator did not grant)
 * the binding.
 */
export interface Bindings {
  /**
   * `CONFIG`: granted plugin settings (operator `[vars]` plus the family
   * settings table) as `application/json`; at most `maxConfigPayloadBytes`.
   */
  config: ExtensibleConfig;
  /**
   * `SECRETS`: granted secret values as `application/json`; empty payload
   * when the manifest declares no `[secrets]`.
   */
  secrets: ExtensibleConfig;
  /**
   * Database-adapter bootstrap for the `databaseAdapter` entrypoint. First-party
   * host-managed adapters receive host-private connect params in `config`;
   * third-party adapters receive this typed bootstrap (and an empty `config`).
   */
  adapter: DatabaseAdapterConfig;
  /**
   * `EVENTS`: outbox publisher; null unless `[[events.producers]]` is granted.
   * Null when the guest does not export this capability.
   */
  events?: EventPublisher | null;
  /**
   * Named plugin-owned `[[databases]]` bindings: each entry is an isolated
   * database provisioned by the active adapter, separate from the Bookclerk
   * library and from every other plugin. Empty when the manifest declares none.
   */
  databases: NamedDatabase[];
  /**
   * Host cancellation for the whole invocation (fence / lease loss).
   * Null when the guest does not export this capability.
   */
  cancel?: Cancellation | null;
  /**
   * `WORK_FS`: host-granted object storage for durable plugin files (work
   * filesystem); null unless `[work_fs]` is granted. Job input/output travel on
   * `JobRunner.job(controller)`, never here.
   * Null when the guest does not export this capability.
   */
  storage?: Destination | null;
  /**
   * Named `[[queues.producers]]` bindings: one host-served producer per
   * binding, each sending into the queue the row names. Empty when the
   * manifest declares none.
   */
  queues: NamedQueue[];
  /**
   * Named `[[kv_namespaces]]` bindings: one host-served durable namespace per
   * binding, scoped to this plugin. Empty when the manifest declares none.
   */
  kv: NamedKv[];
  /**
   * `SOCKETS`: host-brokered outbound WebSockets that stay open while the
   * guest sleeps; null unless `[sockets]` is declared and granted.
   * Null when the guest does not export this capability.
   */
  sockets?: Sockets | null;
  /**
   * `NOTIFY`: raises the notification types the plugin declares in
   * `[[notifications.types]]` and takes a notifier's delivery reports; null
   * when it declares neither types nor `[notifier].delivery_reports`.
   * Null when the guest does not export this capability.
   */
  notify?: NotificationRaiser | null;
  /**
   * `NETWORK`: what the operator granted this plugin's network, including
   * the destination each network setting names and whether it is approved,
   * so a guest can tell an unapproved destination from an unreachable one.
   */
  network: NetworkGrant;
  /**
   * `ORIGIN`: the library itself, for a relay `ingress` plugin to send the
   * public requests it carries to; null unless the plugin is the library's
   * active relay ingress.
   * Null when the guest does not export this capability.
   */
  origin?: Origin | null;
  /**
   * `AI`: runs models other plugins serve; null unless `[ai]` names the
   * tasks the plugin calls and the operator granted them.
   * Null when the guest does not export this capability.
   */
  ai?: AiRunner | null;
  /**
   * `WEBHOOKS`: the instance's inbound webhooks, their URLs and the
   * deliveries the host stored; null unless `[[webhooks]]` is declared and
   * granted.
   * Null when the guest does not export this capability.
   */
  webhooks?: Webhooks | null;
  /**
   * `HOST_ENV`: the `[capabilities.host_env]` names the operator approved,
   * each with the value of the host variable `BOOKCLERK_PLUGIN_<ID>__<NAME>`;
   * a name whose variable is unset (or longer than `maxHostEnvValueBytes`)
   * is left out. Sorted by `key`; empty when none is declared or approved.
   */
  hostEnv: HostValue[];
  /**
   * `HOST_FILES`: the contents of the `[capabilities.host_files]` files the
   * operator approved, read by the host at open. `key` is the path as the
   * manifest writes it (a granted folder contributes the regular UTF-8 files
   * directly inside it, as `<folder>/<file>`). Unreadable, non-UTF-8 or oversized files are left out; see
   * `maxHostFileBytes`, `maxHostFilesTotalBytes` and `maxHostFileEntries`.
   * Sorted by `key`; empty when none is declared or approved.
   */
  hostFiles: HostValue[];
  /**
   * Named `[[buckets]]` bindings: each is the part of one storage destination
   * under the prefix the operator chose for it. Keys are relative to that
   * prefix; the host refuses keys that would leave it, and serves only
   * `head`, `list`, `get`, `put` (not staged) and `delete` (every other
   * `Destination` method answers `unsupported`). Empty when the manifest
   * declares none or the operator has not mapped a binding.
   */
  buckets: NamedBucket[];
  /**
   * Named `[[metrics.datasets]]` bindings: each writes custom metrics data
   * points into one dataset (Workers Analytics Engine's `writeDataPoint`).
   * Empty when the manifest declares none or the operator did not grant
   * the binding.
   */
  metricsDatasets: NamedMetricsDataset[];
  /**
   * Consent scopes the operator approved, each as plugin.toml's rows ask for
   * it (`activity.progress.identity:read`), so a guest can turn a feature off
   * when the scope it needs was refused (`env.EVENTS.granted(scope)`). The
   * host enforces them either way. Sorted; empty when none is approved.
   */
  scopes: string[];
  /**
   * `ACTIVITY`: what patrons do with books, to look up and to change on their
   * behalf; null unless `[bindings.activity.*]` is declared and the operator
   * approved at least one of its scopes. `scopes` says which.
   * Null when the guest does not export this capability.
   */
  activity?: Activity | null;
  /**
   * `PATRONS`: the library's patrons, and links between them and accounts
   * elsewhere; null unless `[bindings.patrons]` is declared and the operator
   * approved it.
   * Null when the guest does not export this capability.
   */
  patrons?: Patrons | null;
  /**
   * `LIBRARY`: the books the library knows, their downloads and who has them;
   * null unless `[bindings.library.*]` is declared and the operator approved
   * at least one of its scopes. `scopes` says which.
   * Null when the guest does not export this capability.
   */
  library?: Library | null;
  /**
   * `DISCOVER`: books in the stores, and what the library recommends to a
   * patron; null unless `[bindings.discover.*]` is declared and the operator
   * approved at least one of its scopes.
   * Null when the guest does not export this capability.
   */
  discover?: Discover | null;
}

/**
 * One read-only value the host hands a guest: a `HOST_ENV` variable or a
 * `HOST_FILES` file.
 */
export interface HostValue {
  /** The variable's short name, or the file's manifest path. */
  key: string;
  /** The variable's value, or the file's UTF-8 contents. */
  value: string;
}

/**
 * The network grant in effect for one `PluginWorker.open`. Read-only
 * feedback: the host enforces the grant whatever the guest does with this.
 */
export interface NetworkGrant {
  /** True when the grant allows outbound connections; false for `deny`. */
  outbound: boolean;
  /**
   * Fetch destinations in effect, as `plugin.toml` `domains` entries
   * (`host`, `*.host`, `host:port`, or `*` for any public host), including
   * approved setting destinations; at most `maxNetworkGrantEntries`.
   */
  domains: string[];
  /**
   * Raw TCP destinations in effect, as `host:port` (IPv6 in brackets), one
   * per granted port; at most `maxNetworkGrantEntries`.
   */
  tcp: string[];
  /**
   * One entry per `[[settings]]` entry that declares `network`, in
   * declaration order; at most `maxNetworkGrantEntries`.
   */
  settings: SettingNetworkGrant[];
}

/** One network setting and the destination its value names. */
export interface SettingNetworkGrant {
  /** The setting key. */
  key: string;
  /** Whether the plugin fetches the destination or opens a socket to it. */
  network: SettingNetworkKind;
  /**
   * The destination as the consent form shows it: `scheme://host:port` for
   * a fetch, `host:port` for TCP (IPv6 in brackets); empty when `state` is
   * `unset` or `invalid`.
   * Omitted when absent (wire zero value).
   */
  destination?: string;
  /** Where the destination stands. */
  state: SettingGrantState;
  /**
   * Why the value names no destination, when `state` is `invalid`.
   * Omitted when absent (wire zero value).
   */
  error?: string;
}

/**
 * Exported entrypoints returned by `PluginWorker.open`. One capability per
 * `plugin.toml` `entrypoints` entry / trigger; null when not exported. The host
 * refuses an entrypoint the manifest or operator grant did not allow.
 */
export interface Entrypoints {
  /**
   * `[[events.consumers]]` trigger: `event(batch)` handler.
   * Null when the guest does not export this capability.
   */
  eventConsumer?: EventConsumer | null;
  /**
   * `[triggers] jobs` trigger: `job(controller)` handler.
   * Null when the guest does not export this capability.
   */
  jobRunner?: JobRunner | null;
  /**
   * `storefront` entrypoint.
   * Null when the guest does not export this capability.
   */
  storefront?: ContentSource | null;
  /**
   * `storage` entrypoint.
   * Null when the guest does not export this capability.
   */
  storage?: Destination | null;
  /**
   * `databaseAdapter` entrypoint.
   * Null when the guest does not export this capability.
   */
  databaseAdapter?: Database | null;
  /**
   * `remoteLibrary` entrypoint.
   * Null when the guest does not export this capability.
   */
  remoteLibrary?: RemoteLibrary | null;
  /**
   * `cli` entrypoint.
   * Null when the guest does not export this capability.
   */
  cli?: PluginCli | null;
  /**
   * `oidc` entrypoint.
   * Null when the guest does not export this capability.
   */
  oidc?: Oidc | null;
  /**
   * `[[queues.consumers]]` trigger: `queue(batch)` handler.
   * Null when the guest does not export this capability.
   */
  queueConsumer?: QueueConsumer | null;
  /**
   * `[triggers] crons` trigger: `scheduled(controller)` handler.
   * Null when the guest does not export this capability.
   */
  scheduledHandler?: ScheduledHandler | null;
  /**
   * `metadata` entrypoint.
   * Null when the guest does not export this capability.
   */
  metadata?: MetadataProvider | null;
  /**
   * `mediaDownload` entrypoint.
   * Null when the guest does not export this capability.
   */
  mediaDownload?: MediaDownloader | null;
  /**
   * `[sockets]` handler: messages and closes on host-brokered sockets.
   * Null when the guest does not export this capability.
   */
  socketHandler?: SocketHandler | null;
  /**
   * `metadataFiles` entrypoint.
   * Null when the guest does not export this capability.
   */
  metadataFiles?: MetadataFiles | null;
  /**
   * `notifier` entrypoint.
   * Null when the guest does not export this capability.
   */
  notifier?: Notifier | null;
  /**
   * `ingress` entrypoint.
   * Null when the guest does not export this capability.
   */
  ingress?: Ingress | null;
  /**
   * `ai` entrypoint.
   * Null when the guest does not export this capability.
   */
  ai?: AiModels | null;
  /**
   * `[[webhooks]]` handler: called after the host stores deliveries.
   * Null when the guest does not export this capability.
   */
  webhookHandler?: WebhookHandler | null;
  /**
   * `provisioning` entrypoint: guided setup.
   * Null when the guest does not export this capability.
   */
  provisioning?: Provisioning | null;
  /**
   * `observabilityDestination` entrypoint: logs, traces and metrics out.
   * Null when the guest does not export this capability.
   */
  observabilityDestination?: ObservabilityDestination | null;
}

/** Result union of `PluginWorker.open`. */
export type EntrypointsReply =
  | { kind: "ok"; value: Entrypoints } // Success: exported entrypoint capabilities.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Durable command envelope (not a domain event). Command payload schema
 * version and checkpoint schema versions are independent of the plugin ABI.
 * The envelope itself is not persisted as opaque bytes across ABI majors.
 * Idempotency keys are scoped to (account, plugin, commandType) until a
 * terminal fenced outcome is committed.
 */
export interface JobInvocation {
  /** Schema version of `payloadJson`, owned by the command type. */
  payloadSchemaVersion: number;
  /** Unique id of this invocation attempt. */
  invocationId: string;
  /** Command type the handler dispatches on. */
  commandType: string;
  /** Command payload (JSON); at most `maxScalarBytes`. */
  payloadJson: string;
  /** Caller idempotency key scoped to (account, plugin, commandType). */
  idempotencyKey: string;
  /** Failure retry counter, starting at 1. */
  attempt: number;
  /** Trace correlation id; empty when none. */
  correlationId: string;
  /** Id of the event or command that caused this one; empty when none. */
  causationId: string;
  /**
   * UTC Unix milliseconds. Host fence/lease is authoritative; this hint must
   * not outlive the fence (clock skew across VPS nodes).
   */
  deadlineUnixMs: number;
  /** Checkpoint persisted by a prior `SuspendedOutcome`; empty on first run. */
  checkpointJson: string;
  /** Schema version of `checkpointJson`. */
  checkpointSchemaVersion: number;
  /** Resume ordinal; distinct from failure `attempt`. */
  invocationSequence: number;
  /** Optional step identifier for multi-step commands. */
  stepId: string;
}

/** Job finished successfully. */
export interface CompletedOutcome {
  /** Short human summary. */
  message: string;
  /** Bytes produced, when meaningful. */
  bytesCopied: number;
}

/** Job failed transiently; the host reschedules it. */
export interface RetryableOutcome {
  /** Short human reason. */
  message: string;
  /** Earliest retry time; `0` lets the host choose. */
  retryAfterUnixMs: number;
}

/** Job failed permanently; no retry. */
export interface RejectedOutcome {
  /** Short human reason. */
  message: string;
}

/** Job observed cancellation and stopped. */
export interface CancelledOutcome {
  /** Short human note. */
  message: string;
}

/** Job released the process and asks to be resumed later. */
export interface SuspendedOutcome {
  /** Bounded checkpoint to replay on resume; at most `maxCheckpointBytes`. */
  checkpointJson: string;
  /** Schema version of `checkpointJson`. */
  checkpointSchemaVersion: number;
  /** Earliest resume time. */
  wakeAtUnixMs: number;
}

/** Terminal or suspended result of `JobRunner.job`. */
export type JobOutcome =
  | { kind: "completed"; value: CompletedOutcome } // Finished successfully.
  | { kind: "retryable"; value: RetryableOutcome } // Transient failure; retry later.
  | { kind: "rejected"; value: RejectedOutcome } // Permanent failure.
  | { kind: "cancelled"; value: CancelledOutcome } // Stopped on cancellation.
  | { kind: "suspended"; value: SuspendedOutcome }; // Released with a checkpoint.

/** Domain event (not a job). Outbox-produced, at-least-once, idempotent consume. */
export interface DomainEvent {
  /** Unique event id (outbox row identity). */
  eventId: string;
  /** Dotted event type (e.g. `library.title.added`). */
  eventType: string;
  /** Schema version of `payload`, owned by the event type. */
  schemaVersion: number;
  /** When the producer observed the fact. */
  occurredAtUnixMs: number;
  /** Account scope; empty for host-wide events. */
  accountId: string;
  /** Trace correlation id; empty when none. */
  correlationId: string;
  /** Id of the command or event that caused this one; empty when none. */
  causationId: string;
  /** Consumer-side idempotency key; stable across redeliveries. */
  deduplicationKey: string;
  /** Delivery counter, starting at 1. */
  deliveryAttempt: number;
  /** Encoded event payload; at most `maxEventPayloadBytes`. */
  payload: Uint8Array;
  /** Append-only. Resume a prior EventResult.suspended. */
  checkpointJson: string;
  /** Schema version of `checkpointJson`. */
  checkpointSchemaVersion: number;
  /** Resume ordinal; distinct from `deliveryAttempt`. */
  invocationSequence: number;
  /** True when this delivery resumes a prior suspension. */
  resumePending: boolean;
  /** Append-only. Producer plugin id; empty when unknown. */
  source: string;
}

/** Event handled; the host marks it delivered. */
export interface EventAck {
  /** Placeholder; the struct carries no data. */
  dummy: void;
}

/** Redeliver later. */
export interface EventRetry {
  /** Earliest redelivery time; `0` lets the host choose. */
  retryAtUnixMs: number;
  /** Short human reason. */
  reason: string;
}

/** Event rejected; the host records the reason and stops delivering. */
export interface EventReject {
  /** Short human reason. */
  reason: string;
}

/** Event moved to the dead-letter queue for operator review. */
export interface EventDeadLetter {
  /** Short human reason. */
  reason: string;
}

/**
 * Append-only. Mirrors job SuspendedOutcome; event handlers persist a
 * bounded checkpoint and release the process until wakeAtUnixMs. Optional
 * wake-on-matching-event fields (empty = timestamp-only).
 */
export interface EventSuspended {
  /** Bounded checkpoint to replay on resume; at most `maxCheckpointBytes`. */
  checkpointJson: string;
  /** Schema version of `checkpointJson`. */
  checkpointSchemaVersion: number;
  /** Earliest resume time. */
  wakeAtUnixMs: number;
  /** Also wake when an event of this type arrives; empty disables. */
  wakeOnEventType: string;
  /** JSON filter applied to matching wake events; empty matches all. */
  wakeOnFilterJson: string;
}

/** Per-event outcome inside an `EventConsumer.event` batch reply. */
export type EventResult =
  | { kind: "ack"; value: EventAck } // Handled.
  | { kind: "retry"; value: EventRetry } // Redeliver later.
  | { kind: "reject"; value: EventReject } // Stop delivering.
  | { kind: "deadLetter"; value: EventDeadLetter } // Park for operator review.
  | { kind: "suspended"; value: EventSuspended }; // Released with a checkpoint.

/**
 * One `EventConsumer.event` delivery: at most `maxListPage` events, each
 * bounded by `maxEventPayloadBytes` / `maxCheckpointBytes`.
 */
export interface EventBatch {
  /** Events in delivery order; the reply carries one `EventResult` per entry. */
  events: DomainEvent[];
}

/**
 * Result union of `EventConsumer.event`. `ok` has exactly one entry per
 * `EventBatch.events` entry, in order; a short list is a host-side error and
 * the missing tail is retried.
 */
export type EventBatchReply =
  | { kind: "ok"; value: EventResult[] } // Success: per-event outcomes.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Request of `EventPublisher.read`: one page of past outbox events, oldest
 * first. Only types the instance's consented `[[events.consumers]]` rows
 * subscribe to are returned, through the same schema-version and filter match
 * as delivery, and only back to `[events].retention_days`.
 */
export interface EventReadRequest {
  /**
   * Opaque cursor from an earlier `EventReadPage.cursor`; empty starts at
   * `sinceUnixMs`. At most `maxEventCursorBytes`. Set at most one of `after`
   * and `sinceUnixMs`.
   */
  after: string;
  /**
   * UTC Unix milliseconds to start from when `after` is empty; zero starts at
   * the oldest retained event.
   */
  sinceUnixMs: number;
  /**
   * Event types to return; empty means every consented subscription. Each
   * entry must be a consented subscription type; at most `maxListPage`.
   */
  types: string[];
  /** Most events to return; zero means `maxListPage`. At most `maxListPage`. */
  limit: number;
}

/** Success payload of `EventPublisher.read`. */
export interface EventReadPage {
  /**
   * Matching events in outbox order. `deliveryAttempt` is zero and
   * `deduplicationKey` is the event id: a read is not a delivery, so dedupe
   * on `eventId`.
   */
  events: DomainEvent[];
  /**
   * Opaque position after the last event scanned; pass it as `after` to
   * continue. Empty only when nothing was scanned and the request had no
   * cursor. At most `maxEventCursorBytes`.
   */
  cursor: string;
  /**
   * True when more events may follow: the page filled or the host's scan
   * budget ran out before the newest event.
   */
  more: boolean;
  /**
   * Ids of the events on this page whose delivery to this plugin expired
   * unleased: the events the instance missed.
   */
  expiredEventIds: string[];
  /**
   * True when the start position is older than `[events].retention_days`, so
   * events before the retained window may be gone.
   */
  truncated: boolean;
}

/** Result union of `EventPublisher.read`. */
export type EventReadReply =
  | { kind: "ok"; value: EventReadPage } // Success: one page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Everything one `JobRunner.job` invocation may touch. Capabilities are
 * host-served; the guest never sees OS paths or sockets.
 */
export interface JobController {
  /** Durable command envelope. */
  invocation: JobInvocation;
  /**
   * Job input objects.
   * Null when the guest does not export this capability.
   */
  input?: Source | null;
  /**
   * Job output object store.
   * Null when the guest does not export this capability.
   */
  output?: Destination | null;
  /**
   * Progress reporter (host coalesces frequent updates).
   * Null when the guest does not export this capability.
   */
  progress?: ProgressSink | null;
  /**
   * Host cancellation probe for this job (fence / lease).
   * Null when the guest does not export this capability.
   */
  cancel?: Cancellation | null;
}

/** Success payload of `Destination.head`. */
export interface HeadOk {
  /** Whether the object exists. */
  found: boolean;
  /** Object metadata; meaningful only when `found`. */
  meta: ObjectMetadata;
}

/** Result union of `Destination.head`. */
export type HeadReply =
  | { kind: "ok"; value: HeadOk } // Success: head probe outcome.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.list`. */
export type ListReply =
  | { kind: "ok"; value: ListPage } // Success: one list page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `Destination.get`. */
export interface GetOk {
  /** Object metadata. */
  meta: ObjectMetadata;
  /**
   * Streamed object bytes.
   * Null when the guest does not export this capability.
   */
  body?: ByteSource | null;
}

/** Result union of `Destination.get`. */
export type GetReply =
  | { kind: "ok"; value: GetOk } // Success: object metadata and body stream.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.put` / `Destination.commit`. */
export type PutReply =
  | { kind: "ok"; value: PutResult } // Success: stored object summary.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.copy`. */
export type CopyReply =
  | { kind: "ok"; value: CopyResult } // Success: copy summary.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.move`. */
export type MoveReply =
  | { kind: "ok"; value: MoveResult } // Success: how the move was done.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.moveMany`. */
export type MoveManyReply =
  | { kind: "ok"; value: MoveManyPage } // Success: per-key outcomes and the continuation.
  | { kind: "err"; value: PluginError }; // Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.deleteMany`. */
export type DeleteManyReply =
  | { kind: "ok"; value: DeleteManyResult } // Success: per-key outcomes.
  | { kind: "err"; value: PluginError }; // Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.headMany`. */
export type HeadManyReply =
  | { kind: "ok"; value: HeadManyResult } // Success: one probe per key.
  | { kind: "err"; value: PluginError }; // Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.translateKeys`. */
export type TranslateKeysReply =
  | { kind: "ok"; value: TranslateKeysResult } // Success: one translated key per host key.
  | { kind: "err"; value: PluginError }; // Typed failure of the whole call; `code` is a `PluginErrorCode` wire string.

/** Result union of `Destination.changes`. */
export type ChangesReply =
  | { kind: "ok"; value: ChangesPage } // Success: one page of changes.
  | { kind: "err"; value: PluginError }; // Typed failure; `invalid_cursor` means the cursor expired and the host starts over with a full listing.

/** Result union of `methods without a success payload`. */
export type EmptyReply =
  | { kind: "ok" } // Success: no payload.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `ByteSource.pull`. */
export interface PullOk {
  /** Next bytes; may be shorter than requested. */
  chunk: Uint8Array;
  /** True when the stream is exhausted after `chunk`. */
  done: boolean;
}

/** Result union of `ByteSource.pull`. */
export type PullReply =
  | { kind: "ok"; value: PullOk } // Success: one stream window.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `Source.open`. */
export interface OpenOk {
  /** Object metadata. */
  meta: ObjectMetadata;
  /**
   * Streamed object bytes.
   * Null when the guest does not export this capability.
   */
  body?: ByteSource | null;
}

/** Result union of `Source.open`. */
export type OpenReply =
  | { kind: "ok"; value: OpenOk } // Success: object metadata and body stream.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `PluginWorker.describe`. */
export type DescribeReply =
  | { kind: "ok"; value: PluginDescribe } // Success: plugin identity.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `JobRunner.job`. */
export type HandleReply =
  | { kind: "ok"; value: JobOutcome } // Success: job outcome.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Typed liveness report. */
export interface HealthOk {
  /** True when the guest is healthy enough for traffic. */
  ok: boolean;
  /** Short human status line; empty when none. */
  detail: string;
}

/** Result union of `health`. */
export type HealthReply =
  | { kind: "ok"; value: HealthOk } // Success: health status.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Database.openSession`. */
export type AdapterSessionReply =
  | { kind: "ok"; value: AdapterDatabaseSession } // Success: opened `AdapterDatabaseSession` capability.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `guest database opens`. */
export type GuestDatabaseReply =
  | { kind: "ok"; value: GuestDatabase } // Success: opened `GuestDatabase` capability.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Transferred readable byte stream. The capability *is* the stream; callers
 * pull bounded windows. Abort is capability drop / RPC cancel. A failed pull
 * MUST set `err` — never a successful empty EOF.
 */
export interface ByteSource {
  /**
   * Pull the next window of bytes. `done = true` on the final chunk.
   *
   * @param maxBytes - Upper bound for this window; at most `maxStreamWindowBytes`.
   * @returns {@link PullReply}
   */
  pull(maxBytes: number): Promise<PullReply>;
}

/**
 * Success payload of `Origin.fetch`: the library's response head and its
 * streamed body.
 */
export interface OriginResponse {
  /** HTTP status code, 100 to 599. */
  status: number;
  /**
   * Response header fields in order, at most `maxOriginHeaders` and
   * `maxOriginHeaderBytes`; repeated names (`set-cookie`) stay separate.
   */
  headers: OriginHeader[];
  /**
   * Response body; read to `done`. Null when the response has no body.
   * Null when the guest does not export this capability.
   */
  body?: ByteSource | null;
}

/** Result union of `Origin.fetch`. */
export type OriginFetchReply =
  | { kind: "ok"; value: OriginResponse } // Success: the library answered (any HTTP status).
  | { kind: "err"; value: PluginError }; // Typed failure: the request was refused before the library saw it (`invalid_params`) or the library is unavailable.

/**
 * Object store the host writes acquired media into (`output.*` plugins).
 * Keys are relative object paths; the plugin owns the physical layout.
 */
export interface Destination {
  /**
   * Metadata probe. `found = false` is a success, not `not_found`.
   *
   * @param key - Object key to probe.
   * @returns {@link HeadReply}
   */
  head(key: string): Promise<HeadReply>;
  /**
   * Page through objects under a prefix; at most `maxListPage` per page.
   *
   * @param options - Prefix, cursor, and page size.
   * @returns {@link ListReply}
   */
  list(options: ListOptions): Promise<ListReply>;
  /**
   * Open an object (or a byte range of it) for reading.
   *
   * @param key - Object key to read.
   * @param options - Optional byte range.
   * @returns {@link GetReply}
   */
  get(key: string, options: ReadOptions): Promise<GetReply>;
  /**
   * Store an object from a transferred byte stream.
   *
   * @param key - Object key to write.
   * @param body - Streamed object bytes.
   * @param options - Content type, length, digest, staging.
   * @returns {@link PutReply}
   */
  put(key: string, body: ByteSource, options: WriteOptions): Promise<PutReply>;
  /**
   * Server-side copy (requires `storage.copy`).
   *
   * @param from - Source object key.
   * @param to - Destination object key.
   * @returns {@link CopyReply}
   */
  copy(from: string, to: string): Promise<CopyReply>;
  /**
   * Remove an object; deleting a missing key is a success.
   *
   * @param key - Object key to remove.
   * @returns {@link EmptyReply}
   */
  delete(key: string): Promise<EmptyReply>;
  /**
   * Finalize a destination-side staged object. Staging itself is `put` with
   * `stageOnly = true`; bytes must stream into destination-managed temp/multipart
   * storage, never a complete local spool on host/adapter/broker/guest.
   *
   * @param key - Object key that was staged.
   * @param commitToken - Token from `WriteOptions.commitToken`.
   * @returns {@link PutReply}
   */
  commit(key: string, commitToken: string): Promise<PutReply>;
  /**
   * Discard a staged object without publishing it.
   *
   * @param key - Object key that was staged.
   * @param commitToken - Token from `WriteOptions.commitToken`.
   * @returns {@link EmptyReply}
   */
  abortStage(key: string, commitToken: string): Promise<EmptyReply>;
  /**
   * Move one object (requires `storage.move`). Repeating a finished move
   * succeeds with `alreadyMoved`.
   *
   * @param from - Source object key.
   * @param to - Target object key.
   * @param options - Overwrite and source preconditions.
   * @returns {@link MoveReply}
   */
  move(from: string, to: string, options: MoveOptions): Promise<MoveReply>;
  /**
   * Move a set of objects or a whole prefix (requires `storage.moveMany`).
   * Paged and safe to repeat.
   *
   * @param request - Pairs or prefix, cursor, and options.
   * @returns {@link MoveManyReply}
   */
  moveMany(request: MoveManyRequest): Promise<MoveManyReply>;
  /**
   * Remove up to `maxBatchKeys` objects (requires `storage.deleteMany`).
   *
   * @param keys - Object keys to remove.
   * @returns {@link DeleteManyReply}
   */
  deleteMany(keys: string[]): Promise<DeleteManyReply>;
  /**
   * Probe up to `maxBatchKeys` objects (requires `storage.headMany`).
   *
   * @param keys - Object keys to probe.
   * @returns {@link HeadManyReply}
   */
  headMany(keys: string[]): Promise<HeadManyReply>;
  /**
   * Keys changed since a cursor (requires `storage.changes`). A hint for
   * what to read; a scheduled listing stays the backstop.
   *
   * @param request - Cursor and page size.
   * @returns {@link ChangesReply}
   */
  changes(request: ChangesRequest): Promise<ChangesReply>;
  /**
   * Translate up to `maxBatchKeys` host keys into the keys the guest stores
   * them under (requires `storage.translateKeys`). A host key is `/`-joined
   * segments, none empty, `.`, `..` or holding a backslash or a control character.
   * The same host key must always translate to the same key. Without the
   * feature the host stores each host key as written.
   *
   * @param keys - Host keys to translate.
   * @returns {@link TranslateKeysReply}
   */
  translateKeys(keys: string[]): Promise<TranslateKeysReply>;
  /**
   * Remove only the named object identity, using a provider-enforced condition
   * or immutable version id (requires `storage.deleteIfMatch`). A
   * guest over a remote service never checks first and then deletes
   * unconditionally: where the service cannot enforce the identity, it answers
   * `unsupported` for every key, present or not, and removes nothing.
   *
   * @param key - Object key.
   * @param etag - Nonempty identity from a previous listing or probe.
   * @returns {@link EmptyReply}
   */
  deleteIfMatch(key: string, etag: string): Promise<EmptyReply>;
}

/** Read-only byte source for job inputs (not a storefront). */
export interface Source {
  /**
   * Open an object for streaming reads.
   *
   * @param key - Object key to open.
   * @returns {@link OpenReply}
   */
  open(key: string): Promise<OpenReply>;
}

/** Host-side progress reporter handed to job handlers. */
export interface ProgressSink {
  /**
   * Report progress; the host coalesces frequent updates.
   *
   * @param percent - Completion in `[0, 100]`.
   * @param message - Short human-readable status line.
   * @returns {@link EmptyReply}
   */
  report(percent: number, message: string): Promise<EmptyReply>;
}

/**
 * Transport cancellation. SDKs project this into a locally created AbortSignal
 * (AbortSignal is not a serializable Workers RPC value).
 */
export interface Cancellation {
  /**
   * Non-blocking check; `true` once the host has fenced the invocation.
   *
   * @returns `cancelled` (boolean)
   */
  poll(): Promise<boolean>;
}

/** `[triggers] jobs` handler (`Entrypoints.jobRunner`); runs one durable command. */
export interface JobRunner {
  /**
   * Run one command invocation to a terminal or suspended outcome. Named
   * database bindings come from `Bindings.databases` at `open`, not per job.
   *
   * @param controller - Envelope plus host-served capabilities.
   * @returns {@link HandleReply}
   */
  job(controller: JobController): Promise<HandleReply>;
}

/**
 * `[[events.consumers]]` handler (`Entrypoints.eventConsumer`). Delivery is
 * at-least-once; consumers must be idempotent on `deduplicationKey`.
 */
export interface EventConsumer {
  /**
   * Deliver one ordered batch of domain events.
   *
   * @param batch - Events in delivery order.
   * @returns {@link EventBatchReply}
   */
  event(batch: EventBatch): Promise<EventBatchReply>;
}

/**
 * `EVENTS` binding: host-served outbox publisher granted through
 * `Bindings.events`. Event types must be listed in `[[events.producers]]`.
 */
export interface EventPublisher {
  /**
   * Append one event to the outbox (idempotent on `deduplicationKey`).
   *
   * @param event - Event to publish.
   * @returns {@link PublishReply}
   */
  publish(event: PluginEvent): Promise<PublishReply>;
  /**
   * Read one page of past outbox events this instance subscribes to, oldest
   * first, to catch up after a gap (`env.EVENTS.read`).
   *
   * @param request - Where to start, which types, how many.
   * @returns {@link EventReadReply}
   */
  read(request: EventReadRequest): Promise<EventReadReply>;
}

/** One named plugin-owned database binding delivered on `Bindings.databases`. */
export interface NamedDatabase {
  /** Binding name from `plugin.toml` `[[databases]]`. */
  name: string;
  /**
   * Isolated typed SQL session for this binding (plugin-owned schema).
   * Null when the guest does not export this capability.
   */
  database?: GuestDatabase | null;
}

/**
 * `[triggers] crons` handler (`Entrypoints.scheduledHandler`), the Workers
 * `scheduled(controller)` trigger. Each fire is delivered at least once;
 * a fire that throws is retried with backoff, keeping `scheduledTime` and
 * `fireId`, so handlers dedupe on `fireId`.
 */
export interface ScheduledHandler {
  /**
   * Run one cron fire to completion.
   *
   * @param controller - The fire being delivered.
   * @param cancel - Fires once the host cancels the fire (fence loss or operator cancel); null from hosts that predate it.
   * @returns {@link EmptyReply}
   */
  scheduled(controller: ScheduledController, cancel: Cancellation): Promise<EmptyReply>;
}

/**
 * `[[queues.consumers]]` handler (`Entrypoints.queueConsumer`). Delivery is
 * at-least-once; consumers must be idempotent on `QueueMessage.id`.
 */
export interface QueueConsumer {
  /**
   * Deliver one ordered batch of messages from one queue.
   *
   * @param batch - Messages in delivery order.
   * @returns {@link QueueBatchReply}
   */
  queue(batch: QueueBatch): Promise<QueueBatchReply>;
}

/**
 * Queue producer binding: host-served send into the queue a
 * `[[queues.producers]]` row names, granted through `Bindings.queues`.
 */
export interface QueueProducer {
  /**
   * Send one message.
   *
   * @param message - Body, encoding, and delay.
   * @returns {@link QueueSendReply}
   */
  send(message: QueueSendMessage): Promise<QueueSendReply>;
  /**
   * Send up to `maxListPage` messages in order; `delaySeconds` applies to
   * every message that carries no delay of its own.
   *
   * @param messages - Messages in send order.
   * @param delaySeconds - Default delay for the batch.
   * @returns {@link QueueSendReply}
   */
  sendBatch(messages: QueueSendMessage[], delaySeconds: number): Promise<QueueSendReply>;
}

/** One named queue producer delivered on `Bindings.queues`. */
export interface NamedQueue {
  /** Binding name from `plugin.toml` `[[queues.producers]]`. */
  name: string;
  /** Queue the binding sends to. */
  queue: string;
  /**
   * Host-served producer for that queue.
   * Null when the guest does not export this capability.
   */
  producer?: QueueProducer | null;
}

/**
 * Durable key/value namespace: a Workers `KVNamespace`-shaped binding the host
 * serves from the library database, scoped to the plugin and the namespace a
 * `[[kv_namespaces]]` row names, granted through `Bindings.kv`. Values live in
 * the library, so an instance moved to another host reads its own keys.
 */
export interface KvNamespace {
  /**
   * Read one key; `found = false` when absent or expired.
   *
   * @param key - Key, at most `maxKvKeyBytes` UTF-8 bytes.
   * @returns {@link KvGetReply}
   */
  get(key: string): Promise<KvGetReply>;
  /**
   * Write one key, replacing any previous value and metadata.
   *
   * @param key - Key, at most `maxKvKeyBytes` UTF-8 bytes.
   * @param value - Value, at most the namespace's `max_value_bytes`.
   * @param options - Expiration and metadata.
   * @returns {@link KvPutReply}
   */
  put(key: string, value: Uint8Array, options: KvPutOptions): Promise<KvPutReply>;
  /**
   * Delete one key; a missing key is not an error.
   *
   * @param key - Key to delete.
   * @returns {@link KvDeleteReply}
   */
  delete(key: string): Promise<KvDeleteReply>;
  /**
   * List keys in lexical order, one page at a time.
   *
   * @param options - Prefix, cursor, and page size.
   * @returns {@link KvListReply}
   */
  list(options: KvListOptions): Promise<KvListReply>;
}

/** One bucket binding delivered on `Bindings.buckets`. */
export interface NamedBucket {
  /** Binding name from `plugin.toml` `[[buckets]]`. */
  name: string;
  /**
   * The destination's objects under the operator's prefix.
   * Null when the guest does not export this capability.
   */
  bucket?: Destination | null;
}

/**
 * `[[metrics.datasets]]` binding: writes custom metrics data points.
 * The host checks each point against the `maxDataPoint*` limits, keeps an
 * equitable sample past `dataPointsPerMinute`, and aggregates the kept
 * points into OTLP metrics named `<dataset>.<double name>` with the blobs
 * as attributes. Points are written only while observability collects
 * metrics; otherwise the call succeeds and keeps nothing.
 */
export interface MetricsDataset {
  /**
   * Write data points, in order. A point past a per-point limit refuses
   * the whole call (`invalid_params`) and writes none; points past
   * `maxDataPointsPerInvocation` refuse it with `limit_exceeded`.
   *
   * @param points - Points to write, at most `maxDataPointsPerInvocation`.
   * @returns {@link WriteDataPointsReply}
   */
  writeDataPoints(points: DataPoint[]): Promise<WriteDataPointsReply>;
}

/** One metrics dataset binding delivered on `Bindings.metricsDatasets`. */
export interface NamedMetricsDataset {
  /** Binding name from `plugin.toml` `[[metrics.datasets]]`. */
  name: string;
  /**
   * The dataset's writer.
   * Null when the guest does not export this capability.
   */
  dataset?: MetricsDataset | null;
}

/** One named durable namespace delivered on `Bindings.kv`. */
export interface NamedKv {
  /** Binding name from `plugin.toml` `[[kv_namespaces]]`. */
  name: string;
  /** Namespace the binding is scoped to. */
  namespace: string;
  /**
   * Host-served namespace.
   * Null when the guest does not export this capability.
   */
  kv?: KvNamespace | null;
}

/**
 * Host-brokered outbound WebSockets, granted through `Bindings.sockets`.
 *
 * The guest asks for a socket; a broker the host runs for the plugin
 * instance dials it under the plugin's network grant and keeps it open while
 * the guest sleeps, in the manner of hibernatable Workers WebSockets. Each
 * incoming message wakes the guest and arrives on
 * `Entrypoints.socketHandler`. Heartbeat pairs declared at connect are
 * answered by the broker without waking the guest, and a heartbeat set with
 * `setHeartbeat` is sent by the broker on its own timer.
 */
export interface Sockets {
  /**
   * Open a socket; it is owned by the plugin instance, not this invocation.
   *
   * @param request - Target, subprotocols, headers, heartbeats.
   * @returns {@link SocketConnectReply}
   */
  connect(request: SocketConnectRequest): Promise<SocketConnectReply>;
  /**
   * Send one message on an open socket.
   *
   * @param socket - Socket id from `connect` or `list`.
   * @param frame - Message, at most `maxSocketFrameBytes`.
   * @returns {@link EmptyReply}
   */
  send(socket: string, frame: SocketFrame): Promise<EmptyReply>;
  /**
   * Close a socket; closing an unknown or closed socket is not an error.
   *
   * @param socket - Socket id.
   * @param code - WebSocket close code; zero sends 1000.
   * @param reason - Close reason, at most 123 UTF-8 bytes.
   * @returns {@link EmptyReply}
   */
  close(socket: string, code: number, reason: string): Promise<EmptyReply>;
  /**
   * Replace the attachment the host keeps for a socket.
   *
   * @param socket - Socket id.
   * @param attachment - Opaque bytes, at most `maxSocketAttachmentBytes`.
   * @returns {@link EmptyReply}
   */
  setAttachment(socket: string, attachment: Uint8Array): Promise<EmptyReply>;
  /**
   * The instance's open sockets, for a guest that just woke.
   *
   * @returns {@link SocketListReply}
   */
  list(): Promise<SocketListReply>;
  /**
   * Set, replace or stop the heartbeat the broker sends on a socket while the
   * guest sleeps. A WebSocket only: a `tls://` stream and a socket into the
   * library (`Origin.connect`) refuse it.
   *
   * @param socket - Socket id.
   * @param heartbeat - What to send, how often, and what answers it.
   * @returns {@link EmptyReply}
   */
  setHeartbeat(socket: string, heartbeat: SocketHeartbeat): Promise<EmptyReply>;
}

/** Guest handler for host-brokered sockets (`Entrypoints.socketHandler`). */
export interface SocketHandler {
  /**
   * One message arrived on an open socket.
   *
   * @param event - Socket, frame, and attachment.
   * @returns {@link SocketMessageReply}
   */
  message(event: SocketMessage): Promise<SocketMessageReply>;
  /**
   * A socket closed, by the remote side, the network, or the host.
   *
   * @param event - Socket, close code, and attachment.
   * @returns {@link EmptyReply}
   */
  closed(event: SocketClosed): Promise<EmptyReply>;
}

/**
 * The library, as a relay `ingress` plugin reaches it (`Bindings.origin`,
 * `ORIGIN` in the Workers idiom). The plugin turns each request its provider
 * delivers into a `fetch` and streams the response back. The host treats
 * every request as the `tunnel` transport: public `https`, never loopback,
 * with the client address the plugin reports.
 */
export interface Origin {
  /**
   * Serve one request; the response body streams as the library writes it.
   *
   * @param request - Method, target, headers, client address.
   * @param body - Request body; null when the request has none.
   * @returns {@link OriginFetchReply}
   */
  fetch(request: OriginRequest, body: ByteSource): Promise<OriginFetchReply>;
  /**
   * Open a WebSocket to the library for one upgrade request the provider
   * delivers. An accepted upgrade becomes a socket in the instance's
   * `Bindings.sockets`: its messages arrive on `Entrypoints.socketHandler`
   * and the plugin answers with `Sockets.send` and `Sockets.close`, as on
   * any socket it dialed. Needs `[sockets]`. These sockets count toward
   * `maxOriginSocketsPerInstance`, not `maxSocketsPerInstance`.
   *
   * @param request - A `GET` with `upgrade: websocket`.
   * @param attachment - Initial attachment, at most `maxSocketAttachmentBytes`.
   * @returns {@link OriginConnectReply}
   */
  connect(request: OriginRequest, attachment: Uint8Array): Promise<OriginConnectReply>;
}

/**
 * A public address provider (`Entrypoints.ingress`): the one `ingress`
 * family instance the library runs. A relay provider carries traffic to
 * `Bindings.origin`; a direct provider keeps a DNS name pointing at this
 * install.
 */
export interface Ingress {
  /**
   * Bring the public address up; answers the origin it serves.
   *
   * @returns {@link IngressStartReply}
   */
  start(): Promise<IngressStartReply>;
  /**
   * Whether the public address is serving now.
   *
   * @returns {@link IngressHealthReply}
   */
  health(): Promise<IngressHealthReply>;
  /**
   * Take the public address down; stopping a stopped one is not an error.
   *
   * @returns {@link EmptyReply}
   */
  stop(): Promise<EmptyReply>;
}

/**
 * Guided setup (`Entrypoints.provisioning`). The host collects a
 * short-lived grant from the operator (a pasted API token, or an OAuth access
 * token), opens the instance with `Invocation.purpose = provision` and hands
 * the grant over. The plugin creates what it needs at the provider and
 * returns settings and narrowly scoped credentials; the host checks them
 * against `[provisioning] outputs` and the pinned settings schema, writes the
 * settings, seals the credentials and drops the grant.
 */
export interface Provisioning {
  /**
   * Create (or, when `CONFIG` holds earlier outputs, update or rotate) what
   * the instance needs.
   *
   * @param request - The grant and the operator's choices.
   * @returns {@link ProvisionReply}
   */
  provision(request: ProvisionRequest): Promise<ProvisionReply>;
  /**
   * Remove what `provision` created. Removing what is already gone is not an
   * error.
   *
   * @param request - A grant, or none to use stored secrets.
   * @returns {@link EmptyReply}
   */
  deprovision(request: DeprovisionRequest): Promise<EmptyReply>;
}

/**
 * `observabilityDestination` entrypoint: sends one signal's batches to one
 * observability platform, in the manner of a Cloudflare Workers
 * observability destination. The host taps its own logs, traces and
 * metrics after redaction, buffers them in memory per destination and
 * signal, and calls one handler per batch; the plugin only sends. A batch
 * is OTLP in the encoding the plugin's `[observability] encoding` asked
 * for. The host owns retries: `ObservabilityOutcome.retry` is sent again
 * after its wait (or the host's backoff), and every other outcome ends the
 * batch. Each call may run `observabilityCallDeadlineMs`.
 */
export interface ObservabilityDestination {
  /**
   * Liveness / readiness probe: credentials and reachability.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * Send one batch of log records (`signal = logs`).
   *
   * @param batch - OTLP logs and their attempt.
   * @returns {@link ObservabilityReply}
   */
  logs(batch: ObservabilityBatch): Promise<ObservabilityReply>;
  /**
   * Send one batch of spans (`signal = traces`).
   *
   * @param batch - OTLP traces and their attempt.
   * @returns {@link ObservabilityReply}
   */
  traces(batch: ObservabilityBatch): Promise<ObservabilityReply>;
  /**
   * Send one batch of metric data points (`signal = metrics`).
   *
   * @param batch - OTLP metrics and their attempt.
   * @returns {@link ObservabilityReply}
   */
  metrics(batch: ObservabilityBatch): Promise<ObservabilityReply>;
  /**
   * Answer a read-only SQL query over what a local store keeps
   * (`[observability] store = true`); other destinations answer
   * `unsupported`.
   *
   * @param request - The SQL and the time range it reads.
   * @returns {@link ObservabilityQueryReply}
   */
  query(request: ObservabilityQuery): Promise<ObservabilityQueryReply>;
  /**
   * Hand over the rows a local store holds in memory, for a query another
   * node's store runs: the host asks every other live replica of the
   * store, so the last minutes from every node show at once. A store
   * whose rows do not fit `maxBytes` writes them to its files instead and
   * answers `pagedOut`; other destinations answer `unsupported`.
   *
   * @param request - The tables and the time range.
   * @returns {@link ObservabilityHotReply}
   */
  hotRows(request: ObservabilityHotRequest): Promise<ObservabilityHotReply>;
  /**
   * Keep one batch of plugins' custom data points as written
   * (`signal = dataPoints`), for a local store: the body is an OTLP logs
   * request in which every log record is one point, an event named
   * `bookclerk.data_point`. Other destinations answer `unsupported`.
   *
   * @param batch - The points and their attempt.
   * @returns {@link ObservabilityReply}
   */
  dataPoints(batch: ObservabilityBatch): Promise<ObservabilityReply>;
  /**
   * Receive one batch of finished units of work (`signal = tail`), for a
   * tail consumer the settings' `tail_consumers` name: the body is a JSON
   * array of tail items, each one web request, job, event delivery,
   * scheduled pass or plugin call with the logs and exceptions recorded
   * while it ran, already redacted. Other destinations answer
   * `unsupported`.
   *
   * @param batch - The tail items and their attempt.
   * @returns {@link ObservabilityReply}
   */
  tail(batch: ObservabilityBatch): Promise<ObservabilityReply>;
}

/**
 * Host-served inbound webhooks, granted through `Bindings.webhooks`.
 *
 * The host serves each `[[webhooks]]` row at a secret URL under the
 * library's public origin, checks every request against the row's body cap,
 * rate limit and signature rule, stores it and answers at once. The guest
 * takes stored deliveries with `pull` and settles them with `ack`, in the
 * manner of a Cloudflare Queues HTTP pull consumer: a pulled delivery stays
 * leased until acknowledged, retried, or its visibility timeout ends.
 */
export interface Webhooks {
  /**
   * The URL an outside service should call for one webhook.
   *
   * @param name - `[[webhooks]]` name.
   * @returns {@link WebhookUrlReply}
   */
  url(name: string): Promise<WebhookUrlReply>;
  /**
   * Lease up to `batchSize` stored deliveries, oldest first.
   *
   * @param request - Webhook, batch size, visibility timeout.
   * @returns {@link WebhookPullReply}
   */
  pull(request: WebhookPullRequest): Promise<WebhookPullReply>;
  /**
   * Acknowledge finished deliveries and offer retried ones again at once.
   *
   * @param request - Webhook and lease ids.
   * @returns {@link EmptyReply}
   */
  ack(request: WebhookAckRequest): Promise<EmptyReply>;
}

/** Guest handler for inbound webhooks (`Entrypoints.webhookHandler`). */
export interface WebhookHandler {
  /**
   * The host stored deliveries for one webhook; the guest pulls them.
   *
   * @param event - Webhook and how many wait.
   * @returns {@link EmptyReply}
   */
  delivered(event: WebhookDelivered): Promise<EmptyReply>;
  /**
   * Answer one request to a webhook whose row sets `respond`. The host has
   * checked the request's size, rate and signature, holds the caller's
   * connection open and sends back what the guest returns; it does not store
   * the request, so nothing is offered again when this fails.
   *
   * @param request - The request, and when the host stops waiting.
   * @returns {@link WebhookRespondReply}
   */
  respond(request: WebhookRequest): Promise<WebhookRespondReply>;
}

/**
 * Storefront content source (not byte Source). Every method takes and
 * returns typed structs from the "Typed method payloads" section.
 */
export interface ContentSource {
  /**
   * Connect an account (password or one-shot OAuth).
   *
   * @param params - Credentials, marketplace, callback wiring.
   * @returns {@link LoginReply}
   */
  login(params: LoginParams): Promise<LoginReply>;
  /**
   * One page of one account's library scan pass (see `ScanPage`).
   *
   * @param params - Account, cursor, sync token, credential.
   * @returns {@link ScanReply}
   */
  scan(params: ScanParams): Promise<ScanReply>;
  /**
   * Download and decrypt one title, streaming each file to the host.
   *
   * @param params - Title, credentials, and fetch options.
   * @returns {@link FetchTitleReply}
   */
  fetchTitle(params: FetchTitleParams): Promise<FetchTitleReply>;
  /**
   * Enumerate accounts the guest knows about.
   *
   * @returns {@link SourceAccountsReply}
   */
  listAccounts(): Promise<SourceAccountsReply>;
  /**
   * Begin an interactive OAuth login; returns a session id.
   *
   * @param params - Same shape as `login`; host fills callback IPC.
   * @returns {@link LoginStartReply}
   */
  loginStart(params: LoginParams): Promise<LoginStartReply>;
  /**
   * Finish an interactive OAuth login started by `loginStart`.
   *
   * @param params - Session id from `loginStart`.
   * @returns {@link LoginReply}
   */
  loginComplete(params: LoginCompleteParams): Promise<LoginReply>;
  /**
   * Free-text storefront catalog search.
   *
   * @param params - Query, region, paging, sort, facet.
   * @returns {@link CatalogHitsReply}
   */
  searchCatalog(params: SearchCatalogParams): Promise<CatalogHitsReply>;
  /**
   * Related-title expansion from a seed title.
   *
   * @param params - Seed identity fields and limit.
   * @returns {@link CatalogHitsReply}
   */
  expandCandidates(params: ExpandCandidatesParams): Promise<CatalogHitsReply>;
  /**
   * Purchase link / price hint for one title.
   *
   * @param params - Identity fields and price flag.
   * @returns {@link PurchaseHintReply}
   */
  purchaseHint(params: PurchaseHintParams): Promise<PurchaseHintReply>;
  /**
   * Current storefront deals.
   *
   * @param params - Optional result cap.
   * @returns {@link CatalogHitsReply}
   */
  listDeals(params: ListDealsParams): Promise<CatalogHitsReply>;
  /**
   * Liveness / readiness probe.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * Human-readable diagnostic lines.
   *
   * @returns {@link DiagnoseReply}
   */
  diagnose(): Promise<DiagnoseReply>;
  /**
   * Full catalog record for one product.
   *
   * @param params - Product id and optional ISBN.
   * @returns {@link CatalogDetailReply}
   */
  catalogDetail(params: CatalogDetailParams): Promise<CatalogDetailReply>;
  /**
   * Undo store-side state for one account before the host deletes its
   * stored credentials (for example, deregister the device registered at
   * login). Best effort: the host revokes the account whatever this returns.
   *
   * @param params - Account id and its stored credentials.
   * @returns {@link EmptyReply}
   */
  revokeAccount(params: RevokeAccountParams): Promise<EmptyReply>;
  /**
   * Purchase links / price hints for several titles in one call, so a guest
   * whose backend prices many products per request makes one request for a
   * page of cards. A guest that cannot batch answers each query as
   * `purchaseHint` would, and marks the ones it had no time for
   * `incomplete`.
   *
   * @param params - The titles to price, in order.
   * @returns {@link PurchaseHintsReply}
   */
  purchaseHints(params: PurchaseHintsParams): Promise<PurchaseHintsReply>;
  /**
   * The audio quality one account would download for each of several
   * titles today, so the host can tell when a better file than the one it
   * holds is on offer. Asked only of guests that declare
   * `CatalogCapabilities.qualityOffers`; it must not license or download.
   *
   * @param params - Account, credentials, and title ids.
   * @returns {@link QualityOffersReply}
   */
  qualityOffers(params: QualityOffersParams): Promise<QualityOffersReply>;
  /**
   * Refresh one account's sign-in now when its access token expires within
   * `refreshWithinMs`, and say until when it is good. The install that keeps
   * a single-keeper account calls this ahead of expiry, so the libraries it
   * shares the account with get the new sign-in before the old one lapses.
   * It must not download or license. The SDK default answers `unsupported`.
   *
   * @param params - Account, credentials, and window.
   * @returns {@link RefreshCredentialsReply}
   */
  refreshCredentials(params: RefreshCredentialsParams): Promise<RefreshCredentialsReply>;
  /**
   * Answer one browser request of a sign-in started by `loginStart`. The
   * host serves `LoginParams.signIn.path` on the library's own origin and
   * hands every request under it here, in the manner of a Workers `fetch`
   * handler; the guest answers with the page, a redirect, or the "you can
   * close this tab" page once it holds what `loginComplete` needs. The SDK
   * default answers `unsupported`.
   *
   * @param params - Session id plus the browser request.
   * @returns {@link SignInResponseReply}
   */
  loginRequest(params: SignInRequest): Promise<SignInResponseReply>;
  /**
   * Every book of one series the store lists, by the store's own series id
   * (`SeriesEntry.storeSeriesId`), with the series' own text. Asked only of a
   * store that declares `CatalogCapabilities.seriesListing`; the SDK default
   * answers `unsupported`.
   *
   * @param params - Store series id, name hint, region, page.
   * @returns {@link EntityListingReply}
   */
  listSeries(params: ListSeriesParams): Promise<EntityListingReply>;
  /**
   * The books the store lists for one contributor, by the store's own id for
   * them (`Credit.storeContributorId`), with the store's biography and photo.
   * Asked only of a store that declares
   * `CatalogCapabilities.contributorListing`; the SDK default answers
   * `unsupported`.
   *
   * @param params - Store contributor id, hints, page.
   * @returns {@link EntityListingReply}
   */
  listContributor(params: ListContributorParams): Promise<EntityListingReply>;
  /**
   * The feeds this install offers, given its settings: each one a ranked
   * list of books the host shows as a Discover shelf. Asked only of a store
   * that declares `CatalogCapabilities.feeds`; the SDK default answers
   * `unsupported`.
   *
   * @returns {@link FeedListReply}
   */
  listFeeds(): Promise<FeedListReply>;
  /**
   * One page of one feed, in list order. Asked only of a store that
   * declares `CatalogCapabilities.feeds`, for a `feedId` its `listFeeds`
   * named; the SDK default answers `unsupported`.
   *
   * @param params - Feed id, region, cursor and page size.
   * @returns {@link FeedPageReply}
   */
  readFeed(params: ReadFeedParams): Promise<FeedPageReply>;
  /**
   * One account holder's own state on the store for some titles: listening
   * position, finished flag, ratings and review. Asked only of a store that
   * declares `CatalogCapabilities.personalReads`; the SDK default answers
   * `unsupported`. It must not download, license or change anything.
   *
   * @param params - Account, credential, titles or delta token.
   * @returns {@link ReadPersonalStateReply}
   */
  readPersonalState(params: ReadPersonalStateParams): Promise<ReadPersonalStateReply>;
  /**
   * Save one account holder's own state on the store: the host sends only
   * fields it merged as newer than the store's (`docs/adr/store-personal-state.md`).
   * Asked only of a store that declares `CatalogCapabilities.personalWrites`,
   * and only for the fields declared there; the SDK default answers
   * `unsupported`.
   *
   * @param params - Account, credential, changes.
   * @returns {@link WritePersonalStateReply}
   */
  writePersonalState(params: WritePersonalStateParams): Promise<WritePersonalStateReply>;
  /**
   * List the titles the account holder wants to read, a page at a time: the
   * host keeps the list and that patron's wishlist the same
   * (`docs/adr/store-personal-state.md`). Asked only of a store that
   * declares `CatalogCapabilities.wantedTitles`; the SDK default answers
   * `unsupported`.
   *
   * @param params - Account, credential, page.
   * @returns {@link WantedTitlesReply}
   */
  listWantedTitles(params: ListWantedTitlesParams): Promise<WantedTitlesReply>;
  /**
   * One page of a show's episodes, newest first, with what the show says of
   * itself and when to look again. The host calls it once per show for the
   * whole library, whenever the show's next check is due. Asked only of a
   * store that declares `CatalogCapabilities.episodeListing`; the SDK default
   * answers `unsupported`. It must not download an episode.
   *
   * @param params - Show, its address, token and page.
   * @returns {@link EpisodePageReply}
   */
  listEpisodes(params: ListEpisodesParams): Promise<EpisodePageReply>;
}

/**
 * `remoteLibrary` entrypoint: long-running remote-library lifecycle (start /
 * stop, library rescan, listening sync, external-user polling). Event delivery
 * is `EventConsumer`; credential verification is `Oidc`.
 */
export interface RemoteLibrary {
  /**
   * Liveness / readiness probe.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * Start background work after the host has granted bindings.
   *
   * @returns {@link EmptyReply}
   */
  start(): Promise<EmptyReply>;
  /**
   * Stop background work; the host may drop the capability afterwards.
   *
   * @returns {@link EmptyReply}
   */
  stop(): Promise<EmptyReply>;
  /**
   * Human-readable diagnostic lines.
   *
   * @returns {@link DiagnoseReply}
   */
  diagnose(): Promise<DiagnoseReply>;
  /**
   * Re-sync the remote library.
   *
   * @param params - Full-rescan flag.
   * @returns {@link EmptyReply}
   */
  scanLibrary(params: ScanLibraryParams): Promise<EmptyReply>;
  /**
   * Push / pull listening progress.
   *
   * @returns {@link SyncListeningReply}
   */
  syncListening(): Promise<SyncListeningReply>;
  /**
   * External users the remote side observed and the host has not
   * acknowledged. Without `params.ackFollows` (hosts that predate
   * `ackEvents`) a returned user counts as delivered.
   *
   * @param params - Whether the host acknowledges what it receives.
   * @returns {@link EventPollReply}
   */
  pollEvents(params: EventPollParams): Promise<EventPollReply>;
  /**
   * Acknowledge users a `pollEvents` reply handed over: the host has passed
   * them on, so the guest stops returning them.
   *
   * @param params - The acknowledged users.
   * @returns {@link EmptyReply}
   */
  ackEvents(params: EventAckParams): Promise<EmptyReply>;
  /**
   * The listening sessions the remote library recorded, a page at a time,
   * for the hours on the Stats page. The host keeps the returned cursor and
   * sends it back, so each call hands over what is new or changed since. A
   * remote library that keeps no sessions leaves this out; the SDK default
   * answers `unsupported`.
   *
   * @param params - Where the last page ended.
   * @returns {@link ListeningSessionsReply}
   */
  listeningSessions(params: ListeningSessionsParams): Promise<ListeningSessionsReply>;
}

/** `cli` entrypoint: guest commands under `bookclerk plugins <id> <command>`. */
export interface PluginCli {
  /**
   * Declared CLI surface.
   *
   * @returns {@link CliSchemaReply}
   */
  describe(): Promise<CliSchemaReply>;
  /**
   * Run one plugin CLI command.
   *
   * @param params - Command name and argument values.
   * @returns {@link CliInvokeReply}
   */
  invoke(params: CliInvokeParams): Promise<CliInvokeReply>;
}

/**
 * `oidc` entrypoint: relying-party client templates and credential
 * verification on behalf of the host authorization server.
 */
export interface Oidc {
  /**
   * Plugin-provided OIDC AS client templates. Empty list when unused.
   *
   * @returns {@link OidcClientsReply}
   */
  clients(): Promise<OidcClientsReply>;
  /**
   * Verify remote credentials on behalf of the host.
   *
   * @param params - Username and password.
   * @returns {@link ExternalUserReply}
   */
  authenticateUser(params: AuthenticateUserParams): Promise<ExternalUserReply>;
}

/**
 * `metadata` entrypoint: bibliographic lookups against a public catalog
 * (OpenLibrary, Audnexus, ...). A provider describes what it finds as
 * edition records; the host decides identity and never trusts a record to
 * name an existing library row. Network access is limited to the domains the
 * manifest's `[capabilities.network]` declares.
 */
export interface MetadataProvider {
  /**
   * Liveness / readiness probe.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * Records for the editions the given identifiers name.
   *
   * @param params - Identifiers to resolve and a result cap.
   * @returns {@link MetadataRecordsReply}
   */
  lookup(params: MetadataLookupParams): Promise<MetadataRecordsReply>;
  /**
   * Records matching a title and, optionally, an author.
   *
   * @param params - Title, author, language and a result cap.
   * @returns {@link MetadataRecordsReply}
   */
  search(params: MetadataSearchParams): Promise<MetadataRecordsReply>;
  /**
   * Chapter layout of the edition the given identifiers name.
   *
   * @param params - Identifiers of one edition.
   * @returns {@link MetadataChaptersReply}
   */
  chapters(params: MetadataChaptersParams): Promise<MetadataChaptersReply>;
  /**
   * For each asked identifier, the work it belongs to and that work's other
   * editions: the host uses it to place a print or ebook ISBN from a
   * bestseller list under a work and find the work's audio editions. A
   * provider that does not answer it keeps the default `unsupported`.
   *
   * @param params - Identifiers to place and carriers wanted.
   * @returns {@link MetadataEditionsReply}
   */
  editions(params: MetadataEditionsParams): Promise<MetadataEditionsReply>;
  /**
   * Free-licensed text about one work, such as an encyclopedia article's
   * plot summary, found by the work's identifiers and never by its title.
   * The host embeds the text into the work's narrative vector and keeps
   * the text with its source URL, revision and licence for its credit. A
   * provider that does not answer it keeps the default `unsupported`.
   *
   * @param params - One work's identifiers and the languages wanted.
   * @returns {@link MetadataPassagesReply}
   */
  passages(params: MetadataPassagesParams): Promise<MetadataPassagesReply>;
  /**
   * A biography and a picture of one author or narrator, found by the
   * person's own ids or through the works credited to them. A name alone
   * answers only where the source leaves one person it can be
   * (docs/adr/entity-identity.md). The host keeps each with its source and
   * licence for the credit line. A provider that does not answer it keeps
   * the default `unsupported`.
   *
   * @param params - The person's name, roles, ids and works, and the languages wanted.
   * @returns {@link MetadataPersonReply}
   */
  person(params: MetadataPersonParams): Promise<MetadataPersonReply>;
}

/**
 * `mediaDownload` entrypoint: downloads public media (cover images and
 * storefronts' audio samples) on the host's behalf, so the host itself never
 * makes an outbound request to a URL a plugin or a store supplied. The
 * downloader only transports bytes: the host sniffs, decodes and re-encodes
 * every body in its media worker before anything stores or serves it. Network access is limited to what the manifest's
 * `[capabilities.network]` declares.
 */
export interface MediaDownloader {
  /**
   * Liveness / readiness probe.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * Fetches every URL concurrently and streams each body into `sink` under
   * its index in `params.urls` (`"0"`, `"1"`, ...). The reply says, per URL,
   * whether its body was stored.
   *
   * @param params - URLs, media kind and the per-body byte cap.
   * @param sink - Host-served store that accepts only those keys.
   * @returns {@link DownloadResultsReply}
   */
  downloadMedia(params: MediaDownloadParams, sink: Destination): Promise<DownloadResultsReply>;
}

/**
 * `metadataFiles` entrypoint: reads and writes metadata files that sit next
 * to an edition's media (sidecars such as `metadata.json`, OPF, NFO or CUE),
 * one dialect per format. The plugin only converts bytes: the host reads the
 * file, chooses every path and writes the result, so a dialect plugin needs
 * no network or file grants. The manifest's `[metadata_files]` table names
 * each dialect, the file names it reads and the fields it carries, so the
 * host routes a file to a sleeping plugin without starting it.
 */
export interface MetadataFiles {
  /**
   * Liveness / readiness probe.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * What one metadata file says about its edition.
   *
   * @param params - Dialect, file name and bytes.
   * @returns {@link MetadataFileParseReply}
   */
  parse(params: MetadataFileParseParams): Promise<MetadataFileParseReply>;
  /**
   * The bytes of a metadata file with the given fields set to the record's
   * values and everything else kept from the existing file.
   *
   * @param params - Dialect, record, fields and existing bytes.
   * @returns {@link MetadataFileRenderReply}
   */
  render(params: MetadataFileRenderParams): Promise<MetadataFileRenderReply>;
}

/**
 * `notifier` entrypoint: delivers one host-rendered message to one
 * destination (an email address, a chat webhook, a push subscription). The
 * host decides what is worth a notification, who gets it and which instance
 * carries it; the plugin only sends. Each send is one claimed `notify.send`
 * job, so the host owns retries: a reply of `rate_limited`, `unavailable`,
 * `deadline_exceeded` or `cancelled` is retried (`rate_limited` honouring
 * `details.retryAfterMs`), any other error is a permanent failure for that
 * destination.
 */
export interface Notifier {
  /**
   * Liveness / readiness probe: credentials and reachability.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * Deliver one message to one destination.
   *
   * @param params - Message and destination.
   * @returns {@link NotifySendReply}
   */
  send(params: NotifySendParams): Promise<NotifySendReply>;
  /**
   * Normalise and check a personal destination's address before the host
   * saves it.
   *
   * @param params - Address document to check.
   * @returns {@link NotifyValidateReply}
   */
  validateDestination(params: NotifyValidateParams): Promise<NotifyValidateReply>;
  /**
   * Operator's deliverability check: send a sample the way real messages go,
   * ask checker services how it scores, and merge their findings into
   * advice. Only plugins that declare `[notifier].deliverability_check`
   * implement it (others answer `unsupported`); it may run up to
   * `deliverabilityCheckDeadlineMs`.
   *
   * @param params - Sample message to check.
   * @returns {@link NotifyDeliverabilityReply}
   */
  checkDeliverability(params: NotifyDeliverabilityParams): Promise<NotifyDeliverabilityReply>;
}

/**
 * `NOTIFY` binding: raises a notification type the plugin declared in
 * `[[notifications.types]]`, and takes a notifier's delivery reports. The
 * host router applies the administrators' routing and each patron's
 * preferences; the raising plugin never learns where the notification went.
 */
export interface NotificationRaiser {
  /**
   * Raise one notification.
   *
   * @param params - Declared type, fields and optional patron.
   * @returns {@link NotifyRaiseReply}
   */
  raise(params: NotifyRaiseParams): Promise<NotifyRaiseReply>;
  /**
   * Report what became of messages this instance sent, as its service told
   * it later (a signed webhook, a status poll). Only a notifier that declares
   * `[notifier].delivery_reports` may call it, only for the kinds it lists,
   * and only about its own instance's messages.
   *
   * @param params - Reports, oldest first.
   * @returns {@link NotifyReportReply}
   */
  report(params: NotifyReportParams): Promise<NotifyReportReply>;
}

/**
 * `ai` entrypoint: serves models. The plugin lists the models it serves,
 * each with one task, and runs one model on one input. The host routes
 * every call (its own and other plugins' through the `AI` binding) to the
 * deployed plugin that serves the named model; a model plugin never learns
 * who asked. Bulk work arrives as many `run` calls from a host job, each
 * within the per-call caps.
 */
export interface AiModels {
  /**
   * Liveness / readiness probe: model files present and loadable.
   *
   * @returns {@link HealthReply}
   */
  health(): Promise<HealthReply>;
  /**
   * The models this plugin serves right now, under its current settings.
   *
   * @returns {@link AiModelsReply}
   */
  models(): Promise<AiModelsReply>;
  /**
   * Run one model on one input.
   *
   * @param params - Model name and the task's input.
   * @returns {@link AiRunReply}
   */
  run(params: AiRunParams): Promise<AiRunReply>;
}

/**
 * `AI` binding: runs a model by name, as `env.AI.run(model, input)` does on
 * Cloudflare Workers. The host checks the caller's `[ai]` grant for the
 * model's task, applies the call's deadline and the caller's budget, and
 * forwards to the serving plugin's `AiModels.run`.
 */
export interface AiRunner {
  /**
   * Run one model on one input.
   *
   * @param params - Model name or task alias, and the task's input.
   * @returns {@link AiRunReply}
   */
  run(params: AiRunParams): Promise<AiRunReply>;
}

/**
 * `ACTIVITY` binding: looks up and changes what patrons do with books: wishes,
 * follows, progress, reading status, ratings and reviews. The host makes each
 * change as the patron would, within what that patron may see, and publishes
 * the event for it with this plugin as its origin. Each kind belongs to one
 * consent scope (`activity.wishlist`, `activity.follows`, `activity.progress`,
 * `activity.ratings`, `activity.reviews`); a call whose scope the operator did
 * not approve answers `forbidden`.
 */
export interface Activity {
  /**
   * Look up entries of one kind. Needs the kind's `:read` scope.
   *
   * @param params - Kind, filters and page.
   * @returns {@link ActivityListReply}
   */
  list(params: ActivityQuery): Promise<ActivityListReply>;
  /**
   * Make one change for one patron. Needs the kind's `:write` scope. Safe to
   * repeat: a value already there answers `unchanged` and publishes nothing.
   *
   * @param params - The patron and the change.
   * @returns {@link ActivityChangeReply}
   */
  change(params: ActivityEdit): Promise<ActivityChangeReply>;
}

/**
 * `PATRONS` binding: the library's patrons, and links between them and accounts
 * elsewhere. A link is made only by the patron, who opens a one-time address,
 * signs in and confirms, so nobody can claim to be someone else.
 */
export interface Patrons {
  /**
   * The library's active patrons by name. Needs `patrons:read`.
   *
   * @param params - Page.
   * @returns {@link PatronListReply}
   */
  list(params: PatronListParams): Promise<PatronListReply>;
  /**
   * A one-time address that links an outside account to the patron who opens
   * and confirms it. Needs `patrons:write`.
   *
   * @param params - The outside account.
   * @returns {@link PatronLinkUrlReply}
   */
  linkUrl(params: PatronLinkParams): Promise<PatronLinkUrlReply>;
  /**
   * The patron this plugin's outside account is linked to, if any. Needs
   * `patrons:write`, as it answers only for this plugin's own links.
   *
   * @param externalId - `PatronLinkParams.externalId` of the link.
   * @returns {@link PatronLinkedReply}
   */
  linked(externalId: string): Promise<PatronLinkedReply>;
  /**
   * Remove this plugin's link of an outside account; removing one that does
   * not exist is not an error. Needs `patrons:write`.
   *
   * @param externalId - `PatronLinkParams.externalId` of the link.
   * @returns {@link EmptyReply}
   */
  unlink(externalId: string): Promise<EmptyReply>;
  /**
   * Use up a link code someone made in the web app and typed elsewhere. A
   * patron's code links the outside account to that patron; a library's code
   * says that an Administrator wants the plugin connected there. A code that
   * was used, has expired or was made for another plugin is `not_found`.
   * Needs `patrons:write`.
   *
   * @param params - The code, and who typed it.
   * @returns {@link RedeemCodeReply}
   */
  redeemCode(params: RedeemCodeParams): Promise<RedeemCodeReply>;
}

/**
 * `LIBRARY` binding: looks up the books the library knows, how far their
 * downloads are, who has them, what their stored audio sounds like and what the
 * stores say about them, and asks for a download. Each part belongs to one
 * consent scope (`library.books`, `library.downloads`, `library.holdings`,
 * `library.fingerprints`, `library.listings`); a call whose scope the operator
 * did not approve answers `forbidden`.
 */
export interface Library {
  /**
   * Find books by words, or walk all of them. Needs `library.books:read`.
   *
   * @param params - Words, whose view, and page.
   * @returns {@link BookPageReply}
   */
  search(params: BookSearch): Promise<BookPageReply>;
  /**
   * One book with its editions, series and people. Needs `library.books:read`.
   *
   * @param params - The book, and whose view.
   * @returns {@link LibraryBookReply}
   */
  get(params: BookLookup): Promise<LibraryBookReply>;
  /**
   * The series, authors or narrators of the library's books, by name. Their
   * ids are what `ActivityFollowRef` takes. Needs `library.books:read`.
   *
   * @param params - Kind, whose view, and page.
   * @returns {@link NamePageReply}
   */
  names(params: NameQuery): Promise<NamePageReply>;
  /**
   * How far the downloads of editions are. Needs `library.downloads:read`.
   *
   * @param params - Filters and page.
   * @returns {@link DownloadPageReply}
   */
  downloads(params: DownloadQuery): Promise<DownloadPageReply>;
  /**
   * Download a book an account of the library holds. Needs
   * `library.downloads:write`. Safe to repeat: a book already downloaded or
   * waiting answers `unchanged`.
   *
   * @param params - The book, and for whom.
   * @returns {@link DownloadAskReply}
   */
  requestDownload(params: DownloadAsk): Promise<DownloadAskReply>;
  /**
   * Who has which editions. Needs `library.holdings:read`.
   *
   * @param params - Filters and page.
   * @returns {@link HoldingPageReply}
   */
  holdings(params: HoldingQuery): Promise<HoldingPageReply>;
  /**
   * The audio fingerprints of the copies the library stores, copy by copy.
   * Needs `library.fingerprints:read`.
   *
   * @param params - The page.
   * @returns {@link FingerprintPageReply}
   */
  fingerprints(params: FingerprintQuery): Promise<FingerprintPageReply>;
  /**
   * One fingerprint's bytes, a stretch at a time. Needs
   * `library.fingerprints:read`.
   *
   * @param params - Which one, and from where.
   * @returns {@link FingerprintBytesReply}
   */
  fingerprint(params: FingerprintRead): Promise<FingerprintBytesReply>;
  /**
   * What the stores say about the editions the library's store accounts hold,
   * store by store. Needs `library.listings:read`.
   *
   * @param params - The page.
   * @returns {@link ListingPageReply}
   */
  listings(params: ListingQuery): Promise<ListingPageReply>;
}

/**
 * `DISCOVER` binding: books in the stores the library is connected to, and
 * what the library recommends to a patron. Prices are never part of an answer,
 * as a patron may not be allowed to see them.
 */
export interface Discover {
  /**
   * Search the stores. Needs `discover.search:read`.
   *
   * @param params - Words, whose view, and page.
   * @returns {@link StoreBookPageReply}
   */
  search(params: StoreSearch): Promise<StoreBookPageReply>;
  /**
   * The shelves recommended to a patron, without their books. Needs
   * `discover.shelves:read`.
   *
   * @param patronId - Whose shelves.
   * @returns {@link ShelfListReply}
   */
  shelves(patronId: string): Promise<ShelfListReply>;
  /**
   * The books on one shelf. Needs `discover.shelves:read`.
   *
   * @param params - The shelf and the page.
   * @returns {@link StoreBookPageReply}
   */
  shelf(params: ShelfQuery): Promise<StoreBookPageReply>;
}

/**
 * One declared event consumer: a `[[events.consumers]]` row the default
 * entrypoint's `event(batch)` handler accepts.
 */
export interface EventConsumerSpec {
  /** Versioned event type (snake_case, e.g. `book_acquired`). */
  eventType: string;
  /** Schema versions the guest can consume; never empty. */
  schemaVersions: number[];
  /** Whether `EventResult.suspended` is supported for this type. */
  supportsSuspend: boolean;
}

/**
 * Typed capability declaration returned by `describe()`. The host compares
 * it with `plugin.toml` and the operator grant; widening is rejected at spawn.
 */
export interface PluginCapabilities {
  /** Named entrypoints the guest exports. */
  entrypoints: Entrypoint[];
  /** Event types the default entrypoint consumes (`event(batch)` trigger). */
  consumes: EventConsumerSpec[];
  /** Event types the guest may publish through its `EVENTS` binding. */
  produces: string[];
  /** Command types the default entrypoint runs (`job(controller)` trigger). */
  jobs: string[];
  /** Plugin-owned database binding names (`[[databases]]`). */
  databases: string[];
  /**
   * Other named bindings the guest expects on `env` (`CONFIG`, `SECRETS`,
   * `WORK_FS`, `OAUTH`, `KV`, `EVENTS`, `[[queues.producers]]` names, ...).
   */
  bindings: string[];
  /** Queues the default entrypoint consumes (`queue(batch)` trigger). */
  queueConsumers: string[];
  /** Queues the guest may send to through its `[[queues.producers]]` bindings. */
  queueProducers: string[];
  /**
   * Five-field UTC cron schedules the default entrypoint handles
   * (`scheduled(controller)` trigger, `[triggers] crons`), normalized to
   * single spaces.
   */
  crons: string[];
  /**
   * True when the guest declared `[sockets]`: it receives the host-brokered
   * `Sockets` binding and may export a `SocketHandler` for pushed messages.
   */
  sockets: boolean;
  /**
   * True when the guest declared `[[webhooks]]`: it receives the host-served
   * `Webhooks` binding and may export a `WebhookHandler` the host wakes when
   * it stores deliveries.
   */
  webhooks: boolean;
}

/**
 * Catalog behaviours a storefront declares in `describe()`. Catalog search
 * reads them instead of special-casing plugin ids; every flag defaults to
 * false, so a guest that says nothing keeps the plain behaviour.
 */
export interface CatalogCapabilities {
  /**
   * True when `catalogDetail` resolves a bare ISBN (sent in both `productId`
   * and `isbn`) to a full bibliographic record. Catalog search then asks this
   * store to fill description, narrators, runtime and genres on lean result
   * rows from any store that carry an ISBN.
   */
  detailByIsbn: boolean;
  /**
   * True when `purchaseHint` / `purchaseHints` price a query by its exact
   * ISBN (`lookup = isbn`): the answer is the store's listing of that ISBN
   * or not found, never a title match. The host then prices a card at this
   * store by the ISBNs of the card's recording before searching by title.
   */
  priceByIsbn: boolean;
  /**
   * True when `purchaseHint` / `purchaseHints` price a query by its exact
   * ASIN (`lookup = asin`), as `priceByIsbn` does for ISBNs.
   */
  priceByAsin: boolean;
  /**
   * True when `catalogDetail` resolves this store's own `productId` (an id
   * its search, expand or deals hits gave) to a full bibliographic record.
   * Catalog search then asks this store to fill lean result rows it listed
   * itself, and a book's page asks it for the editions it listed. A store
   * that leaves it false is never woken for a detail lookup by product id.
   */
  detailByProductId: boolean;
  /**
   * True when `qualityOffers` answers which audio quality an account would
   * download for a title. The host's quality-upgrade check asks only stores
   * that declare it.
   */
  qualityOffers: boolean;
  /**
   * True when `listSeries` answers the books of a series by the store's own
   * series id. The host fills series from this store's ids only when set.
   */
  seriesListing: boolean;
  /**
   * True when `listContributor` answers the books of a contributor by the
   * store's own contributor id. The host fills people from this store's ids
   * only when set.
   */
  contributorListing: boolean;
  /**
   * True when `expandCandidates`, sent a seed that names only one of this
   * store's own product ids (its `source` and `productId`, with no title,
   * people or series), answers that product's related list as the store
   * shows it ("listeners also enjoyed", "you might also like") and nothing
   * else. The host's catalog fill asks only stores that declare it for the
   * related lists of the books the library holds or wishes for.
   */
  relatedListing: boolean;
  /**
   * True when `listFeeds` and `readFeed` answer: the store offers ranked
   * lists of books (bestsellers, deals, editors' picks) that the host shows
   * as Discover shelves. The host asks only stores that declare it.
   */
  feeds: boolean;
  /**
   * The parts of a patron's own state on this store (listening position,
   * finished flag, ratings, review) that `readPersonalState` answers. All
   * false (the default) means the host never asks.
   */
  personalReads: PersonalFields;
  /**
   * The parts of a patron's own state `writePersonalState` saves on the
   * store. All false (the default) means the host never sends changes.
   */
  personalWrites: PersonalFields;
  /**
   * How the host names the titles it asks about: by the product ids the
   * account's scan listed (the default), or, for a store that keeps a
   * patron's shelves without selling them, by the identifiers of the
   * patron's titles in the library (`ReadPersonalStateParams.titles`).
   */
  personalMatch: PersonalMatch;
  /**
   * The scale the store rates on. The host keeps a patron's own rating in
   * half stars and converts at the boundary
   * (`docs/adr/store-personal-state.md`). The default is whole stars.
   */
  ratingScale: RatingScale;
  /**
   * True when `listWantedTitles` answers: the store keeps a list of titles
   * the account holder wants to read. The host asks only stores that
   * declare it. When the store is matched by product id and also reads and
   * writes `readingStatus`, that status says only whether a title is on the
   * list: the host asks for it by `ReadPersonalStateParams.titles` to send
   * the patron's wishes, and not for the titles the account holds.
   */
  wantedTitles: boolean;
  /**
   * True when every title the store lists is free to download and needs no
   * sign-in (public-domain recordings, a publisher's giveaways): the host
   * calls `fetchTitle` for it with empty `credentials`. The host lets a
   * patron add such a title to the library straight from its catalog record
   * (`catalogDetail`, so `detailByProductId` must be true too), and keeps it
   * under an account of its own making that holds no sign-in. Only valid with
   * `portalAuthMode = none`; the store then counts as one that sells, so its
   * titles are listed, priced (`priceCents = 0`) and shown on its feeds'
   * shelves like any store's.
   */
  openTitles: boolean;
  /**
   * True when `fetchTitle` answers `FetchOptions.recordsOnly`: the store's
   * own records of a title (`catalogRecord`, `annotations`) without its
   * audio. The host then takes the audio from a copy it can reach and asks
   * the store only for the records. A store that leaves it false is never
   * sent `recordsOnly`.
   */
  storeRecords: boolean;
  /**
   * True when `listEpisodes` answers: the store lists the episodes of a show
   * by the show's product id, newest first, and says when to look again. The
   * host asks only stores that declare it, for the shows a patron follows.
   * It holds the episodes as free titles, so it honours this only for a
   * store with no sign-in (`portalAuthMode = none`).
   */
  episodeListing: boolean;
  /**
   * True when the store finds a show by an address a patron gives (a podcast
   * feed) rather than in a catalog of its own. The host then keeps each
   * show's address sealed and sends it with every `listEpisodes` and
   * `fetchTitle` call for the show. Only valid with `episodeListing`.
   */
  showAddresses: boolean;
}

/** The scale a store rates titles on. */
export interface RatingScale {
  /** The kind of scale. */
  kind: RatingScaleKind;
  /**
   * The scale's top step for `points` (2 to 100) and `thumbs` (2 or 3);
   * ignored for stars.
   */
  steps: number;
  /**
   * True when the store rates the performance and the story apart from
   * the overall rating (`PersonalStateEntry.ratingPerformance` and
   * `ratingStory`, whole stars; Audible). Only a `wholeStars` scale may
   * declare it. False (the default) means the store keeps one overall
   * rating, and the host keeps Bookclerk's performance and story ratings
   * whatever the store answers.
   */
  dimensions: boolean;
}

/**
 * One title the host asks a store about by its identifiers
 * (`PersonalMatch.identifiers`, or a wish on a store with
 * `CatalogCapabilities.wantedTitles`).
 */
export interface PersonalTitleRef {
  /**
   * The host's key for the title (its work id); entries answer with it as
   * `PersonalStateEntry.productId`.
   */
  productId: string;
  /**
   * The title's identifiers in the library (ISBN, ASIN, the store's own
   * schemes); at most `maxPersonalTitleIdentifiers`.
   */
  identifiers: Identifier[];
  /**
   * The store's own reference for the title, as an earlier entry's
   * `storeRef` gave it; empty before the store first matched it.
   */
  storeRef: string;
}

/**
 * Portal brand crossing the RPC boundary. Distinct from `plugin.toml`
 * `logo`: `iconUrl` is the live URL or data URI the SPA renders.
 */
export interface Brand {
  /** Brand id (often matches the plugin id); empty means "no brand". */
  id: string;
  /** Display name shown next to the brand swatch. */
  name: string;
  /** Background CSS color (hex or named). */
  bg: string;
  /** Foreground CSS color for text on `bg`. */
  fg: string;
  /** Accent CSS color for highlights / CTAs. */
  accent: string;
  /**
   * Icon URL or data URI for the portal.
   * Omitted when absent (wire zero value).
   */
  iconUrl?: string;
}

/** One discoverable config option group advertised for sources. */
export interface ConfigOption {
  /** Config key under the plugin's `config.toml` table. */
  key: string;
  /** Operator-facing label for the option group. */
  label: string;
  /** Allowed selectable values for this key. */
  values: ConfigOptionValue[];
}

/** One selectable value under a `ConfigOption`. */
export interface ConfigOptionValue {
  /** Value written to config when selected. */
  id: string;
  /** Operator-facing label for this value. */
  label: string;
}

/** Declared plugin CLI surface (`PluginCli.describe` / `describe().cli`). */
export interface CliSchema {
  /** Commands exposed as `bookclerk plugins <id> <command> ...`. */
  commands: CliCommandSpec[];
}

/** One plugin CLI command under `CliSchema`. */
export interface CliCommandSpec {
  /** Command verb after the plugin id (for example "ping"). */
  name: string;
  /**
   * Short help text for `--help`.
   * Omitted when absent (wire zero value).
   */
  about?: string;
  /** Argument / flag specs for this command. */
  args: CliArgSpec[];
}

/** One CLI argument or flag under a `CliCommandSpec`. */
export interface CliArgSpec {
  /** Internal arg name used as `CliArg.name` on invoke. */
  name: string;
  /**
   * Long flag without leading dashes (e.g. "message" -> `--message`).
   * Omitted when absent (wire zero value).
   */
  long?: string;
  /**
   * Short flag character (e.g. "m" -> `-m`).
   * Omitted when absent (wire zero value).
   */
  short?: string;
  /** Parsed value kind. */
  kind: CliArgKind;
  /** When true, the host rejects invoke if the arg is missing. */
  required: boolean;
  /**
   * Default string form when the operator omits the arg.
   * Omitted when absent (wire zero value).
   */
  default?: string;
  /**
   * Help text for this arg.
   * Omitted when absent (wire zero value).
   */
  about?: string;
  /** When true, the arg is positional rather than a flagged option. */
  positional: boolean;
}

/** One named argument value passed to `PluginCli.invoke`. */
export interface CliArg {
  /** Arg name matching a `CliArgSpec.name`. */
  name: string;
  /** String form of the value (the guest parses per `CliArgSpec.kind`). */
  value: string;
}

/** Params of `PluginCli.invoke`. */
export interface CliInvokeParams {
  /** Command name matching a `CliCommandSpec.name`. */
  command: string;
  /** Named argument values. */
  args: CliArg[];
}

/** Result of `PluginCli.invoke`. */
export interface CliInvokeResult {
  /** Process-style exit code (0 = success). */
  exitCode: number;
  /** Captured standard output text. */
  stdout: string;
  /** Captured standard error text. */
  stderr: string;
  /** Structured payload for machine consumers; empty `mediaType` when absent. */
  payload: ExtensibleConfig;
}

/** Result union of `PluginCli.describe`. */
export type CliSchemaReply =
  | { kind: "ok"; value: CliSchema } // Success: declared CLI surface.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `PluginCli.invoke`. */
export type CliInvokeReply =
  | { kind: "ok"; value: CliInvokeResult } // Success: command output.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Author-facing database adapter configuration carried in
 * `DatabaseContext.adapter`. This is the generic bootstrap mechanism for
 * third-party adapters: the operator's granted `[database.<id>]` table plus
 * the scoped writable data dir. First-party host-managed adapters receive
 * host-private connect params in `DatabaseContext.config` instead.
 */
export interface DatabaseAdapterConfig {
  /** Scoped writable directory for this plugin (`.../plugins/<id>/data`). */
  pluginDataDir: string;
  /**
   * Granted plugin settings (operator `[database.<id>]` table) as
   * `application/json`; `{}` when the operator configured nothing.
   */
  settings: ExtensibleConfig;
  /**
   * Named plugin database binding this open serves; empty for the primary
   * library open. Adapters advertising `DbCapabilities.pluginDatabases` must
   * serve each binding from its own isolated database.
   * Omitted when absent (wire zero value).
   */
  binding?: string;
  /**
   * Host-issued opaque instance id for this (owner plugin, binding) pair.
   * Collision-resistant and stable across re-opens. Empty for the primary
   * library open. Third-party adapters must key isolated databases on this
   * value rather than `binding` alone (two plugins may both declare `DB`).
   * Omitted when absent (wire zero value).
   */
  instanceId?: string;
  /**
   * When true, open an existing binding unit and do not provision a missing
   * one (read-only backup capture). False lets the adapter create the unit.
   */
  openExisting: boolean;
}

/** Operator-facing diagnostic lines printed by `bookclerk plugins diagnose`. */
export interface DiagnoseResult {
  /** Human-readable probe lines. */
  lines: string[];
}

/** Result union of `diagnose`. */
export type DiagnoseReply =
  | { kind: "ok"; value: DiagnoseResult } // Success: diagnostic lines.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Source account metadata returned from login and stored by the host. */
export interface SourceAccount {
  /** Stable account id within this source plugin. */
  accountId: string;
  /** Source plugin id (the host forces this to the guest's install id). */
  source: string;
  /** Storefront marketplace / region code (for example `us`, `uk`). */
  marketplace: string;
  /**
   * Operator-facing label.
   * Omitted when absent (wire zero value).
   */
  label?: string;
  /**
   * When true, bare / scheduled scans include this account. Explicit CLI
   * `--account` bypasses this flag.
   */
  scanEnabled: boolean;
}

/**
 * Params of `ContentSource.login` and `ContentSource.loginStart`. Password
 * sources fill email/password; OAuth sources use callback / external fields.
 * There is no files-dir root or library DB path -- only `pluginDataDir`.
 */
export interface LoginParams {
  /** Scoped writable directory for this plugin only (`.../plugins/<id>/data`). */
  pluginDataDir: string;
  /** Marketplace / locale for the storefront; empty means the guest default. */
  marketplace: string;
  /**
   * Operator label stored on the account row.
   * Omitted when absent (wire zero value).
   */
  label?: string;
  /**
   * Account email / username for password logins; empty for pure OAuth.
   * Omitted when absent (wire zero value).
   */
  email?: string;
  /**
   * Account password for password logins; never logged; empty for OAuth.
   * Omitted when absent (wire zero value).
   */
  password?: string;
  /** When true, overwrite an existing sealed credential for this account. */
  force: boolean;
  /**
   * Unused: hosts leave it empty since browser sign-in moved to `signIn`,
   * and guests ignore it. Kept so the ordinals stay append-only.
   * Omitted when absent (wire zero value).
   */
  callbackBind?: string;
  /**
   * Unused: hosts leave it empty since browser sign-in moved to `signIn`,
   * and guests ignore it. Kept so the ordinals stay append-only.
   * Omitted when absent (wire zero value).
   */
  callbackIpc?: string;
  /**
   * Unused: hosts leave it empty since browser sign-in moved to `signIn`,
   * and guests ignore it. Kept so the ordinals stay append-only.
   * Omitted when absent (wire zero value).
   */
  callbackPublicBase?: string;
  /**
   * When true, the operator pastes the store's redirect URL back instead of
   * the host serving the sign-in.
   */
  external: boolean;
  /**
   * Pre-supplied OAuth redirect URL (paste flow).
   * Omitted when absent (wire zero value).
   */
  responseUrl?: string;
  /** Prefer QR output when the guest supports it. */
  showQr: boolean;
  /**
   * Seconds a browser sign-in may take to complete; guest default when 0.
   * Omitted when absent (wire zero value).
   */
  timeoutSecs?: number;
  /** Store-specific knobs as `application/json`; guests may ignore unknowns. */
  extra: ExtensibleConfig;
  /**
   * Where the host serves this browser sign-in, on `loginStart` only. Its
   * `path` is empty on `login`, and on a `loginStart` from a host that
   * cannot serve one: the guest then fails with `unsupported` or falls back
   * to `external`.
   */
  signIn: SignInOffer;
}

/**
 * The host's offer for one browser sign-in (`LoginParams.signIn`).
 *
 * The host serves `path` on the library's own origin, the one the person's
 * browser already reaches it at (a domain name, a local address, a branch,
 * the hosted demo), and forwards every request under it to the guest's
 * `ContentSource.loginRequest`. The guest needs no listener of its own. It
 * answers `loginStart` with a URL under `path` to serve its own pages (a
 * sign-in proxy), or with the provider's page when the provider redirects
 * back to `origin` + `path`.
 */
export interface SignInOffer {
  /**
   * Path prefix on the library's origin, such as
   * `/api/portal/sign-in/3f9c...`: starts with `/`, no trailing slash, at
   * most `maxSignInPathBytes`. Its last segment is a host-chosen token of
   * 128 random bits, the only thing that admits a request, so the guest
   * must not show it to anyone but the person signing in.
   */
  path: string;
  /**
   * The library's public origin (`https://books.example.com`), no path or
   * trailing slash, when the operator pinned one; empty otherwise. A guest
   * whose provider needs an absolute redirect URL refuses with
   * `unsupported` when it is empty.
   * Omitted when absent (wire zero value).
   */
  origin?: string;
}

/**
 * One browser request under `SignInOffer.path`, for
 * `ContentSource.loginRequest`.
 */
export interface SignInRequest {
  /** Session id `loginStart` returned. */
  sessionId: string;
  /** Request method, an HTTP token (`GET`, `POST`, ...). */
  method: string;
  /**
   * Path and query in origin form, starting with `SignInOffer.path`, at
   * most `maxSignInTargetBytes`.
   */
  target: string;
  /**
   * Request header fields in order, at most `maxSignInHeaders` and
   * `maxSignInHeaderBytes`. The host removes `cookie`, `authorization`,
   * `host`, hop-by-hop and forwarding fields: the library's own sign-in
   * never reaches the guest.
   */
  headers: OriginHeader[];
  /** Request body, at most `maxSignInRequestBodyBytes`; empty when none. */
  body: Uint8Array;
}

/** The guest's answer to one `SignInRequest`. */
export interface SignInResponse {
  /** HTTP status code, 200 to 599 and never `101`. */
  status: number;
  /**
   * Response header fields, at most `maxSignInHeaders` and
   * `maxSignInHeaderBytes`. The host keeps only `content-type`, `location`
   * (a path under `SignInOffer.path`, or an absolute `https://` URL) and
   * `cache-control`, and sets its own security headers: the page runs in a
   * sandbox with no access to the library's origin, and sets no cookies.
   */
  headers: OriginHeader[];
  /** Response body, at most `maxSignInResponseBodyBytes`. */
  body: Uint8Array;
  /**
   * True when this answer ends the browser's part: the guest holds what
   * `loginComplete` needs. The host then serves its own finish page in place
   * of `headers` and `body`, so a person who came from a Bookclerk app finds
   * the way back to it. A guest still sends its "you can close this tab"
   * page, for hosts that do not know this field.
   */
  finished: boolean;
  /**
   * A form for the host to show in place of `headers` and `body`: empty, or
   * one entry. Password managers refuse to fill a sandboxed page,
   * so a guest that asks for a store's user name and password itself
   * describes the form here and the library writes the page, outside the
   * sandbox. A guest still sends the form as a page in `body`, for hosts
   * that do not know this field. An answer whose form breaks a rule below is
   * refused with `502`.
   */
  form: SignInForm[];
}

/**
 * A sign-in form the host writes for the guest (`SignInResponse.form`).
 * Every text is plain text of at most `maxSignInFormTextBytes`, never HTML.
 */
export interface SignInForm {
  /**
   * Where the form posts, as `application/x-www-form-urlencoded`: a path
   * under `SignInOffer.path`.
   */
  action: string;
  /**
   * What the form asks for, shown above the fields.
   * Omitted when absent (wire zero value).
   */
  note?: string;
  /**
   * What went wrong, shown first and announced to screen readers: the
   * store's own error, for example.
   * Omitted when absent (wire zero value).
   */
  error?: string;
  /** The fields in order, 1 to `maxSignInFormFields`, each with its own name. */
  fields: SignInField[];
  /** Label of the button that sends the form. */
  submitLabel: string;
  /**
   * Label of a second button that sends the form without checking that its
   * fields are filled in, to sign in another way. It adds `other=1`.
   * Omitted when absent (wire zero value).
   */
  otherLabel?: string;
}

/** One field of a `SignInForm`. */
export interface SignInField {
  /** Form field name: ASCII letters, digits and `_`, and not `other`. */
  name: string;
  /** Visible label. */
  label: string;
  /** What the field holds. */
  kind: SignInFieldKind;
  /**
   * What the field starts with, or the chosen option's `value`. Must be
   * empty for `password`.
   * Omitted when absent (wire zero value).
   */
  value?: string;
  /**
   * The choices of a `choice` field, 1 to `maxSignInFieldOptions`; empty for
   * every other kind.
   */
  options: SignInFieldOption[];
}

/** One choice of a `SignInField`. */
export interface SignInFieldOption {
  /** The value the form sends. */
  value: string;
  /** What the person reads. */
  label: string;
}

/** Result union of `ContentSource.loginRequest`. */
export type SignInResponseReply =
  | { kind: "ok"; value: SignInResponse } // Success: the answer to serve (any HTTP status).
  | { kind: "err"; value: PluginError }; // Typed failure; the host answers `502`. `code` is a `PluginErrorCode` wire string.

/**
 * Result of `ContentSource.login` / `loginComplete`: account metadata plus
 * opaque credentials for the host to seal into `encrypted_secrets`
 * (`provider = plugin id`). Guests never write secrets into the library DB.
 */
export interface LoginResult {
  /** Account row fields for the host to upsert. */
  account: SourceAccount;
  /**
   * Opaque credential blob the host seals; empty when login only refreshed
   * metadata. Guests choose the encoding (typically JSON bytes).
   * Omitted when absent (wire zero value).
   */
  credentials?: Uint8Array;
}

/**
 * Result of `ContentSource.loginStart` (interactive OAuth). The person
 * opens `url`; the host forwards each request under `LoginParams.signIn.path`
 * to `loginRequest` with `sessionId`, and `loginComplete` later uses it too.
 */
export interface LoginStartResult {
  /** Opaque session id for `loginRequest` and `loginComplete`. */
  sessionId: string;
  /**
   * Browser URL the person should open: a path under
   * `LoginParams.signIn.path` (the host serves it on the library's origin),
   * or an absolute `https://` URL of the provider's own page.
   */
  url: string;
}

/** Params of `ContentSource.loginComplete`. */
export interface LoginCompleteParams {
  /** Session id previously returned by `loginStart`. */
  sessionId: string;
}

/** Result union of `ContentSource.login` / `loginComplete`. */
export type LoginReply =
  | { kind: "ok"; value: LoginResult } // Success: account plus credentials to seal.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `ContentSource.loginStart`. */
export type LoginStartReply =
  | { kind: "ok"; value: LoginStartResult } // Success: session id and browser URL.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Host-sealed credentials for one account, delivered on `scan`. */
export interface AccountCredential {
  /** Account id the blob belongs to. */
  accountId: string;
  /** Opaque credential bytes exactly as the guest returned them at login. */
  credentials: Uint8Array;
  /**
   * True when another install keeps this account's sign-in (a branch keeps a
   * `credentials = "single_keeper"` account for this library): use the
   * access token as it is and never refresh it at the store. When it has
   * expired, fail with `unauthorized` and `details.reason =
   * "refresh_kept_elsewhere"`; the host then asks the keeper to refresh.
   */
  refreshKeptElsewhere: boolean;
}

/**
 * Params of `ContentSource.scan`: one page of one account's scan pass. The
 * host injects that account's sealed credentials so the plugin does not need a
 * private credential store under `pluginDataDir`, and drives the pass page by
 * page: the first call of a pass sends an empty `cursor`, every later call
 * echoes the previous page's `nextCursor`.
 */
export interface ScanParams {
  /** Scoped plugin data directory. */
  pluginDataDir: string;
  /** Account this pass scans; always one of the plugin's connected accounts. */
  accountId: string;
  /** Storefront page size; the host always sends an explicit value. */
  pageSize: number;
  /** When true, import podcast/episode-style rows. */
  importEpisodes: boolean;
  /** When true, import Plus/catalog entitlement titles. */
  importPlusTitles: boolean;
  /** Host-loaded credential blob for `accountId`. */
  credential: AccountCredential;
  /**
   * Opaque position the guest returned as `ScanPage.nextCursor`; empty on the
   * first page of a pass. At most `maxScanCursorBytes`.
   */
  cursor: string;
  /**
   * Opaque token the guest returned as `ScanPage.syncToken` at the end of the
   * account's last pass; empty asks for a full pass. At most
   * `maxScanCursorBytes`.
   */
  syncToken: string;
}

/**
 * Media a plugin works with, declared in `describe()` and in the manifest's
 * `[media]` table. Required for plugins that export the storefront or
 * metadata entrypoint: the host refuses to spawn one whose `workKinds` or
 * `lists` is empty, holds `unspecified`, or is wider than its manifest, and
 * refuses any record whose kinds fall outside the declaration.
 */
export interface MediaSupport {
  /** Work kinds the plugin reports. */
  workKinds: WorkKind[];
  /**
   * Edition carriers the plugin reports in scans, catalog search and
   * metadata records.
   */
  lists: MediaKind[];
  /**
   * Edition carriers `ContentSource.fetchTitle` can deliver; a subset of
   * `lists`. Empty for metadata providers and for stores that only list.
   */
  fetches: MediaKind[];
}

/** One external identifier a storefront or metadata provider reports. */
export interface Identifier {
  /** Scheme the value belongs to; it decides the identifier's level. */
  scheme: IdentifierScheme;
  /** The identifier as the source printed it; the host trims and normalises. */
  value: string;
  /**
   * Marketplace the id is scoped to (ASIN); absent for global schemes.
   * Omitted when absent (wire zero value).
   */
  marketplace?: string;
}

/** One credited contributor. Credits are listed in billing order. */
export interface Credit {
  /** Contributor display name as the source prints it, one person or body. */
  name: string;
  /** What the contributor did. */
  role: CreditRole;
  /** Level the credit attaches to. */
  level: CreditLevel;
  /**
   * The store's own id for this contributor (an Audible author ASIN) when
   * it has one. Two credits with one store id are one person to the host;
   * a name alone never joins two people (docs/adr/entity-identity.md).
   * Omitted when absent (wire zero value).
   */
  storeContributorId?: string;
}

/** One piece of a genre label path, as the source names it. */
export interface GenreLabelPiece {
  /**
   * The piece's display text as the source prints it ("Epic", "Fantasy",
   * "FIC009000"). Never translated or mapped by the plugin.
   */
  name: string;
  /**
   * The source's own id for this node when it has one (an Audible category
   * id, a Thema or BISAC code an ONIX feed carried).
   * Omitted when absent (wire zero value).
   */
  sourceId?: string;
}

/**
 * One genre label as the source gives it. A store with a category tree sends
 * the whole ladder, broadest first ("Science Fiction & Fantasy" > "Fantasy" >
 * "Epic"); a flat tag is a one-piece path. Plugins split combined strings
 * into labels but never map them: the host matches every label to the
 * library's genre vocabulary (docs/adr/genre-vocabulary.md).
 */
export interface GenreLabel {
  /** The path's pieces, broadest first; never empty. */
  path: GenreLabelPiece[];
}

/** A work's place in one series. */
export interface SeriesEntry {
  /** Series name as the source prints it. */
  name: string;
  /**
   * Position label as the source prints it (`1`, `2.5`, `1-3`).
   * Omitted when absent (wire zero value).
   */
  position?: string;
  /**
   * The store's own id for the series (an Audible series ASIN) when known.
   * Omitted when absent (wire zero value).
   */
  storeSeriesId?: string;
}

/**
 * One library title returned by `ContentSource.scan`. The host forces `source`
 * to the plugin id and, until the library stores works, expressions and
 * editions, maps the record onto one flat library row.
 */
export interface ScanBook {
  /** Account that owns this library entry. */
  accountId: string;
  /** Storefront product / SKU id. */
  productId: string;
  /** Primary title string. */
  title: string;
  /**
   * Marketplace / region when known.
   * Omitted when absent (wire zero value).
   */
  marketplace?: string;
  /**
   * Publisher name when known.
   * Omitted when absent (wire zero value).
   */
  publisher?: string;
  /**
   * Runtime in whole minutes when known.
   * Omitted when absent (wire zero value).
   */
  lengthMinutes?: bigint;
  /**
   * Subtitle when distinct from `title`.
   * Omitted when absent (wire zero value).
   */
  subtitle?: string;
  /** Kind of work the title is. */
  workKind: WorkKind;
  /** How the work is realised in this edition. */
  expressionKind: ExpressionKind;
  /** Carrier of this edition. */
  mediaKind: MediaKind;
  /** External identifiers (ISBN, ASIN, OpenLibrary ids). */
  identifiers: Identifier[];
  /** Credited contributors in billing order. */
  credits: Credit[];
  /** Series the work belongs to. */
  seriesEntries: SeriesEntry[];
  /**
   * Product id of the parent podcast show, for a podcast episode.
   * Omitted when absent (wire zero value).
   */
  parentProductId?: string;
  /**
   * Content language code when known.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /** Whether the edition is abridged when the storefront says so. */
  abridgement: Abridgement;
  /**
   * Publication date as RFC 3339 when known.
   * Omitted when absent (wire zero value).
   */
  publishedAt?: string;
  /**
   * When the account bought or added the title, as RFC 3339, when known.
   * Omitted when absent (wire zero value).
   */
  purchasedAt?: string;
  /** Genre labels as the source gives them, ladders whole. */
  genres: GenreLabel[];
  /** Whether the storefront marks the edition explicit (adult) content. */
  explicitness: Explicitness;
  /**
   * The store's synopsis of the title (its publisher summary), as the store
   * gives it (it may hold simple HTML), when known. The host keeps it on the
   * listing and fills the work's description with it when the work has none.
   * Omitted when absent (wire zero value).
   */
  description?: string;
  /** On what terms the account holds the title. */
  entitlement: ScanEntitlement;
  /**
   * Whether the account can download or play the title now. A store that
   * keeps a title listed after its terms end (a membership title that left
   * the catalog) reports `ended`: the host keeps the title in the library
   * and acquires it only while access is `available` or unspecified.
   */
  access: HoldingAccess;
  /**
   * The store's cover image of the title, an absolute `https` URL, when
   * known. The host keeps it on the listing and downloads it through a media
   * downloader only when a page shows it; a client never sees the URL. Send
   * an address that stays the same between scans: one that changes every
   * time makes the title read as changed on every delta scan.
   * Omitted when absent (wire zero value).
   */
  coverUrl?: string;
}

/**
 * One page of an account's scan pass, the result of `ContentSource.scan`.
 * A pass is the run of pages from an empty `cursor` to the page whose
 * `nextCursor` is empty; `syncToken` and `complete` are read from that last
 * page only. A guest that does not page answers the first call with every
 * title, an empty `nextCursor` and `complete = true`.
 */
export interface ScanPage {
  /** Titles for the host to upsert; at most `maxScanPageBooks`. */
  books: ScanBook[];
  /**
   * Product ids the storefront reports as gone from the account since the
   * pass's `syncToken` (delta passes only); at most `maxScanPageBooks`.
   */
  removed: string[];
  /**
   * Opaque position of the next page; empty ends the pass. At most
   * `maxScanCursorBytes`; never equal to the cursor this page answered.
   */
  nextCursor: string;
  /**
   * On the last page: the opaque token the host sends as
   * `ScanParams.syncToken` on the account's next pass; empty means the next
   * pass is a full one. At most `maxScanCursorBytes`.
   */
  syncToken: string;
  /**
   * On the last page: true when the pass listed every title the account
   * holds (a full pass), false for a delta pass that listed only changes.
   */
  complete: boolean;
  /** Storefront requests this page took. */
  storePages: number;
  /**
   * The account's credentials as the guest holds them after refreshing them
   * while producing this page (for example a renewed access token): the
   * same encoding login returned, a JSON object of at most
   * `maxRefreshedCredentialBytes`. The host stores them in place of the
   * credentials it sent, unless the account was signed in again meanwhile,
   * and sends them on the pass's later pages. Empty when nothing changed.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
}

/** Result union of `ContentSource.scan`. */
export type ScanReply =
  | { kind: "ok"; value: ScanPage } // Success: one page of the pass.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Fetch-relevant acquire knobs the host forwards so external load matches
 * in-process. Packaging / naming knobs stay host-side.
 */
export interface FetchOptions {
  /** Prefer Widevine/CENC download when the store offers it. */
  widevine: boolean;
  /** Prefer xHE-AAC on the Widevine path when offered. */
  xheAac: boolean;
  /**
   * Retired: hosts never send it and guests ignore it. A guest cannot read a
   * path its jail does not hold; a plugin that takes a device file of the
   * operator's declares a `secret` setting.
   * Omitted when absent (wire zero value).
   */
  widevineCdmPath?: string;
  /**
   * The outside service that may hand out a Widevine device file for this
   * account: `default` for the one the plugin knows, or the service's URL.
   * Sent only once the account's owner allowed that service. Empty means they
   * have not: send nothing to any service, and when the download needs a file
   * fail with `forbidden` and `details.reason = "cdm_service_not_allowed"`;
   * the host then asks the owner. `off` means the operator turned it off.
   * Omitted when absent (wire zero value).
   */
  widevineCdmProvider?: string;
  /** When true, download a cover image alongside audio. */
  downloadCover: boolean;
  /**
   * When true, hand back the title's companion PDF as a `companionPdf` file
   * when the store has one.
   */
  downloadPdf: boolean;
  /** Cover image size request (`500`, `1215`, or `native`). */
  coverSize: string;
  /** Preferred chapter API layout when fetching (`tree` or `flat`). */
  chapterLayout: string;
  /** When true, trim Audible brand intro/outro from the remux window. */
  stripAudibleBrandAudio: boolean;
  /**
   * When true, hand back the account's clips and bookmarks for the title as
   * an `annotations` file when the store keeps them.
   */
  downloadClipsBookmarks: boolean;
  /**
   * Retired: hosts always send false and guests ignore it. A kept encrypted
   * download plays only with its keys, which the host does not store.
   */
  retainAaxFile: boolean;
  /** Fetch speed cap in KB/s (`0` = unlimited). */
  downloadSpeedLimitKbps: number;
  /**
   * When true, hand back the store's catalog record of the title as a
   * `catalogRecord` file.
   */
  saveMetadataJson: boolean;
  /**
   * When true, hand back only the records `saveMetadataJson` and
   * `downloadClipsBookmarks` ask for, and download no audio, cover or PDF:
   * `PlainFetch.files` then holds at most one `catalogRecord` and one
   * `annotations` file, or none when the store has neither, and
   * `mediaKind`, the chapters and the cuts are ignored. A reply with any
   * other file is refused. Answer with an error when the store did not
   * answer, so the host can tell that from a title without records. Sent
   * only to a storefront that declares `CatalogCapabilities.storeRecords`.
   */
  recordsOnly: boolean;
}

/**
 * Params of `ContentSource.fetchTitle`. The plugin answers with plain
 * (DRM-free) streams, which the host drains into its own work folder. The
 * host injects credentials; guests must not open `library.db` or
 * `master.key`.
 */
export interface FetchTitleParams {
  /** Scoped plugin data directory. */
  pluginDataDir: string;
  /** Account whose credentials apply. */
  accountId: string;
  /** Library / storefront title id to download. */
  titleId: string;
  /**
   * Host-loaded credential blob for this account; empty when unavailable.
   * Omitted when absent (wire zero value).
   */
  credentials?: Uint8Array;
  /** Granted `[sources.<id>]` table as `application/json`. */
  sourceConfig: ExtensibleConfig;
  /** Fetch-relevant acquire options. */
  fetch: FetchOptions;
  /** As `AccountCredential.refreshKeptElsewhere`, for `credentials`. */
  refreshKeptElsewhere: boolean;
  /**
   * Bytes the host already holds from an earlier attempt at this title, per
   * file key. Empty on a fresh start. The guest may begin those files'
   * bodies at the given offsets (`FetchedStream.startOffset`).
   */
  resume: FetchResume[];
  /**
   * For an episode of a show the host follows by its address
   * (`CatalogCapabilities.showAddresses`): that address, kept like a
   * password, since a member's feed carries its key in it. Empty otherwise.
   * Omitted when absent (wire zero value).
   */
  showAddress?: string;
  /**
   * For an episode of a show the host follows: the show's product id. Empty
   * otherwise.
   * Omitted when absent (wire zero value).
   */
  showId?: string;
}

/** How far an earlier attempt got with one file (`FetchTitleParams.resume`). */
export interface FetchResume {
  /** The file's `FetchedStream.key` from the earlier attempt. */
  key: string;
  /** Bytes of the file the host holds, from the start of the file. */
  offset: number;
  /**
   * The earlier attempt's `FetchedStream.validator`, echoed; empty when it
   * had none. A guest whose current validator differs restarts the file.
   * Omitted when absent (wire zero value).
   */
  validator?: string;
}

/** One chapter marker of a fetched title. */
export interface ChapterMarker {
  /** Chapter title. */
  title: string;
  /** Chapter start offset in milliseconds from the beginning of the title. */
  startMs: number;
}

/** Success payload of `ContentSource.listAccounts`. */
export interface SourceAccounts {
  /** Accounts the guest knows about. */
  accounts: SourceAccount[];
}

/** Result union of `ContentSource.listAccounts`. */
export type SourceAccountsReply =
  | { kind: "ok"; value: SourceAccounts } // Success: account list.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `ContentSource.searchCatalog`. */
export interface SearchCatalogParams {
  /** Free-text search query. */
  query: string;
  /** Storefront region / marketplace code; empty means the guest default. */
  region: string;
  /** Maximum hits to return; 0 means the storefront default (20 hits). */
  limit: number;
  /** 1-based page for storefronts that page. */
  page: number;
  /** Sort order. */
  sort: CatalogSort;
  /** Facet restriction. */
  field: CatalogField;
  /**
   * Preferred content language (soft-prioritize; e.g. `en`).
   * Omitted when absent (wire zero value).
   */
  language?: string;
}

/**
 * Params of `ContentSource.expandCandidates`. Seed fields identify a known
 * title; the guest returns related catalog hits.
 */
export interface ExpandCandidatesParams {
  /** Source plugin id hint when expanding across storefronts. */
  source: string;
  /** Seed storefront product id. */
  productId: string;
  /** Seed title text. */
  title: string;
  /**
   * Seed authors string.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
  /**
   * Seed narrators string.
   * Omitted when absent (wire zero value).
   */
  narrators?: string;
  /**
   * Seed series name.
   * Omitted when absent (wire zero value).
   */
  series?: string;
  /**
   * Seed series ASIN when known.
   * Omitted when absent (wire zero value).
   */
  seriesAsin?: string;
  /**
   * Seed Amazon ASIN.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * Seed ISBN.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /** Storefront region / marketplace code. */
  region: string;
  /** Maximum candidates to return; the host always sends an explicit value. */
  limit: number;
}

/**
 * Params of `ContentSource.purchaseHint`. At least one identity field
 * (`productId` / `asin` / `isbn` / title+authors) should be set; guests may
 * return `invalid_params` when none are usable.
 */
export interface PurchaseHintParams {
  /**
   * Storefront product id when known.
   * Omitted when absent (wire zero value).
   */
  productId?: string;
  /**
   * Title text for fuzzy lookup.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /**
   * Authors string for fuzzy lookup.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
  /**
   * Amazon ASIN when known.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * ISBN when known.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /** Storefront region / marketplace code. */
  region: string;
  /** When true, guests should include live price fields when available. */
  withPrice: boolean;
  /**
   * How the host asks the store to find the title. `unspecified` (an older
   * host) leaves the guest free to use any field, as before.
   */
  lookup: PriceLookup;
}

/** Params of `ContentSource.listDeals`. */
export interface ListDealsParams {
  /**
   * Maximum number of deals to return; guest default when 0.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** Params of `ContentSource.catalogDetail`. */
export interface CatalogDetailParams {
  /** Store product id (Libro ISBN or ISBN-slug). */
  productId: string;
  /**
   * ISBN when it differs from `productId`.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
}

/**
 * Params of `ContentSource.revokeAccount`. The host sends the credentials it
 * is about to delete so the guest can sign the device out at the store.
 */
export interface RevokeAccountParams {
  /** Account being revoked. */
  accountId: string;
  /**
   * Decrypted credential blob for this account, exactly as login returned
   * it; never log it. Empty when none is stored.
   * Omitted when absent (wire zero value).
   */
  credentials?: Uint8Array;
}

/**
 * One catalog / candidate hit returned by `searchCatalog`,
 * `expandCandidates`, `listDeals`, and `catalogDetail`.
 */
export interface CatalogHit {
  /** Storefront product / SKU id. */
  productId: string;
  /** Primary title. */
  title: string;
  /**
   * Storefront product page URL.
   * Omitted when absent (wire zero value).
   */
  url?: string;
  /**
   * Cover image URL.
   * Omitted when absent (wire zero value).
   */
  coverUrl?: string;
  /** Hit origin label (plugin id or storefront name). */
  origin: string;
  /**
   * Subtitle when distinct from `title`.
   * Omitted when absent (wire zero value).
   */
  subtitle?: string;
  /**
   * Long description / blurb when fetched.
   * Omitted when absent (wire zero value).
   */
  description?: string;
  /**
   * Publisher name when known.
   * Omitted when absent (wire zero value).
   */
  publisher?: string;
  /**
   * Runtime in whole minutes.
   * Omitted when absent (wire zero value).
   */
  lengthMinutes?: bigint;
  /**
   * Publication date string as provided by the storefront.
   * Omitted when absent (wire zero value).
   */
  publishedAt?: string;
  /** Genre labels as the source gives them, ladders whole. */
  genres: GenreLabel[];
  /**
   * Content language code when known.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /**
   * What someone without an account at the store pays now, in minor units of
   * `currency`: cents for most, whole yen for `JPY`, which has none.
   * Omitted when absent (wire zero value).
   */
  priceCents?: bigint;
  /**
   * ISO currency code for `priceCents`.
   * Omitted when absent (wire zero value).
   */
  currency?: string;
  /**
   * Pre-formatted price for display.
   * Omitted when absent (wire zero value).
   */
  priceLabel?: string;
  /**
   * Aggregate rating when known.
   * Omitted when absent (wire zero value).
   */
  ratingOverall?: number;
  /**
   * Number of ratings when known.
   * Omitted when absent (wire zero value).
   */
  ratingCount?: bigint;
  /** Whether the edition is abridged when the storefront says so. */
  abridgement: Abridgement;
  /** Kind of work the hit is. */
  workKind: WorkKind;
  /** How the work is realised in this edition. */
  expressionKind: ExpressionKind;
  /** Carrier of this edition. */
  mediaKind: MediaKind;
  /** External identifiers (ISBN, ASIN, OpenLibrary ids). */
  identifiers: Identifier[];
  /** Credited contributors in billing order. */
  credits: Credit[];
  /** Series the work belongs to. */
  seriesEntries: SeriesEntry[];
  /**
   * Product id of the parent podcast show, for a podcast episode.
   * Omitted when absent (wire zero value).
   */
  parentProductId?: string;
  /**
   * The storefront's own rank for this hit in `searchCatalog` results:
   * 1-based position in the store's ordering for the requested sort across
   * all pages (page 2 of 20-hit pages starts at 21), or a store-wide
   * popularity rank when the store has one. 0 means unranked. Catalog search
   * merges stores by it for relevance and popularity sorts and puts unranked
   * hits after ranked ones. Other catalog methods leave it 0.
   * Omitted when absent (wire zero value).
   */
  rankHint?: number;
  /** Whether the storefront marks the edition explicit (adult) content. */
  explicitness: Explicitness;
  /**
   * Absolute `https://` URL of a short audio sample of this edition that
   * the storefront offers publicly (a few minutes, in any format the media
   * worker decodes). The host never hands it to a client: a book's details
   * play it through a same-origin path, fetched by a `mediaDownload` plugin with
   * `media = audio` and re-encoded in the media worker. Empty when the store
   * has none.
   * Omitted when absent (wire zero value).
   */
  sampleUrl?: string;
  /**
   * What `priceCents` is reduced from while a sale open to everyone runs, in
   * minor units. Absent when the price is the store's usual one. A member
   * price is not a sale.
   * Omitted when absent (wire zero value).
   */
  regularPriceCents?: bigint;
  /**
   * Pre-formatted regular price.
   * Omitted when absent (wire zero value).
   */
  regularPriceLabel?: string;
  /**
   * When the sale ends, as an RFC 3339 time, when the store says.
   * Omitted when absent (wire zero value).
   */
  saleEndsAt?: string;
  /**
   * Whole credits the store takes for the edition. Set it only from what
   * the store reports, never as an assumed 1.
   * Omitted when absent (wire zero value).
   */
  creditPrice?: bigint;
  /**
   * Whether the store sells the edition for credits. A `creditPrice` counts
   * as `accepted`.
   * Omitted when absent (wire zero value).
   */
  creditSale?: CreditSale;
  /**
   * Member or cart price in minor units, when the store tells it apart from
   * `priceCents`.
   * Omitted when absent (wire zero value).
   */
  memberPriceCents?: bigint;
  /**
   * Pre-formatted member price.
   * Omitted when absent (wire zero value).
   */
  memberPriceLabel?: string;
}

/** Success payload of the catalog list methods. */
export interface CatalogHits {
  /** Hits in storefront order. */
  hits: CatalogHit[];
}

/** Result union of `searchCatalog` / `expandCandidates` / `listDeals`. */
export type CatalogHitsReply =
  | { kind: "ok"; value: CatalogHits } // Success: catalog hits.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `ContentSource.catalogDetail`. */
export interface CatalogDetail {
  /** False when the product is unknown to the storefront (`hit` is empty). */
  found: boolean;
  /** Full catalog record when `found`. */
  hit: CatalogHit;
}

/** Result union of `ContentSource.catalogDetail`. */
export type CatalogDetailReply =
  | { kind: "ok"; value: CatalogDetail } // Success: detail record or not-found marker.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `ContentSource.listSeries`. */
export interface ListSeriesParams {
  /**
   * The store's own id for the series, as its `SeriesEntry.storeSeriesId`
   * gave it; never empty.
   */
  storeSeriesId: string;
  /**
   * The series name the host knows it by; a hint only.
   * Omitted when absent (wire zero value).
   */
  name?: string;
  /** Storefront region / marketplace code. */
  region: string;
  /** 1-based page; 0 means the first. */
  page: number;
  /** Maximum books per page; 0 means the storefront default. */
  limit: number;
}

/** Params of `ContentSource.listContributor`. */
export interface ListContributorParams {
  /**
   * The store's own id for the contributor, as its
   * `Credit.storeContributorId` gave it; never empty.
   */
  storeContributorId: string;
  /**
   * The name the host knows the contributor by; a hint only.
   * Omitted when absent (wire zero value).
   */
  name?: string;
  /**
   * The role the host is filling (an author's or a narrator's books); a hint
   * for stores that list them apart.
   */
  role: CreditRole;
  /** Storefront region / marketplace code. */
  region: string;
  /** 1-based page; 0 means the first. */
  page: number;
  /** Maximum books per page; 0 means the storefront default. */
  limit: number;
}

/** What a store says about a series or contributor itself. */
export interface EntityProfile {
  /**
   * The name as the store prints it.
   * Omitted when absent (wire zero value).
   */
  name?: string;
  /**
   * The store's description of a series, or biography of a person.
   * Omitted when absent (wire zero value).
   */
  description?: string;
  /**
   * Absolute `https://` URL of the series' artwork or the person's photo.
   * Omitted when absent (wire zero value).
   */
  imageUrl?: string;
  /**
   * The store's page for the series or person.
   * Omitted when absent (wire zero value).
   */
  url?: string;
}

/** Success payload of `listSeries` and `listContributor`. */
export interface EntityListing {
  /** False when the store does not know the id (`hits` is empty). */
  found: boolean;
  /** The store's text for the series or person. */
  profile: EntityProfile;
  /**
   * One page of the entity's books, in the store's order (series order for a
   * series). Each hit carries its credits and series entries, so the host
   * places it in the series or under the person.
   */
  hits: CatalogHit[];
  /**
   * The next page to ask for; 0 when this is the last.
   * Omitted when absent (wire zero value).
   */
  nextPage?: number;
  /**
   * How many books the store lists for the entity, when it says.
   * Omitted when absent (wire zero value).
   */
  total?: number;
}

/** Result union of `listSeries` / `listContributor`. */
export type EntityListingReply =
  | { kind: "ok"; value: EntityListing } // Success: one page of the entity's books.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Who publishes a feed's list, as its shelf credits it. */
export interface FeedAttribution {
  /**
   * The credit line shown under the shelf heading ("Data from ...") as its
   * subtitle.
   */
  label: string;
  /**
   * Absolute `https://` URL of the list's own page: a host name (no IP
   * address, so the last label is not a number), an optional port up to
   * 65535, no user info. The host stores it with the feed; Discover does
   * not link it yet.
   * Omitted when absent (wire zero value).
   */
  url?: string;
}

/** One feed a storefront offers. */
export interface FeedDescriptor {
  /**
   * The store's stable id for the feed, unique within the plugin (for
   * example `hardcover-fiction`); the host keys the shelf by it. Never empty.
   */
  feedId: string;
  /** Shelf heading, as readers know the list. */
  title: string;
  /**
   * One-line description of the list. The host stores it; a feed shelf's
   * subtitle is the attribution label for now.
   * Omitted when absent (wire zero value).
   */
  subtitle?: string;
  /** What kind of list it is. */
  kind: FeedKind;
  /**
   * Region / marketplace codes the feed is published for (`us`, `de`, ...);
   * empty when it is not regional.
   */
  regions: string[];
  /**
   * Content language codes the list's books are mostly in; empty when mixed
   * or unknown.
   */
  languages: string[];
  /**
   * How often the list changes, in hours: the host reuses its last answer
   * for this long before reading the list again. The host honours 24 to
   * 720 hours: shorter is read as 24 (never more often than daily), longer
   * as 720 (30 days). Absent or 0 means 24.
   * Omitted when absent (wire zero value).
   */
  refreshEveryHours?: number;
  /** The credit the shelf shows. */
  attribution: FeedAttribution;
  /**
   * Carriers the list's entries are (print, ebook, audio). The host places
   * print and ebook entries, and every entry of a catalog-only storefront,
   * under their works by ISBN and shows the audio editions found there.
   */
  mediaKinds: MediaKind[];
}

/** Success payload of `listFeeds`. */
export interface FeedList {
  /** Feeds in the order the store suggests showing them. */
  feeds: FeedDescriptor[];
}

/** Result union of `listFeeds`. */
export type FeedListReply =
  | { kind: "ok"; value: FeedList } // Success: the feeds this install offers.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `ContentSource.readFeed`. */
export interface ReadFeedParams {
  /** A `FeedDescriptor.feedId` from `listFeeds`; never empty. */
  feedId: string;
  /** Region / marketplace code to answer for; empty for the feed's default. */
  region: string;
  /** Opaque cursor from the previous page's `nextCursor`; empty for the first. */
  cursor: string;
  /** Maximum entries per page; 0 means the store default. */
  limit: number;
}

/** One book on a feed. */
export interface FeedEntry {
  /**
   * 1-based position on the list as published. Entries with the same rank
   * are tied.
   */
  rank: number;
  /**
   * The book's rank on the previous edition of the list; 0 when it is new
   * or the list does not say.
   * Omitted when absent (wire zero value).
   */
  previousRank?: number;
  /**
   * Weeks (or editions) the book has been on the list; 0 when unknown.
   * Omitted when absent (wire zero value).
   */
  weeksOnList?: number;
  /**
   * The book as the list describes it. The shelf places it by its store
   * edition (this storefront and `productId`). An audio entry is recorded
   * as a catalog listing like any search hit, so the catalog resolver
   * joins it to a work by its identifiers (ISBN, ASIN, Open Library ids)
   * or, with none that match, by a unique title and author match. Matching
   * print or ebook entries to audio editions goes by identifiers only and
   * is not done yet.
   */
  hit: CatalogHit;
}

/** Success payload of `readFeed`. */
export interface FeedPage {
  /**
   * Publication date of this edition of the list (`YYYY-MM-DD`); empty when
   * the list is not dated.
   * Omitted when absent (wire zero value).
   */
  listDate?: string;
  /** Entries in list order. */
  entries: FeedEntry[];
  /**
   * Cursor for the next page; empty when this is the last.
   * Omitted when absent (wire zero value).
   */
  nextCursor?: string;
}

/** Result union of `readFeed`. */
export type FeedPageReply =
  | { kind: "ok"; value: FeedPage } // Success: one page of the feed.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Purchase hint for SPA / CLI purchase deep-links. */
export interface PurchaseHint {
  /** Storefront product id. */
  productId: string;
  /**
   * Title when resolved.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /**
   * Purchase or product-page URL.
   * Omitted when absent (wire zero value).
   */
  url?: string;
  /**
   * Current price in minor units of `currency`: cents for most, whole yen
   * for `JPY`, which has none.
   * Omitted when absent (wire zero value).
   */
  priceCents?: bigint;
  /**
   * ISO currency code for price fields.
   * Omitted when absent (wire zero value).
   */
  currency?: string;
  /**
   * Pre-formatted current price.
   * Omitted when absent (wire zero value).
   */
  priceLabel?: string;
  /**
   * What someone without an account at the store pays, in minor units: the
   * sale price while a sale open to everyone runs.
   * Omitted when absent (wire zero value).
   */
  listPriceCents?: bigint;
  /**
   * Pre-formatted list price.
   * Omitted when absent (wire zero value).
   */
  listPriceLabel?: string;
  /**
   * Member / Plus price in minor units.
   * Omitted when absent (wire zero value).
   */
  memberPriceCents?: bigint;
  /**
   * Pre-formatted member price.
   * Omitted when absent (wire zero value).
   */
  memberPriceLabel?: string;
  /**
   * What `listPriceCents` is reduced from while a sale open to everyone runs, in
   * minor units. Absent when the price is the store's usual one. A member
   * price is not a sale.
   * Omitted when absent (wire zero value).
   */
  regularPriceCents?: bigint;
  /**
   * Pre-formatted regular price.
   * Omitted when absent (wire zero value).
   */
  regularPriceLabel?: string;
  /**
   * When the sale ends, as an RFC 3339 time, when the store says.
   * Omitted when absent (wire zero value).
   */
  saleEndsAt?: string;
  /**
   * Whole credits the store takes for the edition. Set it only from what
   * the store reports, never as an assumed 1.
   * Omitted when absent (wire zero value).
   */
  creditPrice?: bigint;
  /**
   * Whether the store sells the edition for credits. A `creditPrice` counts
   * as `accepted`.
   * Omitted when absent (wire zero value).
   */
  creditSale?: CreditSale;
}

/** Success payload of `ContentSource.purchaseHint`. */
export interface PurchaseHintResult {
  /** False when the guest could not resolve the title (`hint` is empty). */
  found: boolean;
  /** Purchase hint when `found`. */
  hint: PurchaseHint;
  /**
   * Every priced listing a title search matched (`lookup = title`), each
   * with its full catalog record, so the host can tell recordings apart by
   * identifiers, credits and kinds rather than by title. Empty for other
   * lookups and for guests that do not return records; `hint` then stays
   * the answer.
   */
  records: PricedRecord[];
  /**
   * True when the guest did not finish looking this title up: it ran out of
   * time before starting, or the store did not answer. Not the same as
   * `found = false`, which says the store does not sell the title. The host
   * shows what is here and asks again later. A batch answers the titles it
   * did not reach with `incomplete` alone set.
   */
  incomplete: boolean;
}

/** One priced listing returned by a title search. */
export interface PricedRecord {
  /** The listing's catalog record: identifiers, credits, kinds, language. */
  record: CatalogHit;
  /** Its purchase link and prices, as `PurchaseHint` carries them. */
  hint: PurchaseHint;
}

/** Result union of `ContentSource.purchaseHint`. */
export type PurchaseHintReply =
  | { kind: "ok"; value: PurchaseHintResult } // Success: hint or not-found marker.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `ContentSource.purchaseHints`: the titles to price together. */
export interface PurchaseHintsParams {
  /** One query per title, each as for `purchaseHint`; at most `maxListPage`. */
  queries: PurchaseHintParams[];
}

/** Success payload of `ContentSource.purchaseHints`. */
export interface PurchaseHintsResult {
  /** One answer per query, in the order the queries were sent. */
  results: PurchaseHintResult[];
}

/**
 * Result union of `ContentSource.purchaseHints`. A whole-batch `err` (for
 * example `rateLimited`) applies to every query in it.
 */
export type PurchaseHintsReply =
  | { kind: "ok"; value: PurchaseHintsResult } // Success: an answer per query.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** The stream one account would download for a title today. */
export interface QualityOffer {
  /** Codec of the offered stream. */
  codec: OfferedCodec;
  /** AAC profile when `codec` is `aac`; `unknown` otherwise. */
  aacProfile: OfferedAacProfile;
  /**
   * Average bitrate in kbit/s; zero when unknown.
   * Omitted when absent (wire zero value).
   */
  bitrateKbps?: number;
  /**
   * Sample rate in Hz; zero when unknown.
   * Omitted when absent (wire zero value).
   */
  sampleRateHz?: number;
  /**
   * Channel count; zero when unknown.
   * Omitted when absent (wire zero value).
   */
  channels?: number;
}

/** Params of `ContentSource.qualityOffers`: the titles one account holds. */
export interface QualityOffersParams {
  /** Account whose download would be made. */
  accountId: string;
  /**
   * Decrypted credential blob for this account; never log it. Empty when
   * none is stored.
   * Omitted when absent (wire zero value).
   */
  credentials?: Uint8Array;
  /**
   * The instance's settings as `application/json` (bitrate tier and the
   * like, which change what a download gets).
   */
  sourceConfig: ExtensibleConfig;
  /**
   * Store product ids, as the account's scan listed them; at most
   * `maxListPage`.
   */
  titleIds: string[];
  /**
   * The fetch options a download would carry (DRM path, xHE-AAC), so the
   * answer names what that download would get.
   */
  fetch: FetchOptions;
  /** As `AccountCredential.refreshKeptElsewhere`, for `credentials`. */
  refreshKeptElsewhere: boolean;
}

/** One title's answer in `QualityOffersResult`. */
export interface TitleQualityOffer {
  /** False when the store could not say for this title (`offer` is empty). */
  found: boolean;
  /** What a download would get, when `found`. */
  offer: QualityOffer;
}

/** Success payload of `ContentSource.qualityOffers`. */
export interface QualityOffersResult {
  /**
   * One answer per title id, in the order they were sent. A short list
   * leaves the rest unanswered.
   */
  offers: TitleQualityOffer[];
  /**
   * The account's credentials as the guest holds them after refreshing them
   * during the call, as in `ScanPage.refreshedCredentials`. Empty when
   * nothing changed.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
}

/**
 * Result union of `ContentSource.qualityOffers`. A whole-batch `err` (for
 * example `rateLimited`) applies to every title in it.
 */
export type QualityOffersReply =
  | { kind: "ok"; value: QualityOffersResult } // Success: an answer per title.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `RemoteLibrary.scanLibrary` (remote library sync). */
export interface ScanLibraryParams {
  /**
   * When true, force a full rescan even if the guest would otherwise
   * incremental-sync.
   */
  force: boolean;
}

/** Params of `Oidc.authenticateUser`. */
export interface AuthenticateUserParams {
  /** Integration username / login id. */
  username: string;
  /** Integration password; never logged by the host. */
  password: string;
}

/**
 * One external user observed by an integration. The host may mint claim
 * tickets without exposing portal details to the guest.
 */
export interface ExternalUser {
  /** Integration provider id (often the plugin id). */
  provider: string;
  /** Provider-scoped user id. */
  externalUserId: string;
  /**
   * Display name for UI.
   * Omitted when absent (wire zero value).
   */
  displayName?: string;
  /**
   * Ephemeral remote token (e.g. ABS JWT). Guest-to-host only; never
   * persisted.
   * Omitted when absent (wire zero value).
   */
  accessToken?: string;
}

/** Result union of `Oidc.authenticateUser`. */
export type ExternalUserReply =
  | { kind: "ok"; value: ExternalUser } // Success: verified external user.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Success payload of `RemoteLibrary.pollEvents`: signals for the host to kick
 * off workflows.
 */
export interface EventPollResult {
  /** Newly observed external users since the last poll. */
  users: ExternalUser[];
}

/** Result union of `RemoteLibrary.pollEvents`. */
export type EventPollReply =
  | { kind: "ok"; value: EventPollResult } // Success: observed users.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * One listening-progress row. The host upserts into `listening_progress`
 * tagged with the plugin id; plugins never open the library DB.
 */
export interface ListeningProgress {
  /** Provider-scoped user id. */
  externalUserId: string;
  /** Provider-scoped item / library id. */
  externalItemId: string;
  /**
   * Bookclerk identity row id when already linked.
   * Omitted when absent (wire zero value).
   */
  identityId?: bigint;
  /**
   * Title text when known.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /**
   * Authors string when known.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
  /**
   * Amazon ASIN when known.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * ISBN when known.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /**
   * Fractional progress in `0.0..=1.0` when the provider reports it.
   * Omitted when absent (wire zero value).
   */
  progress?: number;
  /**
   * Current playback position in seconds.
   * Omitted when absent (wire zero value).
   */
  currentTimeSeconds?: number;
  /**
   * Total duration in seconds when known.
   * Omitted when absent (wire zero value).
   */
  durationSeconds?: number;
  /** When true, the provider marks the item finished. */
  isFinished: boolean;
  /**
   * Last listen timestamp as unix milliseconds (UTC).
   * Omitted when absent (wire zero value).
   */
  lastListenedAtUnixMs?: number;
}

/** Success payload of `RemoteLibrary.syncListening`. */
export interface SyncListeningResult {
  /** Progress snapshots to upsert. */
  items: ListeningProgress[];
}

/** Result union of `RemoteLibrary.syncListening`. */
export type SyncListeningReply =
  | { kind: "ok"; value: SyncListeningResult } // Success: progress snapshots.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Guest-published domain event (`EventPublisher.publish`). The host stamps
 * `eventId`, `source` (the plugin id), and `accountId` from the invocation;
 * guests cannot forge either.
 */
export interface PluginEvent {
  /** Snake_case event type; must be listed in `[[events.producers]]`. */
  eventType: string;
  /** Schema version of `payload`, owned by the event type. */
  schemaVersion: number;
  /**
   * Producer idempotency key, unique per (account, source, eventType) in the
   * outbox; a repeat returns `PublishOk.duplicate = true` with the earlier id.
   * Empty publishes unconditionally.
   */
  deduplicationKey: string;
  /** Encoded event payload; at most `maxEventPayloadBytes`. */
  payload: Uint8Array;
  /** When the producer observed the fact; zero means "now" on the host clock. */
  occurredAtUnixMs: number;
  /** Trace correlation id; empty inherits `Invocation.correlationId`. */
  correlationId: string;
  /**
   * Id of the event or command that caused this one; empty inherits
   * `Invocation.causationId`.
   */
  causationId: string;
}

/** Success payload of `EventPublisher.publish`. */
export interface PublishOk {
  /** Outbox event id (new or the earlier row when `duplicate`). */
  eventId: string;
  /** True when `deduplicationKey` matched an existing outbox row. */
  duplicate: boolean;
}

/** Result union of `EventPublisher.publish`. */
export type PublishReply =
  | { kind: "ok"; value: PublishOk } // Success: outbox row identity.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Identity of one `PluginWorker.open` invocation. The host issues ids; guests
 * echo `correlationId` / `causationId` onto published events.
 */
export interface Invocation {
  /** Unique host-issued invocation id. */
  id: string;
  /** Account scope; empty for operator / host-wide invocations. */
  accountId: string;
  /**
   * UTC Unix milliseconds; zero when the invocation has no deadline. The host
   * fence is authoritative.
   */
  deadlineUnixMs: number;
  /** Trace correlation id; empty when none. */
  correlationId: string;
  /** Id of the event or command that caused this invocation; empty when none. */
  causationId: string;
  /**
   * What the host opens the entrypoints for. `provision` opens an instance
   * that may not be configured yet: `CONFIG` and `SECRETS` hold what is
   * stored so far, required settings may be missing, and the host calls
   * only `Entrypoints.provisioning`.
   */
  purpose: InvocationPurpose;
}

/** One message on a Workers-style queue, delivered by `QueueConsumer.queue`. */
export interface QueueMessage {
  /** Outbox row id; stable across redeliveries. */
  id: string;
  /** When the producer sent the message (UTC Unix milliseconds). */
  timestampUnixMs: number;
  /** Encoded body; at most `maxEventPayloadBytes`. */
  body: Uint8Array;
  /** Body encoding: `json`, `text`, or `bytes`. */
  contentType: string;
  /** Delivery counter, starting at 1. */
  attempts: number;
  /** Producer plugin id; empty when the host sent it. */
  source: string;
}

/** One `QueueConsumer.queue` delivery: messages from one queue in send order. */
export interface QueueBatch {
  /** Queue the messages were sent to. */
  queue: string;
  /** Messages in delivery order; the reply carries one `QueueResult` per entry. */
  messages: QueueMessage[];
}

/** Redeliver a queue message later. */
export interface QueueRetry {
  /** Seconds before redelivery; zero applies the consumer's `retry_delay`. */
  delaySeconds: number;
  /** Short human reason. */
  reason: string;
}

/** Per-message outcome inside a `QueueConsumer.queue` batch reply. */
export type QueueResult =
  | { kind: "ack" } // Handled; the host marks the message delivered.
  | { kind: "retry"; value: QueueRetry }; // Redeliver later.

/**
 * Success payload of `QueueConsumer.queue`: exactly one entry per
 * `QueueBatch.messages` entry, in order. A short list is a host-side error
 * and the missing tail is retried.
 */
export interface QueueBatchOk {
  /** Per-message outcomes in delivery order. */
  results: QueueResult[];
}

/** Result union of `QueueConsumer.queue`. */
export type QueueBatchReply =
  | { kind: "ok"; value: QueueBatchOk } // Success: per-message outcomes.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One message to send through a `[[queues.producers]]` binding. */
export interface QueueSendMessage {
  /** Encoded body; at most `maxEventPayloadBytes`. */
  body: Uint8Array;
  /** Body encoding: `json` (default when empty), `text`, or `bytes`. */
  contentType: string;
  /** Seconds before the message may be delivered; zero means now. */
  delaySeconds: number;
}

/** Success payload of `QueueProducer.send` / `sendBatch`. */
export interface QueueSendOk {
  /** Outbox row ids in send order. */
  messageIds: string[];
}

/** Result union of `QueueProducer.send` / `sendBatch`. */
export type QueueSendReply =
  | { kind: "ok"; value: QueueSendOk } // Success: the ids the host assigned.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Expiration and metadata for `KvNamespace.put`. */
export interface KvPutOptions {
  /** Absolute expiry (UTC Unix milliseconds); zero means none. */
  expirationUnixMs: number;
  /**
   * Relative expiry in seconds from the write; zero means none. Ignored when
   * `expirationUnixMs` is set.
   */
  expirationTtlSeconds: number;
  /** Opaque JSON metadata text, at most `maxKvMetadataBytes`; empty means none. */
  metadata: string;
}

/** Success payload of `KvNamespace.get`. */
export interface KvGetOk {
  /** True when the key exists and has not expired. */
  found: boolean;
  /** Stored value; empty when not found. */
  value: Uint8Array;
  /** Stored metadata JSON text; empty when none. */
  metadata: string;
  /** Absolute expiry (UTC Unix milliseconds); zero means none. */
  expirationUnixMs: number;
}

/** Result union of `KvNamespace.get`. */
export type KvGetReply =
  | { kind: "ok"; value: KvGetOk } // Success: the value, when found.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `KvNamespace.put`. */
export interface KvPutOk {
  /** Effective absolute expiry (UTC Unix milliseconds); zero means none. */
  expirationUnixMs: number;
}

/** Success payload of `KvNamespace.delete`. */
export interface KvDeleteOk {
  /** True when a live value existed before the delete. */
  existed: boolean;
}

/** Result union of `KvNamespace.put`. */
export type KvPutReply =
  | { kind: "ok"; value: KvPutOk } // Success: the write is durable.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `KvNamespace.delete`. */
export type KvDeleteReply =
  | { kind: "ok"; value: KvDeleteOk } // Success: the key is gone (or never existed).
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Page request for `KvNamespace.list`. */
export interface KvListOptions {
  /** Only keys starting with this prefix; empty means all. */
  prefix: string;
  /** Opaque cursor from a previous page; empty means the first page. */
  cursor: string;
  /** Most keys to return; zero means the host default, at most `maxListPage`. */
  limit: number;
}

/** One key on a `KvNamespace.list` page. */
export interface KvListKey {
  /** Key name. */
  key: string;
  /** Stored metadata JSON text; empty when none. */
  metadata: string;
  /** Absolute expiry (UTC Unix milliseconds); zero means none. */
  expirationUnixMs: number;
}

/** Success payload of `KvNamespace.list`. */
export interface KvListOk {
  /** Keys in lexical order. */
  keys: KvListKey[];
  /** True when no further page exists. */
  listComplete: boolean;
  /** Cursor for the next page; empty when `listComplete`. */
  cursor: string;
}

/** Result union of `KvNamespace.list`. */
export type KvListReply =
  | { kind: "ok"; value: KvListOk } // Success: one page of keys.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One fire of a `[triggers] crons` schedule (`scheduled(controller)`). */
export interface ScheduledController {
  /** The schedule that fired, normalized to single spaces (`0 3 * * MON`). */
  cron: string;
  /**
   * Fire time, UTC unix milliseconds (always a whole minute). Retries of
   * one fire keep it.
   */
  scheduledTime: number;
  /** Durable id of this fire, stable across retries; dedupe on it. */
  fireId: string;
  /** Failure attempt, starting at 1. */
  attempt: number;
  /**
   * UTC unix milliseconds. Host fence/lease is authoritative; this hint must
   * not outlive the fence.
   */
  deadlineUnixMs: number;
}

/** Params of `MetadataProvider.lookup`. */
export interface MetadataLookupParams {
  /**
   * Identifiers naming the wanted edition or work; never empty. A provider
   * ignores schemes it does not serve.
   */
  identifiers: Identifier[];
  /**
   * Marketplace to answer for (`us`, `uk`, ...) when the provider is
   * regional.
   * Omitted when absent (wire zero value).
   */
  marketplace?: string;
  /**
   * Most records to return; the provider picks a small default when absent.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
  /**
   * The account this provider looks up as, for a provider whose manifest
   * declares `[metadata] account = "lookup"`: the sealed credential of the
   * account its `type = "account"` setting names. Empty (`accountId` "")
   * for every other provider and when no account is chosen; never log it.
   */
  credential: AccountCredential;
}

/** Params of `MetadataProvider.search`. */
export interface MetadataSearchParams {
  /** Title to match; never empty. */
  title: string;
  /**
   * Author display name to narrow the match when known.
   * Omitted when absent (wire zero value).
   */
  author?: string;
  /**
   * Preferred content language code when known.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /**
   * Marketplace to answer for when the provider is regional.
   * Omitted when absent (wire zero value).
   */
  marketplace?: string;
  /**
   * Most records to return; the provider picks a small default when absent.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
  /**
   * The account this provider looks up as, for a provider whose manifest
   * declares `[metadata] account = "lookup"`: the sealed credential of the
   * account its `type = "account"` setting names. Empty (`accountId` "")
   * for every other provider and when no account is chosen; never log it.
   */
  credential: AccountCredential;
}

/** Params of `MetadataProvider.chapters`. */
export interface MetadataChaptersParams {
  /** Identifiers of one edition (an ASIN for Audnexus); never empty. */
  identifiers: Identifier[];
  /**
   * Marketplace to answer for when the provider is regional.
   * Omitted when absent (wire zero value).
   */
  marketplace?: string;
  /**
   * The account this provider looks up as, for a provider whose manifest
   * declares `[metadata] account = "lookup"`: the sealed credential of the
   * account its `type = "account"` setting names. Empty (`accountId` "")
   * for every other provider and when no account is chosen; never log it.
   */
  credential: AccountCredential;
}

/**
 * One edition as a metadata provider describes it: the same structured
 * fields as `CatalogHit`, without store pricing.
 */
export interface MetadataRecord {
  /** Primary title. */
  title: string;
  /**
   * Subtitle when distinct from `title`.
   * Omitted when absent (wire zero value).
   */
  subtitle?: string;
  /**
   * Long description / blurb when known.
   * Omitted when absent (wire zero value).
   */
  description?: string;
  /**
   * Cover image URL.
   * Omitted when absent (wire zero value).
   */
  coverUrl?: string;
  /**
   * The provider's page for this record.
   * Omitted when absent (wire zero value).
   */
  url?: string;
  /**
   * Publisher name when known.
   * Omitted when absent (wire zero value).
   */
  publisher?: string;
  /**
   * Runtime in whole minutes when known.
   * Omitted when absent (wire zero value).
   */
  lengthMinutes?: number;
  /**
   * Publication date string as the provider prints it.
   * Omitted when absent (wire zero value).
   */
  publishedAt?: string;
  /** Genre labels as the source gives them, ladders whole. */
  genres: GenreLabel[];
  /**
   * Content language code when known.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /** Whether the edition is abridged when the provider says so. */
  abridgement: Abridgement;
  /** Kind of work the record describes. */
  workKind: WorkKind;
  /** How the work is realised in this edition. */
  expressionKind: ExpressionKind;
  /** Carrier of this edition. */
  mediaKind: MediaKind;
  /** External identifiers (ISBN, ASIN, OpenLibrary ids). */
  identifiers: Identifier[];
  /** Credited contributors in billing order. */
  credits: Credit[];
  /** Series the work belongs to. */
  seriesEntries: SeriesEntry[];
  /**
   * Aggregate rating when the provider publishes one; a finite number
   * (the host refuses an `editions` reply carrying NaN or an infinity).
   * Omitted when absent (wire zero value).
   */
  ratingOverall?: number;
  /**
   * Number of ratings behind `ratingOverall` when known.
   * Omitted when absent (wire zero value).
   */
  ratingCount?: number;
}

/** Success payload of `MetadataProvider.lookup` / `search`. */
export interface MetadataRecords {
  /** Records in the provider's relevance order; empty when nothing matched. */
  records: MetadataRecord[];
}

/** Result union of `MetadataProvider.lookup` / `search`. */
export type MetadataRecordsReply =
  | { kind: "ok"; value: MetadataRecords } // Success: matching records.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * One chapter in a provider's chapter layout. Chapters are listed in
 * pre-order: a chapter with `depth` n + 1 is nested under the nearest
 * earlier chapter with `depth` n.
 */
export interface MetadataChapter {
  /** Chapter title. */
  title: string;
  /** Start offset in milliseconds from the beginning of the title. */
  startMs: number;
  /**
   * Length in milliseconds when known.
   * Omitted when absent (wire zero value).
   */
  lengthMs?: number;
  /** Nesting depth; 0 for a top-level chapter. */
  depth: number;
}

/** Success payload of `MetadataProvider.chapters`. */
export interface MetadataChapters {
  /** False when the provider has no chapter layout for the edition. */
  found: boolean;
  /** Chapters in pre-order; empty when not `found`. */
  chapters: MetadataChapter[];
  /**
   * Length of the store's spoken brand intro in milliseconds when known.
   * Omitted when absent (wire zero value).
   */
  brandIntroMs?: number;
  /**
   * Length of the store's spoken brand outro in milliseconds when known.
   * Omitted when absent (wire zero value).
   */
  brandOutroMs?: number;
  /**
   * Total runtime the layout was measured against, in milliseconds.
   * Omitted when absent (wire zero value).
   */
  runtimeMs?: number;
  /** Whether the provider marks the offsets as exact rather than estimated. */
  accurate: boolean;
}

/** Result union of `MetadataProvider.chapters`. */
export type MetadataChaptersReply =
  | { kind: "ok"; value: MetadataChapters } // Success: chapter layout or not-found marker.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `MetadataProvider.editions`. */
export interface MetadataEditionsParams {
  /**
   * Identifiers to place, at most `maxMetadataEditionIds`; never empty. A
   * provider answers the schemes it serves (ISBN for Open Library) and
   * leaves the rest out of its reply.
   */
  identifiers: Identifier[];
  /**
   * Carriers the host wants listed in `MetadataEditionGroup.editions`; empty
   * means every carrier.
   */
  mediaKinds: MediaKind[];
  /**
   * The account this provider looks up as, for a provider whose manifest
   * declares `[metadata] account = "lookup"`: the sealed credential of the
   * account its `type = "account"` setting names. Empty (`accountId` "")
   * for every other provider and when no account is chosen; never log it.
   */
  credential: AccountCredential;
}

/** What a provider knows about the work one asked identifier belongs to. */
export interface MetadataEditionGroup {
  /** The asked identifier this group answers, as the host sent it. */
  identifier: Identifier;
  /**
   * Identifiers naming the work (an Open Library or catalog work id); empty when the
   * provider knows the identifier but not its work. At most
   * `maxMetadataGroupIdentifiers`.
   */
  workIdentifiers: Identifier[];
  /**
   * Editions of that work in a wanted carrier, each with its `mediaKind`
   * set and its own identifiers; at most `maxMetadataGroupEditions`. The
   * asked edition itself may be among them.
   */
  editions: MetadataRecord[];
  /**
   * Identifiers of the work's other editions whose carrier the provider does
   * not know; the host may ask storefronts about them. At most
   * `maxMetadataGroupIdentifiers`.
   */
  otherIdentifiers: Identifier[];
}

/** Success payload of `MetadataProvider.editions`. */
export interface MetadataEditions {
  /**
   * One group per asked identifier the provider could place, in any order;
   * an identifier it knows nothing about has no group.
   */
  groups: MetadataEditionGroup[];
}

/** Result union of `MetadataProvider.editions`. */
export type MetadataEditionsReply =
  | { kind: "ok"; value: MetadataEditions } // Success: the groups the provider could place.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `MetadataProvider.passages`. */
export interface MetadataPassagesParams {
  /**
   * Identifiers of one work: its editions' ISBNs and store ids and the
   * work's own ids (an Open Library work id); at most `maxPassageIds`, never
   * empty. A provider uses the schemes it can resolve and ignores the rest.
   */
  identifiers: Identifier[];
  /**
   * Language tags the library reads (`en`, `de`), most preferred first; at
   * most `maxPassageLanguages`. Empty means any language.
   */
  languages: string[];
}

/**
 * One passage of free-licensed text about a work, with what its licence
 * needs to credit it.
 */
export interface MetadataPassage {
  /** What the passage tells; `unspecified` is refused. */
  kind: PassageKind;
  /**
   * Language tag of the text; one of the asked languages when any were
   * asked.
   */
  language: string;
  /** Plain text without markup, 1 to `maxPassageBytes` bytes. */
  text: string;
  /**
   * `https://` address of the page the text comes from, at most
   * `maxPassageFieldBytes` bytes.
   */
  sourceUrl: string;
  /**
   * The source's id of the page version the text was read from, 1 to
   * `maxPassageFieldBytes` bytes; another value means the text changed.
   */
  revision: string;
  /** SPDX identifier of the text's licence, such as `CC-BY-SA-4.0`. */
  licence: string;
  /**
   * Title of the source page, for the credit line; at most
   * `maxPassageFieldBytes` bytes.
   */
  title: string;
}

/** Success payload of `MetadataProvider.passages`. */
export interface MetadataPassages {
  /**
   * Passages about the work, at most `maxPassages`, best first; empty when
   * the provider found none.
   */
  passages: MetadataPassage[];
}

/** Result union of `MetadataProvider.passages`. */
export type MetadataPassagesReply =
  | { kind: "ok"; value: MetadataPassages } // Success: the passages found.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One id a store or catalog gives a person. */
export interface PersonId {
  /**
   * Key of the plugin that issued the id (`audible`), as the host records it;
   * a provider uses the issuers it knows and ignores the rest.
   */
  source: string;
  /** The id as the issuer prints it (an Audible author ASIN); never empty. */
  value: string;
  /**
   * Marketplace the id is scoped to; absent for global ids.
   * Omitted when absent (wire zero value).
   */
  marketplace?: string;
}

/** Params of `MetadataProvider.person`. */
export interface MetadataPersonParams {
  /**
   * The person's name as the library shows it, 1 to `maxPersonFieldBytes`
   * bytes.
   */
  name: string;
  /**
   * What the person does in the library (`author`, `narrator`, or both);
   * never empty.
   */
  roles: CreditRole[];
  /**
   * Ids stores and catalogs give the person, at most `maxPersonIds`; empty
   * when none is known.
   */
  ids: PersonId[];
  /**
   * Identifiers of works credited to the person and of their editions, at
   * most `maxPersonWorkIds`. A provider may follow a work to its author or
   * narrator and accept the one whose name this is.
   */
  workIdentifiers: Identifier[];
  /**
   * Language tags the library reads, most preferred first, at most
   * `maxPersonLanguages`. Empty means any language.
   */
  languages: string[];
}

/** One biography of a person, with what its credit line needs. */
export interface PersonBiography {
  /**
   * Language tag of the text; one of the asked languages when any were
   * asked.
   */
  language: string;
  /**
   * Plain text without markup, 1 to `maxBiographyBytes` bytes; a blank line
   * separates paragraphs.
   */
  text: string;
  /**
   * Name of the source, as a reader knows it (`Wikipedia`); 1 to
   * `maxPersonLabelBytes` bytes.
   */
  sourceName: string;
  /**
   * `https://` address of the page the text comes from; absent when the
   * source has no page for the person.
   * Omitted when absent (wire zero value).
   */
  sourceUrl?: string;
  /**
   * The source's id of the page version the text was read from; absent when
   * the source keeps none.
   * Omitted when absent (wire zero value).
   */
  revision?: string;
  /**
   * SPDX identifier of the text's licence, such as `CC-BY-SA-4.0`; absent
   * when the source states none.
   * Omitted when absent (wire zero value).
   */
  licence?: string;
}

/** One picture of a person, with what its credit line needs. */
export interface PersonPicture {
  /** `https://` address of the image; the host downloads and re-encodes it. */
  imageUrl: string;
  /**
   * Name of the source, as a reader knows it (`Wikimedia Commons`); 1 to
   * `maxPersonLabelBytes` bytes.
   */
  sourceName: string;
  /**
   * `https://` address of the page that describes the image; absent when
   * there is none.
   * Omitted when absent (wire zero value).
   */
  sourceUrl?: string;
  /**
   * Who made the image, as plain text; absent when the source does not say.
   * Omitted when absent (wire zero value).
   */
  credit?: string;
  /**
   * The image's licence as a reader knows it (`CC BY-SA 4.0`, `Public
   * domain`), at most `maxPersonLabelBytes` bytes; absent when the source
   * states none.
   * Omitted when absent (wire zero value).
   */
  licence?: string;
}

/** Success payload of `MetadataProvider.person`. */
export interface MetadataPerson {
  /**
   * Biographies, at most `maxPersonEntries`, best first; empty when the
   * provider found none.
   */
  biographies: PersonBiography[];
  /**
   * Pictures, at most `maxPersonEntries`, best first; empty when the
   * provider found none.
   */
  pictures: PersonPicture[];
}

/** Result union of `MetadataProvider.person`. */
export type MetadataPersonReply =
  | { kind: "ok"; value: MetadataPerson } // Success: what the provider found.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `MediaDownloader.downloadMedia`. */
export interface MediaDownloadParams {
  /**
   * Absolute `https://` URLs to fetch, at most `maxDownloadUrls`; never empty.
   * The host has already checked each one against its URL policy.
   */
  urls: string[];
  /**
   * Largest body, in bytes, the host accepts for one URL; at most
   * `maxImageBytes` for images and `maxAudioBytes` for audio. The sink refuses a larger body, which fails that URL
   * only.
   */
  maxBytes: number;
  /**
   * Conditional request headers per URL, in the same order as `urls`, from
   * the host's cached copy. Empty, or shorter than `urls`, means the
   * remaining URLs are fetched unconditionally.
   */
  conditions: DownloadCondition[];
  /**
   * What the URLs name: cover art (the default) or a storefront's audio
   * sample (`CatalogHit.sampleUrl`). A fetcher sends a matching `Accept`
   * header and refuses a body whose `Content-Type` names something else;
   * the host checks and re-encodes either kind regardless.
   */
  media: RemoteMedia;
  /** First byte to fetch of each body, when `rangeLength` is not zero. */
  rangeStart: number;
  /**
   * How many bytes to fetch of each body from `rangeStart` on; `0` (the
   * default) fetches whole bodies. At most `maxBytes`. A fetcher sends a
   * `Range` header and stores only a `206` for exactly these bytes, with
   * `DownloadResult.completeLength`; it stores nothing when the server
   * answers with the whole body. The host then does without the range.
   */
  rangeLength: number;
}

/**
 * Validators the host already holds for one URL, sent as conditional request
 * headers so an unchanged image costs a `304` instead of its body.
 */
export interface DownloadCondition {
  /**
   * `If-None-Match` value: the `ETag` the host stored, verbatim; empty for
   * none.
   * Omitted when absent (wire zero value).
   */
  ifNoneMatch?: string;
  /**
   * `If-Modified-Since` value: the `Last-Modified` the host stored,
   * verbatim; empty for none.
   * Omitted when absent (wire zero value).
   */
  ifModifiedSince?: string;
}

/** What happened to one requested URL. */
export interface DownloadResult {
  /** The requested URL, verbatim. */
  url: string;
  /** Whether the body was put into the sink under this URL's index. */
  stored: boolean;
  /**
   * `Content-Type` the server sent. Advisory: the host sniffs the bytes.
   * Omitted when absent (wire zero value).
   */
  contentType?: string;
  /**
   * Why nothing was stored (HTTP status, size cap, timeout, refused host).
   * Omitted when absent (wire zero value).
   */
  error?: string;
  /**
   * The server answered `304 Not Modified` to the URL's conditions: nothing
   * was put into the sink and the host's copy is still current.
   */
  notModified: boolean;
  /**
   * `ETag` the server sent, verbatim. Advisory: the host parses and caps it.
   * Omitted when absent (wire zero value).
   */
  etag?: string;
  /**
   * `Last-Modified` the server sent, verbatim.
   * Omitted when absent (wire zero value).
   */
  lastModified?: string;
  /**
   * `Cache-Control` the server sent, verbatim (several lines joined with
   * `, `).
   * Omitted when absent (wire zero value).
   */
  cacheControl?: string;
  /**
   * `Expires` the server sent, verbatim.
   * Omitted when absent (wire zero value).
   */
  expires?: string;
  /**
   * `Date` the server sent, verbatim.
   * Omitted when absent (wire zero value).
   */
  date?: string;
  /**
   * `Age` the server (or a cache in front of it) sent, verbatim.
   * Omitted when absent (wire zero value).
   */
  age?: string;
  /**
   * HTTP status of the final response when the server answered but nothing
   * was stored because of that answer (for example `404` for an image that
   * does not exist). Absent when something else stopped the download (a
   * timeout, a refused host, the size cap) or a body was stored. The host
   * answers its own clients `404` for a `404` or `410` here instead of a
   * gateway failure.
   * Omitted when absent (wire zero value).
   */
  status?: number;
  /**
   * Length of the complete body in bytes, from the `Content-Range` of a
   * stored range (`MediaDownloadParams.rangeLength`); absent for a whole
   * body. The host refuses a range of a body of another length than the one
   * it is reading.
   * Omitted when absent (wire zero value).
   */
  completeLength?: number;
}

/** Success payload of `MediaDownloader.downloadMedia`. */
export interface DownloadResults {
  /** One entry per requested URL, in request order. */
  downloads: DownloadResult[];
}

/** Result union of `MediaDownloader.downloadMedia`. */
export type DownloadResultsReply =
  | { kind: "ok"; value: DownloadResults } // Success: one entry per requested URL.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * What one metadata file says about the edition it sits beside. A field the
 * file does not state is left out of `present` and means "unknown", never
 * "cleared"; a field in `present` with an empty value means the file states
 * that it is empty. The host checks every value against the `maxMetadataFile*`
 * caps and refuses a record that states a field its dialect does not carry.
 */
export interface MetadataFileRecord {
  /**
   * Fields the file states, each at most once; at most the fields the
   * dialect declares.
   */
  present: MetadataField[];
  /**
   * Primary title.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /**
   * Subtitle when distinct from `title`.
   * Omitted when absent (wire zero value).
   */
  subtitle?: string;
  /**
   * Long description / blurb; at most `maxMetadataFileDescriptionBytes`.
   * Omitted when absent (wire zero value).
   */
  description?: string;
  /**
   * Publisher name.
   * Omitted when absent (wire zero value).
   */
  publisher?: string;
  /**
   * Publication date as `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
   * Omitted when absent (wire zero value).
   */
  publishedAt?: string;
  /**
   * Content language as the file prints it (a code or a name).
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /** Genre labels in file order. */
  genres: string[];
  /** Free tags in file order. */
  tags: string[];
  /** Whether the edition is abridged; `unknown` when the file does not say. */
  abridgement: Abridgement;
  /** How the work is realised; `unspecified` when the file does not say. */
  expressionKind: ExpressionKind;
  /** External identifiers the file carries. */
  identifiers: Identifier[];
  /**
   * Credited contributors in billing order, only in the roles `creditRoles`
   * names.
   */
  credits: Credit[];
  /**
   * Credit roles the file states, each at most once. A role listed here
   * with no credit means the file states nobody in that role; a role left
   * out is unknown. Empty unless `present` holds `credits`.
   */
  creditRoles: CreditRole[];
  /** Series the work belongs to. */
  seriesEntries: SeriesEntry[];
  /**
   * Chapter layout in pre-order (see `MetadataChapter`); at most
   * `maxMetadataFileChapters`, starts never decreasing.
   */
  chapters: MetadataChapter[];
  /**
   * Running time in milliseconds.
   * Omitted when absent (wire zero value).
   */
  durationMs?: number;
  /**
   * Whether the edition is explicit (adult) content; `unknown` when the
   * file does not say.
   */
  explicitness: Explicitness;
}

/** Params of `MetadataFiles.parse`. */
export interface MetadataFileParseParams {
  /**
   * Dialect id from the manifest's `[[metadata_files.dialects]]` that the
   * host routed the file to.
   */
  dialect: string;
  /** The file's name without any folder (`metadata.json`, `Book.opf`). */
  fileName: string;
  /** The whole file; at most `maxMetadataFileBytes`. */
  bytes: Uint8Array;
}

/** Success payload of `MetadataFiles.parse`. */
export interface MetadataFileParsed {
  /** What the file says. */
  record: MetadataFileRecord;
}

/**
 * Result union of `MetadataFiles.parse`. A file the dialect cannot read is
 * `invalid_params`, so the host records it as unreadable and moves on.
 */
export type MetadataFileParseReply =
  | { kind: "ok"; value: MetadataFileParsed } // Success: the parsed record.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * One audio file of the edition a sidecar describes, for formats that name
 * their audio (a CUE sheet's `FILE` lines).
 */
export interface MetadataAudioFile {
  /** The file's name without any folder, as it sits next to the sidecar. */
  name: string;
  /** Running time in milliseconds; 0 when the host does not know it. */
  durationMs: number;
}

/** Params of `MetadataFiles.render`. */
export interface MetadataFileRenderParams {
  /** Dialect id from the manifest; one that declares `writes = true`. */
  dialect: string;
  /** Values to write. Only the fields in `fields` are read from it. */
  record: MetadataFileRecord;
  /**
   * Fields to set, each at most once and all declared by the dialect. A
   * listed field with an empty value removes it from the file.
   */
  fields: MetadataField[];
  /**
   * The file as it is now; empty when the host is creating it. Everything
   * the dialect does not change (unknown keys, comments, other fields) is
   * kept. At most `maxMetadataFileBytes`.
   */
  existing: Uint8Array;
  /**
   * The edition's audio files in playback order, at most
   * `maxMetadataAudioFiles`; empty when the host has none or does not know
   * them. Chapter starts in `record` count from the start of the first file.
   */
  audioFiles: MetadataAudioFile[];
}

/** Success payload of `MetadataFiles.render`. */
export interface MetadataFileRendered {
  /**
   * The new file; at most `maxMetadataFileBytes`. Empty when the dialect has
   * nothing left to write; the host decides whether to remove the file.
   */
  bytes: Uint8Array;
}

/** Result union of `MetadataFiles.render`. */
export type MetadataFileRenderReply =
  | { kind: "ok"; value: MetadataFileRendered } // Success: the new file.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One labelled value shown with a notification. */
export interface NotificationField {
  /** Label; at most `maxNotificationTitleBytes`. */
  name: string;
  /** Value; at most `maxNotificationFieldBytes`. */
  value: string;
}

/**
 * A message the host rendered for one notification. Every link is built
 * from the library's public origin, never from a request.
 */
export interface NotificationMessage {
  /**
   * Host-assigned id, the same on every destination's copy; plugins use it
   * as an idempotency key where the service takes one.
   */
  notificationId: string;
  /** Notification type id (`job_failed`, `<plugin>:sync_failed`). */
  notificationType: string;
  /** How urgent it is. */
  severity: NotificationSeverity;
  /** Short title; at most `maxNotificationTitleBytes`. */
  title: string;
  /** Plain-text body; at most `maxNotificationTextBytes`. */
  text: string;
  /**
   * Markdown body for chat services; at most `maxNotificationTextBytes`.
   * Omitted when absent (wire zero value).
   */
  markdown?: string;
  /**
   * Minimal HTML body for email; at most `maxNotificationHtmlBytes`.
   * Omitted when absent (wire zero value).
   */
  html?: string;
  /**
   * Absolute `https` (or loopback `http`) link into the library.
   * Omitted when absent (wire zero value).
   */
  link?: string;
  /** Labelled values, at most `maxNotificationFields`. */
  fields: NotificationField[];
  /**
   * Messages with one group key may be threaded or collapsed together.
   * Omitted when absent (wire zero value).
   */
  groupKey?: string;
  /** Alert lifecycle step; `none` for a one-off message. */
  alertAction: NotificationAlertAction;
  /**
   * Alert this message opens or closes; required unless `alertAction` is
   * `none`.
   * Omitted when absent (wire zero value).
   */
  alertKey?: string;
  /**
   * True when the body carries a secret (an account-mail link): the plugin
   * and SDKs must never log it.
   */
  sensitive: boolean;
  /**
   * The library's home page (`https://library.example.com/`), built from its
   * public origin like `link`; absent when no public origin is set. Email
   * footers link to it.
   * Omitted when absent (wire zero value).
   */
  libraryOrigin?: string;
  /**
   * One-click unsubscribe link (RFC 8058) for a patron notification sent to
   * one patron's personal address, built from the public origin like `link`:
   * a POST of `List-Unsubscribe=One-Click` to it turns this notification
   * type off at this address, and a GET shows a confirmation page. Absent
   * for channel destinations, account mail and when the public origin is
   * not set or not `https`. Email notifiers put it in `List-Unsubscribe`
   * with `List-Unsubscribe-Post` and link it from the footer. The URL is a
   * credential (its token turns the type off without signing in): the
   * plugin and SDKs must never log it, even when `sensitive` is false.
   * Omitted when absent (wire zero value).
   */
  unsubscribeUrl?: string;
}

/** Where a `Notifier.send` goes. */
export interface NotifyDestination {
  /** Channel or personal destination. */
  kind: NotifyDestinationKind;
  /** Host id of the destination, stable across sends. */
  destinationId: string;
  /**
   * Personal address as a JSON object of the fields the manifest's
   * `[[notifier.address_fields]]` declare; empty for a channel. At most
   * `maxNotifierAddressBytes`. May hold secrets; never logged.
   */
  addressJson: string;
}

/**
 * Logo of a `MessageTheme`: a lockup drawn in place of the Bookclerk mark and
 * name at the top of a message.
 */
export interface MessageThemeLogo {
  /**
   * The PNG, at most `maxMessageThemeLogoBytes`; empty when the theme has no
   * logo. The host checked that it is one still image of `width` by `height`
   * pixels. Send it inside the message; there is no URL to link to.
   */
  png: Uint8Array;
  /** Width in pixels, at most 1024. */
  width: number;
  /** Height in pixels, 30 to 1024. */
  height: number;
  /** What the logo says, for readers that do not show it. */
  alt: string;
}

/**
 * How the library's administrator wants messages to look: values the host
 * read from the library's theme and checked, for a notifier that lays its
 * messages out. It is the same for every recipient and says nothing about
 * them.
 *
 * Colours are `#rrggbb` in lower case. Font stacks are CSS `font-family`
 * lists that end in a generic family; no font is fetched for them.
 */
export interface MessageTheme {
  /**
   * SHA-256 of the frozen theme, in lower-case hex. Empty when the host gives
   * no theme: every other value is then unset, and the notifier uses its own
   * look.
   */
  revision: string;
  /** The theme's name. */
  name: string;
  /** Behind everything. */
  page: string;
  /** Behind the message. */
  card: string;
  /** Behind an introduction or aside. */
  panel: string;
  /** Body text and headings. */
  text: string;
  /** Secondary text and the footer. */
  mutedText: string;
  /** The rule across the card's top. */
  accent: string;
  /** Hairlines between fields. */
  line: string;
  /** The button's fill. */
  buttonBackground: string;
  /** The button's label. */
  buttonText: string;
  /** Font stack of headings. */
  headingFont: string;
  /** Font stack of everything else. */
  bodyFont: string;
  /** Corner radius of cards and buttons, in pixels. */
  cornerRadiusPx: number;
  /** Logo, when the theme has one. */
  logo: MessageThemeLogo;
}

/** Params of `Notifier.send`. */
export interface NotifySendParams {
  /** What to send. */
  message: NotificationMessage;
  /** Where to send it. */
  destination: NotifyDestination;
  /**
   * Recipient keys this attempt is for: the ones an earlier `NotifySent`
   * said were deferred or left unanswered. Empty sends to every recipient.
   * A plugin that never answers recipients never gets any.
   */
  recipients: string[];
  /** How the library's messages look. */
  theme: MessageTheme;
}

/** What happened to one recipient of a message with several. */
export interface NotifyRecipientResult {
  /**
   * The plugin's own stable key for the recipient, at most
   * `maxNotifyRecipientKeyBytes` of printable ASCII without spaces. Never the
   * address itself: it is stored in the delivery log.
   */
  recipient: string;
  /**
   * Masked name for administrators (`a***@example.com`); at most
   * `maxNotificationTitleBytes`.
   */
  label: string;
  /** How far this recipient's copy got. */
  state: NotifySendState;
  /**
   * Short machine code of the answer (`550 5.1.1`), at most
   * `maxNotifyCodeBytes` of letters, digits, spaces, `.`, `_` and `-`; never
   * the service's own text.
   * Omitted when absent (wire zero value).
   */
  code?: string;
}

/** Success payload of `Notifier.send`. */
export interface NotifySent {
  /**
   * The service's id for the message, when it gives one. Delivery reports
   * name the message by it or by `messageId`.
   * Omitted when absent (wire zero value).
   */
  providerId?: string;
  /**
   * Where the message landed, as `service:kind:id`
   * (`discord:channel:1234`), when the service says. The library keeps it so
   * another plugin that posts there can tell what is already there. Never a
   * secret, and never the address the message was sent through.
   * Omitted when absent (wire zero value).
   */
  place?: string;
  /**
   * How far the message got. Ignored when `recipients` is not empty.
   * `deferred` and `rejected` are not valid here.
   */
  state: NotifySendState;
  /**
   * The id the plugin itself gave the message (an email's `Message-ID`), the
   * same on every attempt with one `notificationId`. It correlates copies and
   * reports; it does not stop a service from delivering twice.
   * Omitted when absent (wire zero value).
   */
  messageId?: string;
  /**
   * One entry per recipient tried, at most `maxNotifyRecipients`; empty when
   * the destination is a single recipient the plugin does not name.
   */
  recipients: NotifyRecipientResult[];
}

/** One report about one message. */
export interface NotifyDeliveryReport {
  /**
   * The service's id for this report, at most `maxNotificationFieldBytes`;
   * the host applies each id once per instance.
   */
  eventId: string;
  /** What happened. */
  kind: NotifyReportKind;
  /** The `providerId` or `messageId` the send answered. */
  message: string;
  /**
   * The recipient key it is about; absent for the whole message.
   * Omitted when absent (wire zero value).
   */
  recipient?: string;
  /**
   * Short machine code, as `NotifyRecipientResult.code`.
   * Omitted when absent (wire zero value).
   */
  code?: string;
  /**
   * When the service says it happened, in Unix milliseconds; zero when it
   * does not say. The host never stores a time in the future.
   */
  occurredAtMs: number;
}

/** Params of `NotificationRaiser.report`. */
export interface NotifyReportParams {
  /** 1 to `maxNotifyReports` reports. */
  reports: NotifyDeliveryReport[];
}

/** Success payload of `NotificationRaiser.report`. */
export interface NotifyReported {
  /** Reports that changed the delivery log. */
  recorded: number;
  /** Reports that changed nothing: repeats, or older news than the log has. */
  ignored: number;
  /**
   * `eventId`s that name no message this instance sent. A report can outrun
   * the `send` it is about, so offer these again later (leave the webhook
   * delivery unacknowledged) before giving up.
   */
  unmatched: string[];
}

/** Result union of `NotificationRaiser.report`. */
export type NotifyReportReply =
  | { kind: "ok"; value: NotifyReported } // The reports were read.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `Notifier.send`. */
export type NotifySendReply =
  | { kind: "ok"; value: NotifySent } // Delivered.
  | { kind: "err"; value: PluginError }; // Typed failure; `rate_limited`, `unavailable`, `deadline_exceeded` and `cancelled` are retried.

/** Params of `Notifier.validateDestination`. */
export interface NotifyValidateParams {
  /**
   * Address document as the patron entered it; at most
   * `maxNotifierAddressBytes`.
   */
  addressJson: string;
}

/** Success payload of `Notifier.validateDestination`. */
export interface NotifyValidated {
  /**
   * Normalised address document the host saves; at most
   * `maxNotifierAddressBytes`.
   */
  addressJson: string;
  /**
   * Short label shown to the patron (`a***@example.com`); never a secret.
   * Omitted when absent (wire zero value).
   */
  label?: string;
}

/**
 * Result union of `Notifier.validateDestination`. An address the plugin
 * refuses is `invalid_params`.
 */
export type NotifyValidateReply =
  | { kind: "ok"; value: NotifyValidated } // Accepted, normalised address.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Notifier.checkDeliverability`. */
export interface NotifyDeliverabilityParams {
  /**
   * The host's `test` notification, rendered as a real one is, so the
   * checkers score the plugin's real output.
   */
  message: NotificationMessage;
  /** How the library's messages look, as `Notifier.send` gets it. */
  theme: MessageTheme;
}

/** One checker's result. */
export interface NotifyDeliverabilityCheck {
  /** Service name (`Postmark spam check`); at most `maxNotificationTitleBytes`. */
  service: string;
  /** How it came out. */
  outcome: NotifyCheckOutcome;
  /**
   * One-line result (`SpamAssassin score 0.8; under 5 passes`); at most
   * `maxNotificationFieldBytes`.
   */
  summary: string;
  /**
   * Absolute `https` link to the service's full report, when it has one.
   * Omitted when absent (wire zero value).
   */
  reportUrl?: string;
}

/** One thing the operator can do, merged from every check. */
export interface NotifyDeliverabilityAdvice {
  /**
   * `failed` is a fix, `warning` an improvement, `passed` what is already
   * right; never `skipped`.
   */
  outcome: NotifyCheckOutcome;
  /** Short heading; at most `maxNotificationTitleBytes`. */
  title: string;
  /** What to change and where; at most `maxNotificationFieldBytes`. */
  detail: string;
  /** The `service` names of the checks that raised it. */
  sources: string[];
}

/** Success payload of `Notifier.checkDeliverability`. */
export interface NotifyDeliverabilityReport {
  /** One entry per checker, at most `maxDeliverabilityChecks`. */
  checks: NotifyDeliverabilityCheck[];
  /** Merged advice, most urgent first; at most `maxDeliverabilityAdvice`. */
  advice: NotifyDeliverabilityAdvice[];
}

/** Result union of `Notifier.checkDeliverability`. */
export type NotifyDeliverabilityReply =
  | { kind: "ok"; value: NotifyDeliverabilityReport } // The report.
  | { kind: "err"; value: PluginError }; // Typed failure; `unsupported` when the plugin has no check.

/** Params of `NotificationRaiser.raise`. */
export interface NotifyRaiseParams {
  /**
   * Type id from the plugin's `[[notifications.types]]` (without the plugin
   * prefix the host adds).
   */
  notificationType: string;
  /** Labelled values, at most `maxNotificationFields`. */
  fields: NotificationField[];
  /**
   * Patron the notification is for; required for a patron-audience type
   * and must be inside the invocation's account scope; empty otherwise.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /**
   * Path inside the library the notification links to (starts with `/`);
   * the host prefixes the public origin.
   * Omitted when absent (wire zero value).
   */
  linkPath?: string;
  /**
   * Messages with one group key may be threaded or collapsed together.
   * Omitted when absent (wire zero value).
   */
  groupKey?: string;
  /** Alert lifecycle step; `none` for a one-off notification. */
  alertAction: NotificationAlertAction;
  /**
   * Alert this raise opens or closes; required unless `alertAction` is
   * `none`.
   * Omitted when absent (wire zero value).
   */
  alertKey?: string;
}

/** Success payload of `NotificationRaiser.raise`. */
export interface NotifyRaised {
  /** Host-assigned notification id. */
  notificationId: string;
}

/** Result union of `NotificationRaiser.raise`. */
export type NotifyRaiseReply =
  | { kind: "ok"; value: NotifyRaised } // Accepted by the router.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * One data point, shaped like Workers Analytics Engine's
 * `writeDataPoint({ blobs, doubles, indexes })`.
 */
export interface DataPoint {
  /**
   * Dimensions, `blob1` onwards; at most `maxDataPointBlobs`, together at
   * most `maxDataPointBlobBytes`.
   */
  blobs: DataPointValue[];
  /**
   * Numeric values, `double1` onwards; at most `maxDataPointDoubles`, each
   * finite.
   */
  doubles: number[];
  /**
   * The sampling key; at most `maxDataPointIndexes`, at most
   * `maxDataPointIndexBytes`.
   */
  indexes: DataPointValue[];
}

/** One blob or index of a `DataPoint`. */
export type DataPointValue =
  | { kind: "null" } // No value (JavaScript `null`).
  | { kind: "text"; value: string } // A UTF-8 string.
  | { kind: "bytes"; value: Uint8Array }; // Bytes (JavaScript `ArrayBuffer`).

/** Success payload of `MetricsDataset.writeDataPoints`. */
export interface DataPointsWritten {
  /** Points accepted: kept, sampled out, or dropped because metrics are off. */
  accepted: number;
}

/** Result union of `MetricsDataset.writeDataPoints`. */
export type WriteDataPointsReply =
  | { kind: "ok"; value: DataPointsWritten } // The points were accepted.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One model an `ai` plugin serves. */
export interface AiModel {
  /**
   * Model id within the plugin (`bekko-a8m`): lowercase letters, digits,
   * `.`, `_` and `-`. Callers name it `@<plugin id>/<model id>`; the whole
   * name is at most `maxAiModelNameBytes`.
   */
  modelId: string;
  /** The model's one task. */
  task: AiTask;
  /**
   * Digest of everything that decides the output: weights, tokenizer and
   * the language packs loaded. Outputs are comparable only when it matches.
   */
  revision: string;
  /**
   * Text embeddings: numbers per vector, at most `maxAiEmbedDimensions`.
   * Omitted when absent (wire zero value).
   */
  dimensions?: number;
  /**
   * Text embeddings: tokens read from one text; the rest is cut off.
   * Omitted when absent (wire zero value).
   */
  maxTokens?: number;
  /**
   * BCP 47 tags of the languages the model is loaded for, at most
   * `maxAiLanguages`; empty when it has no language packs. For speech to
   * text, the languages the model transcribes; empty when it does not say.
   */
  languages: string[];
  /**
   * Speech to text: longest audio one run takes, in milliseconds, at most
   * the length `maxAiSpeechAudioBytes` holds. A caller cuts longer audio
   * into pieces.
   * Omitted when absent (wire zero value).
   */
  maxAudioMs?: number;
  /** Speech to text: whether a reply carries `AiSpeechToTextOutput.words`. */
  wordTimes: boolean;
}

/** Success payload of `AiModels.models`. */
export interface AiModelList {
  /** Served models, at most `maxAiModels`, each `modelId` once. */
  models: AiModel[];
}

/** Result union of `AiModels.models`. */
export type AiModelsReply =
  | { kind: "ok"; value: AiModelList } // The served models.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One text to embed. */
export interface AiEmbedText {
  /** The text, at most `maxAiEmbedTextBytes`; never empty. */
  text: string;
  /** Document or query. */
  role: AiTextRole;
}

/** Input of the `textEmbeddings` task. */
export interface AiTextEmbeddingsInput {
  /** Texts to embed, 1 to `maxAiEmbedTexts`. */
  texts: AiEmbedText[];
}

/** Output of the `textEmbeddings` task. */
export interface AiTextEmbeddingsOutput {
  /** Numbers per vector; equals the model's `AiModel.dimensions`. */
  dimensions: number;
  /**
   * One vector per input text, in input order: `dimensions` little-endian
   * IEEE 754 32-bit floats each, concatenated. Every number is finite.
   */
  vectors: Uint8Array;
  /** `AiModel.revision` of the model that made the vectors. */
  revision: string;
  /**
   * Indexes (into the input texts, ascending, each once) of the texts
   * where the tokenizer met text outside the loaded language packs and
   * fell back to smaller pieces; such a vector should be recomputed after
   * the missing pack is added.
   */
  fallbacks: number[];
}

/** Input of the `speechToText` task: one stretch of audio. */
export interface AiSpeechToTextInput {
  /**
   * The audio: one channel of signed 16-bit little-endian samples at
   * `aiSpeechSampleRateHz`. At least one sample, a whole number of
   * samples, at most `maxAiSpeechAudioBytes` and no longer than the
   * model's `AiModel.maxAudioMs`.
   */
  audio: Uint8Array;
  /**
   * BCP 47 tag of the language spoken, when the caller knows it. Empty
   * lets the model decide. A model may ignore it.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /**
   * Names and unusual words likely to be spoken (an author, a character),
   * to help the model spell them. At most `maxAiSpeechHints`, each 1 to
   * `maxAiSpeechHintBytes` bytes with no control character. A model may
   * ignore them.
   */
  hints: string[];
}

/** One word of an `AiSpeechToTextOutput`, with when it was spoken. */
export interface AiSpeechWord {
  /**
   * The word as written, with any punctuation attached to it: 1 to
   * `maxAiSpeechWordBytes` bytes, no control character.
   */
  text: string;
  /** When the word starts, in milliseconds from the start of the audio. */
  startMs: number;
  /**
   * When the word ends, in milliseconds from the start of the audio; not
   * before `startMs` and not after the end of the audio.
   */
  endMs: number;
}

/** Output of the `speechToText` task. */
export interface AiSpeechToTextOutput {
  /**
   * What was said, as one line: at most `maxAiSpeechTextBytes` bytes, no
   * control character. Empty when the audio holds no speech.
   */
  text: string;
  /**
   * The words of `text` in spoken order, at most `maxAiSpeechWords`, with
   * start times that never go back. Empty when the model's
   * `AiModel.wordTimes` is false.
   */
  words: AiSpeechWord[];
  /**
   * BCP 47 tag of the language the model wrote; empty when it does not
   * say.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /** `AiModel.revision` of the model that wrote the text. */
  revision: string;
  /**
   * How sure the model is of the text, 1 (a guess) to 100 (certain); absent
   * when the model gives no figure.
   * Omitted when absent (wire zero value).
   */
  confidence?: number;
}

/**
 * Input to one model run: one field per `AiTask`, and exactly one is set
 * (the others are null). A new task appends a field.
 */
export interface AiInput {
  /** `textEmbeddings` task. */
  textEmbeddings: AiTextEmbeddingsInput;
  /** `speechToText` task. */
  speechToText: AiSpeechToTextInput;
}

/**
 * Output of one model run: one field per `AiTask`, and exactly one is set
 * (the others are null). A new task appends a field.
 */
export interface AiOutput {
  /** `textEmbeddings` task. */
  textEmbeddings: AiTextEmbeddingsOutput;
  /** `speechToText` task. */
  speechToText: AiSpeechToTextOutput;
}

/** Params of `AiModels.run` and `AiRunner.run`. */
export interface AiRunParams {
  /**
   * On `AiModels.run`, the plugin's own `AiModel.modelId`. On
   * `AiRunner.run`, `@<plugin id>/<model id>` or a task alias
   * (`@library/text-embeddings`: the model the library chose for the task).
   */
  model: string;
  /** The input; the field set must match the model's task. */
  input: AiInput;
}

/** Success payload of a model run. */
export interface AiRunOk {
  /** The output; the field set matches the model's task. */
  output: AiOutput;
  /**
   * Full name of the model that ran (`@<plugin id>/<model id>`), so a
   * caller that used a task alias knows what answered. Set by the host on
   * `AiRunner.run`; empty on `AiModels.run`.
   * Omitted when absent (wire zero value).
   */
  model?: string;
}

/**
 * Result union of `AiModels.run` and `AiRunner.run`. A model the plugin
 * does not serve is `not_found`; an input for another task is
 * `invalid_params`; a caller without the grant gets `forbidden`.
 */
export type AiRunReply =
  | { kind: "ok"; value: AiRunOk } // The model ran.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Names one book. Exactly one of `workId`, `editionId`, `productId`, `asin` and
 * `isbn` is set; a title never names a book, as two books can share one.
 */
export interface BookRef {
  /**
   * The library's work id, as events carry it.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /**
   * The library's edition id, as events carry it.
   * Omitted when absent (wire zero value).
   */
  editionId?: string;
  /**
   * A store's product id.
   * Omitted when absent (wire zero value).
   */
  productId?: string;
  /**
   * With `productId`: plugin key of the store it belongs to
   * (`platform:bookclerk/source-chirp`); absent means the calling plugin.
   * Omitted when absent (wire zero value).
   */
  pluginKey?: string;
  /**
   * Audible ASIN of an edition.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * ISBN-10 or ISBN-13 of an edition. One that sits on several works names
   * none of them.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
}

/**
 * Wishes for a book. The one change that may name a book the library does not
 * know: by `asin`, `isbn` or `productId`, which the host then looks up in the
 * stores.
 */
export interface WishAdd {
  /** The book. */
  book: BookRef;
  /**
   * Title to show until the stores answer, at most `maxWishTextBytes`; ignored
   * for a book the library knows. Stores are asked by the book's ids only.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /**
   * Authors to show until the stores answer, at most `maxWishTextBytes`;
   * ignored for a book the library knows.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
}

/** One followed series or person. */
export interface ActivityFollowRef {
  /** Whether it is a series or a person. */
  kind: ActivityFollowKind;
  /** The library's series or person id, as events carry it. */
  id: string;
}

/** Sets how far a patron is in an edition. */
export interface PositionSet {
  /**
   * The book. An edition is the clearest name; for a work, the host takes the
   * edition the patron last played, or else its first.
   */
  book: BookRef;
  /** Milliseconds from the start of the library's copy. */
  positionMs: number;
  /**
   * When the patron got there; 0 or a time in the future means now.
   * Omitted when absent (wire zero value).
   */
  changedAtUnixMs?: number;
}

/** Marks a book finished, or not finished again. */
export interface FinishedSet {
  /** The book. */
  book: BookRef;
  /** Whether the patron finished it. */
  finished: boolean;
  /**
   * When that changed; 0 or a time in the future means now.
   * Omitted when absent (wire zero value).
   */
  changedAtUnixMs?: number;
}

/** Puts a book on a shelf, or takes it off. */
export interface ReadingStatusSet {
  /** The book. */
  book: BookRef;
  /**
   * The shelf; `none` takes the book off every shelf, and `unknown` is
   * refused. `read` also marks the book finished.
   */
  status: ReadingStatus;
  /**
   * The day the patron started, `YYYY-MM-DD`; absent keeps the one stored.
   * Omitted when absent (wire zero value).
   */
  startedOn?: string;
  /**
   * The day the patron finished, `YYYY-MM-DD`; absent keeps the one stored.
   * Omitted when absent (wire zero value).
   */
  finishedOn?: string;
  /**
   * When that changed; 0 or a time in the future means now.
   * Omitted when absent (wire zero value).
   */
  changedAtUnixMs?: number;
}

/**
 * Rates a book in stars: 0.5 to 5 in half steps. A rating left out is kept; at
 * least one is set.
 */
export interface RatingSet {
  /** The book. */
  book: BookRef;
  /**
   * The book overall.
   * Omitted when absent (wire zero value).
   */
  overall?: number;
  /**
   * The narration.
   * Omitted when absent (wire zero value).
   */
  performance?: number;
  /**
   * The story.
   * Omitted when absent (wire zero value).
   */
  story?: number;
  /**
   * When the patron rated it; 0 or a time in the future means now.
   * Omitted when absent (wire zero value).
   */
  changedAtUnixMs?: number;
}

/**
 * Writes a patron's review. It stays in the library: a plugin can never turn
 * on "Also post on" for a store.
 */
export interface ReviewSet {
  /** The book. */
  book: BookRef;
  /**
   * Headline, plain text, at most `maxReviewTitleBytes`.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /** The review, plain text, at most `maxReviewTextBytes`. */
  text: string;
  /**
   * When the patron wrote it; 0 or a time in the future means now.
   * Omitted when absent (wire zero value).
   */
  changedAtUnixMs?: number;
}

/** Removes a patron's ratings or review of a book. */
export interface ActivityRemove {
  /** The book. */
  book: BookRef;
  /**
   * When it was removed; 0 or a time in the future means now.
   * Omitted when absent (wire zero value).
   */
  changedAtUnixMs?: number;
}

/** One change to what a patron does. */
export type ActivityChange =
  | { kind: "addWish"; value: WishAdd } // Wish for a book (`activity.wishlist:write`).
  | { kind: "removeWish"; value: BookRef } // Stop wishing for a book (`activity.wishlist:write`).
  | { kind: "addFollow"; value: ActivityFollowRef } // Follow a series or a person (`activity.follows:write`).
  | { kind: "removeFollow"; value: ActivityFollowRef } // Stop following one (`activity.follows:write`).
  | { kind: "setPosition"; value: PositionSet } // Set how far the patron is (`activity.progress:write`).
  | { kind: "setFinished"; value: FinishedSet } // Mark a book finished or not (`activity.progress:write`).
  | { kind: "setReadingStatus"; value: ReadingStatusSet } // Put a book on a shelf (`activity.progress:write`).
  | { kind: "setRating"; value: RatingSet } // Rate a book (`activity.ratings:write`).
  | { kind: "removeRating"; value: ActivityRemove } // Remove the ratings of a book (`activity.ratings:write`).
  | { kind: "setReview"; value: ReviewSet } // Write a review (`activity.reviews:write`).
  | { kind: "removeReview"; value: ActivityRemove }; // Remove a review (`activity.reviews:write`).

/** Params of `Activity.change`. */
export interface ActivityEdit {
  /**
   * The patron to act for, as events and `Patrons` name them. A patron that is
   * disabled or does not exist is refused.
   */
  patronId: string;
  /** The change. */
  change: ActivityChange;
}

/** Success payload of `Activity.change`. */
export interface ActivityChanged {
  /** What came of it. */
  outcome: ActivityOutcome;
}

/**
 * Result union of `Activity.change`. A book, series or person the library does
 * not know, or the patron may not see, is `not_found`, as is an unknown
 * patron; a disabled patron is `forbidden`.
 */
export type ActivityChangeReply =
  | { kind: "ok"; value: ActivityChanged } // What came of the change.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Activity.list`. */
export interface ActivityQuery {
  /** The kind of entry. */
  kind: ActivityKind;
  /**
   * Only this patron's entries. Needs the kind's `.identity` scope.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /**
   * Only entries about this work (`ActivityPage` entries carry the id); not
   * for follows.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /**
   * `ActivityPage.cursor` of the page before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** An open wish. */
export interface WishEntry {
  /**
   * Who wishes; absent without `activity.wishlist.identity:read`, and for a
   * wish of the library's own.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /** The library's work id. */
  workId: string;
  /**
   * The edition wished for, when the wish names one.
   * Omitted when absent (wire zero value).
   */
  editionId?: string;
  /** The book's title. */
  title: string;
  /**
   * Its authors, comma-separated.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
  /**
   * Its Audible ASIN.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * Its ISBN.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /** When the wish was made. */
  createdAtUnixMs: number;
}

/** A follow. */
export interface FollowEntry {
  /**
   * Who follows; absent without `activity.follows.identity:read`, and for a
   * follow of the library's own.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /** What is followed. */
  follow: ActivityFollowRef;
  /** Its name. */
  name: string;
  /** When the follow was made. */
  createdAtUnixMs: number;
}

/** How far a patron is in one edition. */
export interface ProgressEntry {
  /**
   * Who; absent without `activity.progress.identity:read`.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /**
   * The edition's work; absent only while the edition moves between works.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /** The edition. */
  editionId: string;
  /** Milliseconds from the start of the library's copy. */
  positionMs: number;
  /**
   * The copy's length in milliseconds, when known.
   * Omitted when absent (wire zero value).
   */
  durationMs?: number;
  /** Whether they reached its end. */
  finished: boolean;
  /** When it last changed. */
  changedAtUnixMs: number;
}

/** The shelf a book is on for a patron. */
export interface ReadingStatusEntry {
  /**
   * Who; absent without `activity.progress.identity:read`.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /** The book. */
  workId: string;
  /** The shelf; `none` when it is on none. */
  status: ReadingStatus;
  /** Whether they finished the book. */
  finished: boolean;
  /**
   * The day they started, `YYYY-MM-DD`.
   * Omitted when absent (wire zero value).
   */
  startedOn?: string;
  /**
   * The day they finished, `YYYY-MM-DD`.
   * Omitted when absent (wire zero value).
   */
  finishedOn?: string;
  /** When any of these last changed. */
  changedAtUnixMs: number;
}

/** A patron's ratings of a book, in stars. */
export interface RatingEntry {
  /**
   * Who; absent without `activity.ratings.identity:read`.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /** The book. */
  workId: string;
  /**
   * The book overall.
   * Omitted when absent (wire zero value).
   */
  overall?: number;
  /**
   * The narration.
   * Omitted when absent (wire zero value).
   */
  performance?: number;
  /**
   * The story.
   * Omitted when absent (wire zero value).
   */
  story?: number;
  /** When they last changed. */
  changedAtUnixMs: number;
}

/** That a patron reviewed a book. The words stay in the library. */
export interface ReviewEntry {
  /**
   * Who; absent without `activity.reviews.identity:read`.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /** The book. */
  workId: string;
  /** When the review last changed. */
  changedAtUnixMs: number;
}

/** One entry of an `ActivityPage`; its member matches the kind asked for. */
export type ActivityEntry =
  | { kind: "wish"; value: WishEntry } // `ActivityKind.wish`.
  | { kind: "follow"; value: FollowEntry } // `ActivityKind.follow`.
  | { kind: "progress"; value: ProgressEntry } // `ActivityKind.progress`.
  | { kind: "readingStatus"; value: ReadingStatusEntry } // `ActivityKind.readingStatus`.
  | { kind: "rating"; value: RatingEntry } // `ActivityKind.rating`.
  | { kind: "review"; value: ReviewEntry }; // `ActivityKind.review`.

/** Success payload of `Activity.list`. */
export interface ActivityPage {
  /** The entries, in a stable order that says nothing about who they belong to. */
  entries: ActivityEntry[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Activity.list`. */
export type ActivityListReply =
  | { kind: "ok"; value: ActivityPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Patrons.list`. */
export interface PatronListParams {
  /**
   * `PatronPage.cursor` of the page before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most patrons to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** One patron of the library. */
export interface PatronEntry {
  /** Their id, as events and `Activity` name them. */
  patronId: string;
  /** The name the library shows for them. */
  name: string;
}

/** Success payload of `Patrons.list`. */
export interface PatronPage {
  /** Active patrons, in id order. */
  patrons: PatronEntry[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Patrons.list`. */
export type PatronListReply =
  | { kind: "ok"; value: PatronPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Patrons.linkUrl`. */
export interface PatronLinkParams {
  /**
   * The outside account's own id, such as a Discord user id; at most
   * `maxPatronExternalIdBytes`. The patron never sees it.
   */
  externalId: string;
  /**
   * How the patron knows that account, such as a user name; at most
   * `maxPatronLinkLabelBytes`. Shown where they confirm.
   */
  label: string;
}

/** Success payload of `Patrons.linkUrl`. */
export interface PatronLinkUrl {
  /**
   * The address to hand to the person, privately: whoever opens it first and
   * signs in is linked. It works once.
   */
  url: string;
  /** When it stops working. */
  expiresAtUnixMs: number;
}

/**
 * Result union of `Patrons.linkUrl`; `unavailable` while the library has no
 * address patrons can open.
 */
export type PatronLinkUrlReply =
  | { kind: "ok"; value: PatronLinkUrl } // The address.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `Patrons.linked`. */
export interface PatronLinked {
  /**
   * The linked patron; absent when the account is linked to nobody, or to a
   * patron who is disabled.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
}

/** Result union of `Patrons.linked`. */
export type PatronLinkedReply =
  | { kind: "ok"; value: PatronLinked } // The link, or none.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * JSON body of the message the host puts on the queue `[link_codes]` names
 * when someone makes a code. It never carries the code itself: a plugin whose
 * service must recognize the code compares hashes.
 */
export interface LinkCodeMade {
  /** Whom the code is for. */
  kind: LinkCodeKind;
  /**
   * SHA-256 of the code's `linkCodeChars` capital characters, as unpadded
   * base64url.
   */
  codeHash: string;
  /** When the code stops working. */
  expiresAtUnixMs: number;
}

/** Params of `Patrons.redeemCode`. Exactly one of `code` and `codeHash` is set. */
export interface RedeemCodeParams {
  /** Whom the code must be for; one for the other is `not_found`. */
  kind: LinkCodeKind;
  /**
   * The code as the person typed it: spaces, hyphens and small letters do not
   * matter, and `O`, `I` and `L` read as digits.
   * Omitted when absent (wire zero value).
   */
  code?: string;
  /**
   * The code's hash instead, as `LinkCodeMade.codeHash`.
   * Omitted when absent (wire zero value).
   */
  codeHash?: string;
  /**
   * For a patron's code, the own id of the account it was typed from
   * (`PatronLinkParams.externalId`); absent for a library's.
   * Omitted when absent (wire zero value).
   */
  externalId?: string;
  /**
   * For a patron's code, how the patron knows that account
   * (`PatronLinkParams.label`); absent for a library's.
   * Omitted when absent (wire zero value).
   */
  label?: string;
}

/** Success payload of `Patrons.redeemCode`. */
export interface CodeRedeemed {
  /**
   * The patron the account is now linked to; absent for a library's code.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
}

/** Result union of `Patrons.redeemCode`. */
export type RedeemCodeReply =
  | { kind: "ok"; value: CodeRedeemed } // The code was used up.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * One WebSocket message, or one chunk of a `tls://` stream (always
 * `binary`).
 */
export type SocketFrame =
  | { kind: "text"; value: string } // Text message, UTF-8.
  | { kind: "binary"; value: Uint8Array }; // Binary message.

/** One request header on `Sockets.connect`. */
export interface SocketHeader {
  /** Header name; the broker refuses hop-by-hop and WebSocket handshake names. */
  name: string;
  /** Header value. May carry a credential: the host never logs it. */
  value: string;
}

/**
 * A heartbeat the broker answers itself: when `request` arrives byte for byte,
 * it sends `response` and does not wake the guest.
 */
export interface SocketAutoResponse {
  /** Frame to match, at most `maxSocketAutoResponseBytes`. */
  request: SocketFrame;
  /** Frame to send back, at most `maxSocketAutoResponseBytes`. */
  response: SocketFrame;
}

/**
 * How the broker recognizes one incoming frame of at most
 * `maxSocketAutoResponseBytes`; a longer frame never matches.
 */
export type SocketFrameMatch =
  | { kind: "exact"; value: SocketFrame } // The same frame, byte for byte.
  | { kind: "json"; value: string }; // A JSON object, as text. A text frame matches when it is a JSON object whose top-level members include every member given here with an equal value, whatever else it holds: `{"type":"pong"}` matches `{"type":"pong","at":1700000000}`.

/**
 * A heartbeat the broker sends on a timer (`Sockets.setHeartbeat`).
 *
 * The first beat goes out after a random part of the interval, then one every
 * interval. Setting a heartbeat again with the same interval replaces what is
 * sent and keeps the timer, so a guest may update a sequence number after
 * each message; a different interval starts the timer again.
 */
export interface SocketHeartbeat {
  /**
   * Frame to send, 1 to `maxSocketAutoResponseBytes` bytes. Ignored when
   * `intervalMs` is zero.
   */
  frame: SocketFrame;
  /**
   * Time between beats, `minSocketHeartbeatMs` to `maxSocketHeartbeatMs`;
   * zero stops the heartbeat.
   */
  intervalMs: number;
  /**
   * Frames that acknowledge a beat, at most `maxSocketHeartbeatMatches`. The
   * broker keeps them from the guest. With any here, a beat still
   * unacknowledged when the next one is due ends the socket: the broker drops
   * the connection and `closed` reports 1006. Empty checks nothing.
   */
  acks: SocketFrameMatch[];
  /**
   * Frames by which the server asks for a beat at once, at most
   * `maxSocketHeartbeatMatches`. The broker answers with `frame`, keeps them
   * from the guest and leaves the timer alone.
   */
  requests: SocketFrameMatch[];
}

/** Arguments of `Sockets.connect`. */
export interface SocketConnectRequest {
  /**
   * `wss://` or `ws://` URL, at most `maxSocketUrlBytes`, or
   * `tls://host:port` for a raw TLS byte stream (port required, nothing
   * after it). The host must be on the plugin's network grant; a `tls://`
   * stream needs a `tcp` grant for that host and port.
   */
  url: string;
  /**
   * Requested subprotocols, at most `maxSocketHeaders`; on a `tls://`
   * stream, the ALPN protocol ids to offer (visible ASCII, 1 to 255 bytes).
   */
  protocols: string[];
  /** Extra request headers, at most `maxSocketHeaders`; none on `tls://`. */
  headers: SocketHeader[];
  /**
   * Heartbeats the broker answers, at most `maxSocketAutoResponses`; none on
   * `tls://`.
   */
  autoResponses: SocketAutoResponse[];
  /** Initial attachment, at most `maxSocketAttachmentBytes`. */
  attachment: Uint8Array;
  /**
   * `tls://` only: DER root certificates, at most `maxSocketTrustAnchors` of
   * at most `maxSocketTrustAnchorBytes` each, that the server's chain must
   * end in instead of Mozilla's roots, for a service that signs its own
   * (an ngrok or Cloudflare Tunnel agent endpoint). Empty uses Mozilla's.
   */
  trustAnchors: Uint8Array[];
  /**
   * `tls://` only: the DNS name to send as SNI and to check the server's
   * certificate against, for an endpoint reached at one name that answers
   * for another (a Cloudflare Tunnel edge, dialed at `region1.v2.argotunnel.com`
   * and serving `h2.cftunnel.com`). It must be on a `tcp` grant for the
   * URL's port too, so it can't route past the grant by name. At most
   * `maxSocketServerNameBytes`; empty uses the URL's host.
   */
  serverName: string;
}

/** One open host-brokered socket. */
export interface SocketInfo {
  /** Host-minted socket id, stable for the socket's life. */
  socket: string;
  /** URL the socket was opened to, without credentials. */
  url: string;
  /**
   * Subprotocol the server chose (on `tls://`, the negotiated ALPN id);
   * empty when none.
   * Omitted when absent (wire zero value).
   */
  protocol?: string;
  /** Current attachment. */
  attachment: Uint8Array;
}

/** Result union of `Sockets.connect`. */
export type SocketConnectReply =
  | { kind: "ok"; value: SocketInfo } // Success: the handshake finished and the socket is open.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `Sockets.list`. */
export interface SocketList {
  /** Open sockets, oldest first. */
  sockets: SocketInfo[];
}

/** Result union of `Sockets.list`. */
export type SocketListReply =
  | { kind: "ok"; value: SocketList } // Success: the open sockets.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Reply of `SocketHandler.message`. */
export type SocketMessageReply =
  | { kind: "ok"; value: SocketMessageOk } // Success: what the guest asks of the host after the message.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** What a guest asks of the host after handling one pushed message. */
export interface SocketMessageOk {
  /**
   * True asks the host to call `Integration.pollEvents` now, while the
   * guest is awake, instead of at the next scheduled poll: the message
   * announced something the poll hands over (a new user). The host ignores
   * it for a plugin whose host schedules no poll.
   */
  pollEvents: boolean;
}

/** Argument of `SocketHandler.message`. */
export interface SocketMessage {
  /** Socket the message arrived on. */
  socket: string;
  /** The message. */
  frame: SocketFrame;
  /** The socket's attachment when the message arrived. */
  attachment: Uint8Array;
}

/** Argument of `SocketHandler.closed`. */
export interface SocketClosed {
  /** Socket that closed; its id is not reused. */
  socket: string;
  /** WebSocket close code; 1006 when the connection dropped without one. */
  code: number;
  /**
   * Close reason the peer sent; empty when none.
   * Omitted when absent (wire zero value).
   */
  reason?: string;
  /** True when the close handshake completed. */
  clean: boolean;
  /** The socket's last attachment. */
  attachment: Uint8Array;
}

/** One header field on an `Origin.fetch` request or response. */
export interface OriginHeader {
  /** Field name, an HTTP token; the host refuses hop-by-hop names. */
  name: string;
  /**
   * Field value, visible ASCII, spaces and tabs. May carry a credential (a
   * cookie, an authorization): the host never logs it.
   */
  value: string;
}

/**
 * The head of one public request a relay `ingress` plugin carries
 * (`Origin.fetch`). Its scheme is `https` and its authority is the library's
 * public origin; neither is the plugin's to choose.
 */
export interface OriginRequest {
  /** Request method, an HTTP token (`GET`, `PUT`, ...). */
  method: string;
  /**
   * Path and query in origin form (`/api/status?x=1`), at most
   * `maxOriginTargetBytes`.
   */
  target: string;
  /**
   * Request header fields in order, at most `maxOriginHeaders` and
   * `maxOriginHeaderBytes`. `host` and forwarding headers are ignored.
   */
  headers: OriginHeader[];
  /**
   * IP address of the client, from the provider's own connection metadata;
   * empty when the provider gives none.
   * Omitted when absent (wire zero value).
   */
  clientAddress?: string;
}

/**
 * The library's answer to an `Origin.connect` it did not upgrade: an
 * ordinary response (`401`, `403`, `404`, ...) for the plugin to hand back
 * to the client.
 */
export interface OriginRefusal {
  /** HTTP status code, 200 to 599 and never `101`. */
  status: number;
  /**
   * Response header fields in order, at most `maxOriginHeaders` and
   * `maxOriginHeaderBytes`.
   */
  headers: OriginHeader[];
  /** Response body, at most `maxOriginRefusalBodyBytes`. */
  body: Uint8Array;
}

/** Success payload of `Origin.connect`. */
export type OriginConnected =
  | { kind: "socket"; value: SocketInfo } // The library accepted the upgrade; the socket is open in `Bindings.sockets`. Its `protocol` is the subprotocol the library chose.
  | { kind: "refused"; value: OriginRefusal }; // The library answered without upgrading.

/** Result union of `Origin.connect`. */
export type OriginConnectReply =
  | { kind: "ok"; value: OriginConnected } // Success: an open socket or the library's refusal.
  | { kind: "err"; value: PluginError }; // Typed failure: the request was refused before the library saw it (`invalid_params`, `forbidden` without `[sockets]`, `limit_exceeded` when the instance holds `maxOriginSocketsPerInstance`) or the library is unavailable.

/** Success payload of `Ingress.start`. */
export interface IngressStarted {
  /**
   * The public origin now serving: `https://` and a host name, no port, path
   * or trailing slash, at most `maxIngressOriginBytes` after the scheme.
   */
  origin: string;
}

/** Result union of `Ingress.start`. */
export type IngressStartReply =
  | { kind: "ok"; value: IngressStarted } // Success: the address is up.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `Webhooks.url`. */
export interface WebhookUrl {
  /**
   * Absolute `https://` URL; empty when the library cannot be reached from
   * the Internet or webhooks are turned off, and the plugin should use its
   * fallback.
   * Omitted when absent (wire zero value).
   */
  url?: string;
}

/** Result union of `Webhooks.url`. */
export type WebhookUrlReply =
  | { kind: "ok"; value: WebhookUrl } // Success: the URL, or none.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Arguments of `Webhooks.pull`. */
export interface WebhookPullRequest {
  /** `[[webhooks]]` name. */
  name: string;
  /** Most deliveries to lease, 1 to `maxWebhookPullBatch`. */
  batchSize: number;
  /**
   * How long leased deliveries stay hidden from the next pull, in
   * milliseconds, at most `maxWebhookVisibilityMs`; zero means one minute.
   */
  visibilityTimeoutMs: number;
}

/** One request header kept with a delivery. */
export interface WebhookHeader {
  /** Lowercase header name, one the row's `headers` names or `content-type`. */
  name: string;
  /** Header value as received. */
  value: string;
}

/** One stored request, leased to the guest. */
export interface WebhookDelivery {
  /**
   * Lease id for `ack`, at most `maxWebhookLeaseIdBytes`; a new one each
   * time the delivery is pulled.
   */
  leaseId: string;
  /** When the host stored the request, in Unix milliseconds. */
  receivedAtUnixMs: number;
  /** How many times this delivery has been pulled, counting this one. */
  attempt: number;
  /** Kept request headers, in the order the row names them. */
  headers: WebhookHeader[];
  /** Request body as received, at most the row's `max_body_bytes`. */
  body: Uint8Array;
}

/** Success payload of `Webhooks.pull`. */
export interface WebhookPullPage {
  /** Leased deliveries, oldest first. */
  deliveries: WebhookDelivery[];
  /**
   * True when the host dropped deliveries for this webhook since the last
   * pull (the waiting cap was full or a delivery expired unacknowledged):
   * the guest should treat what it follows as incomplete.
   */
  missed: boolean;
}

/** Result union of `Webhooks.pull`. */
export type WebhookPullReply =
  | { kind: "ok"; value: WebhookPullPage } // Success: the leased deliveries.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `Ingress.health`. */
export interface IngressHealth {
  /** True when the address is serving. */
  serving: boolean;
  /**
   * Why it is not serving, for the operator; empty when serving.
   * Omitted when absent (wire zero value).
   */
  detail?: string;
}

/** Result union of `Ingress.health`. */
export type IngressHealthReply =
  | { kind: "ok"; value: IngressHealth } // Success: the provider's view of the address.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Arguments of `Webhooks.ack`. */
export interface WebhookAckRequest {
  /** `[[webhooks]]` name. */
  name: string;
  /** Leases whose deliveries are done and are deleted. */
  acks: string[];
  /** Leases whose deliveries the next pull offers again. */
  retries: string[];
}

/** Argument of `WebhookHandler.delivered`. */
export interface WebhookDelivered {
  /** `[[webhooks]]` name. */
  name: string;
  /** Deliveries waiting for this webhook when the host called. */
  waiting: number;
}

/** Argument of `WebhookHandler.respond`. */
export interface WebhookRequest {
  /** `[[webhooks]]` name. */
  name: string;
  /** When the host received the request, in Unix milliseconds. */
  receivedAtUnixMs: number;
  /** When the host stops waiting for the answer, in Unix milliseconds. */
  deadlineUnixMs: number;
  /** Kept request headers, in the order the row names them. */
  headers: WebhookHeader[];
  /** Request body as received, at most the row's `max_body_bytes`. */
  body: Uint8Array;
}

/**
 * What the host sends back to a webhook's caller. The host adds headers that
 * keep a browser from running or sniffing it, since the route shares the
 * library's origin.
 */
export interface WebhookResponse {
  /** HTTP status, 200 to 299 or 400 to 599. */
  status: number;
  /**
   * `application/json`, `text/plain`, `application/xml` or `text/xml`, with
   * at most a `charset=utf-8` parameter. Empty only without a body.
   * Omitted when absent (wire zero value).
   */
  contentType?: string;
  /** Response body, at most `maxWebhookResponseBytes`; empty for status 204. */
  body: Uint8Array;
}

/** Result union of `WebhookHandler.respond`. */
export type WebhookRespondReply =
  | { kind: "ok"; value: WebhookResponse } // Success: the response to send.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string. The caller gets status 503 and none of the message.

/**
 * A short-lived credential for one guided setup run. The host never stores
 * or logs it; the plugin uses it only during the call.
 */
export interface ProvisionGrant {
  /** Kind of grant. */
  kind: ProvisionGrantKind;
  /**
   * The token; empty for `none`. At most `maxProvisionTokenBytes`.
   * Omitted when absent (wire zero value).
   */
  token?: string;
  /**
   * When the token expires (UTC Unix milliseconds); zero when unknown or it
   * does not expire.
   * Omitted when absent (wire zero value).
   */
  expiresAtUnixMs?: number;
}

/** Arguments of `Provisioning.provision`. */
export interface ProvisionRequest {
  /** The operator's grant; never `none`. */
  grant: ProvisionGrant;
  /**
   * The operator's choices as a JSON object keyed by `[provisioning] inputs`
   * setting keys (`{"bucket": "books"}`); `{}` when none were asked for.
   */
  inputsJson: string;
}

/** One credential a guided setup returns for the host to seal. */
export interface ProvisionedSecret {
  /** A `secret` setting key listed in `[provisioning] outputs`. */
  key: string;
  /** The credential, at most `maxProvisionSecretBytes`. */
  value: string;
}

/** Success payload of `Provisioning.provision`. */
export interface Provisioned {
  /**
   * Non-secret settings to store, as a JSON object keyed by setting keys
   * listed in `[provisioning] outputs`; at most `maxProvisionSettingsBytes`.
   */
  settingsJson: string;
  /** Credentials to seal; each key at most once. */
  secrets: ProvisionedSecret[];
  /**
   * Short lines for the setup screen ("Created bucket books"), at most
   * `maxProvisionSummaryLines` of `maxProvisionSummaryLineBytes`. Never a
   * credential.
   */
  summary: string[];
}

/** Result union of `Provisioning.provision`. */
export type ProvisionReply =
  | { kind: "ok"; value: Provisioned } // Success: what to store.
  | { kind: "err"; value: PluginError }; // Typed failure: `invalid_params` for a refused choice, `unauthorized` or `forbidden` when the grant cannot do what is needed.

/** Params of `ContentSource.refreshCredentials`. */
export interface RefreshCredentialsParams {
  /** Account whose sign-in to refresh. */
  accountId: string;
  /** Decrypted credential blob for this account; never log it. */
  credentials: Uint8Array;
  /** The instance's settings as `application/json`. */
  sourceConfig: ExtensibleConfig;
  /**
   * Refresh when the access token expires within this many milliseconds
   * (`0` refreshes only an expired token; the largest value always
   * refreshes).
   */
  refreshWithinMs: number;
}

/** Success payload of `ContentSource.refreshCredentials`. */
export interface RefreshCredentialsResult {
  /**
   * The account's credentials after the refresh, as in
   * `ScanPage.refreshedCredentials`; empty when nothing changed. At most
   * `maxRefreshedCredentialBytes`.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
  /**
   * When the access token the guest now holds expires, UTC Unix
   * milliseconds; absent when the store does not say.
   * Omitted when absent (wire zero value).
   */
  validUntilUnixMs?: number;
}

/** Result union of `ContentSource.refreshCredentials`. */
export type RefreshCredentialsReply =
  | { kind: "ok"; value: RefreshCredentialsResult } // Success: the refreshed credentials, if any, and their expiry.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Arguments of `Provisioning.deprovision`. */
export interface DeprovisionRequest {
  /** The operator's grant, or kind `none` to use the stored secrets. */
  grant: ProvisionGrant;
}

/** Params of `RemoteLibrary.pollEvents`. */
export interface EventPollParams {
  /**
   * The host calls `ackEvents` with every user it passes on, so the guest
   * keeps returning a user until it is acknowledged. False from hosts that
   * predate `ackEvents`: the guest then treats a returned user as delivered.
   */
  ackFollows: boolean;
}

/** Params of `RemoteLibrary.ackEvents`. */
export interface EventAckParams {
  /** `ExternalUser.externalUserId` of each user the host passed on. */
  externalUserIds: string[];
}

/** Params of `RemoteLibrary.listeningSessions`. */
export interface ListeningSessionsParams {
  /**
   * The cursor of the last page the host stored, as the guest wrote it.
   * Empty asks from the beginning of the history.
   */
  cursor: string;
}

/** One stretch of listening the remote library recorded. */
export interface ListeningSession {
  /**
   * Provider-scoped session id. The host stores one session per id: the same
   * id sent again replaces what was stored.
   */
  sessionId: string;
  /** Provider-scoped user id, as `ListeningProgress.externalUserId` names it. */
  externalUserId: string;
  /**
   * Amazon ASIN when known.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * ISBN when known. A session with no identifier the library holds is not
   * stored.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /** When listening began, as unix milliseconds (UTC). */
  startedAtUnixMs: number;
  /**
   * When it last moved on, as unix milliseconds (UTC); never before
   * `startedAtUnixMs`.
   */
  endedAtUnixMs: number;
  /** Time spent listening in between, in seconds; pauses do not count. */
  listenedSeconds: number;
}

/** Success payload of `RemoteLibrary.listeningSessions`. */
export interface ListeningSessionsResult {
  /** Sessions that are new or changed since the cursor; at most `maxListPage`. */
  items: ListeningSession[];
  /**
   * Opaque position after this page, at most `maxScalarBytes`. The host
   * stores it once the page is written.
   */
  cursor: string;
  /** True when the host should ask again now with the new cursor. */
  more: boolean;
}

/** Result union of `RemoteLibrary.listeningSessions`. */
export type ListeningSessionsReply =
  | { kind: "ok"; value: ListeningSessionsResult } // Success: one page of sessions.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * One batch of one signal, handed to an `ObservabilityDestination`
 * handler.
 */
export interface ObservabilityBatch {
  /** Which signal the body carries; matches the handler called. */
  signal: ObservabilitySignal;
  /** How the body is encoded: the plugin's `[observability] encoding`. */
  encoding: ObservabilityEncoding;
  /**
   * One OTLP export request (`ExportLogsServiceRequest`,
   * `ExportTraceServiceRequest` or `ExportMetricsServiceRequest`) in
   * `encoding`, or a records document for `records`, or for `tail` a JSON
   * array of tail items whatever the encoding; already redacted. At most
   * `maxObservabilityBatchBytes`.
   */
  body: Uint8Array;
  /** Log records, spans or metric data points in `body`. */
  recordCount: number;
  /** Which send of this batch this is: 1 for the first, higher on a retry. */
  attempt: number;
  /**
   * Records of this signal the host dropped for this destination since its
   * previous batch (buffer full, record too large, batch given up); zero
   * when none.
   * Omitted when absent (wire zero value).
   */
  droppedRecords?: number;
  /**
   * Temporality of the sums and histograms in a metrics batch; `cumulative`
   * for logs and traces.
   */
  temporality: MetricsTemporality;
  /**
   * Time of the batch's oldest record (a log's time, a span's start, a
   * data point's time), in nanoseconds since the Unix epoch.
   */
  firstTimeUnixNano: bigint;
  /** Time of the batch's newest record, in nanoseconds since the Unix epoch. */
  lastTimeUnixNano: bigint;
}

/** Some records of a batch were refused for good (OTLP partial success). */
export interface ObservabilityPartial {
  /** Records the platform refused. */
  rejectedRecords: number;
  /**
   * The platform's reason, at most `maxObservabilityMessageBytes`.
   * Omitted when absent (wire zero value).
   */
  message?: string;
}

/** The platform asked for the batch again later. */
export interface ObservabilityRetry {
  /**
   * How long to wait first, in milliseconds (an HTTP `Retry-After`); zero
   * when the platform did not say, and the host backs off on its own. At
   * most `maxObservabilityRetryAfterMs`.
   * Omitted when absent (wire zero value).
   */
  retryAfterMs?: number;
  /**
   * Why, at most `maxObservabilityMessageBytes`.
   * Omitted when absent (wire zero value).
   */
  message?: string;
}

/** What became of one batch. */
export type ObservabilityOutcome =
  | { kind: "ok" } // The platform took every record.
  | { kind: "partial"; value: ObservabilityPartial } // The platform took the batch but refused some records; never retried.
  | { kind: "retry"; value: ObservabilityRetry } // The batch was not taken and may succeed later (OTLP 408, 429, 502, 503, 504 or a network failure).
  | { kind: "failed"; value: string }; // The batch was refused for good; the reason, at most `maxObservabilityMessageBytes`.

/** Result union of the `ObservabilityDestination` handlers. */
export type ObservabilityReply =
  | { kind: "ok"; value: ObservabilityOutcome } // The batch's outcome.
  | { kind: "err"; value: PluginError }; // Typed failure of the plugin itself (the host treats `unavailable`, `rate_limited`, `deadline_exceeded` and `cancelled` as a retry, any other code as `failed`).

/** One read-only query of a local store's logs, spans and metrics. */
export interface ObservabilityQuery {
  /**
   * One SQL `SELECT` (or `WITH ... SELECT`) over the `logs`, `spans` and
   * `metrics` tables, at most `maxObservabilityQuerySqlBytes`.
   */
  sql: string;
  /**
   * Oldest record time the query reads, in nanoseconds since the Unix
   * epoch; the store skips files wholly older.
   */
  startTimeUnixNano: bigint;
  /**
   * Record time the query reads up to (exclusive), in nanoseconds since the
   * Unix epoch; the store skips files wholly newer.
   */
  endTimeUnixNano: bigint;
  /** Most rows to answer, 1 to `maxObservabilityQueryRows`. */
  maxRows: number;
  /**
   * Rows other nodes' stores hold in memory (`hotRows` answers), read as
   * part of their tables; at most `maxObservabilityQueryExtraTables`.
   */
  extraRows: ObservabilityHotTable[];
  /**
   * Files the store skips because `extraRows` already holds their rows
   * (other stores' page-outs in flight); at most
   * `maxObservabilityQuerySkipKeys`.
   */
  skipKeys: string[];
  /**
   * Files other nodes' stores wrote for this query instead of handing their
   * rows over (`ObservabilityHotReply.pagedOutFiles`), spelled as there; at
   * most `maxObservabilityQueryPagedOutKeys`. The store reads them after
   * everything else and leaves out those that pass what one query may read,
   * naming them in `ObservabilityRows.omittedKeys`, rather than refuse the
   * query as it does for any other file.
   */
  pagedOutKeys: string[];
}

/** What `ObservabilityDestination.hotRows` asks a local store for. */
export interface ObservabilityHotRequest {
  /** Table names (`logs`, `spans`, `metrics`) whose rows to hand over. */
  tables: string[];
  /** Oldest record time wanted, in nanoseconds since the Unix epoch. */
  startTimeUnixNano: bigint;
  /**
   * Record time wanted up to (exclusive), in nanoseconds since the Unix
   * epoch; 0 for no end.
   */
  endTimeUnixNano: bigint;
  /**
   * Most bytes the answer may carry, Parquet and `skipKeys` together, at
   * most `maxObservabilityHotRowsBytes`.
   */
  maxBytes: number;
}

/**
 * One table's rows, as one zstd-compressed Parquet file in the table's
 * columns.
 */
export interface ObservabilityHotTable {
  /** The table (`logs`, `spans` or `metrics`). */
  table: string;
  /** The Parquet bytes. */
  parquet: Uint8Array;
}

/** The rows a store held in memory. */
export interface ObservabilityHotRows {
  /** One entry per table that held rows in range. */
  tables: ObservabilityHotTable[];
  /**
   * Keys of the store's files being written now, whose rows `tables`
   * already holds; at most `maxObservabilityHotSkipKeys`, each 1 to 1,024
   * visible ASCII bytes (no space, quote or backslash), and counted in
   * `maxBytes`.
   */
  skipKeys: string[];
}

/** What `ObservabilityDestination.hotRows` answered. */
export type ObservabilityHotReply =
  | { kind: "rows"; value: ObservabilityHotRows } // The rows in memory.
  | { kind: "pagedOut" } // The rows did not fit `maxBytes`, so the store wrote them to its files, where the asking store reads them like any other file. A store that can name those files answers `pagedOutFiles` instead.
  | { kind: "err"; value: PluginError } // Why the store could not answer (`unsupported` for a destination that is not a store).
  | { kind: "pagedOutFiles"; value: ObservabilityPagedOutFiles }; // As `pagedOut`, with the files named, so the asking store can leave them out when they pass what its query may read.

/** The files a store wrote its rows to for one query. */
export interface ObservabilityPagedOutFiles {
  /**
   * Their keys, at most `maxObservabilityHotSkipKeys`, each 1 to 1,024
   * visible ASCII bytes (no space, quote or backslash), and together at
   * most `maxBytes`. An `observabilityHotRowsAfter` mark names every file
   * its writer wrote from a sequence number on. A file merged since is
   * named by what named the files it covers.
   */
  keys: string[];
}

/** The rows a query answered. */
export interface ObservabilityRows {
  /** Column names in result order, at most `maxObservabilityQueryColumns`. */
  columns: string[];
  /**
   * The rows as one UTF-8 JSON array of arrays, one value per column (a
   * string, number, boolean or null), at most
   * `maxObservabilityQueryReplyBytes`.
   */
  rows: Uint8Array;
  /**
   * Whether rows were left out (more matched than `maxRows`, or the rows
   * did not fit `maxObservabilityQueryReplyBytes`).
   */
  truncated: boolean;
  /**
   * The entries of `ObservabilityQuery.pagedOutKeys` whose files the store
   * left out, wholly or in part, because the query would have read too
   * much; the host names the nodes that wrote them partial.
   */
  omittedKeys: string[];
}

/** What a query answered. */
export type ObservabilityQueryReply =
  | { kind: "ok"; value: ObservabilityRows } // The rows.
  | { kind: "err"; value: PluginError }; // Why the query was refused or failed (`invalid_params` for SQL the store does not run, `unsupported` for a destination that is not a store).

/** Which parts of an account holder's own state a call or capability covers. */
export interface PersonalFields {
  /** Listening position and runtime. */
  position: boolean;
  /** Finished flag. */
  finished: boolean;
  /** Overall, performance and story star ratings. */
  ratings: boolean;
  /** Review title and text. */
  review: boolean;
  /** Reading status (want to read, reading, read, did not finish). */
  readingStatus: boolean;
  /** The dates the account holder started and finished the title. */
  readingDates: boolean;
}

/** Params of `ContentSource.readPersonalState`. */
export interface ReadPersonalStateParams {
  /**
   * Account whose holder's state is read; always one of the plugin's
   * connected accounts.
   */
  accountId: string;
  /** Host-loaded credential blob for `accountId`. */
  credential: AccountCredential;
  /**
   * Store product ids, as the account's scan listed them; at most
   * `maxPersonalStateBatch`. Empty asks for every title whose state changed
   * since `syncToken` (all titles with any state when `syncToken` is empty).
   */
  productIds: string[];
  /**
   * Opaque token from the previous reply's `syncToken`; empty for a full
   * read. Ignored when `productIds` is not empty.
   */
  syncToken: string;
  /**
   * Opaque position from the previous reply's `nextCursor`; empty on the
   * first page. At most `maxScanCursorBytes`.
   */
  cursor: string;
  /** The fields the host wants; the guest may leave the rest unknown. */
  fields: PersonalFields;
  /**
   * For a store matched by identifiers (`PersonalMatch.identifiers`): the
   * titles in `productIds`, in the same order, with their identifiers.
   * Empty for a store matched by product id, except when the host asks
   * whether wished titles are on its want-to-read list
   * (`CatalogCapabilities.wantedTitles`): the account holds none of them,
   * so `productIds` then holds the host's keys and not the store's ids.
   */
  titles: PersonalTitleRef[];
}

/**
 * One title's own state for the account holder on the store. Every change
 * time is unix milliseconds (UTC) when the store said when the value last
 * changed, and 0 when it did not (the host then treats a changed value as
 * changed when it read it).
 */
export interface PersonalStateEntry {
  /** Store product id, as the account's scan listed it. */
  productId: string;
  /**
   * Listening position in milliseconds from the start; 0 with
   * `positionChangedAtUnixMs` 0 means unknown.
   * Omitted when absent (wire zero value).
   */
  positionMs?: number;
  /**
   * When the position last changed.
   * Omitted when absent (wire zero value).
   */
  positionChangedAtUnixMs?: number;
  /**
   * The recording's runtime in milliseconds when known, so the host can
   * check the position belongs to the same timeline.
   * Omitted when absent (wire zero value).
   */
  runtimeMs?: number;
  /** Finished flag. */
  finished: FinishedState;
  /**
   * When the finished flag last changed.
   * Omitted when absent (wire zero value).
   */
  finishedChangedAtUnixMs?: number;
  /**
   * Overall rating, 1 to 5 whole stars, for a store whose scale declares
   * `RatingScale.dimensions` (any other store uses `ratingSteps`); 0 means
   * unrated.
   * Omitted when absent (wire zero value).
   */
  ratingOverall?: number;
  /**
   * Performance (narration) rating, 1 to 5, only with
   * `RatingScale.dimensions`; 0 means unrated.
   * Omitted when absent (wire zero value).
   */
  ratingPerformance?: number;
  /**
   * Story rating, 1 to 5, only with `RatingScale.dimensions`; 0 means
   * unrated.
   * Omitted when absent (wire zero value).
   */
  ratingStory?: number;
  /**
   * When any rating last changed. Three ratings of 0 with this 0 read as
   * not reported (the host keeps its own); send it with a cleared rating.
   * Omitted when absent (wire zero value).
   */
  ratingsChangedAtUnixMs?: number;
  /**
   * Review headline; at most `maxReviewTitleBytes`. Plain text.
   * Omitted when absent (wire zero value).
   */
  reviewTitle?: string;
  /**
   * Review body; at most `maxReviewTextBytes`. Plain text, never HTML.
   * Omitted when absent (wire zero value).
   */
  reviewText?: string;
  /**
   * When the review last changed.
   * Omitted when absent (wire zero value).
   */
  reviewChangedAtUnixMs?: number;
  /**
   * Overall rating in the store's declared `RatingScale` steps, for every
   * store whose scale does not declare `dimensions`, whole stars included
   * (a store that declares it uses `ratingOverall`, `ratingPerformance` and
   * `ratingStory`); 0 means unrated. Shares `ratingsChangedAtUnixMs`.
   * Omitted when absent (wire zero value).
   */
  ratingSteps?: number;
  /** Reading status. */
  readingStatus: ReadingStatus;
  /**
   * When the reading status last changed.
   * Omitted when absent (wire zero value).
   */
  readingStatusChangedAtUnixMs?: number;
  /**
   * The day the account holder started the title, `YYYY-MM-DD`; absent
   * when not set.
   * Omitted when absent (wire zero value).
   */
  startedOn?: string;
  /**
   * The day the account holder finished the title, `YYYY-MM-DD`; absent
   * when not set.
   * Omitted when absent (wire zero value).
   */
  finishedOn?: string;
  /**
   * When either date last changed.
   * Omitted when absent (wire zero value).
   */
  readingDatesChangedAtUnixMs?: number;
  /**
   * The store's own reference for the title (for example its book id), for
   * a title asked for by its identifiers: the host sends it back in
   * `PersonalTitleRef.storeRef`. At most `maxPersonalStoreRefBytes`.
   * Omitted when absent (wire zero value).
   */
  storeRef?: string;
}

/** Success payload of `ContentSource.readPersonalState`. */
export interface ReadPersonalStateResult {
  /**
   * One entry per title with state; at most `maxPersonalStateBatch`. A title
   * asked for by id with no state on the store may be left out.
   */
  entries: PersonalStateEntry[];
  /**
   * Opaque cursor for the next page; empty on the last page. At most
   * `maxScanCursorBytes`.
   */
  nextCursor: string;
  /**
   * Opaque token for the next delta read, returned on the last page of a
   * delta or full read; empty when the store has none. At most
   * `maxScanCursorBytes`.
   */
  syncToken: string;
  /**
   * New credentials when the guest refreshed the sign-in during the call;
   * empty otherwise. At most `maxRefreshedCredentialBytes`.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
}

/** Result union of `ContentSource.readPersonalState`. */
export type ReadPersonalStateReply =
  | { kind: "ok"; value: ReadPersonalStateResult } // Success: entries and paging.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `ContentSource.listWantedTitles`. */
export interface ListWantedTitlesParams {
  /**
   * Account whose holder's list is read; always one of the plugin's
   * connected accounts.
   */
  accountId: string;
  /** Host-loaded credential blob for `accountId`. */
  credential: AccountCredential;
  /**
   * Opaque position from the previous reply's `nextCursor`; empty on the
   * first page. At most `maxScanCursorBytes`.
   */
  cursor: string;
}

/**
 * One title the account holder wants to read, with what the host needs to
 * find it in the library or to wish for it.
 */
export interface WantedTitle {
  /**
   * The store's own reference for the title (for example its book id), the
   * same on every read and unique in the list. At most
   * `maxPersonalStoreRefBytes`.
   */
  storeRef: string;
  /** The title's name, never blank; at most `maxWantedTitleBytes`. */
  title: string;
  /**
   * The authors' names, first author first; at most `maxWantedTitleAuthors`
   * of `maxWantedTitleAuthorBytes` each.
   */
  authors: string[];
  /**
   * Identifiers of the work itself and of its audiobook editions, the best
   * first; at most `maxPersonalTitleIdentifiers`. A wish names the first
   * ISBN and the first ASIN.
   */
  identifiers: Identifier[];
  /**
   * Identifiers of the work's other editions (print, ebook), used only to
   * find the work in the library; at most `maxPersonalTitleIdentifiers`.
   */
  otherIdentifiers: Identifier[];
  /**
   * An `https` URL of the cover, when known; at most `maxWantedTitleBytes`.
   * Omitted when absent (wire zero value).
   */
  coverUrl?: string;
}

/** Success payload of `ContentSource.listWantedTitles`. */
export interface WantedTitles {
  /**
   * The page's titles, at most `maxWantedTitles`. Leave out a title that is
   * no longer wanted; the whole list, over all pages, is what the account
   * holder wants now.
   */
  titles: WantedTitle[];
  /**
   * Opaque cursor for the next page; empty on the last page. At most
   * `maxScanCursorBytes`.
   */
  nextCursor: string;
  /**
   * New credentials when the guest refreshed the sign-in during the call;
   * empty otherwise. At most `maxRefreshedCredentialBytes`.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
}

/** Result union of `ContentSource.listWantedTitles`. */
export type WantedTitlesReply =
  | { kind: "ok"; value: WantedTitles } // Success: titles and paging.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `ContentSource.listEpisodes`. */
export interface ListEpisodesParams {
  /**
   * The show's product id, as an earlier `EpisodePage.show` gave it; empty
   * when a patron names a new show by its address.
   */
  showId: string;
  /**
   * The show's address, for a store that declares
   * `CatalogCapabilities.showAddresses`; empty for any other. Treat it like
   * a password: never log it or put it in an error. At most
   * `maxShowAddressBytes`.
   * Omitted when absent (wire zero value).
   */
  address?: string;
  /**
   * Opaque token from the last read's `EpisodePage.token`; empty asks for
   * every episode. At most `maxScanCursorBytes`.
   */
  token: string;
  /**
   * Opaque position from the previous page's `nextCursor`; empty on the first
   * page. At most `maxScanCursorBytes`.
   */
  cursor: string;
  /**
   * Most episodes the host wants on the page, 1 to `maxEpisodePage`; the host
   * always sends an explicit value.
   */
  limit: number;
}

/** One episode of a show. */
export interface Episode {
  /**
   * The episode's record. `productId` is the store's own id for it, the same
   * on every read and free of the show's address; `parentProductId` is the
   * show's; `accountId` is empty. `lengthMinutes` is the length rounded up.
   */
  record: ScanBook;
  /** What the episode is to its show. */
  kind: EpisodeKind;
  /** The season it belongs to, from 1; 0 when the show does not say. */
  season: number;
  /**
   * Its number, within the season when there is one, from 1; 0 when the show
   * does not say.
   */
  number: number;
  /** Its exact length in milliseconds; 0 when unknown. */
  durationMs: number;
  /**
   * An `https` or `http` page about the episode, when the show links one
   * that is not itself a secret. At most `maxShowAddressBytes`.
   * Omitted when absent (wire zero value).
   */
  url?: string;
}

/** Success payload of `ContentSource.listEpisodes`: one page of a show. */
export interface EpisodePage {
  /**
   * The show's own record: `workKind` is `podcast`, `productId` its id at the
   * store and `parentProductId` empty. On every first page that is not
   * `unchanged`; an empty `productId` everywhere else.
   */
  show: ScanBook;
  /**
   * The page's episodes, newest first; at most `maxEpisodePage`. With a
   * `token` sent, a store may leave out episodes that have not changed since.
   */
  episodes: Episode[];
  /**
   * Opaque position of the next page; empty on the last. At most
   * `maxScanCursorBytes`; never the cursor this page answered.
   */
  nextCursor: string;
  /**
   * On the last page: the opaque token for the show's next read (what tells
   * an unchanged feed from a changed one). At most `maxScanCursorBytes`.
   */
  token: string;
  /**
   * True when nothing changed since the `token` sent: no show and no
   * episodes follow.
   */
  unchanged: boolean;
  /**
   * How long the host should wait before it looks again, in milliseconds
   * from now, by the show's own habits and wishes; 0 leaves it to the host.
   * The host keeps it between 15 minutes and 31 days.
   */
  nextCheckMs: number;
  /** True when the show says it has ended and publishes nothing more. */
  ended: boolean;
  /**
   * The show's new address, when it has moved for good; the host sends that
   * one from then on. At most `maxShowAddressBytes`.
   * Omitted when absent (wire zero value).
   */
  movedTo?: string;
  /**
   * The show's own web page, `https` or `http`. At most
   * `maxShowAddressBytes`.
   * Omitted when absent (wire zero value).
   */
  website?: string;
  /**
   * True when the show asks directories not to list it, or its address looks
   * like one person's own (it carries a name, password or key, or belongs to
   * a membership service).
   */
  personal: boolean;
}

/** Result union of `ContentSource.listEpisodes`. */
export type EpisodePageReply =
  | { kind: "ok"; value: EpisodePage } // Success: one page of the show.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string. `not_found` means the address answers with no show.

/** One title's change in `ContentSource.writePersonalState`. */
export interface PersonalStateChange {
  /**
   * The fields to save; the others in `entry` are ignored. Only fields the
   * store declares in `CatalogCapabilities.personalWrites`.
   */
  fields: PersonalFields;
  /**
   * The values to save; `entry.productId` names the title. A rating of 0
   * clears that rating; an empty review clears the review; a position of 0
   * with a change time is a restart (the patron started the book over).
   */
  entry: PersonalStateEntry;
}

/** Params of `ContentSource.writePersonalState`. */
export interface WritePersonalStateParams {
  /** Account whose holder's state is saved. */
  accountId: string;
  /** Host-loaded credential blob for `accountId`. */
  credential: AccountCredential;
  /** The changes; at most `maxPersonalStateBatch`, one per product id. */
  changes: PersonalStateChange[];
}

/** The outcome of one change of `ContentSource.writePersonalState`. */
export interface PersonalWriteOutcome {
  /** Store product id of the change. */
  productId: string;
  /** What happened. */
  status: PersonalWriteStatus;
  /**
   * `PluginErrorCode` wire string when refused or failed; empty when applied.
   * Omitted when absent (wire zero value).
   */
  code?: string;
  /**
   * Human-readable reason; never a credential or the review text.
   * Omitted when absent (wire zero value).
   */
  message?: string;
}

/** Success payload of `ContentSource.writePersonalState`. */
export interface WritePersonalStateResult {
  /** One outcome per change, in any order; a change left out is `unknown`. */
  outcomes: PersonalWriteOutcome[];
  /**
   * New credentials when the guest refreshed the sign-in during the call;
   * empty otherwise. At most `maxRefreshedCredentialBytes`.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
  /**
   * Why the store took no more changes part-way through the batch, as a
   * `PluginErrorCode` wire string: `rate_limited` when it asked to slow
   * down, `unauthorized` when it refused the sign-in. Empty when every
   * change was tried. The outcomes still count; the host sends the changes
   * that are neither applied nor refused again, after `stopRetryAfterMs` for
   * `rate_limited`, and ends the sync for any other code. When nothing was
   * saved, fail the call with the error instead.
   * Omitted when absent (wire zero value).
   */
  stopCode?: string;
  /**
   * Human-readable reason for `stopCode`; never a credential.
   * Omitted when absent (wire zero value).
   */
  stopMessage?: string;
  /**
   * How long the store asked to be left alone, in milliseconds, with a
   * `stopCode` of `rate_limited`; 0 when it did not say.
   * Omitted when absent (wire zero value).
   */
  stopRetryAfterMs?: number;
}

/** Result union of `ContentSource.writePersonalState`. */
export type WritePersonalStateReply =
  | { kind: "ok"; value: WritePersonalStateResult } // Success: per-change outcomes.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.search`. */
export interface BookSearch {
  /**
   * Words of a title, author, narrator or series, at most
   * `maxSearchTextBytes`; absent walks every book by title.
   * Omitted when absent (wire zero value).
   */
  query?: string;
  /**
   * Only what this patron may see; a patron that is disabled or does not
   * exist is refused. Absent means everything in the library.
   * Omitted when absent (wire zero value).
   */
  forPatron?: string;
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** A book in a list. */
export interface BookSummary {
  /** The library's work id. */
  workId: string;
  /** Book or podcast. */
  kind: WorkKind;
  /** Its title. */
  title: string;
  /**
   * Its authors, comma-separated.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
  /**
   * The first series it is in.
   * Omitted when absent (wire zero value).
   */
  series?: string;
  /**
   * Its place in `series`, as the store writes it.
   * Omitted when absent (wire zero value).
   */
  seriesPosition?: string;
  /**
   * Length of the longest edition held, in minutes.
   * Omitted when absent (wire zero value).
   */
  lengthMinutes?: number;
  /** When the library last got a copy of it. */
  addedAtUnixMs: number;
}

/** Success payload of `Library.search`. */
export interface BookPage {
  /** The books: the best matches first, or by title without a query. */
  books: BookSummary[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Library.search`. */
export type BookPageReply =
  | { kind: "ok"; value: BookPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.get`. */
export interface BookLookup {
  /** The book. */
  book: BookRef;
  /**
   * Only what this patron may see; a patron that is disabled or does not
   * exist is refused. Absent means everything in the library.
   * Omitted when absent (wire zero value).
   */
  forPatron?: string;
}

/** One edition of a book. */
export interface LibraryEdition {
  /** The library's edition id, as events carry it. */
  editionId: string;
  /** Its title. */
  title: string;
  /** Audio, ebook or print. */
  mediaKind: MediaKind;
  /**
   * Language as a BCP 47 tag.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /**
   * Length in minutes.
   * Omitted when absent (wire zero value).
   */
  durationMinutes?: number;
  /**
   * When it was published, as the store writes it.
   * Omitted when absent (wire zero value).
   */
  publishedAt?: string;
  /**
   * Its Audible ASIN.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * Its ISBN.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /**
   * The public `https` address of its cover, as the store or a metadata source
   * gave it. It names no one, but whoever loads it is seen by that site.
   * Omitted when absent (wire zero value).
   */
  coverUrl?: string;
}

/** A series, author or narrator. */
export interface LibraryName {
  /** What it is. */
  kind: LibraryNameKind;
  /**
   * The library's id for it, as `ActivityFollowRef` takes it. A person has one
   * id, whether they are named as an author or as a narrator.
   */
  id: string;
  /** Its name. */
  name: string;
}

/** Success payload of `Library.get`. */
export interface LibraryBook {
  /** The library's work id. */
  workId: string;
  /** Book or podcast. */
  kind: WorkKind;
  /** Its title. */
  title: string;
  /**
   * What it is about, plain text.
   * Omitted when absent (wire zero value).
   */
  description?: string;
  /**
   * Its place in the first series of `names`, as the store writes it.
   * Omitted when absent (wire zero value).
   */
  seriesPosition?: string;
  /** Its genres, as the library names them. */
  genres: string[];
  /** Its series, authors and narrators. */
  names: LibraryName[];
  /** Its editions the library knows. */
  editions: LibraryEdition[];
  /**
   * Whether an account, a branch or a patron here has it. The library also
   * knows books it does not have, such as one a patron wishes for.
   */
  held: boolean;
}

/**
 * Result union of `Library.get`. A book the library does not know, or the
 * patron may not see, is `not_found`.
 */
export type LibraryBookReply =
  | { kind: "ok"; value: LibraryBook } // The book.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.names`. */
export interface NameQuery {
  /** Series, authors or narrators. */
  kind: LibraryNameKind;
  /**
   * Only what this patron may see; a patron that is disabled or does not
   * exist is refused. Absent means everything in the library.
   * Omitted when absent (wire zero value).
   */
  forPatron?: string;
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** Success payload of `Library.names`. */
export interface NamePage {
  /** The entries, by name. */
  names: LibraryName[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Library.names`. */
export type NamePageReply =
  | { kind: "ok"; value: NamePage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.downloads`. */
export interface DownloadQuery {
  /** Which states. */
  state: DownloadFilter;
  /**
   * Only the editions of this book.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** The download of one edition. */
export interface DownloadEntry {
  /**
   * The book; absent only while the edition moves between works.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /** The edition. */
  editionId: string;
  /** The edition's title. */
  title: string;
  /** How far it is. */
  state: DownloadState;
  /** When that last changed. */
  changedAtUnixMs: number;
}

/** Success payload of `Library.downloads`. */
export interface DownloadPage {
  /** The downloads, by edition id. */
  downloads: DownloadEntry[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Library.downloads`. */
export type DownloadPageReply =
  | { kind: "ok"; value: DownloadPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.requestDownload`. */
export interface DownloadAsk {
  /** The book. For a work, the host takes an edition an account holds. */
  book: BookRef;
  /**
   * The patron who asks: only a book they may see, and only while their
   * controls let them ask for books. Absent asks for the library itself.
   * Omitted when absent (wire zero value).
   */
  forPatron?: string;
}

/** Success payload of `Library.requestDownload`. */
export interface DownloadAsked {
  /** What came of it. */
  outcome: DownloadAskOutcome;
}

/**
 * Result union of `Library.requestDownload`. A book the library does not know,
 * or the patron may not see, is `not_found`; one no account can download with
 * is `forbidden`.
 */
export type DownloadAskReply =
  | { kind: "ok"; value: DownloadAsked } // What came of it.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.holdings`. */
export interface HoldingQuery {
  /**
   * Only holdings of this book.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /**
   * Only what this patron has. Needs `library.holdings.identity:read`.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** That someone has an edition. */
export interface HoldingEntry {
  /**
   * The patron who has it, or whose store account does; absent without
   * `library.holdings.identity:read`, and for a copy of the library's own.
   * Omitted when absent (wire zero value).
   */
  patronId?: string;
  /**
   * The book; absent only while the edition moves between works.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /** The edition. */
  editionId: string;
  /** Plugin key of the store it comes from. */
  pluginKey: string;
  /**
   * Whether the store still lets the account download it; false for a copy
   * without a store account, such as an upload.
   */
  downloadable: boolean;
  /** When the library learned of it. */
  addedAtUnixMs: number;
}

/** Success payload of `Library.holdings`. */
export interface HoldingPage {
  /** The holdings, in an order that says nothing about who they belong to. */
  holdings: HoldingEntry[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Library.holdings`. */
export type HoldingPageReply =
  | { kind: "ok"; value: HoldingPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.fingerprints`. */
export interface FingerprintQuery {
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most copies to return, at most `maxActivityPage`; 0 means that many. A
   * page can hold fewer while more follow.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/**
 * The fingerprint of one audio file: what it sounds like, not its bytes. Two
 * files of the same recording have nearly the same one.
 */
export interface AudioFingerprint {
  /**
   * How it was made (`chromaprint-1`); fingerprints of different algorithms
   * cannot be compared.
   */
  algorithm: string;
  /** Lowercase hex SHA-256 of its bytes, which names it. */
  digest: string;
  /** Number of 32-bit hashes in it. */
  hashes: number;
  /** Length of the audio it covers. */
  durationMs: number;
}

/**
 * One stored copy of an edition's audio, every file of which has a
 * fingerprint.
 */
export interface FingerprintedCopy {
  /**
   * The book; absent only while the edition moves between works.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /** The edition. */
  editionId: string;
  /** The edition's own identifiers, without those of its work. */
  identifiers: Identifier[];
  /**
   * The store the copy was downloaded from, as its plugin's plain id
   * (`libro`); absent for an upload or when the library does not know.
   * Omitted when absent (wire zero value).
   */
  store?: string;
  /** Its audio files in playing order, at most `maxFingerprintFiles`. */
  files: AudioFingerprint[];
  /**
   * Those of `identifiers` that are the product id of the edition at the
   * store this copy came from (`store`); empty when `store` is absent or it
   * numbers its products with ids of its own. The rest may be another
   * store's, or come from a lookup that found them by the title, so only
   * these say for certain what the audio is a copy of.
   */
  storeIdentifiers: Identifier[];
}

/** Success payload of `Library.fingerprints`. */
export interface FingerprintPage {
  /**
   * The copies, by edition id. Copies of one edition with the same
   * fingerprints are listed once.
   */
  copies: FingerprintedCopy[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Library.fingerprints`. */
export type FingerprintPageReply =
  | { kind: "ok"; value: FingerprintPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.fingerprint`. */
export interface FingerprintRead {
  /** `AudioFingerprint.digest`. */
  digest: string;
  /** First byte to answer; one past the end answers none. */
  offset: number;
}

/** Success payload of `Library.fingerprint`. */
export interface FingerprintBytes {
  /**
   * At most `maxFingerprintReadBytes` of the fingerprint: a byte with the
   * algorithm's number, then every hash in time order, big-endian. All of
   * them hash to its digest.
   */
  bytes: Uint8Array;
  /** How long the whole fingerprint is. */
  size: number;
}

/**
 * Result union of `Library.fingerprint`. One the library no longer stores is
 * `not_found`.
 */
export type FingerprintBytesReply =
  | { kind: "ok"; value: FingerprintBytes } // The bytes asked for.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Library.listings`. */
export interface ListingQuery {
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most listings to return, at most `maxActivityPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/**
 * What one store says about an edition of a book. It says neither who holds
 * the edition nor when they got it.
 */
export interface EditionListing {
  /**
   * The book; absent only while the edition moves between works.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /**
   * The edition. An edition several stores sell has a listing of each, and one
   * of each marketplace of a store.
   */
  editionId: string;
  /**
   * The edition's identifiers this store gives. One the library may have from
   * another store or a lookup is left out.
   */
  identifiers: Identifier[];
  /**
   * The published package the store's plugin comes from:
   * `bookclerk/<package>` for one Bookclerk ships, else `npm/<package>`,
   * `cargo/<package>` or `pypi/<package>`. Absent for a plugin installed from
   * a folder or from another registry, whose name says something about this
   * library.
   * Omitted when absent (wire zero value).
   */
  sourcePackage?: string;
  /** Audio, ebook or print. */
  mediaKind: MediaKind;
  /** Title as the store lists it. */
  title: string;
  /**
   * Subtitle as the store lists it.
   * Omitted when absent (wire zero value).
   */
  subtitle?: string;
  /** Authors as the store credits them, in its order. */
  authors: string[];
  /** Narrators as the store credits them, in its order. */
  narrators: string[];
  /** The series the store lists it in. */
  series: SeriesEntry[];
  /**
   * Publisher or imprint.
   * Omitted when absent (wire zero value).
   */
  publisher?: string;
  /**
   * When it was published, as the store writes it.
   * Omitted when absent (wire zero value).
   */
  publishedAt?: string;
  /**
   * Length in minutes.
   * Omitted when absent (wire zero value).
   */
  lengthMinutes?: number;
  /**
   * Language code as the store gives it.
   * Omitted when absent (wire zero value).
   */
  language?: string;
  /** Whether the store marks it abridged. */
  abridgement: Abridgement;
}

/** Success payload of `Library.listings`. */
export interface ListingPage {
  /** The listings, in an order that says nothing about them. */
  listings: EditionListing[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/** Result union of `Library.listings`. */
export type ListingPageReply =
  | { kind: "ok"; value: ListingPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Discover.search`. */
export interface StoreSearch {
  /** What to look for, 2 bytes to `maxSearchTextBytes`. */
  query: string;
  /**
   * Only what this patron may see; a patron that is disabled or does not
   * exist is refused. Absent means everything the stores answer.
   * Omitted when absent (wire zero value).
   */
  forPatron?: string;
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxStoreBookPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/** A store's listing of a book, named as `BookRef` names one. */
export interface StoreListing {
  /** Plugin key of the store. */
  pluginKey: string;
  /** The store's id of the book. */
  productId: string;
}

/** A book in the stores. */
export interface StoreBook {
  /**
   * The library's work id, when the library knows the book and the plugin
   * has the scope `library.books:read`.
   * Omitted when absent (wire zero value).
   */
  workId?: string;
  /** Its title. */
  title: string;
  /**
   * Its authors, comma-separated.
   * Omitted when absent (wire zero value).
   */
  authors?: string;
  /**
   * Its narrators, comma-separated.
   * Omitted when absent (wire zero value).
   */
  narrators?: string;
  /**
   * The first series it is in.
   * Omitted when absent (wire zero value).
   */
  series?: string;
  /**
   * Its place in `series`, as the store writes it.
   * Omitted when absent (wire zero value).
   */
  seriesPosition?: string;
  /**
   * Its Audible ASIN.
   * Omitted when absent (wire zero value).
   */
  asin?: string;
  /**
   * Its ISBN.
   * Omitted when absent (wire zero value).
   */
  isbn?: string;
  /**
   * Length in minutes.
   * Omitted when absent (wire zero value).
   */
  lengthMinutes?: number;
  /** The stores that list it. */
  listings: StoreListing[];
}

/** Success payload of `Discover.search` and `Discover.shelf`. */
export interface StoreBookPage {
  /** The books, the best first. */
  books: StoreBook[];
  /**
   * Pass it to read the next page; absent on the last one.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
}

/**
 * Result union of `Discover.search` and `Discover.shelf`. A shelf the patron
 * does not have is `not_found`.
 */
export type StoreBookPageReply =
  | { kind: "ok"; value: StoreBookPage } // One page.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One shelf recommended to a patron. */
export interface ShelfInfo {
  /** Its id, as `ShelfQuery.shelfId` takes it. */
  shelfId: string;
  /** Its heading. */
  title: string;
  /** How many books are on it. */
  books: number;
}

/** Success payload of `Discover.shelves`. */
export interface ShelfList {
  /**
   * The shelves, in the order the patron sees them; empty while the library
   * has not worked them out yet.
   */
  shelves: ShelfInfo[];
}

/** Result union of `Discover.shelves`. */
export type ShelfListReply =
  | { kind: "ok"; value: ShelfList } // The shelves.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Params of `Discover.shelf`. */
export interface ShelfQuery {
  /** Whose shelf. A patron that is disabled or does not exist is refused. */
  patronId: string;
  /** `ShelfInfo.shelfId` of the shelf. */
  shelfId: string;
  /**
   * The page's cursor of the call before; absent starts over.
   * Omitted when absent (wire zero value).
   */
  cursor?: string;
  /**
   * Most entries to return, at most `maxStoreBookPage`; 0 means that many.
   * Omitted when absent (wire zero value).
   */
  limit?: number;
}

/**
 * One file of a fetched title, streamed to the host. The host drains the
 * files one at a time in list order, each to `done`, so a guest holds at
 * most one open transfer.
 */
export interface FetchedStream {
  /**
   * Stable name of the file across attempts at the same title (`part-003`,
   * `cover`): 1 to `maxFetchKeyBytes` of `[a-z0-9-]`, unique in the list,
   * never a path, and not a name Windows keeps for a device (`con`, `prn`,
   * `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`). The host names its own
   * files and refuses the whole reply on a bad or repeated key.
   */
  key: string;
  /** What the file is to the edition. */
  role: FetchedFileRole;
  /**
   * MIME type when the guest knows it (`audio/mp4`, `application/epub+zip`,
   * `image/jpeg`); the host sniffs the file either way.
   * Omitted when absent (wire zero value).
   */
  contentType?: string;
  /**
   * Part title (disc or chapter label), for a `part`.
   * Omitted when absent (wire zero value).
   */
  title?: string;
  /**
   * Playing time of the file in milliseconds, for audio, when known.
   * Omitted when absent (wire zero value).
   */
  durationMs?: number;
  /**
   * Total length of the file in bytes, when known. The host refuses a file
   * larger than its remaining scratch budget before reading it, and treats
   * a body that ends short of it as a retryable failure.
   * Omitted when absent (wire zero value).
   */
  size?: number;
  /**
   * Byte offset of the file where `body` begins: `0`, or the offset the
   * host asked for in `FetchTitleParams.resume`. The host refuses any other
   * value; `0` for a file it asked to resume restarts that file.
   */
  startOffset: number;
  /**
   * The file's bytes from `startOffset` to the end. Lazy: the guest starts
   * the transfer on the first `pull`.
   * Null when the guest does not export this capability.
   */
  body?: ByteSource | null;
  /**
   * Version of the file at the store (an ETag, a Last-Modified value, or a
   * guest-chosen token), at most `maxFetchValidatorBytes`; empty when
   * unknown. Echoed in the next attempt's `FetchResume.validator`. Without
   * one, the host resumes only when `size` matches the earlier attempt's.
   * Omitted when absent (wire zero value).
   */
  validator?: string;
}

/**
 * Plain (DRM-free) fetch result. Sources always return decrypted media; DRM
 * guests decrypt before responding.
 */
export interface PlainFetch {
  /**
   * Carrier of what was fetched. Must be one of the storefront's declared
   * `MediaSupport.fetches`; `unspecified` is refused.
   */
  mediaKind: MediaKind;
  /**
   * The title's files, streamed: the edition's ordered `part`s or one
   * `whole` file, plus an optional `cover` and the other single files of
   * `FetchedFileRole`, at most `maxFetchedFiles`.
   */
  files: FetchedStream[];
  /** Chapter markers; empty when unknown. */
  chapters: ChapterMarker[];
  /**
   * Retired: hosts ignore it and never fetch an address a guest names. Hand
   * the PDF back as a `companionPdf` file.
   * Omitted when absent (wire zero value).
   */
  pdfUrl?: string;
  /**
   * The account's credentials as the guest holds them after refreshing them
   * during the fetch, as in `ScanPage.refreshedCredentials`. Empty when
   * nothing changed.
   * Omitted when absent (wire zero value).
   */
  refreshedCredentials?: Uint8Array;
  /**
   * What `chapters` marks. The host ranks literary chapters above track
   * boundaries when it decides an edition's chapters.
   */
  chapterKind: ChapterKind;
  /**
   * Milliseconds of the store's own timeline cut from the start of these
   * files (a brand intro the guest trimmed); 0 when nothing was cut. The
   * host adds it to a position on the files before it sends the position
   * to the store, and takes it off a position the store reports.
   * Omitted when absent (wire zero value).
   */
  leadInCutMs?: number;
  /**
   * Milliseconds of the store's own timeline cut from the end of these
   * files (a brand outro the guest trimmed); 0 when nothing was cut.
   * Omitted when absent (wire zero value).
   */
  tailCutMs?: number;
}

/** Result union of `ContentSource.fetchTitle`. */
export type FetchTitleReply =
  | { kind: "ok"; value: PlainFetch } // Success: plain media streams.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** One typed SQL cell or bind parameter. */
export type DbValue =
  | { kind: "null"; value: DbType } // SQL NULL with its declared type.
  | { kind: "boolean"; value: boolean } // Boolean.
  | { kind: "int64"; value: bigint } // Signed 64-bit integer.
  | { kind: "float64"; value: number } // IEEE-754 double.
  | { kind: "text"; value: string } // UTF-8 text.
  | { kind: "bytes"; value: Uint8Array }; // Raw bytes.

/** Result column descriptor. */
export interface DbColumn {
  /** Column name as projected. */
  name: string;
  /** Declared or inferred column type. */
  dbType: DbType;
}

/** One result row. */
export interface DbRow {
  /** Cells in `columns` order. */
  values: DbValue[];
}

/** One guest statement in an `ExecuteRequest`. */
export interface DbStatement {
  /** BookclerkSQL text; at most `maxScalarBytes`. */
  sql: string;
  /** Positional bind values. */
  parameters: DbValue[];
  /** Statement classification. */
  kind: DbStatementKind;
  /** Row cap for queries; `0` means adapter default. */
  maxRows: number;
  /** Which outcome parts to return. */
  resultSelection: DbResultSelection;
  /**
   * Execute-many: when non-empty the statement runs once per set, in order,
   * inside the batch's transaction, and `parameters` must be empty. Each set
   * binds the statement's placeholders the way `parameters` would. Only
   * `execute` and `returning` statements take sets. The result sums
   * `rowsAffected` and concatenates returned rows in set order. At most
   * `maxParameterSets` sets.
   */
  parameterSets: DbParameterSet[];
}

/** One row of binds for an execute-many statement (`parameterSets`). */
export interface DbParameterSet {
  /** Positional bind values, one per placeholder. */
  values: DbValue[];
}

/** Guest statement batch for `GuestDatabase.execute`; runs atomically. */
export interface ExecuteRequest {
  /** Caller-chosen idempotency key. */
  operationId: string;
  /** SHA-256 hex of the idempotency-relevant request; empty when omitted. */
  requestHash: string;
  /** Statements in execution order; at most `maxStatements`. */
  statements: DbStatement[];
  /** Deadline hint; `0` means none. */
  deadlineUnixMs: number;
}

/** Byte span in the exact canonical SQL string a proof is bound to. */
export interface SqlSpan {
  /** Inclusive start byte offset. */
  start: number;
  /** Exclusive end byte offset. */
  end: number;
}

/** One TEXT expression the adapter must collate bytewise (`COLLATE "C"`). */
export interface TextCollateSite {
  /** Identifier or string-literal span in canonical SQL. */
  span: SqlSpan;
}

/** One INTEGER arithmetic expression that must not wrap or error on overflow. */
export interface IntegerArithSite {
  /** Full expression span (`a + b` or `abs(n)`). */
  full: SqlSpan;
  /** Left operand (or `abs` argument). */
  lhs: SqlSpan;
  /** Right operand (`abs` repeats `lhs`). */
  rhs: SqlSpan;
  /** Operator. */
  kind: IntegerArithKind;
}

/** Physical table/column access used for authorization. */
export interface PhysicalAccess {
  /** Physical table name. */
  table: string;
  /** Empty = table presence only; "*" = projection wildcard. */
  column: string;
}

/** Destination assignment `lhs = rhs` (INSERT, UPDATE, ...). */
export interface ResolvedAssignment {
  /** Target table. */
  table: string;
  /** Target column. */
  column: string;
  /** Declared column type. */
  dest: ResolvedSqlType;
  /** Resolved type of the assigned expression. */
  source: ResolvedSqlType;
}

/** Column name paired with its resolved type. */
export interface NamedSqlType {
  /** Column name. */
  name: string;
  /** Resolved type. */
  sqlType: ResolvedSqlType;
}

/** `REFERENCES` target of one column. */
export interface ColumnReference {
  /** Referenced table. */
  refTable: string;
  /** Referenced columns. */
  refColumns: string[];
}

/** Per-column `REFERENCES` slot in `CreateTableSchema`. */
export type OptionalColumnReference =
  | { kind: "none" } // Column has no reference.
  | { kind: "some"; value: ColumnReference }; // Column references another table.

/** Table-level `FOREIGN KEY` constraint. */
export interface ForeignKeyConstraint {
  /** Local columns. */
  columns: string[];
  /** Referenced table. */
  refTable: string;
  /** Referenced columns. */
  refColumns: string[];
}

/** One table-level constraint. */
export type TableConstraint =
  | { kind: "primaryKey"; value: string[] } // `PRIMARY KEY (...)` columns.
  | { kind: "unique"; value: string[] } // `UNIQUE (...)` columns.
  | { kind: "check"; value: string } // `CHECK (...)` expression text.
  | { kind: "foreignKey"; value: ForeignKeyConstraint }; // `FOREIGN KEY (...) REFERENCES ...`.

/** Parsed `CREATE TABLE` (canonical SQL v1). Per-column lists align with `columns`. */
export interface CreateTableSchema {
  /** Table name. */
  table: string;
  /** Columns with resolved types, in order. */
  columns: NamedSqlType[];
  /** `INTEGER PRIMARY KEY AUTOINCREMENT` column; empty when none. */
  identityColumn: string;
  /** Per-column NOT NULL flags. */
  columnNotNull: boolean[];
  /** Per-column UNIQUE flags. */
  columnUnique: boolean[];
  /** Per-column PRIMARY KEY flags. */
  columnPrimaryKey: boolean[];
  /** Per-column DEFAULT expression text; empty when none. */
  columnDefaults: string[];
  /** Per-column CHECK expression text; empty when none. */
  columnChecks: string[];
  /** Per-column REFERENCES targets. */
  columnReferences: OptionalColumnReference[];
  /** Table-level constraints, in order. */
  tableConstraints: TableConstraint[];
}

/** `CREATE TABLE` action with its durable fingerprint. */
export interface SchemaCreate {
  /** Parsed table schema. */
  schema: CreateTableSchema;
  /** Structured schema fingerprint (hex SHA-256). */
  fingerprint: string;
  /** True when the catalog already holds this exact fingerprint. */
  noop: boolean;
}

/** CREATE/DROP action recorded on a proof. */
export type SchemaAction =
  | { kind: "none" } // Not DDL.
  | { kind: "create"; value: SchemaCreate } // `CREATE TABLE`.
  | { kind: "drop"; value: string }; // `DROP TABLE` of the named table.

/** Host-produced typed proof bound to one exact canonical statement. */
export interface ResolvedStatement {
  /** SHA-256 hex of the exact canonical SQL this proof claims. */
  statementHash: string;
  /** SELECT / RETURNING / VALUES output columns in order. */
  outputColumns: NamedSqlType[];
  /** Physical tables/columns referenced (authorization). */
  physicalAccesses: PhysicalAccess[];
  /** Mutation destination assignments. */
  assignments: ResolvedAssignment[];
  /** TEXT expression spans needing bytewise collation. */
  textCollateSites: TextCollateSite[];
  /** INTEGER overflow sites (`+` `-` `*` `abs`). */
  integerArithSites: IntegerArithSite[];
  /** Function names invoked (folded), for authorization. */
  functions: string[];
  /** DDL action + fingerprint. */
  schemaAction: SchemaAction;
}

/** Replay receipt the host asks the adapter to persist with the batch. */
export interface AdapterReceipt {
  /** Guest statement count inside the receipt wrap (excluding host prune/select). */
  guestLen: number;
  /** Guest `requestHash` compared on replay. */
  guestHash: string;
}

/** One host-lowered statement with its proof. */
export interface AdapterStatement {
  /** Canonical SQL text. */
  sql: string;
  /** Positional bind values. */
  parameters: DbValue[];
  /** Statement classification. */
  kind: DbStatementKind;
  /** Row cap for queries; `0` means adapter default. */
  maxRows: number;
  /** Which outcome parts to return. */
  resultSelection: DbResultSelection;
  /** Typed proof bound to `sql`. */
  proof: ResolvedStatement;
  /**
   * Execute-many bind sets, as `DbStatement.parameterSets`. The proof covers
   * every set: each set binds the same type at each position, or NULL.
   */
  parameterSets: DbParameterSet[];
}

/** Host -> adapter batch: proven statements plus isolation and receipt. */
export interface AdapterExecuteRequest {
  /** Host-chosen idempotency key. */
  operationId: string;
  /** SHA-256 hex of the idempotency-relevant request. */
  requestHash: string;
  /** Statements in execution order. */
  statements: AdapterStatement[];
  /** Deadline hint; `0` means none. */
  deadlineUnixMs: number;
  /** Transaction isolation the adapter must realize. */
  isolation: IsolationReq;
  /** Replay receipt to persist; zero/empty when not required. */
  receipt: AdapterReceipt;
  /**
   * Wake-up hints to publish when this request's transaction commits. Sent
   * only to a session that advertises `nativeSubscriptions`; an adapter
   * that does not advertise it ignores them. At most
   * `maxCommitNoticesPerRequest` entries.
   */
  commitNotices: DbCommitNotice[];
  /**
   * Named, transaction-scoped locks the adapter takes before the request's
   * first statement and holds until its transaction ends (the request's own
   * transaction, or the open transaction an `executeOnHandle` runs in). The
   * adapter takes them in one fixed order, ascending by engine lock key, so
   * the locks of one request never wait on each other in a cycle. A handle
   * keeps the locks its earlier requests took, so handles that take locks
   * over several requests can still deadlock.
   * A wait is bounded by the request's deadline; a deadlock is a confirmed
   * abort (`transactionAborted`). A lock gives exclusion only: it never
   * refreshes a snapshot the transaction already took. Every adapter honours
   * them: one with `nativeTransactionLocks` maps each name to an engine lock,
   * and a single-writer engine meets them with its writer lock. Refused with
   * `invalidParams` on a read view or snapshot. Each name is 1 to
   * `maxTxnLockNameBytes` bytes of `a`-`z`, `0`-`9`, `_`, `-`, `.` and `:`,
   * starting with a letter; at most `maxTxnLocksPerRequest` names, no
   * repeats. Host requests only: guest batches carry none.
   */
  locks: string[];
  /**
   * Zero-based indexes of `statements` that are skip-locked claims. Each is
   * an `UPDATE` of one table whose `WHERE` starts with
   * `<column> IN (SELECT <column> FROM <same table> ...)`: the subquery
   * chooses candidates and the update claims them in one statement. An
   * adapter with `skipLockedClaims` makes the subquery pass over rows another
   * open transaction holds (PostgreSQL `FOR UPDATE SKIP LOCKED`) instead of
   * waiting for them; any other adapter runs the statement as written, which
   * is still one atomic choose-and-claim. A claim may therefore find nothing
   * while a held candidate's holder is still deciding; the caller tries
   * again later. Each index is below the statement count, no repeats, at
   * most `maxTxnLocksPerRequest` entries.
   */
  skipLockedStatements: number[];
}

/**
 * One post-commit wake-up hint carried by an `AdapterExecuteRequest`.
 *
 * The adapter publishes `channel` to every subscriber of this unit when the
 * request's transaction commits, and only if at least one of `statements`
 * changed a row. Nothing is published for a transaction that rolls back.
 * Subscribers of one channel see one hint per commit at most, and hints
 * from one commit may fold together; they are never a message log.
 */
export interface DbCommitNotice {
  /**
   * Channel name: 1 to 32 bytes of `a`-`z`, `0`-`9` and `_`, starting with a
   * letter. The adapter maps it to an engine channel of its own.
   */
  channel: string;
  /**
   * Zero-based indexes into the request's `statements` whose changed rows
   * fire the hint. Each index is below the statement count.
   */
  statements: number[];
}

/** Success payload of `AdapterDatabaseSession.subscribe`. */
export interface DbSubscription {
  /** Opaque adapter-chosen id, valid only on the session that opened it. */
  id: string;
}

/** Result union of `AdapterDatabaseSession.subscribe`. */
export type DbSubscriptionReply =
  | { kind: "ok"; value: DbSubscription } // Success: the subscription, already listening.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Success payload of `AdapterDatabaseSession.awaitNotifications`. */
export interface DbNotifications {
  /**
   * Subscribed channels published by another process's commit since the
   * previous answer, each at most once, in any order. Empty when the wait
   * ended with nothing to report.
   */
  channels: string[];
  /**
   * True when the adapter may have missed hints since the previous answer
   * (its listener connection was lost and has been re-established). The
   * subscriber then re-reads everything it waits on, as at start.
   */
  resynced: boolean;
}

/** Result union of `AdapterDatabaseSession.awaitNotifications`. */
export type DbNotificationsReply =
  | { kind: "ok"; value: DbNotifications } // Success: hints since the previous answer.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Outcome of one statement. */
export interface StatementResult {
  /** Result rows (empty unless `rows` selected). */
  rows: DbRow[];
  /** Result column descriptors. */
  columns: DbColumn[];
  /** Rows changed by a mutation. */
  rowsAffected: number;
}

/** Engine timing on `ExecuteReply`. */
export interface DbTiming {
  /** Monotonic duration of this handler attempt (microseconds). */
  attemptElapsedUs: number;
  /** Engine-reported SQL/transaction time when available (`0` = omitted). */
  dbExecutionUs: number;
  /** How `dbExecutionUs` was measured. */
  dbTimingSource: string;
}

/** Success payload of `execute`. */
export interface ExecuteReply {
  /** Echo of the request `operationId`. */
  operationId: string;
  /** Per-statement results in request order. */
  statements: StatementResult[];
  /** Engine timing. */
  timing: DbTiming;
}

/** Result union of `execute`. */
export type ExecuteResultReply =
  | { kind: "ok"; value: ExecuteReply } // Success: statement results.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** First frame of a streamed execute reply: what the reply is about. */
export interface ExecuteStreamHead {
  /** Echo of the request `operationId`. */
  operationId: string;
  /** Number of `statement` frames that follow, one per request statement. */
  statementCount: number;
}

/**
 * Opens one statement result inside a streamed execute reply. Its rows, if
 * any, follow in `rows` frames until the next `statement`, `end` or `err`.
 */
export interface ExecuteStreamStatement {
  /** Request statement index, `0`-based and increasing by one per frame. */
  index: number;
  /** Result column descriptors. */
  columns: DbColumn[];
  /** Rows changed by a mutation. */
  rowsAffected: number;
}

/**
 * One frame of a streamed execute reply (`executeStreamed`). Frames are
 * consecutive unpacked single-segment Cap'n Proto messages, each at most
 * `maxScalarBytes` unless it carries one row that alone exceeds it. The
 * sequence is `head`, then for each statement `statement` followed by its
 * `rows` frames in order, then `end`; `err` ends the sequence early.
 */
export type ExecuteStreamFrame =
  | { kind: "head"; value: ExecuteStreamHead } // First frame.
  | { kind: "statement"; value: ExecuteStreamStatement } // Opens the next statement result.
  | { kind: "rows"; value: DbRow[] } // Rows of the open statement, in order.
  | { kind: "end"; value: DbTiming } // Last frame: the batch committed; engine timing.
  | { kind: "err"; value: PluginError }; // Last frame: the batch failed; `code` is a `PluginErrorCode` wire string.

/**
 * Result union of `executeStreamed`. The frames (`ExecuteStreamFrame`) travel
 * inline when they fit one scalar, otherwise as a transferred byte stream in
 * `maxStreamWindowBytes` windows. The adapter counts the reply against
 * `maxStreamedResultBytes` and `maxStreamedResultRows` before it commits, so
 * results still fail closed and are never truncated.
 */
export type ExecuteStreamReply =
  | { kind: "inline"; value: Uint8Array } // Success: every frame, concatenated, at most `maxScalarBytes`.
  | { kind: "stream"; value: ByteSource } // Success: the frames as a byte stream.
  | { kind: "err"; value: PluginError }; // Typed failure before any frame; `code` is a `PluginErrorCode` wire string.

/**
 * Semantic SQL-contract advertisement. Diagnostic engine identity is not
 * part of the capability plane — see `DbBootstrap`.
 */
export interface DbCapabilities {
  /** Bookclerk SQL contract version. */
  sqlContractVersion: number;
  /** Guest can run a bounded statement list as one SQL transaction. */
  atomicBatch: boolean;
  /** Guest SQL supports `RETURNING`. */
  returning: boolean;
  /** Guest reports `rowsAffected`. */
  affectedRows: boolean;
  /** Guest versions schema with a `bookclerk_schema_migrations` table. */
  schemaMigrations: boolean;
  /** Guest honors RPC/session cancellation. */
  cancellation: boolean;
  /** Guest can fill `DbTiming.dbExecutionUs`. Not a host connect minimum. */
  timing: boolean;
  /** Maximum bound parameters per statement. */
  maxBinds: number;
  /** Maximum statements in one atomic batch. */
  maxStatements: number;
  /** Maximum rows a query statement may return. */
  maxResultRows: number;
  /** Maximum UTF-8 bytes of SQL plus binds per statement. */
  maxPayloadBytes: number;
  /** Maximum encoded bytes of one statement's result rows. */
  maxResultBytes: number;
  /** Maximum UTF-8 / blob bytes of one result cell. */
  maxCellBytes: number;
  /** Maximum encoded bytes of one `ExecuteRequest`. */
  maxRequestBytes: number;
  /** Maximum encoded bytes of one `ExecuteReply`. */
  maxAtomicResultBytes: number;
  /**
   * Append-only. Adapter can open additional isolated sessions
   * for plugin-owned database bindings (per-binding file / schema / database).
   */
  pluginDatabases: boolean;
  /**
   * Maximum arguments in one physical function call after adapter hiding
   * (nested min / max / coalesce). Portable json_object is already ≤ 32
   * arguments (16 pairs). `0` is unspecified.
   */
  maxFunctionArgs: number;
  /** Maximum columns in one CREATE TABLE / result row. `0` is unspecified. */
  maxSchemaColumns: number;
  /**
   * Maximum UTF-8 bytes of a BookclerkSQL LIKE pattern value (literals and
   * TEXT binds). Adapters that expand LIKE into GLOB must advertise a
   * conservative value that still fits the physical pattern cap. `0` is
   * unspecified.
   */
  maxPatternBytes: number;
  /**
   * Retired in BookclerkSQL v2: hosts no longer read it, and adapters send
   * `0`. It bounded the lowered SQL of an engine with a physical
   * statement-length cap. The ordinal stays reserved.
   */
  maxLoweredStatementBytes: number;
  /**
   * Adapter can expose one stable logical database state while the host
   * reads schema, rows, and identity.
   */
  consistentBackupRead: boolean;
  /**
   * Adapter can destructively replace one logical database unit so an
   * ordinary restore failure does not leave that unit partially replaced.
   */
  atomicUnitRestore: boolean;
  /**
   * Maximum encoded bytes of one `ExecuteReply` answered through
   * `executeStreamed` (the sum of its frames' statement results). `0` means
   * the adapter does not stream and callers stay under the inline caps.
   * When set it is at least `maxAtomicResultBytes`.
   */
  maxStreamedResultBytes: number;
  /**
   * Maximum rows one statement may return through `executeStreamed`. `0`
   * means the adapter does not stream. When set it is at least
   * `maxResultRows`.
   */
  maxStreamedResultRows: number;
  /**
   * The session publishes `commitNotices` when their transaction commits and
   * serves `subscribe` / `awaitNotifications` / `unsubscribe` (post-commit
   * wake-up hints across processes, such as PostgreSQL `LISTEN`/`NOTIFY`).
   * Hints never replace reading the database: a subscriber still re-reads on
   * start, on `resynced` and on a slow safety sweep.
   */
  nativeSubscriptions: boolean;
  /**
   * Most snapshot and transaction handles one `AdapterDatabaseSession` may
   * hold open at once (`openSnapshot`, `beginTransaction`). `0` means the
   * adapter offers no handles; a BookclerkSQL v2 adapter offers at least 2.
   */
  maxSessionHandles: number;
  /**
   * Longest lifetime, in milliseconds, `beginTransaction` accepts. A request
   * for more is clamped to it. `0` means the adapter offers no read-write
   * transactions.
   */
  maxTransactionMillis: number;
  /**
   * Longest lifetime, in milliseconds, `openSnapshot` accepts. A request for
   * more is clamped to it. `0` means the adapter offers no snapshots.
   */
  maxSnapshotMillis: number;
  /**
   * Most snapshot and transaction handles open at once across every session
   * of this adapter process. A begin past it waits for one to close, within
   * the begin's lifetime, then fails with `unavailable`. `0` means the
   * adapter offers no handles.
   */
  maxAdapterHandles: number;
  /**
   * Most parameter sets one execute-many statement may carry
   * (`DbStatement.parameterSets`). `0` means the adapter takes no
   * execute-many statements. Each set is still held to `maxBinds` and
   * `maxPayloadBytes`, and the whole request to `maxRequestBytes`.
   */
  maxParameterSets: number;
  /**
   * The adapter lowers a qualifying execute-many `INSERT` to fewer physical
   * statements (multi-row `INSERT`) instead of one per set. Results are the
   * same either way; this only advertises the acceleration.
   */
  bulkInsert: boolean;
  /**
   * The adapter maps `AdapterExecuteRequest.locks` to engine locks
   * (PostgreSQL `pg_advisory_xact_lock`), so transactions that name
   * different locks still write at the same time. Without it the adapter
   * meets every lock with its single writer lock. Locks are honoured either
   * way; this only advertises how.
   */
  nativeTransactionLocks: boolean;
  /**
   * The adapter lowers `AdapterExecuteRequest.skipLockedStatements` so a
   * claim passes over candidates another transaction holds (PostgreSQL
   * `FOR UPDATE SKIP LOCKED`). Without it the claim runs as written, under
   * the engine's own row or writer locks. Results are correct either way;
   * this only advertises the optimization.
   */
  skipLockedClaims: boolean;
}

/** Result union of `AdapterDatabaseSession.bootstrap`. */
export type DbBootstrapReply =
  | { kind: "ok"; value: DbBootstrap } // Success: bootstrap metadata.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Bootstrap-only diagnostic metadata (not a capability). */
export interface DbBootstrap {
  /**
   * Diagnostic physical engine name. Hosts must not admit or generate SQL
   * from this value. Any string is valid.
   */
  engine: string;
}

/** Result union of `AdapterDatabaseSession.capabilities`. */
export type DbCapabilitiesReply =
  | { kind: "ok"; value: DbCapabilities } // Success: capability advertisement.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** `databaseAdapter` entrypoint (`Entrypoints.databaseAdapter`). */
export interface Database {
  /**
   * Open one adapter session (capability negotiation + typed execute).
   *
   * @returns {@link AdapterSessionReply}
   */
  openSession(): Promise<AdapterSessionReply>;
  /**
   * Physically drop one provisioned binding unit (`unitRef` is adapter-owned).
   *
   * @param unitRef - Adapter-native unit (sqlite path or postgres database).
   * @returns {@link EmptyReply}
   */
  dropUnit(unitRef: string): Promise<EmptyReply>;
}

/**
 * Adapter-private identity high-water (sqlite_sequence / bookclerk_identity).
 * Column names live in the canonical backup schema, not this catalog.
 */
export interface IdentityHighWater {
  /** Table whose identity column the mark belongs to. */
  table: string;
  /** Highest generated or stored value that must not be reused. */
  last: bigint;
}

/** Result union of `AdapterDatabaseSession.exportIdentity`. */
export type IdentityExportReply =
  | { kind: "ok"; value: IdentityHighWater[] } // Success: identity high-water rows.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Handle to an adapter-held read view, snapshot, transaction or staged unit,
 * from `AdapterDatabaseSession.openReadView` / `openSnapshot` /
 * `beginTransaction` / `openStagedUnit`.
 */
export interface DbUnitHandle {
  /**
   * Opaque, unguessable adapter-chosen id, valid only on the session that
   * opened it and only while the handle is open. 1 to 128 bytes of ASCII
   * letters, digits, `-`, `_`, `.` or `:`; the host refuses any other id.
   */
  id: string;
  /**
   * Staged units only: true when `commitStagedUnit` replaces the live unit
   * under its existing identity; false when it answers a new `unitRef` the
   * host must rebind to. Always false for read views, snapshots and
   * transactions.
   */
  replacesInPlace: boolean;
}

/**
 * Result union of `AdapterDatabaseSession.openReadView` / `openSnapshot` /
 * `beginTransaction` / `openStagedUnit`.
 */
export type DbUnitHandleReply =
  | { kind: "ok"; value: DbUnitHandle } // Success: the opened handle.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Outcome of `AdapterDatabaseSession.commitStagedUnit`. */
export interface StagedUnitCommit {
  /**
   * Empty when the staged unit replaced the live unit in place; otherwise the
   * adapter-native identity of the new unit (the old one is left untouched
   * for the host to drop after it rebinds).
   */
  unitRef: string;
}

/** Result union of `AdapterDatabaseSession.commitStagedUnit`. */
export type StagedUnitCommitReply =
  | { kind: "ok"; value: StagedUnitCommit } // Success: where the restored unit now lives.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Result union of `AdapterDatabaseSession.listUserRelations`. */
export type UserRelationsReply =
  | { kind: "ok"; value: string[] } // Success: user relation names.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/** Host ↔ database adapter plugin. Capability negotiation + typed execute only. */
export interface AdapterDatabaseSession {
  /**
   * Semantic SQL-contract advertisement for this session.
   *
   * @returns {@link DbCapabilitiesReply}
   */
  capabilities(): Promise<DbCapabilitiesReply>;
  /**
   * Canonical SQL + required structured proofs (not JSON).
   *
   * @param request - Proven statements plus isolation and receipt.
   * @returns {@link ExecuteResultReply}
   */
  execute(request: AdapterExecuteRequest): Promise<ExecuteResultReply>;
  /**
   * Release the session; further calls fail.
   *
   * @returns {@link EmptyReply}
   */
  close(): Promise<EmptyReply>;
  /**
   * Bootstrap-only SeaORM proxy metadata (not part of DbCapabilities).
   *
   * @returns {@link DbBootstrapReply}
   */
  bootstrap(): Promise<DbBootstrapReply>;
  /**
   * Snapshot/identity/restore primitives (not a SQL dialect API).
   *
   * @returns {@link IdentityExportReply}
   */
  exportIdentity(): Promise<IdentityExportReply>;
  /**
   * Restore identity high-water marks captured by `exportIdentity`.
   *
   * @param rows - High-water rows to apply.
   * @returns {@link EmptyReply}
   */
  importIdentity(rows: IdentityHighWater[]): Promise<EmptyReply>;
  /**
   * Names of user relations present in the logical database unit.
   *
   * @returns {@link UserRelationsReply}
   */
  listUserRelations(): Promise<UserRelationsReply>;
  /**
   * Enter restore mode for one logical unit (`atomicUnitRestore`).
   *
   * @returns {@link EmptyReply}
   */
  prepareUnitRestore(): Promise<EmptyReply>;
  /**
   * Drop the named user relations during restore.
   *
   * @param names - Relation names from `listUserRelations`.
   * @returns {@link EmptyReply}
   */
  dropUserRelations(names: string[]): Promise<EmptyReply>;
  /**
   * Verify constraints hold after restore rows were written.
   *
   * @returns {@link EmptyReply}
   */
  assertRestoreConstraints(): Promise<EmptyReply>;
  /**
   * `execute` whose reply is framed (`ExecuteStreamFrame`) and counted against
   * `maxStreamedResultBytes` / `maxStreamedResultRows` instead of the inline
   * caps. One transaction, one snapshot; `unsupported` when the adapter
   * advertises no streamed budget.
   *
   * @param request - Proven statements plus isolation and receipt.
   * @returns {@link ExecuteStreamReply}
   */
  executeStreamed(request: AdapterExecuteRequest): Promise<ExecuteStreamReply>;
  /**
   * Open one consistent, read-only view of this unit for backup capture.
   * Every read through `executeOnHandle` and `exportHandleIdentity` sees the
   * same point in time; the adapter realizes it its own way (a read
   * transaction, an exported copy). `unsupported` unless the adapter
   * advertises `consistentBackupRead`.
   *
   * @returns {@link DbUnitHandleReply}
   */
  openReadView(): Promise<DbUnitHandleReply>;
  /**
   * Open a fresh, empty staging unit beside the live one for restore. Writes
   * through `executeOnHandle` land only in the staging unit until
   * `commitStagedUnit`; the live unit is untouched until then. `unsupported`
   * unless the adapter advertises `atomicUnitRestore`.
   *
   * @returns {@link DbUnitHandleReply}
   */
  openStagedUnit(): Promise<DbUnitHandleReply>;
  /**
   * Run one atomic batch on a read view or snapshot (reads only), inside an
   * open transaction (no commit of its own), or on a staged unit.
   *
   * @param handle - `DbUnitHandle.id` from this session.
   * @param request - Proven statements plus isolation and receipt.
   * @returns {@link ExecuteResultReply}
   */
  executeOnHandle(handle: string, request: AdapterExecuteRequest): Promise<ExecuteResultReply>;
  /**
   * Identity high-water marks as the handle sees them.
   *
   * @param handle - `DbUnitHandle.id` from this session.
   * @returns {@link IdentityExportReply}
   */
  exportHandleIdentity(handle: string): Promise<IdentityExportReply>;
  /**
   * Apply identity high-water marks to a staged unit.
   *
   * @param handle - Staged `DbUnitHandle.id` from this session.
   * @param rows - High-water rows to apply.
   * @returns {@link EmptyReply}
   */
  importHandleIdentity(handle: string, rows: IdentityHighWater[]): Promise<EmptyReply>;
  /**
   * Fail unless every constraint of the staged unit holds.
   *
   * @param handle - Staged `DbUnitHandle.id` from this session.
   * @returns {@link EmptyReply}
   */
  assertHandleConstraints(handle: string): Promise<EmptyReply>;
  /**
   * Atomically make the staged unit the live unit: afterwards either the
   * whole restored unit is live or the old one still is. Closes the handle.
   *
   * @param handle - Staged `DbUnitHandle.id` from this session.
   * @returns {@link StagedUnitCommitReply}
   */
  commitStagedUnit(handle: string): Promise<StagedUnitCommitReply>;
  /**
   * Release a read view, a snapshot or a transaction (rolling it back), or
   * discard an uncommitted staged unit. Unknown or already-closed handles
   * are success.
   *
   * @param handle - `DbUnitHandle.id` from this session.
   * @returns {@link EmptyReply}
   */
  closeHandle(handle: string): Promise<EmptyReply>;
  /**
   * Start listening for commit hints on `channels` of this unit. Answers
   * once the listener is active, so a subscriber that reads the database
   * after this returns misses no commit that follows its read. `unsupported`
   * unless the session advertises `nativeSubscriptions`.
   *
   * @param channels - 1 to `maxSubscriptionChannels` channel names.
   * @returns {@link DbSubscriptionReply}
   */
  subscribe(channels: string[]): Promise<DbSubscriptionReply>;
  /**
   * Wait up to `waitMs` (at most `maxNotificationWaitMs`) for hints on a
   * subscription, answering at once when some are pending. Hints that arrive
   * between two calls fold into the next answer. One call at a time per
   * subscription.
   *
   * @param subscription - `DbSubscription.id` from this session.
   * @param waitMs - Longest wait in milliseconds; `0` answers at once.
   * @returns {@link DbNotificationsReply}
   */
  awaitNotifications(subscription: string, waitMs: number): Promise<DbNotificationsReply>;
  /**
   * Stop a subscription. Unknown or already-stopped ids are success.
   *
   * @param subscription - `DbSubscription.id` from this session.
   * @returns {@link EmptyReply}
   */
  unsubscribe(subscription: string): Promise<EmptyReply>;
  /**
   * Open a read-only snapshot: every batch through `executeOnHandle` sees
   * the one point in time fixed before this call returns, and anything but
   * a `SELECT` is refused. The adapter ends the snapshot itself when its
   * lifetime passes. `unsupported` when `maxSnapshotMillis` is `0`;
   * `unavailable` when the session or adapter handle budget stays full.
   *
   * @param lifetimeMillis - Requested lifetime; `0` means 30 s; clamped to `maxSnapshotMillis`.
   * @returns {@link DbUnitHandleReply}
   */
  openSnapshot(lifetimeMillis: number): Promise<DbUnitHandleReply>;
  /**
   * Begin a serializable read-write transaction pinned to one connection.
   * Batches through `executeOnHandle` run in order inside it; nothing is
   * visible to others until `commitTransaction`. When the lifetime passes
   * before commit is sent, the adapter cancels running work, rolls back and
   * refuses further calls (a commit already sent may still finish after the
   * lifetime, so elapsed time alone does not prove a rollback).
   * `unsupported` when `maxTransactionMillis` is `0`; `unavailable` or
   * `deadline_exceeded` when no connection or writer frees up within the
   * lifetime.
   *
   * @param lifetimeMillis - Requested lifetime; `0` means 2 s; clamped to `maxTransactionMillis`.
   * @param label - Host operation name, for the adapter's logs only.
   * @returns {@link DbUnitHandleReply}
   */
  beginTransaction(lifetimeMillis: number, label: string): Promise<DbUnitHandleReply>;
  /**
   * Commit a transaction and close its handle. `ok` means committed;
   * `outcome_unknown` means commit was sent without confirmation (also an
   * absent result or an error whose code is not an ABI error code);
   * `transaction_aborted` means a retryable confirmed rollback; any other
   * ABI error code means a confirmed rollback of this commit. A handle the adapter no longer holds answers
   * `not_found`, which says nothing about an earlier commit of that handle
   * (its reply may have been lost after the engine committed), so it never
   * resolves an earlier `outcome_unknown`: the caller reconciles that from
   * its own receipt.
   *
   * @param handle - Transaction `DbUnitHandle.id` from this session.
   * @returns {@link EmptyReply}
   */
  commitTransaction(handle: string): Promise<EmptyReply>;
  /**
   * Roll a transaction back and close its handle. An unknown, expired or
   * already-closed transaction is success.
   *
   * @param handle - Transaction `DbUnitHandle.id` from this session.
   * @returns {@link EmptyReply}
   */
  rollbackTransaction(handle: string): Promise<EmptyReply>;
}

/**
 * Host-granted SQL for job plugin authors. SDK `DatabaseBinding` mirrors the
 * Cloudflare Workers D1 surface (`prepare`/`bind`/`run`/`first`/`all`/`raw`,
 * `batch`, `exec`) over this typed `execute` transport; wire types stay Cap'n
 * `ExecuteRequest`/`ExecuteReply`.
 */
export interface GuestDatabase {
  /**
   * Run one typed statement batch.
   *
   * @param request - Statements, binds, and deadline.
   * @returns {@link ExecuteResultReply}
   */
  execute(request: ExecuteRequest): Promise<ExecuteResultReply>;
  /**
   * Release the session; further calls fail.
   *
   * @returns {@link EmptyReply}
   */
  close(): Promise<EmptyReply>;
  /**
   * Negotiated limits of this session, so guests size requests and reads
   * before sending instead of discovering caps from errors.
   *
   * @returns {@link DbCapabilitiesReply}
   */
  limits(): Promise<DbCapabilitiesReply>;
  /**
   * `execute` whose reply is framed (`ExecuteStreamFrame`) and counted against
   * the session's `maxStreamedResultBytes` / `maxStreamedResultRows`, so a
   * result past the inline caps still arrives whole. `unsupported` when the
   * session advertises no streamed budget.
   *
   * @param request - Statements, binds, and deadline.
   * @returns {@link ExecuteStreamReply}
   */
  executeStreamed(request: ExecuteRequest): Promise<ExecuteStreamReply>;
}

/**
 * One already-separated BookclerkSQL operation in a plugin-owned migration.
 * `schema` is admitted DDL; `data` is admitted DML. There is no native SQL
 * escape hatch.
 */
export type PluginMigrationOp =
  | { kind: "schema"; value: string } // Admitted DDL statement text.
  | { kind: "data"; value: string }; // Admitted DML statement text.

/**
 * One plugin-owned migration application. `id` is an opaque plugin-chosen
 * stable identity (name, UUID, timestamp-like string, or digits-as-text).
 * Bookclerk assigns no order, version, or predecessor meaning to `id`.
 * Registration order is the forward sequence.
 */
export interface PluginMigration {
  /** Opaque plugin-chosen stable identity. */
  id: string;
  /** Operations in forward order; at most `maxPluginMigrationOps`. */
  operations: PluginMigrationOp[];
}

/** Success payload of `PluginWorker.databaseMigrations`. */
export interface PluginMigrationsOk {
  /**
   * At most `maxListPage` entries; aggregate id+SQL bytes at most
   * `maxPluginMigrationRegistrationBytes`; total operations at most
   * `maxPluginMigrationTotalOps`.
   */
  migrations: PluginMigration[];
}

/** Result union of `PluginWorker.databaseMigrations`. */
export type PluginMigrationsReply =
  | { kind: "ok"; value: PluginMigrationsOk } // Success: ordered migration sequence.
  | { kind: "err"; value: PluginError }; // Typed failure; `code` is a `PluginErrorCode` wire string.

/**
 * Plugin bootstrap capability: the guest's root object (Workers `default`
 * export analogue). `describe()` first; `open()` once per invocation.
 */
export interface PluginWorker {
  /**
   * Identity, ABI version, negotiated features, and typed capabilities.
   *
   * @returns {@link DescribeReply}
   */
  describe(): Promise<DescribeReply>;
  /**
   * Open the exported entrypoints for one invocation with host-granted
   * bindings. Entrypoints the manifest does not export are null.
   *
   * @param invocation - Host-issued invocation identity.
   * @param bindings - Granted `env` bindings.
   * @returns {@link EntrypointsReply}
   */
  open(invocation: Invocation, bindings: Bindings): Promise<EntrypointsReply>;
  /**
   * Flush and release resources before the process exits.
   *
   * @returns {@link EmptyReply}
   */
  shutdown(): Promise<EmptyReply>;
  /**
   * Complete ordered plugin-owned migration sequence for one named binding.
   * The host calls this before `open` while provisioning `[[databases]]`
   * (a binding must be migrated before any `Bindings.databases` session is
   * handed out). Empty list means the binding has no plugin-owned migrations.
   * Bounded by `maxListPage` / `maxPluginMigrationOps` /
   * `maxPluginMigrationTotalOps` / `maxScalarBytes` /
   * `maxPluginMigrationRegistrationBytes`.
   *
   * @param binding - Binding name from `plugin.toml`.
   * @returns {@link PluginMigrationsReply}
   */
  databaseMigrations(binding: string): Promise<PluginMigrationsReply>;
}
