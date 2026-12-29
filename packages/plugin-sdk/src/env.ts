/**
 * Workerd runtime binding surfaces available on the guest `env`.
 *
 * These are runtime capability shapes (they carry functions), not wire DTOs,
 * so they live here rather than in the generated `generated.ts` projection.
 * `bookclerk-plugin types` writes a precise `Env` interface for one
 * `plugin.toml` in terms of these types.
 */

import type { ActivityBinding, PatronsBinding } from "./activity.js";
import type { DiscoverBinding, LibraryBinding } from "./library.js";
import type { DatabaseBinding } from "./db-execute.js";
import type { OriginBinding } from "./origin.js";
import type {
  AiTextRole,
  EventReadPage,
  NetworkGrant,
  NotificationAlertAction,
  NotificationField,
  NotifyRaised,
  NotifyRecipientResult,
  NotifyReportKind,
  NotifyReported,
  NotifySendState,
  PluginEvent,
  PublishOk,
  QueueSendOk,
} from "./generated.js";

/**
 * A message that arrived on a host-brokered socket: text as a string, binary
 * as an `ArrayBuffer` (as Workers delivers to `webSocketMessage`).
 */
export type SocketMessageData = string | ArrayBuffer;

/** A message to send on a host-brokered socket. */
export type SocketSendData = string | ArrayBuffer | ArrayBufferView;

/**
 * A heartbeat the host answers itself, like a Workers
 * `WebSocketRequestResponsePair`: when a message equal to `request` (same
 * kind, same bytes) arrives, the host sends `response` and does not wake the
 * plugin.
 */
export interface SocketAutoResponsePair {
  /** Message to match, 1 to `MAX_SOCKET_AUTO_RESPONSE_BYTES` bytes. */
  request: SocketSendData;
  /** Message to send back, 1 to `MAX_SOCKET_AUTO_RESPONSE_BYTES` bytes. */
  response: SocketSendData;
}

/**
 * Which messages from the server a heartbeat recognizes: one exact message
 * (same kind, same bytes), or a text message that is a JSON object with
 * every member of `json`, each equal, whatever other members it has.
 * Only messages of at most 256 bytes are compared.
 */
export type SocketMessageMatch = SocketSendData | { json: Record<string, unknown> };

/** Argument of {@link HostWebSocket.setHeartbeat}. */
export interface SocketHeartbeatOptions {
  /** Message the host sends at each beat. */
  message: SocketSendData;
  /**
   * Time between beats, `MIN_SOCKET_HEARTBEAT_MS` to
   * `MAX_SOCKET_HEARTBEAT_MS`. The first beat goes out at a random point of
   * the first interval.
   */
  intervalMs: number;
  /**
   * Messages that acknowledge a beat, at most
   * `MAX_SOCKET_HEARTBEAT_MATCHES`. They do not wake the plugin. When a beat
   * is due and none arrived since the last one, the host drops the
   * connection without a close message and `webSocketClose` gets code 1006.
   * Left out, no acknowledgement is expected.
   */
  acks?: SocketMessageMatch[];
  /**
   * Messages by which the server asks for a beat at once, at most
   * `MAX_SOCKET_HEARTBEAT_MATCHES`. The host answers with `message` and does
   * not wake the plugin.
   */
  requests?: SocketMessageMatch[];
}

/** Options for {@link SocketsBinding.connect}. */
export interface SocketConnectOptions {
  /**
   * Subprotocols to request (`Sec-WebSocket-Protocol`), at most 16. For a
   * `tls://` stream, the ALPN ids to offer instead (1 to 255 visible ASCII
   * bytes each).
   */
  protocols?: string[];
  /**
   * Extra request headers, at most 16. Values may be credentials; the host
   * never logs them. Handshake and hop-by-hop headers are refused. A
   * `tls://` stream takes none.
   */
  headers?: Record<string, string> | Array<[string, string]>;
  /**
   * Heartbeats the host answers without waking the plugin, at most 4. A
   * `tls://` stream takes none.
   */
  autoResponses?: SocketAutoResponsePair[];
  /**
   * Initial attachment, as {@link HostWebSocket.serializeAttachment} would
   * store it.
   */
  attachment?: unknown;
  /**
   * `tls://` only: root certificates the server's chain must end in instead
   * of Mozilla's roots, for a service that signs its endpoint with its own
   * CA. Each is DER bytes or one PEM `CERTIFICATE` block; at most
   * `MAX_SOCKET_TRUST_ANCHORS`, each at most `MAX_SOCKET_TRUST_ANCHOR_BYTES`
   * of DER.
   */
  trustAnchors?: Array<Uint8Array | string>;
  /**
   * `tls://` only: the DNS name to send as SNI and to check the server's
   * certificate against, for an endpoint dialed at one name that answers for
   * another. It must be on a `tcp` grant for the URL's port too. At most
   * `MAX_SOCKET_SERVER_NAME_BYTES`; IP addresses and `xn--` labels are
   * refused. Defaults to the URL's host.
   */
  serverName?: string;
}

/**
 * One host-brokered WebSocket, shaped like a hibernatable Workers WebSocket.
 *
 * The host holds the connection while the plugin sleeps and wakes the
 * plugin's `webSocketMessage` / `webSocketClose` handlers when something
 * arrives. The object is a handle: it carries the socket's id and the
 * attachment as it was when the handle was made, and each method is one call
 * to the host.
 */
export interface HostWebSocket {
  /** Host-minted id, stable for the socket's life and never reused. */
  readonly id: string;
  /** URL the socket was opened to, without credentials; empty in a handler. */
  readonly url: string;
  /**
   * Subprotocol the server chose (the negotiated ALPN id for a `tls://`
   * stream); empty when none or unknown.
   */
  readonly protocol: string;
  /**
   * Send one message.
   *
   * @param message - Text or bytes, at most `MAX_SOCKET_FRAME_BYTES`; bytes
   *   only on a `tls://` stream, written to it as they are.
   * @throws PluginError `not_found` when the socket has closed,
   *   `invalid_params` for text on a `tls://` stream.
   */
  send(message: SocketSendData): Promise<void>;
  /**
   * Close the socket. Closing a closed socket is not an error.
   *
   * @param code - Close code; omitted sends 1000.
   * @param reason - Close reason, at most 123 UTF-8 bytes.
   */
  close(code?: number, reason?: string): Promise<void>;
  /**
   * Replace the attachment the host keeps for this socket and hands back
   * with every message, so state survives the plugin sleeping. The value is
   * stored as JSON and must encode to at most `MAX_SOCKET_ATTACHMENT_BYTES`.
   *
   * @param value - JSON-serializable value; `null` or `undefined` clears it.
   * @throws PluginError `payload_too_large` when it does not fit.
   */
  serializeAttachment(value: unknown): Promise<void>;
  /**
   * Have the host send a message on a timer while the plugin sleeps, for a
   * server that expects heartbeats from its client. Calling it again
   * replaces the message; a heartbeat whose interval stays the same keeps
   * its timer, so a plugin can update a sequence number in the message each
   * time it handles one.
   *
   * @param heartbeat - What to send and when, or `null` to stop.
   * @throws PluginError `not_found` when the socket has closed,
   *   `invalid_params` for a `tls://` stream or a value out of range.
   */
  setHeartbeat(heartbeat: SocketHeartbeatOptions | null): Promise<void>;
  /**
   * The attachment as this handle last saw it.
   *
   * @returns The stored value, or `null` when none is set.
   */
  deserializeAttachment(): unknown;
}

/**
 * `SOCKETS` binding (`[sockets]`, renamed by `binding = "..."`): outbound
 * WebSockets, and raw TLS byte streams (`tls://host:port`), that the host
 * holds open while the plugin sleeps. Messages and closes reach the default
 * entrypoint's `webSocketMessage(ws, message)` and
 * `webSocketClose(ws, code, reason, wasClean)`. A stream's reads arrive as
 * binary messages in order (up to 64 KiB each, with no message boundaries
 * of their own), and the server ending the stream is a clean close with
 * code 1000.
 */
export interface SocketsBinding {
  /**
   * Open a socket once the handshake finishes. It belongs to the plugin
   * instance and outlives this invocation.
   *
   * @param url - `wss://` or `ws://` URL on the plugin's network grant, or
   *   `tls://host:port` (port required, nothing after it) on a TCP grant
   *   (`[capabilities.network] tcp`) for that host and port.
   * @param options - Subprotocols (ALPN ids for `tls://`), headers,
   *   heartbeats and attachment.
   * @returns The open socket.
   * @throws PluginError `forbidden` for a host outside the network grant,
   *   `limit_exceeded` when the instance already holds `MAX_SOCKETS_PER_INSTANCE`
   *   sockets.
   */
  connect(url: string, options?: SocketConnectOptions): Promise<HostWebSocket>;
  /**
   * The instance's open sockets, oldest first, for a plugin that just woke.
   *
   * @returns One handle per open socket.
   */
  getWebSockets(): Promise<HostWebSocket[]>;
  /**
   * A handle for one socket by its id, without asking the host: for a
   * plugin that keeps socket ids (in another socket's attachment, say) and
   * needs to send on or close that socket. The handle does not carry the
   * socket's URL, subprotocol or attachment (`deserializeAttachment()`
   * returns `null`); sending on a socket that has closed fails with
   * `not_found`.
   *
   * @param id - The socket's id, as `HostWebSocket.id` gave it.
   * @returns The handle.
   */
  getWebSocket(id: string): HostWebSocket;
}

/** Plain JSON object (string keys, JSON values). */
export type JsonObject = Record<string, unknown>;

/** Event a guest publishes; the host stamps id, `source`, and `accountId`. */
export type PublishEvent = Pick<PluginEvent, "eventType"> &
  Partial<Omit<PluginEvent, "eventType" | "payload">> & {
    /** Payload bytes or a JSON-serializable value encoded as UTF-8 JSON. */
    payload?: Uint8Array | JsonObject | unknown[] | string;
  };

/**
 * Where an {@link EventPublisherBinding.read} starts and which events it
 * returns. Set at most one of `after` and `since`; with neither, the read
 * starts at the oldest event the host still keeps (`[events].retention_days`).
 */
export interface EventReadOptions {
  /** Opaque cursor from an earlier page's `cursor`: resume right after it. */
  after?: string;
  /** Start at this instant (a `Date`, or UTC unix milliseconds). */
  since?: Date | number;
  /**
   * The ABI spelling of `since` (UTC unix milliseconds), as the generated
   * `EventReadRequest` names it; used when `since` is absent.
   */
  sinceUnixMs?: number;
  /**
   * Event types to return; each must be a granted `[[events.consumers]]`
   * type. Empty or omitted means every granted type.
   */
  types?: string[];
  /** Most events in the page; `0` or omitted means the host maximum. */
  limit?: number;
}

/**
 * `EVENTS` binding, present when a `[[events.producers]]` or
 * `[[events.consumers]]` entry is declared and granted. Publishing needs a
 * granted producer; reading needs a granted consumer.
 */
export interface EventPublisherBinding {
  /**
   * Publish one domain event through the host outbox.
   *
   * @param event - Event type, schema version, payload, dedup key.
   * @returns Outbox row identity (`duplicate` when the dedup key matched).
   */
  publish(event: PublishEvent): Promise<PublishOk>;

  /**
   * Read one page of past events the plugin's granted subscriptions match,
   * oldest first, to catch up after its deliveries expired.
   *
   * Pass the page's `cursor` back as `after` while `more` is true.
   * `expiredEventIds` names events in the page whose delivery to this
   * plugin expired unhandled, and `truncated` says the start was older
   * than the host keeps. Read events are not deliveries: `deliveryAttempt`
   * is `0` and `deduplicationKey` is the event id.
   *
   * @param options - Start position, types, and page size.
   * @returns One page of events and the cursor after it.
   * @throws PluginError `forbidden` for a type that is not a granted
   *   consumer, `invalid_cursor` for a cursor the host did not issue.
   */
  read(options?: EventReadOptions): Promise<EventReadPage>;

  /**
   * Whether an Administrator approved a consent scope, so the plugin can
   * turn off what it cannot do without it. Asks nothing of the host, which
   * enforces the scopes either way. `EVENTS` itself is absent when no event
   * scope was approved.
   *
   * @param scope - Scope name, such as `activity.progress.identity:read`.
   * @returns `true` when the scope is approved.
   *
   * @example
   * ```ts
   * const named = env.EVENTS?.granted("activity.progress.identity:read") ?? false;
   * ```
   */
  granted(scope: string): boolean;
}

/** Input of a text-embedding model on {@link AiBinding.run}. */
export interface AiTextEmbeddingsRequest {
  /** One text or a batch (at most `MAX_AI_EMBED_TEXTS`), none empty. */
  text: string | string[];
  /**
   * What the texts are: `document` (the default) for stored content, `query`
   * for a search query matched against documents. Some models embed the two
   * differently.
   */
  role?: AiTextRole;
}

/** Output of a text-embedding model on {@link AiBinding.run}. */
export interface AiTextEmbeddingsResponse {
  /** `[number of texts, numbers per vector]`. */
  shape: [number, number];
  /** One vector per input text, in input order. */
  data: number[][];
  /** Full name of the model that ran, also when an alias was asked for. */
  model: string;
  /**
   * Revision of the model that made the vectors. Vectors are comparable only
   * when their model and revision match, so store both beside each vector.
   */
  revision: string;
  /**
   * Indexes of the texts the tokenizer could not cover with the loaded
   * language packs; their vectors are worth recomputing once a pack is added.
   */
  fallbacks: number[];
}

/** Input of a speech-to-text model on {@link AiBinding.run}. */
export interface AiSpeechToTextRequest {
  /**
   * The audio: one channel at `AI_SPEECH_SAMPLE_RATE_HZ`, as signed 16-bit
   * samples (`Int16Array`) or as their little-endian bytes (`Uint8Array`).
   * At least one sample, at most `MAX_AI_SPEECH_AUDIO_BYTES` bytes and no
   * longer than the model's `maxAudioMs`.
   */
  audio: Int16Array | Uint8Array;
  /** BCP 47 tag of the language spoken, when known. A model may ignore it. */
  language?: string;
  /**
   * Names and unusual words likely to be spoken, to help the model spell
   * them: at most `MAX_AI_SPEECH_HINTS`, each one line of at most
   * `MAX_AI_SPEECH_HINT_BYTES` bytes. A model may ignore them.
   */
  hints?: string[];
}

/** One word of an {@link AiSpeechToTextResponse}, with when it was spoken. */
export interface AiSpeechToTextWord {
  /** The word as written in the text, with its punctuation. */
  text: string;
  /** When the word starts, in milliseconds from the start of the audio. */
  startMs: number;
  /** When the word ends, in milliseconds from the start of the audio. */
  endMs: number;
}

/** Output of a speech-to-text model on {@link AiBinding.run}. */
export interface AiSpeechToTextResponse {
  /** What was said, as one line; empty when the audio holds no speech. */
  text: string;
  /**
   * The words of `text` in spoken order with their times; empty when the
   * model lists no word times.
   */
  words: AiSpeechToTextWord[];
  /** BCP 47 tag of the language the model wrote, when it says. */
  language?: string;
  /**
   * How sure the model is of the text, 1 (a guess) to 100 (certain), when
   * it gives a figure.
   */
  confidence?: number;
  /** Full name of the model that ran, also when an alias was asked for. */
  model: string;
  /**
   * Revision of the model that wrote the text. Store it beside the text, so
   * a later model's better text can be told apart.
   */
  revision: string;
}

/**
 * `AI` binding, present when `plugin.toml` lists tasks under `[ai].calls` and
 * the operator approved them. The host routes each run to the deployed plugin
 * that serves the model; the shape follows the `AI` binding of Cloudflare
 * Workers.
 */
export interface AiBinding {
  /**
   * Run one model on one input.
   *
   * @param model - `@<plugin id>/<model id>`, or a task alias
   *   (`@library/text-embeddings`, `@library/speech-to-text`) for the model
   *   the library chose.
   * @param input - The input of the model's task: `text` for text
   *   embeddings, `audio` for speech to text.
   * @returns The model's output.
   * @throws PluginError `invalid_params` for a malformed run, `not_found` when
   *   nothing deployed serves the model, `forbidden` for a task that is not
   *   granted, `rate_limited` past the plugin's budget (work over many items
   *   belongs in a job), `deadline_exceeded` or `unavailable` when the model
   *   plugin cannot answer.
   */
  run(model: string, input: AiTextEmbeddingsRequest): Promise<AiTextEmbeddingsResponse>;
  /**
   * Run one speech-to-text model on one stretch of audio.
   *
   * @param model - `@<plugin id>/<model id>`, or `@library/speech-to-text`.
   * @param input - The audio, with its language and hints when known.
   * @returns The text, and the words with their times when the model lists
   *   them.
   * @throws PluginError As for the other form.
   *
   * @example
   * ```ts
   * const heard = await env.AI!.run("@library/speech-to-text", {
   *   audio: samples,
   *   language: "en",
   *   hints: ["Winston Smith"],
   * });
   * ```
   */
  run(model: string, input: AiSpeechToTextRequest): Promise<AiSpeechToTextResponse>;
}

/** One notification a plugin raises through {@link NotifyBinding.raise}. */
export interface NotifyRaise {
  /** Type id from the plugin's `[[notifications.types]]`, without a plugin prefix. */
  notificationType: string;
  /**
   * Labelled values shown with the notification, as `{ name, value }` rows or
   * a plain object (at most `MAX_NOTIFICATION_FIELDS`).
   */
  fields?: NotificationField[] | Record<string, string>;
  /**
   * Patron the notification is for; required for a `patron` type and must be
   * inside the invocation's account scope.
   */
  patronId?: string;
  /** Path inside the library to link to (`/books/42`); the host adds its origin. */
  linkPath?: string;
  /** Notifications with one group key may be threaded or collapsed together. */
  groupKey?: string;
  /** Alert lifecycle step; `none` (the default) for a one-off notification. */
  alertAction?: NotificationAlertAction;
  /** Alert to open or close; required unless `alertAction` is `none`. */
  alertKey?: string;
}

/** What a notifier's `send` answers: any part of a `NotifySent`. */
export interface NotifySendResult {
  /** The service's id for the message, when it gives one. */
  providerId?: string;
  /** The id the plugin itself gave the message, the same on every attempt. */
  messageId?: string;
  /**
   * Where the message landed, as `service:kind:id` (`discord:channel:1234`),
   * when the service says. Never a secret, and never the address.
   */
  place?: string;
  /**
   * How far the message got; `accepted` when left out. `deferred` and
   * `rejected` are for {@link recipients} only: throw an error when the
   * whole message was put off or refused.
   */
  state?: NotifySendState;
  /** What happened to each recipient of a message with several. */
  recipients?: NotifyRecipientResult[];
}

/** One report a notifier makes through {@link NotifyBinding.report}. */
export interface NotifyReport {
  /** The service's id for this report; the host applies each id once per instance. */
  eventId: string;
  /** What happened; must be listed in `[notifier].delivery_reports`. */
  kind: NotifyReportKind;
  /** The `providerId` or `messageId` the send answered. */
  message: string;
  /** Recipient key the report is about; leave out for the whole message. */
  recipient?: string;
  /** Short machine code (`5.1.1`), never the service's own text. */
  code?: string;
  /** When the service says it happened, in Unix milliseconds. */
  occurredAtMs?: number;
}

/**
 * `NOTIFY` binding, present when `plugin.toml` declares
 * `[[notifications.types]]`, or for a notifier that declares
 * `[notifier].delivery_reports`. The host routes each raise by the
 * administrators' rules and each patron's preferences; the plugin never
 * learns where it went.
 */
export interface NotifyBinding {
  /**
   * Raise one declared notification type.
   *
   * @param raise - Type, fields, optional patron, link path and alert.
   * @returns The host's notification id.
   * @throws PluginError `invalid_params` for an undeclared type or a malformed
   *   raise, `forbidden` for a patron outside the account scope, `rate_limited`
   *   past the per-instance raise budget.
   */
  raise(raise: NotifyRaise): Promise<NotifyRaised>;
  /**
   * Report what the service says became of messages this instance sent, from
   * a `[[webhooks]]` handler that has verified the service's signature. The
   * host applies each `eventId` once and in any order.
   *
   * @param reports - 1 to `MAX_NOTIFY_REPORTS` reports.
   * @returns How many were recorded or ignored, and the `eventId`s that name
   *   no message of this instance (offer those again later: a report can
   *   outrun the `send` it is about).
   * @throws PluginError `invalid_params` for a malformed report, `forbidden`
   *   for a kind the manifest does not declare, `rate_limited` past the
   *   plugin's report budget.
   */
  report(reports: NotifyReport[]): Promise<NotifyReported>;
}

/** Per-send options for a {@link QueueBinding}. */
export interface QueueSendOptions {
  /**
   * Body encoding: `json` (default; the body is JSON-encoded), `text`
   * (UTF-8 string), or `bytes` (raw `Uint8Array`).
   */
  contentType?: "json" | "text" | "bytes";
  /** Seconds before the message may be delivered; `0` means now. */
  delaySeconds?: number;
}

/** One entry of {@link QueueBinding.sendBatch}. */
export interface QueueSendBatchEntry extends QueueSendOptions {
  /** Message body (JSON value, string, or bytes per `contentType`). */
  body: unknown;
}

/**
 * `[[queues.producers]]` binding (`env.<BINDING>`): Workers `Queue`-shaped
 * producer into the queue the row names. The host assigns ids, stamps the
 * sending plugin as `source`, and bounds each body at `maxEventPayloadBytes`.
 */
export interface QueueBinding {
  /**
   * Send one message.
   *
   * @param body - JSON value (default), string, or bytes per `contentType`.
   * @param options - Encoding and delay.
   * @returns The outbox id the host assigned.
   */
  send(body: unknown, options?: QueueSendOptions): Promise<QueueSendOk>;
  /**
   * Send up to `maxListPage` messages in order.
   *
   * @param messages - Bodies with per-message options.
   * @param options - Default delay for entries that carry none.
   * @returns The outbox ids in send order.
   */
  sendBatch(
    messages: ReadonlyArray<QueueSendBatchEntry>,
    options?: Pick<QueueSendOptions, "delaySeconds">,
  ): Promise<QueueSendOk>;
}

/** How {@link KvNamespaceBinding.get} decodes a stored value. */
export type KvValueType = "text" | "json" | "arrayBuffer";

/** Options for {@link KvNamespaceBinding.put} (Workers KV names). */
export interface KvPutOptionsBinding {
  /** Absolute expiry in seconds since the Unix epoch. */
  expiration?: number;
  /** Relative expiry in seconds from the write; ignored when `expiration` is set. */
  expirationTtl?: number;
  /** JSON-serializable metadata, at most `maxKvMetadataBytes` once encoded. */
  metadata?: unknown;
}

/** Page request for {@link KvNamespaceBinding.list}. */
export interface KvListOptionsBinding {
  /** Only keys starting with this prefix. */
  prefix?: string;
  /** Cursor from a previous page. */
  cursor?: string;
  /** Most keys to return (host default when omitted, at most `maxListPage`). */
  limit?: number;
}

/** One key on a {@link KvNamespaceBinding.list} page. */
export interface KvListKeyBinding {
  /** Key name. */
  name: string;
  /** Absolute expiry in seconds since the Unix epoch, when set. */
  expiration?: number;
  /** Stored metadata, when set. */
  metadata?: unknown;
}

/** One page of {@link KvNamespaceBinding.list}. */
export interface KvListResultBinding {
  /** Keys in lexical order. */
  keys: KvListKeyBinding[];
  /** True when no further page exists. */
  list_complete: boolean;
  /** Cursor for the next page; absent when `list_complete`. */
  cursor?: string;
}

/** Value plus metadata from {@link KvNamespaceBinding.getWithMetadata}. */
export interface KvValueWithMetadata<T> {
  /** Decoded value, or `null` when the key is absent or expired. */
  value: T | null;
  /** Stored metadata, or `null` when none. */
  metadata: unknown;
}

/**
 * `[[kv_namespaces]]` binding (`env.<BINDING>`, default `KV`): Workers
 * `KVNamespace`-shaped durable storage the host serves from the library
 * database, scoped to this plugin and the namespace the row names. Values
 * follow the instance across hosts.
 */
export interface KvNamespaceBinding {
  /**
   * Read one key.
   *
   * @param key - Key, at most `maxKvKeyBytes` UTF-8 bytes.
   * @param type - Decoding (`text` by default).
   * @returns The value, or `null` when absent or expired.
   */
  get(key: string, type?: "text"): Promise<string | null>;
  /**
   * Read one key and parse it as JSON.
   *
   * @param key - Key, at most `maxKvKeyBytes` UTF-8 bytes.
   * @param type - `json`.
   * @returns The parsed value, or `null` when absent or expired.
   */
  get<T = unknown>(key: string, type: "json"): Promise<T | null>;
  /**
   * Read one key as bytes.
   *
   * @param key - Key, at most `maxKvKeyBytes` UTF-8 bytes.
   * @param type - `arrayBuffer`.
   * @returns The bytes, or `null` when absent or expired.
   */
  get(key: string, type: "arrayBuffer"): Promise<ArrayBuffer | null>;
  /**
   * Read one key with its metadata.
   *
   * @param key - Key to read.
   * @param type - Decoding (`text` by default).
   * @returns Value and metadata; both `null` when absent.
   */
  getWithMetadata(key: string, type?: "text"): Promise<KvValueWithMetadata<string>>;
  /**
   * Read one key as JSON with its metadata.
   *
   * @param key - Key to read.
   * @param type - `json`.
   * @returns Parsed value and metadata; both `null` when absent.
   */
  getWithMetadata<T = unknown>(key: string, type: "json"): Promise<KvValueWithMetadata<T>>;
  /**
   * Read one key as bytes with its metadata.
   *
   * @param key - Key to read.
   * @param type - `arrayBuffer`.
   * @returns Bytes and metadata; both `null` when absent.
   */
  getWithMetadata(key: string, type: "arrayBuffer"): Promise<KvValueWithMetadata<ArrayBuffer>>;
  /**
   * Write one key, replacing any previous value and metadata.
   *
   * @param key - Key to write.
   * @param value - String (stored as UTF-8) or bytes.
   * @param options - Expiration and metadata.
   */
  put(
    key: string,
    value: string | ArrayBuffer | ArrayBufferView,
    options?: KvPutOptionsBinding,
  ): Promise<void>;
  /**
   * Delete one key; a missing key is not an error.
   *
   * @param key - Key to delete.
   */
  delete(key: string): Promise<void>;
  /**
   * List keys in lexical order, one page at a time.
   *
   * @param options - Prefix, cursor, and page size.
   * @returns One page of keys.
   */
  list(options?: KvListOptionsBinding): Promise<KvListResultBinding>;
}

/**
 * `WORK_FS` binding: host-granted object storage for durable plugin files.
 * Same surface as the `storage` entrypoint the host calls on storage plugins.
 */
export interface StorageBinding {
  /**
   * Object metadata without the body.
   *
   * @param key - Object key.
   * @returns Metadata, or `null` when the key does not exist.
   */
  head(
    key: string,
  ): Promise<{ key: string; size: number; contentType?: string; etag?: string } | null>;
  /**
   * One page of keys under `prefix`.
   *
   * @param options - Prefix, continuation cursor, and page size.
   * @returns Objects plus the cursor for the next page, when any.
   */
  list(options: { prefix?: string; cursor?: string; limit?: number }): Promise<{
    objects: Array<{ key: string; size: number }>;
    nextCursor?: string;
  }>;
  /**
   * Stream an object (optionally a byte range).
   *
   * @param key - Object key.
   * @param options - Optional byte range.
   * @returns Metadata and the body stream.
   */
  get(
    key: string,
    options?: { range?: { offset: number; length?: number } },
  ): Promise<{ meta: { key: string; size: number }; body: ReadableStream<Uint8Array> }>;
  /**
   * Write an object from a stream.
   *
   * @param key - Object key.
   * @param body - Body bytes.
   * @param options - Content type and length hints.
   * @returns Key and bytes written.
   */
  put(
    key: string,
    body: ReadableStream<Uint8Array>,
    options?: { contentType?: string; contentLength?: number },
  ): Promise<{ key: string; bytesWritten: number }>;
  /**
   * Remove an object; missing keys are not an error.
   *
   * @param key - Object key.
   * @returns Resolves when the delete is durable.
   */
  delete(key: string): Promise<void>;
}

/**
 * One stored webhook request, leased to the plugin by
 * {@link WebhooksBinding.pull}. Shaped like a pulled Workers Queue message:
 * acknowledge it with {@link WebhooksBinding.ack} once handled, or it is
 * offered again when its lease runs out.
 */
export interface WebhookMessage {
  /** Lease id for `ack`; a new one each time the request is pulled. */
  leaseId: string;
  /** When the host stored the request, as a `Date`. */
  timestamp: Date;
  /** How many times the request has been pulled, counting this one. */
  attempts: number;
  /**
   * Kept request headers, lowercase names: those the `[[webhooks]]` row
   * lists, plus `content-type`.
   */
  headers: Record<string, string>;
  /** Request body as received. */
  body: Uint8Array;
}

/** What one {@link WebhooksBinding.pull} leased. */
export interface WebhookPullResult {
  /** Leased requests, oldest first. */
  messages: WebhookMessage[];
  /**
   * True when the host dropped requests for this webhook since the last
   * pull (its waiting cap was full, or a request expired unacknowledged):
   * treat what the requests describe as incomplete and fall back to a full
   * listing.
   */
  missed: boolean;
}

/** Options for {@link WebhooksBinding.pull}. */
export interface WebhookPullOptions {
  /** Most requests to lease, 1 to 100; defaults to 10. */
  batchSize?: number;
  /**
   * How long leased requests stay hidden from the next pull, in
   * milliseconds, at most 12 hours; defaults to one minute.
   */
  visibilityTimeoutMs?: number;
}

/**
 * `WEBHOOKS` binding (`[[webhooks]]`): the instance's inbound webhooks. The
 * host serves each row at a secret URL, checks each request's size, rate
 * and signature, and stores it until the plugin pulls and acknowledges it.
 * The default entrypoint's `webhookDelivered(event)` runs when requests
 * arrive.
 */
export interface WebhooksBinding {
  /**
   * The URL to register with the outside service for one webhook.
   *
   * @param name - `[[webhooks]]` name.
   * @returns The URL, or `null` when the library cannot be reached from the
   *   Internet or webhooks are turned off; use the fallback then.
   */
  url(name: string): Promise<string | null>;
  /**
   * Lease waiting requests for one webhook, oldest first.
   *
   * @param name - `[[webhooks]]` name.
   * @param options - Batch size and lease length.
   * @returns The leased requests and whether any were missed.
   */
  pull(name: string, options?: WebhookPullOptions): Promise<WebhookPullResult>;
  /**
   * Finish leased requests: `acks` are deleted, `retries` are offered again
   * on the next pull.
   *
   * @param name - `[[webhooks]]` name.
   * @param leases - Lease ids to acknowledge and to retry.
   * @returns Resolves when the host recorded both lists.
   */
  ack(name: string, leases: { acks?: string[]; retries?: string[] }): Promise<void>;
}

/**
 * One verified request for a `[[webhooks]]` row with `respond = true`, the
 * argument of the default entrypoint's `webhookRequest(request)`.
 */
export interface IncomingWebhookRequest {
  /** `[[webhooks]]` name. */
  name: string;
  /** When the host received the request. */
  timestamp: Date;
  /**
   * When the host stops waiting and answers the sender with 504. Work that
   * takes longer belongs in a queue or a job.
   */
  deadline: Date;
  /**
   * Kept request headers, lowercase names: those the `[[webhooks]]` row
   * lists, plus `content-type`.
   */
  headers: Record<string, string>;
  /** Request body as received. */
  body: Uint8Array;
}

/** Argument of the default entrypoint's `webhookDelivered(event)`. */
export interface WebhookDeliveredEvent {
  /** `[[webhooks]]` name. */
  name: string;
  /** Requests waiting for this webhook when the host called. */
  waiting: number;
}

/**
 * Guest `env` bindings for `api_version = 3` manifests. Every host-provided
 * facility is a binding here; there is no `HOST` object. Bindings appear only
 * when `plugin.toml` declares them and the operator has consented.
 *
 * Run `bookclerk-plugin types` to generate a precise `Env` for one manifest
 * (`bookclerk-configuration.d.ts`), then `extends BookclerkEntrypoint<Env>`.
 */
export interface BookclerkEnv {
  /** `[vars]` plus operator settings, decoded from the granted `CONFIG` payload. */
  CONFIG?: JsonObject;
  /** `[secrets]` values, decoded from the granted `SECRETS` payload. */
  SECRETS?: JsonObject;
  /** `[[events.producers]]` outbox publisher. */
  EVENTS?: EventPublisherBinding;
  /** `[work_fs]` object storage. */
  WORK_FS?: StorageBinding;
  /** `[[kv_namespaces]]` durable KV binding (default name). */
  KV?: KvNamespaceBinding;
  /** `[sockets]` host-brokered WebSockets (default name). */
  SOCKETS?: SocketsBinding;
  /** `[[webhooks]]` inbound webhooks. */
  WEBHOOKS?: WebhooksBinding;
  /**
   * The network grant in effect: fetch hosts, TCP destinations, and each
   * network setting's destination with its approval state (`pending` until
   * the operator approves it). Read-only; the host enforces the grant.
   */
  NETWORK?: NetworkGrant;
  /**
   * `[capabilities.host_env]`: values the operator set on the host as
   * `BOOKCLERK_PLUGIN_<ID>__<NAME>` and approved, keyed by `<NAME>`. A name
   * whose variable is unset is absent.
   */
  HOST_ENV?: Readonly<Record<string, string>>;
  /**
   * `[capabilities.host_files]`: contents of the approved files the host
   * read, keyed by the path as the manifest writes it (a folder's files as
   * `<folder>/<file>`, such as `~/.aws/credentials`). Read-only;
   * unreadable and protected files are absent.
   */
  HOST_FILES?: Readonly<Record<string, string>>;
  /** `[[notifications.types]]` raiser. */
  NOTIFY?: NotifyBinding;
  /**
   * The library a relay `ingress` plugin serves; present only while this
   * instance is the active ingress.
   */
  ORIGIN?: OriginBinding;
  /** `[ai].calls` model runner. */
  AI?: AiBinding;
  /** `[bindings.activity.*]`: what patrons did with books. */
  ACTIVITY?: ActivityBinding;
  /** `[bindings.patrons]`: who the patrons are. */
  PATRONS?: PatronsBinding;
  /** `[bindings.library.*]`: what the library has, and asking for downloads. */
  LIBRARY?: LibraryBinding;
  /** `[bindings.discover.*]`: books in the stores and recommendations. */
  DISCOVER?: DiscoverBinding;
  /** `[oauth]` browser sign-in: the host serves it, so the surface is reserved. */
  OAUTH?: unknown;
  /**
   * Named `[[databases]]` bindings, `[[queues.producers]]` bindings, and any
   * renamed `binding = "..."` entries.
   */
  [binding: string]:
    | DatabaseBinding
    | EventPublisherBinding
    | QueueBinding
    | StorageBinding
    | NetworkGrant
    | JsonObject
    | unknown;
}
