/**
 * GENERATED FILE - do not edit. Bundled from `src/workerd.ts` by
 * `scripts/build-embed.mjs` (`npm run build` in packages/plugin-sdk).
 *
 * Workerd runtime for `@bookclerk/plugin-sdk` / `@bookclerk/plugin-sdk/workerd`
 * (@bookclerk/plugin-sdk@0.1.0). `bookclerk-workerd` injects this module into every
 * plugin isolate under those names; authors import the package, never a
 * relative embed path. Native guests use Rust `serve` / `PluginWorker` instead.
 */

// dist/workerd.js
import { connect as workersConnect } from "cloudflare:sockets";

// dist/tcp.js
var STARTTLS_HOST_SUFFIX = ".starttls.bookclerk.invalid";
var MAX_TCP_FRAME_PAYLOAD = 16 * 1024;
var MAX_TLS_FAILURE_REASON_BYTES = 512;
var KIND_DATA = 0;
var KIND_TLS = 1;
var KIND_TLS_FAILED = 2;
var KIND_TLS_CLOSED = 3;
var HEADER_BYTES = 3;
var RelayFrameDecoder = class {
  /**
   * Backing store; bytes in `[#start, #end)` are buffered and not yet
   * consumed. It grows geometrically, so delivery split into small reads
   * stays linear.
   */
  #buf = new Uint8Array(0);
  /** Offset of the first unconsumed byte. */
  #start = 0;
  /** Offset just past the last buffered byte. */
  #end = 0;
  /**
   * Appends bytes read from the relay. Consumed bytes are dropped only when
   * room is needed, and the store at least doubles when it grows, so each
   * byte is copied a bounded number of times however the stream is split.
   *
   * @param bytes - The next bytes, in order.
   */
  push(bytes) {
    if (this.#end + bytes.length > this.#buf.length) {
      const held = this.#end - this.#start;
      const need = held + bytes.length;
      if (need <= this.#buf.length && held <= this.#buf.length / 2) {
        this.#buf.copyWithin(0, this.#start, this.#end);
      } else {
        const next = new Uint8Array(Math.max(need, this.#buf.length * 2, 64));
        next.set(this.#buf.subarray(this.#start, this.#end), 0);
        this.#buf = next;
      }
      this.#start = 0;
      this.#end = held;
    }
    this.#buf.set(bytes, this.#end);
    this.#end += bytes.length;
  }
  /**
   * Bytes buffered that do not yet make a whole frame.
   *
   * @returns The byte count.
   */
  get buffered() {
    return this.#end - this.#start;
  }
  /**
   * Takes the next complete frame, if one is buffered.
   *
   * @returns The frame, or `null` when more bytes are needed.
   * @throws TypeError when the header shows a malformed frame.
   */
  next() {
    const buf = this.#buf;
    const at = this.#start;
    if (this.#end - at < HEADER_BYTES)
      return null;
    const kind = buf[at];
    const len = buf[at + 1] << 8 | buf[at + 2];
    if (kind === KIND_DATA) {
      if (len === 0 || len > MAX_TCP_FRAME_PAYLOAD) {
        throw new TypeError(`relay sent a data frame of ${len} bytes`);
      }
    } else if (kind === KIND_TLS) {
      if (len !== 0)
        throw new TypeError(`relay sent a TLS-ready frame with ${len} bytes`);
    } else if (kind === KIND_TLS_FAILED) {
      if (len > MAX_TLS_FAILURE_REASON_BYTES) {
        throw new TypeError(`relay sent a TLS-failed reason of ${len} bytes`);
      }
    } else if (kind === KIND_TLS_CLOSED) {
      if (len !== 0)
        throw new TypeError(`relay sent a TLS-closed frame with ${len} bytes`);
    } else {
      throw new TypeError(`relay sent unknown frame kind ${kind}`);
    }
    if (this.#end - at < HEADER_BYTES + len)
      return null;
    const payload = buf.slice(at + HEADER_BYTES, at + HEADER_BYTES + len);
    this.#start = at + HEADER_BYTES + len;
    if (this.#start === this.#end) {
      this.#start = 0;
      this.#end = 0;
    }
    if (kind === KIND_DATA)
      return { kind: "data", bytes: payload };
    if (kind === KIND_TLS)
      return { kind: "tlsReady" };
    if (kind === KIND_TLS_CLOSED)
      return { kind: "tlsClosed" };
    return { kind: "tlsFailed", reason: new TextDecoder().decode(payload) };
  }
};
function encodeDataFrames(bytes) {
  const count = Math.ceil(bytes.length / MAX_TCP_FRAME_PAYLOAD);
  const out = new Uint8Array(bytes.length + count * HEADER_BYTES);
  let at = 0;
  for (let start = 0; start < bytes.length; start += MAX_TCP_FRAME_PAYLOAD) {
    const chunk = bytes.subarray(start, start + MAX_TCP_FRAME_PAYLOAD);
    out[at] = KIND_DATA;
    out[at + 1] = chunk.length >> 8;
    out[at + 2] = chunk.length & 255;
    out.set(chunk, at + HEADER_BYTES);
    at += HEADER_BYTES + chunk.length;
  }
  return out;
}
function encodeStartTlsFrame() {
  return Uint8Array.of(KIND_TLS, 0, 0);
}
function parseTcpAddress(address) {
  let hostname;
  let port;
  if (typeof address === "string") {
    const idx = address.lastIndexOf(":");
    if (idx <= 0)
      throw new TypeError(`connect address ${address} has no port`);
    hostname = address.slice(0, idx);
    if (hostname.startsWith("[") && hostname.endsWith("]"))
      hostname = hostname.slice(1, -1);
    port = Number(address.slice(idx + 1));
  } else {
    hostname = address.hostname;
    port = address.port;
  }
  if (typeof hostname !== "string" || hostname.length === 0) {
    throw new TypeError("connect address has no host");
  }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new TypeError(`connect port ${String(port)} is not 1 to 65535`);
  }
  return { hostname, port };
}
function withoutSuffix(text2) {
  if (text2 === void 0)
    return void 0;
  const at = text2.toLowerCase().indexOf(STARTTLS_HOST_SUFFIX);
  return at === -1 ? text2 : text2.slice(0, at) + text2.slice(at + STARTTLS_HOST_SUFFIX.length);
}
function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  promise.catch(() => void 0);
  return { promise, resolve, reject };
}
var FramedTunnel = class {
  /** The raw socket to the relay. */
  #raw;
  /** Reader on the raw socket; only {@link FramedTunnel.#nextFrame} reads it. */
  #reader;
  /** Writer on the raw socket, shared by every view in order. */
  #writer;
  /** Frames from the relay. */
  #decoder = new RelayFrameDecoder();
  /** Info the raw socket reported, with the suffix removed. */
  #info;
  /** Writes queued so far, so frames go out in order. */
  #writes = Promise.resolve();
  /** Frame reads queued so far, so one read of the raw socket runs at a time. */
  #reads = Promise.resolve();
  /** Where the tunnel is. */
  #state = "plain";
  /** Which view is current: 0 for the plain view, 1 for the secure one. */
  #generation = 0;
  /** Controller of the current view's readable, to end it with the tunnel. */
  #sink = null;
  /** The upgrade, settled by the relay's answer. */
  #upgrade = deferred();
  /** Set once the tunnel failed; later reads and writes report it. */
  #failure = null;
  /** Whether the raw writer has been closed (a half-close). */
  #writerClosed = false;
  /** Whether the relay reported the server's authenticated end of TLS. */
  #tlsClosed = false;
  /** Resolves when the raw socket closes. */
  closed;
  /**
   * @param raw - The raw socket to the relay.
   */
  constructor(raw) {
    this.#raw = raw;
    this.#reader = raw.readable.getReader();
    this.#writer = raw.writable.getWriter();
    this.#info = raw.opened.then((info) => ({
      remoteAddress: withoutSuffix(info?.remoteAddress),
      localAddress: withoutSuffix(info?.localAddress)
    }));
    this.#info.catch(() => void 0);
    this.closed = raw.closed;
    this.closed.catch(() => void 0);
  }
  /**
   * Runs `task` after every earlier frame read, so only one reads the raw
   * socket at a time.
   *
   * @param task - The read to run.
   * @returns What `task` returns.
   */
  #serialRead(task) {
    const next = this.#reads.then(task);
    this.#reads = next.then(() => void 0, () => void 0);
    return next;
  }
  /**
   * The next frame from the relay, reading the raw socket when the decoder
   * holds no whole frame. Call only inside {@link FramedTunnel.#serialRead}.
   *
   * @returns The frame, or `null` once the relay ended on a frame boundary.
   * @throws TypeError for a malformed frame or an end inside a frame.
   */
  async #nextFrame() {
    for (; ; ) {
      const frame2 = this.#decoder.next();
      if (frame2)
        return frame2;
      const { value, done } = await this.#reader.read();
      if (done) {
        if (this.#decoder.buffered > 0)
          throw new TypeError("relay ended inside a frame");
        return null;
      }
      this.#decoder.push(value);
    }
  }
  /**
   * Applies one control frame, or refuses a data frame that arrived while
   * the upgrade waits.
   *
   * @param frame - A frame read while the tunnel was upgrading, or a control
   *   frame read at any time.
   * @throws TypeError or Error for a frame the state does not allow.
   */
  #control(frame2) {
    switch (frame2.kind) {
      case "data":
        throw new TypeError("the server sent data while TLS was starting");
      case "tlsReady":
        if (this.#state !== "upgrading")
          throw new TypeError("relay sent TLS ready unasked");
        this.#state = "secure";
        this.#upgrade.resolve();
        return;
      case "tlsFailed":
        if (this.#state !== "upgrading")
          throw new TypeError("relay sent TLS failed unasked");
        throw new Error(`TLS handshake failed: ${frame2.reason}`);
      case "tlsClosed":
        if (this.#state !== "secure" || this.#tlsClosed) {
          throw new TypeError("relay sent TLS closed unasked");
        }
        this.#tlsClosed = true;
        return;
    }
  }
  /**
   * Reads the next plaintext for the view of `generation`.
   *
   * @param generation - The view asking.
   * @returns The bytes, or `null` when the view's stream has ended.
   */
  #readData(generation) {
    const read = this.#serialRead(async () => {
      for (; ; ) {
        if (this.#failure !== null)
          throw this.#failure;
        if (generation !== this.#generation || this.#state === "closed")
          return null;
        if (this.#tlsClosed)
          return null;
        const frame2 = await this.#nextFrame();
        if (frame2 === null) {
          if (this.#state === "secure") {
            throw new Error("the TLS session ended without close_notify; the reply may be truncated");
          }
          this.#ended();
          return null;
        }
        if (frame2.kind === "data" && this.#state !== "upgrading") {
          if (generation === this.#generation)
            return frame2.bytes;
          throw new TypeError("the server sent data while TLS was starting");
        }
        this.#control(frame2);
      }
    });
    read.catch((err) => this.#fail(err));
    return read;
  }
  /** Reads relay frames until the upgrade is answered. */
  #driveUpgrade() {
    this.#serialRead(async () => {
      while (this.#state === "upgrading") {
        const frame2 = await this.#nextFrame();
        if (frame2 === null) {
          this.#ended();
          return;
        }
        this.#control(frame2);
      }
    }).catch((err) => this.#fail(err));
  }
  /** Handles the relay ending on a frame boundary. */
  #ended() {
    if (this.#state === "upgrading") {
      this.#fail(new Error("the connection closed before TLS was ready"));
    }
  }
  /**
   * Ends the tunnel with `err`.
   *
   * @param err - Why the tunnel ended.
   */
  #fail(err) {
    if (this.#failure !== null || this.#state === "closed")
      return;
    this.#failure = err;
    this.#state = "failed";
    this.#upgrade.reject(err);
    try {
      this.#sink?.error(err);
    } catch {
    }
    void this.#raw.close().catch(() => void 0);
  }
  /** Closes the tunnel on purpose: both directions and any upgrade. */
  async #close() {
    if (this.#state === "closed" || this.#state === "failed")
      return;
    if (this.#state === "upgrading") {
      this.#upgrade.reject(new Error("the socket closed before TLS was ready"));
    }
    this.#state = "closed";
    try {
      this.#sink?.close();
    } catch {
    }
    await this.#raw.close();
  }
  /**
   * Queues `bytes` (already framed) behind earlier writes.
   *
   * @param bytes - Framed bytes for the relay.
   * @returns Settles when the bytes are written.
   */
  #write(bytes) {
    const next = this.#writes.then(() => {
      if (this.#failure !== null)
        throw this.#failure;
      if (this.#state === "closed")
        throw new TypeError("the socket is closed");
      if (this.#writerClosed)
        throw new TypeError("the socket's writable is closed");
      return this.#writer.write(bytes);
    });
    this.#writes = next.catch(() => void 0);
    return next;
  }
  /**
   * Half-closes the tunnel after queued writes: the relay keeps the reply
   * coming until the server ends.
   */
  async #closeWriter() {
    await this.#writes;
    if (this.#writerClosed || this.#failure !== null || this.#state === "closed")
      return;
    this.#writerClosed = true;
    await this.#writer.close();
  }
  /**
   * A socket view that is current from now on.
   *
   * A view stops being current when it upgrades. A stale view's readable
   * has ended, its writes reject, and closing or aborting it does nothing:
   * the secure view owns the connection.
   *
   * @param opened - What the view's `opened` resolves to.
   * @param canUpgrade - Whether the view offers `startTls()`.
   * @returns The view.
   */
  view(opened, canUpgrade) {
    const generation = this.#generation;
    const current = () => generation === this.#generation;
    const readable = new ReadableStream({
      start: (controller) => {
        this.#sink = controller;
      },
      pull: async (controller) => {
        await opened;
        const bytes = await this.#readData(generation);
        try {
          if (bytes === null)
            controller.close();
          else
            controller.enqueue(bytes);
        } catch {
        }
      },
      cancel: async (reason) => {
        if (current())
          await this.#reader.cancel(reason);
      }
    }, { highWaterMark: 0 });
    const writable = new WritableStream({
      write: async (chunk) => {
        if (!current())
          throw new TypeError("the socket upgraded; write to the secure socket");
        await opened;
        if (!current())
          throw new TypeError("the socket upgraded; write to the secure socket");
        if (chunk.length > 0)
          await this.#write(encodeDataFrames(chunk));
      },
      close: async () => {
        if (current())
          await this.#closeWriter();
      },
      abort: async () => {
        if (current())
          await this.#close();
      }
    });
    const socket = {
      readable,
      writable,
      opened,
      closed: this.closed,
      close: async () => {
        if (current())
          await this.#close();
      },
      startTls: () => {
        if (!canUpgrade || !current() || this.#state !== "plain") {
          throw new TypeError('startTls() needs a socket opened with secureTransport: "starttls"');
        }
        return this.startTls();
      }
    };
    return socket;
  }
  /**
   * Sends the start-TLS frame and returns the secure view.
   *
   * Plaintext the plain view never read fails the upgrade: the plugin
   * decided to upgrade without seeing it, so it may be injected.
   *
   * @returns The view whose `opened` settles with the relay's answer.
   */
  startTls() {
    const previous = this.#sink;
    this.#state = "upgrading";
    this.#generation += 1;
    const secure = this.view(Promise.all([this.#info, this.#upgrade.promise]).then(([info]) => info), false);
    try {
      previous?.close();
    } catch {
    }
    if (this.#decoder.buffered > 0) {
      this.#fail(new TypeError("the server sent data the plugin did not read before TLS"));
      return secure;
    }
    this.#write(encodeStartTlsFrame()).catch((err) => this.#fail(err));
    this.#driveUpgrade();
    return secure;
  }
  /**
   * What the plain view's `opened` resolves to.
   *
   * @returns The connection info promise.
   */
  get info() {
    return this.#info;
  }
};
function createConnect(dial) {
  return (address, options = {}) => {
    const target = parseTcpAddress(address);
    const mode = options.secureTransport ?? "off";
    const allowHalfOpen = options.allowHalfOpen ?? false;
    if (mode === "off") {
      return dial(target, { secureTransport: "off", allowHalfOpen });
    }
    if (mode !== "on" && mode !== "starttls") {
      throw new TypeError(`secureTransport ${String(mode)} is not off, on or starttls`);
    }
    if (target.hostname.includes(":")) {
      throw new TypeError("TLS sockets need a host name or IPv4 address, not IPv6");
    }
    if (target.hostname.toLowerCase().endsWith(STARTTLS_HOST_SUFFIX)) {
      throw new TypeError(`connect host may not end in ${STARTTLS_HOST_SUFFIX}`);
    }
    const raw = dial({ hostname: `${target.hostname}${STARTTLS_HOST_SUFFIX}`, port: target.port }, { secureTransport: "off", allowHalfOpen });
    const tunnel = new FramedTunnel(raw);
    return mode === "on" ? tunnel.startTls() : tunnel.view(tunnel.info, true);
  };
}

// dist/abi.js
var PRODUCT_API_VERSION = 3;
var MAX_SCALAR_BYTES = 262144;
var MAX_STREAM_WINDOW_BYTES = 1048576;
var MAX_LIST_PAGE = 256;
var MAX_BATCH_KEYS = 256;
var MAX_CHANGES_PAGE = 256;
var MAX_CHANGES_CURSOR_BYTES = 4096;
var MAX_CHECKPOINT_BYTES = 65536;
var MAX_SCAN_PAGE_BOOKS = 500;
var MAX_SCAN_CURSOR_BYTES = 4096;
var MAX_PERSONAL_STATE_BATCH = 50;
var MAX_REVIEW_TITLE_BYTES = 256;
var MAX_REVIEW_TEXT_BYTES = 8192;
var MAX_EVENT_PAYLOAD_BYTES = 65536;
var MAX_KV_VALUE_BYTES = 1048576;
var MAX_FETCHED_FILES = 512;
var MAX_FETCH_KEY_BYTES = 64;
var MAX_FETCH_VALIDATOR_BYTES = 256;
var MAX_OBSERVABILITY_BATCH_BYTES = 491520;
var MAX_OBSERVABILITY_MESSAGE_BYTES = 1024;
var MAX_OBSERVABILITY_RETRY_AFTER_MS = 3e5;
var MAX_DATA_POINT_BLOBS = 20;
var MAX_DATA_POINT_DOUBLES = 20;
var MAX_DATA_POINT_INDEXES = 1;
var MAX_DATA_POINT_BLOB_BYTES = 16384;
var MAX_DATA_POINT_INDEX_BYTES = 96;
var MAX_DATA_POINTS_PER_INVOCATION = 250;
var OBSERVABILITY_DATA_POINT_EVENT = "bookclerk.data_point";
var MAX_KV_KEY_BYTES = 512;
var MAX_SOCKET_FRAME_BYTES = 262144;
var MAX_SOCKET_ATTACHMENT_BYTES = 2048;
var MAX_ORIGIN_HEADER_BYTES = 65536;
var MAX_ORIGIN_TARGET_BYTES = 8192;
var MAX_WEBHOOK_PULL_BATCH = 100;
var MAX_WEBHOOK_LEASE_ID_BYTES = 128;
var MAX_WEBHOOK_VISIBILITY_MS = 432e5;
var MAX_WEBHOOK_NAME_BYTES = 32;
var MAX_WEBHOOK_RESPONSE_BYTES = 262144;
var MAX_KV_METADATA_BYTES = 1024;
var MAX_PLUGIN_MIGRATION_OPS = 256;
var MAX_PLUGIN_MIGRATION_TOTAL_OPS = 2048;
var MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES = 262144;
var FEATURE_SCALAR_LIMITS = "rpc.scalarLimits";
var FEATURE_STREAMS = "rpc.streams";
var FEATURE_STORAGE_COPY = "storage.copy";
var FEATURE_STORAGE_MOVE = "storage.move";
var FEATURE_STORAGE_MOVE_MANY = "storage.moveMany";
var FEATURE_STORAGE_DELETE_IF_MATCH = "storage.deleteIfMatch";
var FEATURE_STORAGE_DELETE_MANY = "storage.deleteMany";
var FEATURE_STORAGE_HEAD_MANY = "storage.headMany";
var FEATURE_STORAGE_CONDITIONAL_WRITE = "storage.conditionalWrite";
var FEATURE_STORAGE_CHECKED_WRITE = "storage.checkedWrite";
var FEATURE_STORAGE_CHANGES = "storage.changes";
var FEATURE_STORAGE_CONDITIONED_MOVE = "storage.conditionedMove";
var OBJECT_CHANGE_KINDS = ["changed", "upserted", "removed"];
var PLUGIN_ERROR_CODES = ["invalid_params", "unauthorized", "forbidden", "not_found", "unavailable", "unsupported", "internal", "payload_too_large", "deadline_exceeded", "invalid_cursor", "cancelled", "conflict", "limit_exceeded", "rate_limited", "network_not_granted", "transaction_aborted", "outcome_unknown"];
var READING_STATUSS = ["unknown", "none", "wantToRead", "reading", "read", "didNotFinish"];
var CLI_ARG_KINDS = ["string", "bool", "int", "path"];
var SIGN_IN_FIELD_KINDS = ["username", "password", "choice", "hidden"];
var WORK_KINDS = ["unspecified", "book", "podcast"];
var EXPRESSION_KINDS = ["unspecified", "text", "narration", "dramatisation", "graphic", "originalAudio"];
var MEDIA_KINDS = ["unspecified", "audio", "ebook", "print"];
var IDENTIFIER_SCHEMES = ["isbn", "asin", "openLibraryEdition", "openLibraryWork", "hardcoverBook", "hardcoverEdition", "catalogEdition", "catalogWork", "sourceEdition", "sourceWork"];
var CREDIT_ROLES = ["author", "narrator", "translator", "editor", "illustrator", "publisher", "host", "cast", "adaptor"];
var CREDIT_LEVELS = ["roleDefault", "work", "expression", "edition"];
var SCAN_ENTITLEMENTS = ["unspecified", "purchase", "membership", "loan", "free"];
var HOLDING_ACCESSS = ["unspecified", "available", "ended"];
var FETCHED_FILE_ROLES = ["unspecified", "part", "whole", "cover", "catalogRecord", "annotations", "archive", "companionPdf"];
var CHAPTER_KINDS = ["unknown", "chapters", "tracks"];
var CATALOG_SORTS = ["relevance", "popularity", "rating", "title", "author"];
var CATALOG_FIELDS = ["any", "author", "narrator", "series", "genre"];
var PRICE_LOOKUPS = ["unspecified", "product", "isbn", "asin", "title"];
var ABRIDGEMENTS = ["unknown", "unabridged", "abridged"];
var CREDIT_SALES = ["unknown", "accepted", "refused"];
var EXPLICITNESSS = ["unknown", "clean", "explicit"];
var CUSTOMER_REVIEW_SORTS = ["mostHelpful", "mostRecent"];
var FEED_KINDS = ["unspecified", "bestseller", "deals", "editorial", "award"];
var OFFERED_CODECS = ["unknown", "aac", "alac", "flac", "mp3", "opus", "vorbis", "eac3", "ac4"];
var OFFERED_AAC_PROFILES = ["unknown", "lc", "he", "heV2", "xhe"];
var PASSAGE_KINDS = ["unspecified", "plot"];
var REMOTE_MEDIAS = ["image", "audio"];
var METADATA_FIELDS = ["title", "subtitle", "description", "publisher", "publishedAt", "language", "genres", "tags", "abridgement", "expressionKind", "identifiers", "credits", "series", "chapters", "duration", "explicitness"];
var NOTIFICATION_SEVERITYS = ["info", "warning", "critical"];
var NOTIFICATION_ALERT_ACTIONS = ["none", "trigger", "resolve"];
var NOTIFY_DESTINATION_KINDS = ["channel", "personal"];
var NOTIFY_SEND_STATES = ["accepted", "delivered", "ambiguous", "deferred", "rejected"];
var NOTIFY_CHECK_OUTCOMES = ["passed", "warning", "failed", "skipped"];
var AI_TASKS = ["textEmbeddings", "speechToText"];
var AI_TEXT_ROLES = ["document", "query"];
var PROVISION_GRANT_KINDS = ["none", "apiToken", "oauthAccessToken"];
var OBSERVABILITY_SIGNALS = ["logs", "traces", "metrics", "dataPoints", "tail"];
var OBSERVABILITY_ENCODINGS = ["otlpJson", "otlpProtobuf", "records"];
var METRICS_TEMPORALITYS = ["cumulative", "delta"];
var FINISHED_STATES = ["unknown", "unfinished", "finished"];
var PERSONAL_WRITE_STATUSS = ["unknown", "applied", "refused", "failed"];
var DB_TYPES = ["unspecified", "bool", "int64", "float64", "text", "bytes"];
var DB_STATEMENT_KINDS = ["execute", "select", "returning"];
var DB_RESULT_SELECTIONS = ["discard", "affectedRows", "rows"];
var ISOLATION_REQS = ["atomicBatch", "nestedSavepoint", "consistentSnapshot"];
var RESOLVED_SQL_TYPES = ["integer", "real", "text", "blob", "boolean", "null"];
var INTEGER_ARITH_KINDS = ["add", "sub", "mul", "abs"];

// dist/errors.js
var KNOWN_ERROR_CODES = new Set(PLUGIN_ERROR_CODES);
var MAX_DETAILS_BYTES = MAX_SCALAR_BYTES;
var LIMIT_NAME = /^[A-Za-z0-9_]+$/;
var UTF8 = new TextEncoder();
function isCount(n) {
  return typeof n === "number" && Number.isSafeInteger(n) && n >= 0;
}
var LIMIT_MESSAGE_PREFIX = "limit exceeded: ";
function limitExceededMessage(limit) {
  return `${LIMIT_MESSAGE_PREFIX}${limit.limit} is ${limit.cap}; used ${limit.used}`;
}
function parseLimitExceeded(message) {
  const start = message.indexOf(LIMIT_MESSAGE_PREFIX);
  if (start < 0)
    return void 0;
  const match = /^([A-Za-z0-9_]+) is (\d+); used (\d+)/.exec(message.slice(start + LIMIT_MESSAGE_PREFIX.length));
  if (!match)
    return void 0;
  const cap = Number(match[2]);
  const used = Number(match[3]);
  if (!Number.isSafeInteger(cap) || !Number.isSafeInteger(used))
    return void 0;
  return { limit: match[1] ?? "", cap, used };
}
function limitFromDetails(details) {
  const { limit, cap, used } = details;
  if (typeof limit !== "string" || !LIMIT_NAME.test(limit) || !isCount(cap) || !isCount(used)) {
    return void 0;
  }
  return { limit, cap, used };
}
function parseDetails(text2) {
  if (text2 === "" || UTF8.encode(text2).byteLength > MAX_DETAILS_BYTES)
    return void 0;
  try {
    const parsed = JSON.parse(text2);
    if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
      return Object.freeze({ ...parsed });
    }
  } catch {
  }
  return void 0;
}
var PluginError = class _PluginError extends Error {
  /** Known `PluginErrorCode` wire string, or `unknown`. */
  code;
  /** Raw wire code, including codes this SDK does not know. */
  wireCode;
  /** Structured detail object from the wire (`details` JSON), when the error carries one. */
  details;
  /**
   * @param code - Wire error code.
   * @param message - Operator-facing error text.
   * @param details - Detail object, or its JSON text as carried on the wire.
   */
  constructor(code, message, details) {
    super(message);
    this.name = "PluginError";
    this.wireCode = code;
    this.code = KNOWN_ERROR_CODES.has(code) ? code : "unknown";
    this.details = typeof details === "string" ? parseDetails(details) : details === void 0 ? void 0 : Object.freeze({ ...details });
  }
  /**
   * Construct a {@link PluginError} from a Cap'n Proto / JSON wire code.
   *
   * Unknown codes become `unknown` on {@link PluginError.code} while
   * {@link PluginError.wireCode} keeps the raw value.
   *
   * @param code - Wire error code (known or unknown).
   * @param message - Operator-facing error text.
   * @param details - `details` JSON text from the wire (empty when none).
   * @returns Typed plugin error.
   */
  static fromWire(code, message, details = "") {
    return new _PluginError(code, message, details);
  }
  /**
   * Builds a `limit_exceeded` error whose message and `details` both carry
   * the exceeded cap.
   *
   * @param limit - Exceeded cap.
   * @returns Typed plugin error.
   */
  static limitExceeded(limit) {
    return new _PluginError("limit_exceeded", limitExceededMessage(limit), { ...limit });
  }
  /**
   * Builds the `forbidden` error a storefront answers when a download needs
   * an outside service that is not among `FetchTitleParams.accountPermissions`.
   * Send the service nothing before; the host asks the account's owner.
   *
   * @param message - Operator-facing error text; never a key of the service.
   * @param permission - Key of the `[[account_permissions]]` entry.
   * @param service - The service as the owner is shown it: a host name or a
   *   product name, never a URL.
   * @returns Typed plugin error.
   */
  static accountPermissionNeeded(message, permission, service) {
    return new _PluginError("forbidden", message, {
      reason: "account_permission_needed",
      permission,
      service
    });
  }
  /**
   * The exceeded cap when this is a `limit_exceeded` error.
   *
   * @returns The cap from `details` first, then from the canonical message;
   * `undefined` for every other code.
   */
  get limit() {
    if (this.wireCode !== "limit_exceeded")
      return void 0;
    return (this.details && limitFromDetails(this.details)) ?? parseLimitExceeded(this.message);
  }
  /**
   * `details` as the JSON text the wire carries.
   *
   * @returns JSON object text, or an empty string when the error has none.
   */
  get detailsText() {
    if (this.details === void 0)
      return "";
    try {
      return JSON.stringify(this.details) ?? "";
    } catch {
      return "";
    }
  }
};

// dist/fetch-stream.js
var FetchStreamRef = class {
  id;
  /**
   * @param id - Registry id the host's `GET /fetch/stream?id=` names.
   */
  constructor(id) {
    this.id = id;
  }
};
var FETCH_STREAM_TTL_MS = 60 * 60 * 1e3;
var MAX_PENDING_FETCH_STREAMS = 4 * MAX_FETCHED_FILES;
var pending = /* @__PURE__ */ new Map();
var replies = /* @__PURE__ */ new Set();
function forget(id, entry) {
  pending.delete(id);
  entry.reply.ids.delete(id);
  if (entry.reply.ids.size === 0)
    replies.delete(entry.reply);
}
function forgetReply(reply) {
  for (const id of [...reply.ids]) {
    const entry = pending.get(id);
    if (!entry)
      continue;
    forget(id, entry);
    queueRelease(id, entry);
  }
  replies.delete(reply);
}
var MAX_UNCONFIRMED_RELEASES = MAX_PENDING_FETCH_STREAMS;
var unconfirmed = /* @__PURE__ */ new Map();
function queueRelease(id, entry) {
  const release = entry.reply.releaseRemote;
  if (entry.remoteId && release) {
    unconfirmed.set(id, { release, remoteId: entry.remoteId });
  }
}
async function flushReleases() {
  const groups = /* @__PURE__ */ new Map();
  for (const [id, queued] of unconfirmed) {
    const group = groups.get(queued.release);
    if (group)
      group.push([id, queued]);
    else
      groups.set(queued.release, [[id, queued]]);
  }
  for (const [release, group] of groups) {
    try {
      await release(group.map(([, queued]) => queued.remoteId));
    } catch {
      continue;
    }
    for (const [id, queued] of group) {
      if (unconfirmed.get(id) === queued)
        unconfirmed.delete(id);
    }
  }
}
function flushReleasesLater() {
  if (unconfirmed.size > 0)
    void flushReleases();
}
function sweep(now) {
  for (const [id, entry] of pending) {
    if (entry.expires <= now)
      forget(id, entry);
  }
}
function registerFetchReply(entries, release, keep, pinned = false) {
  const now = Date.now();
  sweep(now);
  flushReleasesLater();
  if (pinned)
    return addReply(entries, now, release, true);
  if (release && unconfirmed.size >= MAX_UNCONFIRMED_RELEASES) {
    throw PluginError.fromWire("unavailable", `the storefront has not confirmed releasing ${unconfirmed.size} fetched files`);
  }
  const droppableReply = (old) => !old.reading && !(keep && [...old.ids].some((id) => keep.has(id)));
  if (pending.size + entries.length > MAX_PENDING_FETCH_STREAMS) {
    let droppable = 0;
    for (const old of replies)
      if (droppableReply(old))
        droppable += old.ids.size;
    if (pending.size - droppable + entries.length > MAX_PENDING_FETCH_STREAMS) {
      throw PluginError.fromWire("unavailable", `more than ${MAX_PENDING_FETCH_STREAMS} fetched files are waiting for the host`);
    }
    const drop = [];
    let left = pending.size;
    let queued = 0;
    for (const old of replies) {
      if (left + entries.length <= MAX_PENDING_FETCH_STREAMS)
        break;
      if (!droppableReply(old))
        continue;
      drop.push(old);
      left -= old.ids.size;
      if (old.releaseRemote) {
        for (const id of old.ids)
          if (pending.get(id)?.remoteId)
            queued += 1;
      }
    }
    if (queued > 0 && unconfirmed.size + queued > MAX_UNCONFIRMED_RELEASES) {
      throw PluginError.fromWire("unavailable", `the storefront has not confirmed releasing ${unconfirmed.size} fetched files`);
    }
    for (const old of drop)
      forgetReply(old);
    flushReleasesLater();
  }
  return addReply(entries, now, release, false);
}
function addReply(entries, now, release, pinned) {
  const reply = { reading: pinned, ids: /* @__PURE__ */ new Set() };
  if (release)
    reply.releaseRemote = release;
  const refs = entries.map((body) => {
    const id = crypto.randomUUID();
    pending.set(id, { ...body, reply, expires: now + FETCH_STREAM_TTL_MS });
    reply.ids.add(id);
    return new FetchStreamRef(id);
  });
  if (reply.ids.size > 0)
    replies.add(reply);
  return refs;
}
function registerFetchStream(open, startOffset) {
  const [ref] = registerFetchReply([{ open, startOffset }]);
  if (!ref)
    throw PluginError.fromWire("internal", "no fetched file stream registered");
  return ref;
}
async function openFetchStream(id) {
  sweep(Date.now());
  flushReleasesLater();
  const entry = pending.get(id);
  if (!entry) {
    throw PluginError.fromWire("not_found", "no such fetched file stream");
  }
  forget(id, entry);
  const { reply } = entry;
  if (!reply.reading) {
    reply.reading = true;
    for (const other of reply.ids) {
      const sibling = pending.get(other);
      if (sibling)
        sibling.expires = Number.POSITIVE_INFINITY;
    }
  }
  try {
    const value = await entry.open();
    return recordingFailure(id, bodyStream(value, entry.startOffset, entry.validator));
  } catch (err) {
    queueRelease(id, entry);
    forgetReply(reply);
    await flushReleases();
    throw err;
  }
}
var FETCH_STREAM_FAILURE_TTL_MS = 5 * 60 * 1e3;
var failures = /* @__PURE__ */ new Map();
function isTypedFailure(err) {
  return err !== null && typeof err === "object" && typeof err.wireCode === "string";
}
function recordFailure(id, err) {
  const now = Date.now();
  for (const [key, recorded] of failures) {
    if (recorded.expires <= now)
      failures.delete(key);
  }
  failures.delete(id);
  if (!isTypedFailure(err))
    return;
  while (failures.size >= MAX_PENDING_FETCH_STREAMS) {
    const oldest = failures.keys().next().value;
    if (oldest === void 0)
      break;
    failures.delete(oldest);
  }
  failures.set(id, { failure: settledFailure(err), expires: now + FETCH_STREAM_FAILURE_TTL_MS });
}
function recordingFailure(id, source) {
  const reader = source.getReader();
  return new ReadableStream({
    type: "bytes",
    async pull(controller) {
      let next;
      try {
        next = await reader.read();
      } catch (err) {
        recordFailure(id, err);
        throw err;
      }
      if (next.done) {
        controller.close();
        controller.byobRequest?.respond(0);
        return;
      }
      if (next.value.length > 0)
        controller.enqueue(new Uint8Array(next.value));
    },
    cancel(reason) {
      return reader.cancel(reason);
    }
  });
}
function takeFetchStreamFailure(id) {
  const recorded = failures.get(id);
  failures.delete(id);
  if (!recorded || recorded.expires <= Date.now())
    return null;
  return recorded.failure;
}
function withRemoteFailure(source, lookup) {
  if (!(source instanceof ReadableStream))
    return source;
  const reader = source.getReader();
  return new ReadableStream({
    type: "bytes",
    async pull(controller) {
      let next;
      try {
        next = await reader.read();
      } catch (err) {
        let recorded = null;
        try {
          recorded = await lookup();
        } catch {
          recorded = null;
        }
        const failure = recorded;
        if (failure && typeof failure === "object" && typeof failure.code === "string") {
          throw PluginError.fromWire(failure.code || "internal", typeof failure.message === "string" ? failure.message : "", typeof failure.details === "string" ? failure.details : "");
        }
        throw err;
      }
      if (next.done) {
        controller.close();
        controller.byobRequest?.respond(0);
        return;
      }
      if (next.value.length > 0)
        controller.enqueue(new Uint8Array(next.value));
    },
    cancel(reason) {
      return reader.cancel(reason);
    }
  });
}
function settledFailure(err) {
  const e = err;
  const code = e && typeof e === "object" ? typeof e.wireCode === "string" ? e.wireCode : typeof e.code === "string" ? e.code : "internal" : "internal";
  const message = err instanceof Error ? err.message : typeof err === "string" ? err : String(err);
  let details = "";
  if (err instanceof PluginError) {
    details = err.detailsText;
  } else {
    const raw = e && typeof e === "object" ? e.details : void 0;
    if (raw !== null && typeof raw === "object" && !Array.isArray(raw)) {
      try {
        details = JSON.stringify(raw) ?? "";
      } catch {
        details = "";
      }
    }
  }
  return { code, message, details };
}
async function settleOpenFetchStream(id) {
  try {
    return { ok: await openFetchStream(id) };
  } catch (err) {
    return { err: settledFailure(err) };
  }
}
function openedFetchBody(reply) {
  const settled = reply;
  if (settled && typeof settled === "object" && settled.err && typeof settled.err === "object") {
    const { code, message, details } = settled.err;
    throw PluginError.fromWire(typeof code === "string" && code ? code : "internal", typeof message === "string" ? message : "", typeof details === "string" ? details : "");
  }
  if (settled && typeof settled === "object" && "ok" in settled && settled.ok != null) {
    return settled.ok;
  }
  throw PluginError.fromWire("internal", "openFetchStream answered neither a body nor an error");
}
async function releaseFetchStream(id) {
  const entry = pending.get(id);
  if (entry) {
    forget(id, entry);
    queueRelease(id, entry);
  }
  if (unconfirmed.size > 0)
    await flushReleases();
}
function bodyStream(value, startOffset, validator) {
  if (value instanceof Uint8Array) {
    return new Response(value).body ?? emptyStream();
  }
  if (value instanceof Response) {
    const step = answerStep({
      status: value.status,
      contentRange: value.headers.get("content-range"),
      validator: responseValidator(value)
    }, startOffset, validator);
    switch (step.kind) {
      case "body":
        if (step.length === void 0)
          return value.body ?? emptyStream();
        return trimmedStream(value.body ?? emptyStream(), 0, step.length);
      case "skip":
        return trimmedStream(value.body ?? emptyStream(), step.count, step.length);
      case "empty":
        void value.body?.cancel();
        return emptyStream();
      case "fail":
        void value.body?.cancel();
        throw PluginError.fromWire("unavailable", step.message);
    }
  }
  return value;
}
function emptyStream() {
  return new ReadableStream({
    type: "bytes",
    start(controller) {
      controller.close();
    }
  });
}
function answerStep(answer, startOffset, validator) {
  if (startOffset > 0 && answer.validator !== void 0 && validator !== void 0 && answer.validator !== validator) {
    return { kind: "fail", message: "store answered another version of the file" };
  }
  if (answer.status === 416 && startOffset > 0) {
    const held = parseUnsatisfiedRange(answer.contentRange);
    if (held === startOffset)
      return { kind: "empty" };
  }
  let range;
  if (answer.status === 206) {
    range = parseContentRange(answer.contentRange);
    if (range === void 0) {
      return { kind: "fail", message: "store answered HTTP 206 with a bad Content-Range" };
    }
    if (range.total !== void 0 && range.end + 1 !== range.total) {
      return {
        kind: "fail",
        message: `store answered ${answer.contentRange ?? ""}, not the rest of the file`
      };
    }
  } else if (answer.status !== 200) {
    return { kind: "fail", message: `store answered HTTP ${answer.status}` };
  }
  const begins = range?.start ?? 0;
  const length = range === void 0 ? void 0 : range.end - range.start + 1;
  if (begins === 0 && startOffset > 0 && answer.validator === validator) {
    if (length === void 0)
      return { kind: "skip", count: startOffset };
    if (length < startOffset) {
      return {
        kind: "fail",
        message: `store answered ${length} bytes, fewer than the ${startOffset} the host holds`
      };
    }
    return { kind: "skip", count: startOffset, length: length - startOffset };
  }
  if (begins !== startOffset) {
    return {
      kind: "fail",
      message: `store answered from byte ${begins}, not the promised ${startOffset}`
    };
  }
  return length === void 0 ? { kind: "body" } : { kind: "body", length };
}
function trimOws(value) {
  return value.replace(/^[ \t]+|[ \t]+$/g, "");
}
function parseContentRange(value) {
  if (!value)
    return void 0;
  const m = /^bytes ([0-9]{1,15})-([0-9]{1,15})\/([0-9]{1,15}|\*)$/i.exec(trimOws(value));
  if (!m)
    return void 0;
  const start = Number(m[1]);
  const end = Number(m[2]);
  if (end < start)
    return void 0;
  const total = m[3] === "*" ? void 0 : Number(m[3]);
  if (total !== void 0 && end >= total)
    return void 0;
  return { start, end, total };
}
function parseUnsatisfiedRange(value) {
  const m = /^bytes \*\/([0-9]{1,15})$/i.exec(trimOws(value ?? ""));
  return m ? Number(m[1]) : void 0;
}
function responseValidator(response) {
  const etag = response.headers.get("etag");
  const candidate = etag && !etag.startsWith("W/") ? etag : response.headers.get("last-modified") ?? void 0;
  if (!candidate)
    return void 0;
  return new TextEncoder().encode(candidate).length <= MAX_FETCH_VALIDATOR_BYTES ? candidate : void 0;
}
function isValidFetchKey(key) {
  return key.length >= 1 && key.length <= MAX_FETCH_KEY_BYTES && /^[a-z0-9-]+$/.test(key) && !/^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])$/.test(key);
}
function fetchResume(params, key) {
  return (params.resume ?? []).find((entry) => entry.key === key);
}
function resumableBody(params, key, url, init = {}, validator) {
  const held = fetchResume(params, key);
  const same = (held?.validator ?? void 0) === validator;
  const startOffset = held && held.offset > 0 && same ? held.offset : 0;
  const body = async () => {
    const headers = new Headers(init.headers);
    headers.delete("range");
    headers.delete("if-range");
    if (startOffset > 0) {
      headers.set("range", `bytes=${startOffset}-`);
      if (validator)
        headers.set("if-range", validator);
    }
    return fetch(url, { ...init, headers });
  };
  return validator === void 0 ? { startOffset, body } : { startOffset, body, validator };
}
function trimmedStream(source, skip, length) {
  const reader = source.getReader();
  let skipLeft = skip;
  let sent = 0;
  return new ReadableStream({
    type: "bytes",
    async pull(controller) {
      for (; ; ) {
        const { done, value } = await reader.read();
        if (done) {
          if (skipLeft > 0) {
            throw PluginError.fromWire("unavailable", `store sent ${skip - skipLeft} of the ${skip} bytes the host holds`);
          }
          if (length !== void 0 && sent < length) {
            throw PluginError.fromWire("unavailable", `store sent ${sent} of the ${length} bytes it promised`);
          }
          controller.close();
          controller.byobRequest?.respond(0);
          return;
        }
        let chunk = value;
        if (skipLeft > 0) {
          const dropped = Math.min(skipLeft, chunk.length);
          skipLeft -= dropped;
          chunk = chunk.subarray(dropped);
        }
        if (chunk.length === 0)
          continue;
        if (length !== void 0 && sent + chunk.length > length) {
          void reader.cancel();
          throw PluginError.fromWire("unavailable", `store sent more than the ${length} bytes it promised`);
        }
        sent += chunk.length;
        controller.enqueue(chunk.slice());
        return;
      }
    },
    cancel(reason) {
      return reader.cancel(reason);
    }
  });
}
function prepareFetchReply(fetched) {
  const files = Array.isArray(fetched.files) ? fetched.files : [];
  if (files.length > MAX_FETCHED_FILES) {
    throw PluginError.fromWire("invalid_params", `fetch returned ${files.length} files, more than ${MAX_FETCHED_FILES}`);
  }
  const seen = /* @__PURE__ */ new Set();
  const checked = files.map((file) => {
    if (!isValidFetchKey(file.key) || seen.has(file.key)) {
      throw PluginError.fromWire("invalid_params", `bad or repeated fetched file key ${file.key}`);
    }
    seen.add(file.key);
    const { body, ...meta } = file;
    if (body instanceof Response || body instanceof ReadableStream) {
      throw PluginError.fromWire("invalid_params", `fetched file ${file.key}: return a function that makes the body, so it is opened when the host reads the file`);
    }
    const startOffset = file.startOffset ?? 0;
    const open = typeof body === "function" ? body : () => body;
    return { meta, startOffset, open, validator: file.validator ?? void 0 };
  });
  const refs = registerFetchReply(checked);
  const marked = checked.map(({ meta, startOffset }, i) => ({
    ...meta,
    startOffset,
    body: { fetchStream: refs[i]?.id ?? "" }
  }));
  return { ...fetched, files: marked };
}
function adoptFetchReply(marked, open, release) {
  const listed = Array.isArray(marked?.files) ? marked.files : [];
  const ids = listed.map((file) => {
    const id = file.body?.fetchStream;
    if (typeof id !== "string" || !id) {
      throw PluginError.fromWire("internal", `fetched file ${file.key} has no body`);
    }
    return id;
  });
  const refs = registerFetchReply(listed.map((file, i) => ({
    open: () => open(ids[i] ?? ""),
    startOffset: file.startOffset,
    validator: file.validator ?? void 0,
    remoteId: ids[i] ?? ""
  })), release, new Set(ids));
  const files = listed.map((file, i) => ({
    ...file,
    body: refs[i]
  }));
  return { ...marked, files };
}
function releaseFetchStreams(ids) {
  for (const id of ids) {
    const entry = pending.get(id);
    if (entry)
      forget(id, entry);
  }
}

// dist/db-capnp.js
var WORD = 8;
var MAX_TRAVERSAL_WORDS = 64 * 1024;
var NO_CAPS = {
  exportCap() {
    throw new Error("message carries a capability but no CapTable was provided");
  },
  importCap(index) {
    if (index === null) {
      return null;
    }
    throw new Error("message carries a capability but no CapTable was provided");
  }
};
var textEncoder = new TextEncoder();
var textDecoder = new TextDecoder();
var CapnpMessage = class {
  buf;
  view;
  /** Words used in the segment, including the root pointer at word 0. */
  usedWords = 1;
  constructor() {
    this.buf = new Uint8Array(256);
    this.view = new DataView(this.buf.buffer, this.buf.byteOffset, this.buf.byteLength);
  }
  alloc(nWords) {
    const off = this.usedWords;
    this.usedWords += nWords;
    this.ensure((this.usedWords + 1) * WORD);
    return off;
  }
  initRoot(dataWords, pointerWords) {
    const off = this.alloc(dataWords + pointerWords);
    this.writeStructPointer(0, off, dataWords, pointerWords);
    return new CapnpStruct(this, off, dataWords, pointerWords);
  }
  finish() {
    const segBytes = this.usedWords * WORD;
    const out = new Uint8Array(WORD + segBytes);
    const view = new DataView(out.buffer);
    view.setUint32(0, 0, true);
    view.setUint32(4, this.usedWords, true);
    out.set(this.buf.subarray(0, segBytes), WORD);
    return out;
  }
  writeStructPointer(ptrWord, targetWord, dataWords, pointerWords) {
    const offset = targetWord - (ptrWord + 1);
    const word = 0n | BigInt(offset & 1073741823) << 2n | BigInt(dataWords) << 32n | BigInt(pointerWords) << 48n;
    this.setWord(ptrWord, word);
  }
  writeListPointer(ptrWord, targetWord, elementSize, listLength) {
    const offset = targetWord - (ptrWord + 1);
    const word = 1n | BigInt(offset & 1073741823) << 2n | BigInt(elementSize) << 32n | BigInt(listLength) << 35n;
    this.setWord(ptrWord, word);
  }
  writeCapPointer(ptrWord, index) {
    this.setWord(ptrWord, 3n | BigInt(index) << 32n);
  }
  writeEmptyCompositeList(ptrWord, dataWords, pointerWords) {
    const tagWord = this.alloc(1);
    this.writeListPointer(ptrWord, tagWord, 7, 0);
    const tag = 0n | BigInt(dataWords) << 32n | BigInt(pointerWords) << 48n;
    this.setWord(tagWord, tag);
  }
  initStructList(ptrWord, count, dataWords, pointerWords) {
    if (count === 0) {
      this.writeEmptyCompositeList(ptrWord, dataWords, pointerWords);
      return [];
    }
    const elemWords = dataWords + pointerWords;
    const payloadWords = count * elemWords;
    const tagWord = this.alloc(1 + payloadWords);
    this.writeListPointer(ptrWord, tagWord, 7, payloadWords);
    const tag = 0n | BigInt(count) << 2n | BigInt(dataWords) << 32n | BigInt(pointerWords) << 48n;
    this.setWord(tagWord, tag);
    const out = [];
    for (let i = 0; i < count; i++) {
      out.push(new CapnpStruct(this, tagWord + 1 + i * elemWords, dataWords, pointerWords));
    }
    return out;
  }
  setText(ptrWord, value) {
    const encoded = textEncoder.encode(value);
    const withNul = new Uint8Array(encoded.length + 1);
    withNul.set(encoded, 0);
    this.setByteList(ptrWord, withNul);
  }
  setData(ptrWord, value) {
    this.setByteList(ptrWord, value);
  }
  setByteList(ptrWord, bytes) {
    if (bytes.length === 0) {
      this.writeListPointer(ptrWord, ptrWord + 1, 2, 0);
      return;
    }
    const nWords = Math.ceil(bytes.length / WORD);
    const target = this.alloc(nWords);
    this.buf.set(bytes, target * WORD);
    this.writeListPointer(ptrWord, target, 2, bytes.length);
  }
  /**
   * Allocates a list of `count` pointers.
   *
   * @param ptrWord - Word holding the list pointer.
   * @param count - Number of pointer elements.
   * @returns The word of each element, in order.
   */
  setPointerList(ptrWord, count) {
    if (count === 0) {
      this.writeListPointer(ptrWord, ptrWord + 1, 6, 0);
      return [];
    }
    const target = this.alloc(count);
    this.writeListPointer(ptrWord, target, 6, count);
    const out = [];
    for (let i = 0; i < count; i++) {
      out.push(target + i);
    }
    return out;
  }
  setTextList(ptrWord, values) {
    const words = this.setPointerList(ptrWord, values.length);
    for (let i = 0; i < values.length; i++) {
      this.setText(words[i], values[i]);
    }
  }
  setDataList(ptrWord, values) {
    const words = this.setPointerList(ptrWord, values.length);
    for (let i = 0; i < values.length; i++) {
      this.setData(words[i], values[i]);
    }
  }
  /**
   * Writes a `List(UInt16)` / `List(UInt32)` (element size codes 3 / 4).
   *
   * @param ptrWord - Word holding the list pointer.
   * @param values - Unsigned integers in range for `byteWidth`.
   * @param byteWidth - `2` for UInt16 (enums), `4` for UInt32.
   */
  setUintList(ptrWord, values, byteWidth) {
    const count = values.length;
    const sizeCode = byteWidth === 2 ? 3 : 4;
    if (count === 0) {
      this.writeListPointer(ptrWord, ptrWord + 1, sizeCode, 0);
      return;
    }
    const target = this.alloc(Math.ceil(count * byteWidth / WORD));
    const view = new DataView(this.buf.buffer, this.buf.byteOffset + target * WORD);
    for (let i = 0; i < count; i++) {
      if (byteWidth === 2) {
        view.setUint16(i * 2, values[i], true);
      } else {
        view.setUint32(i * 4, values[i], true);
      }
    }
    this.writeListPointer(ptrWord, target, sizeCode, count);
  }
  /**
   * Writes a `List(Float64)` (element size 8 bytes) at `ptrWord`.
   *
   * @param ptrWord - Word of the list pointer.
   * @param values - The values, little-endian IEEE 754.
   */
  setFloat64List(ptrWord, values) {
    const count = values.length;
    if (count === 0) {
      this.writeListPointer(ptrWord, ptrWord + 1, 5, 0);
      return;
    }
    const target = this.alloc(count);
    const view = new DataView(this.buf.buffer, this.buf.byteOffset + target * WORD);
    for (let i = 0; i < count; i++) {
      view.setFloat64(i * 8, values[i], true);
    }
    this.writeListPointer(ptrWord, target, 5, count);
  }
  setBoolList(ptrWord, values) {
    const count = values.length;
    if (count === 0) {
      this.writeListPointer(ptrWord, ptrWord + 1, 1, 0);
      return;
    }
    const target = this.alloc(Math.ceil(count / 64));
    const base = target * WORD;
    for (let i = 0; i < count; i++) {
      if (values[i]) {
        this.buf[base + (i >> 3)] |= 1 << (i & 7);
      }
    }
    this.writeListPointer(ptrWord, target, 1, count);
  }
  setUint16(word, fieldIndex, value) {
    this.view.setUint16(word * WORD + fieldIndex * 2, value, true);
  }
  setInt32(word, fieldIndex, value) {
    this.view.setInt32(word * WORD + fieldIndex * 4, value | 0, true);
  }
  setUint32(word, fieldIndex, value) {
    this.view.setUint32(word * WORD + fieldIndex * 4, value >>> 0, true);
  }
  setInt64(word, fieldIndex, value) {
    this.view.setBigInt64(word * WORD + fieldIndex * 8, value, true);
  }
  setUint64(word, fieldIndex, value) {
    this.view.setBigUint64(word * WORD + fieldIndex * 8, value, true);
  }
  setFloat32(word, fieldIndex, value) {
    this.view.setFloat32(word * WORD + fieldIndex * 4, value, true);
  }
  setFloat64(word, fieldIndex, value) {
    this.view.setFloat64(word * WORD + fieldIndex * 8, value, true);
  }
  setBool(word, bitIndex, value) {
    const byteOff = word * WORD + (bitIndex >> 3);
    const mask = 1 << (bitIndex & 7);
    if (value) {
      this.buf[byteOff] |= mask;
    } else {
      this.buf[byteOff] &= ~mask;
    }
  }
  setWord(word, value) {
    this.view.setBigUint64(word * WORD, value, true);
  }
  ensure(bytes) {
    if (this.buf.byteLength >= bytes) {
      return;
    }
    let n = this.buf.byteLength;
    while (n < bytes) {
      n *= 2;
    }
    const next = new Uint8Array(n);
    next.set(this.buf);
    this.buf = next;
    this.view = new DataView(this.buf.buffer, this.buf.byteOffset, this.buf.byteLength);
  }
};
var CapnpStruct = class _CapnpStruct {
  msg;
  word;
  dataWords;
  pointerWords;
  constructor(msg, word, dataWords, pointerWords) {
    this.msg = msg;
    this.word = word;
    this.dataWords = dataWords;
    this.pointerWords = pointerWords;
  }
  pointerWord(index) {
    if (index >= this.pointerWords) {
      throw new Error("pointer index outside struct pointer section");
    }
    return this.word + this.dataWords + index;
  }
  setUint16(fieldIndex, value) {
    this.msg.setUint16(this.word, fieldIndex, value);
  }
  setInt32(fieldIndex, value) {
    this.msg.setInt32(this.word, fieldIndex, value);
  }
  setUint32(fieldIndex, value) {
    this.msg.setUint32(this.word, fieldIndex, value);
  }
  setInt64(fieldIndex, value) {
    this.msg.setInt64(this.word, fieldIndex, value);
  }
  setUint64(fieldIndex, value) {
    this.msg.setUint64(this.word, fieldIndex, value);
  }
  setFloat32(fieldIndex, value) {
    this.msg.setFloat32(this.word, fieldIndex, value);
  }
  setFloat64(fieldIndex, value) {
    this.msg.setFloat64(this.word, fieldIndex, value);
  }
  setBool(bitIndex, value) {
    this.msg.setBool(this.word, bitIndex, value);
  }
  setText(pointerIndex, value) {
    this.msg.setText(this.pointerWord(pointerIndex), value);
  }
  setData(pointerIndex, value) {
    this.msg.setData(this.pointerWord(pointerIndex), value);
  }
  setCap(pointerIndex, index) {
    this.msg.writeCapPointer(this.pointerWord(pointerIndex), index);
  }
  setTextList(pointerIndex, values) {
    this.msg.setTextList(this.pointerWord(pointerIndex), values);
  }
  setDataList(pointerIndex, values) {
    this.msg.setDataList(this.pointerWord(pointerIndex), values);
  }
  setBoolList(pointerIndex, values) {
    this.msg.setBoolList(this.pointerWord(pointerIndex), values);
  }
  setUint16List(pointerIndex, values) {
    this.msg.setUintList(this.pointerWord(pointerIndex), values, 2);
  }
  setUint32List(pointerIndex, values) {
    this.msg.setUintList(this.pointerWord(pointerIndex), values, 4);
  }
  setFloat64List(pointerIndex, values) {
    this.msg.setFloat64List(this.pointerWord(pointerIndex), values);
  }
  initStructList(pointerIndex, count, dataWords, pointerWords) {
    return this.msg.initStructList(this.pointerWord(pointerIndex), count, dataWords, pointerWords);
  }
  initStruct(pointerIndex, dataWords, pointerWords) {
    const ptrWord = this.pointerWord(pointerIndex);
    const off = this.msg.alloc(dataWords + pointerWords);
    this.msg.writeStructPointer(ptrWord, off, dataWords, pointerWords);
    return new _CapnpStruct(this.msg, off, dataWords, pointerWords);
  }
};
var CapnpReader = class {
  view;
  segOff;
  size0;
  /** Largest segment, pointer list or composite list, in words. */
  maxWords;
  /**
   * Words the reader may still visit. Every struct and list reached is
   * charged its size, so a message whose pointers alias one large value
   * many times over cannot materialize more than the budget, as the Cap'n
   * Proto traversal limit does.
   */
  remaining;
  /**
   * @param bytes - Unpacked single-segment message.
   * @param maxWords - Traversal budget in words; the default suits control
   *   messages, a streamed result frame passes the budget its stream
   *   negotiated.
   */
  constructor(bytes, maxWords = MAX_TRAVERSAL_WORDS) {
    this.maxWords = maxWords;
    this.remaining = maxWords;
    if (bytes.byteLength < WORD) {
      throw new Error("truncated Cap'n message");
    }
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const nsegMinus = this.view.getUint32(0, true);
    if (nsegMinus + 1 !== 1) {
      throw new Error("multi-segment Cap'n messages are not supported");
    }
    const size0 = this.view.getUint32(4, true);
    this.segOff = WORD;
    this.size0 = size0;
    if (this.segOff + size0 * WORD > bytes.byteLength) {
      throw new Error("truncated Cap'n segment");
    }
    if (size0 > this.maxWords) {
      throw new Error("Cap'n segment exceeds traversal budget");
    }
  }
  root(dataWords, pointerWords) {
    return this.structAt(0, dataWords, pointerWords);
  }
  structAt(ptrWord, dataWords, pointerWords) {
    void dataWords;
    void pointerWords;
    const word = this.readWord(ptrWord);
    if (word === 0n) {
      return new StructReader(this, 0, 0, 0);
    }
    const a = Number(word & 3n);
    if (a === 2 || a === 3) {
      throw new Error("far pointers are not supported");
    }
    if (a !== 0) {
      throw new Error("expected struct pointer");
    }
    const offset = signExtend30(Number(word >> 2n & 0x3fffffffn));
    const dw = Number(word >> 32n & 0xffffn);
    const pw = Number(word >> 48n & 0xffffn);
    const target = ptrWord + 1 + offset;
    this.visit(target, dw + pw);
    return new StructReader(this, target, dw, pw);
  }
  readWord(word) {
    this.checkRange(word, 1);
    return this.view.getBigUint64(this.segOff + word * WORD, true);
  }
  checkRange(word, nWords) {
    if (word < 0 || nWords < 0 || word + nWords > this.size0) {
      throw new Error("Cap'n pointer out of segment");
    }
  }
  /**
   * Checks that `nWords` from `word` lie in the segment and charges them to
   * the traversal budget.
   *
   * @param word - First word of the struct or list reached.
   * @param nWords - Its size in words.
   * @throws When the range leaves the segment or exhausts the budget.
   */
  visit(word, nWords) {
    this.checkRange(word, nWords);
    this.charge(nWords);
  }
  /**
   * Charges `nWords` to the traversal budget without a range check, for
   * elements that occupy no words of their own.
   *
   * @param nWords - Words to charge.
   * @throws `Error` when the budget is exhausted.
   */
  charge(nWords) {
    this.remaining -= nWords;
    if (this.remaining < 0) {
      throw new Error("Cap'n message exceeds traversal budget");
    }
  }
  listPointer(ptrWord, expectSize) {
    const word = this.readWord(ptrWord);
    if (word === 0n) {
      return null;
    }
    const a = Number(word & 3n);
    if (a === 2 || a === 3) {
      throw new Error("far pointers are not supported");
    }
    if (a !== 1) {
      throw new Error("expected list pointer");
    }
    const offset = signExtend30(Number(word >> 2n & 0x3fffffffn));
    const c = Number(word >> 32n & 7n);
    const d = Number(word >> 35n);
    if (c !== expectSize) {
      throw new Error(`expected list element size ${expectSize}, found ${c}`);
    }
    return { target: ptrWord + 1 + offset, length: d };
  }
  getUint16(word, fieldIndex) {
    return this.view.getUint16(this.segOff + word * WORD + fieldIndex * 2, true);
  }
  getInt32(word, fieldIndex) {
    return this.view.getInt32(this.segOff + word * WORD + fieldIndex * 4, true);
  }
  getUint32(word, fieldIndex) {
    return this.view.getUint32(this.segOff + word * WORD + fieldIndex * 4, true);
  }
  getInt64(word, fieldIndex) {
    return this.view.getBigInt64(this.segOff + word * WORD + fieldIndex * 8, true);
  }
  getUint64(word, fieldIndex) {
    return this.view.getBigUint64(this.segOff + word * WORD + fieldIndex * 8, true);
  }
  getFloat32(word, fieldIndex) {
    return this.view.getFloat32(this.segOff + word * WORD + fieldIndex * 4, true);
  }
  getFloat64(word, fieldIndex) {
    return this.view.getFloat64(this.segOff + word * WORD + fieldIndex * 8, true);
  }
  getBool(word, bitIndex) {
    const byteOff = this.segOff + word * WORD + (bitIndex >> 3);
    return (this.view.getUint8(byteOff) & 1 << (bitIndex & 7)) !== 0;
  }
  readByteList(ptrWord) {
    const lp = this.listPointer(ptrWord, 2);
    if (lp === null) {
      return new Uint8Array(0);
    }
    const nWords = lp.length === 0 ? 0 : Math.ceil(lp.length / WORD);
    this.visit(lp.target, nWords);
    const start = this.segOff + lp.target * WORD;
    if (start + lp.length > this.view.byteLength) {
      throw new Error("truncated Cap'n byte list");
    }
    return new Uint8Array(this.view.buffer, this.view.byteOffset + start, lp.length);
  }
  readText(ptrWord) {
    const bytes = this.readByteList(ptrWord);
    const end = bytes.length > 0 && bytes[bytes.length - 1] === 0 ? bytes.length - 1 : bytes.length;
    return textDecoder.decode(bytes.subarray(0, end));
  }
  readCapIndex(ptrWord) {
    const word = this.readWord(ptrWord);
    if (word === 0n) {
      return null;
    }
    if ((word & 3n) !== 3n) {
      throw new Error("expected capability pointer");
    }
    return Number(word >> 32n);
  }
  pointerList(ptrWord) {
    const lp = this.listPointer(ptrWord, 6);
    if (lp === null || lp.length === 0) {
      return [];
    }
    if (lp.length > this.maxWords) {
      throw new Error("pointer list exceeds traversal budget");
    }
    this.visit(lp.target, lp.length);
    const out = [];
    for (let i = 0; i < lp.length; i++) {
      out.push(lp.target + i);
    }
    return out;
  }
  readTextList(ptrWord) {
    return this.pointerList(ptrWord).map((w) => this.readText(w));
  }
  readDataList(ptrWord) {
    return this.pointerList(ptrWord).map((w) => this.readByteList(w));
  }
  /**
   * Reads a `List(UInt16)` / `List(UInt32)`.
   *
   * @param ptrWord - Word holding the list pointer.
   * @param byteWidth - `2` for UInt16 (enums), `4` for UInt32.
   * @returns Decoded unsigned integers.
   */
  readUintList(ptrWord, byteWidth) {
    const lp = this.listPointer(ptrWord, byteWidth === 2 ? 3 : 4);
    if (lp === null || lp.length === 0) {
      return [];
    }
    this.visit(lp.target, Math.ceil(lp.length * byteWidth / WORD));
    const base = this.segOff + lp.target * WORD;
    const out = [];
    for (let i = 0; i < lp.length; i++) {
      out.push(byteWidth === 2 ? this.view.getUint16(base + i * 2, true) : this.view.getUint32(base + i * 4, true));
    }
    return out;
  }
  /**
   * Reads a `List(Float64)` at `ptrWord`.
   *
   * @param ptrWord - Word of the list pointer.
   * @returns The values; `[]` for a null or empty list.
   */
  readFloat64List(ptrWord) {
    const lp = this.listPointer(ptrWord, 5);
    if (lp === null || lp.length === 0) {
      return [];
    }
    this.visit(lp.target, lp.length);
    const base = this.segOff + lp.target * WORD;
    const out = [];
    for (let i = 0; i < lp.length; i++) {
      out.push(this.view.getFloat64(base + i * 8, true));
    }
    return out;
  }
  readBoolList(ptrWord) {
    const lp = this.listPointer(ptrWord, 1);
    if (lp === null || lp.length === 0) {
      return [];
    }
    this.visit(lp.target, Math.ceil(lp.length / 64));
    const base = this.segOff + lp.target * WORD;
    const out = [];
    for (let i = 0; i < lp.length; i++) {
      out.push((this.view.getUint8(base + (i >> 3)) >> (i & 7) & 1) === 1);
    }
    return out;
  }
  readStructList(ptrWord, dataWords, pointerWords) {
    void dataWords;
    void pointerWords;
    const lp = this.listPointer(ptrWord, 7);
    if (lp === null) {
      return [];
    }
    const { tagWord, count, dw, pw } = this.compositeTag(lp);
    const elemWords = dw + pw;
    this.checkRange(tagWord, 1 + count * elemWords);
    this.charge(1 + Math.max(count * elemWords, count));
    const out = [];
    for (let i = 0; i < count; i++) {
      out.push(new StructReader(this, tagWord + 1 + i * elemWords, dw, pw));
    }
    return out;
  }
  /**
   * Element count of a composite list without visiting its elements, so a
   * caller can refuse a list that is too long before any element decodes.
   *
   * @param ptrWord - Word holding the list pointer.
   * @returns The number of elements the list's tag announces, `0` for a
   *   null or empty list.
   * @throws `Error` when the pointer is not a composite list pointer or the
   *   count exceeds the list's payload.
   */
  readStructListLength(ptrWord) {
    const lp = this.listPointer(ptrWord, 7);
    if (lp === null) {
      return 0;
    }
    return this.compositeTag(lp).count;
  }
  /**
   * The tag word of a composite list: its element count and element shape.
   *
   * A composite list of zero words still carries its tag (zero-width
   * elements, or no elements), so the tag is read whenever the pointer is
   * not null.
   *
   * @param lp - A composite (element size 7) list pointer.
   * @returns The tag's word, element count, data words and pointer words.
   * @throws `Error` when the count exceeds the list's payload or the
   *   traversal budget.
   */
  compositeTag(lp) {
    const tagWord = lp.target;
    this.checkRange(tagWord, 1);
    const tag = this.readWord(tagWord);
    const count = Number(tag >> 2n & 0x3fffffffn);
    const dw = Number(tag >> 32n & 0xffffn);
    const pw = Number(tag >> 48n & 0xffffn);
    const elemWords = dw + pw;
    if (elemWords > 0 && count > Math.floor(lp.length / elemWords)) {
      throw new Error("composite list count exceeds payload");
    }
    if (count > this.maxWords) {
      throw new Error("composite list count exceeds traversal budget");
    }
    return { tagWord, count, dw, pw };
  }
};
function signExtend30(n) {
  const v = n & 1073741823;
  return v & 536870912 ? v - 1073741824 : v;
}
var StructReader = class _StructReader {
  reader;
  word;
  dataWords;
  pointerWords;
  constructor(reader, word, dataWords, pointerWords) {
    this.reader = reader;
    this.word = word;
    this.dataWords = dataWords;
    this.pointerWords = pointerWords;
  }
  hasData(fieldIndex, size) {
    return (fieldIndex + 1) * size <= this.dataWords * WORD;
  }
  pointerWord(index) {
    if (index >= this.pointerWords) {
      return null;
    }
    return this.word + this.dataWords + index;
  }
  getUint16(fieldIndex) {
    return this.hasData(fieldIndex, 2) ? this.reader.getUint16(this.word, fieldIndex) : 0;
  }
  getInt32(fieldIndex) {
    return this.hasData(fieldIndex, 4) ? this.reader.getInt32(this.word, fieldIndex) : 0;
  }
  getUint32(fieldIndex) {
    return this.hasData(fieldIndex, 4) ? this.reader.getUint32(this.word, fieldIndex) : 0;
  }
  getInt64(fieldIndex) {
    return this.hasData(fieldIndex, 8) ? this.reader.getInt64(this.word, fieldIndex) : 0n;
  }
  getUint64(fieldIndex) {
    return this.hasData(fieldIndex, 8) ? this.reader.getUint64(this.word, fieldIndex) : 0n;
  }
  getFloat32(fieldIndex) {
    return this.hasData(fieldIndex, 4) ? this.reader.getFloat32(this.word, fieldIndex) : 0;
  }
  getFloat64(fieldIndex) {
    return this.hasData(fieldIndex, 8) ? this.reader.getFloat64(this.word, fieldIndex) : 0;
  }
  getBool(bitIndex) {
    if (bitIndex >= this.dataWords * 64) {
      return false;
    }
    return this.reader.getBool(this.word, bitIndex);
  }
  getText(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? "" : this.reader.readText(ptr);
  }
  getData(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? new Uint8Array(0) : this.reader.readByteList(ptr);
  }
  getCapIndex(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? null : this.reader.readCapIndex(ptr);
  }
  getTextList(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readTextList(ptr);
  }
  getDataList(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readDataList(ptr);
  }
  getBoolList(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readBoolList(ptr);
  }
  getUint16List(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readUintList(ptr, 2);
  }
  getUint32List(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readUintList(ptr, 4);
  }
  getFloat64List(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readFloat64List(ptr);
  }
  getStructList(pointerIndex, dataWords, pointerWords) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? [] : this.reader.readStructList(ptr, dataWords, pointerWords);
  }
  /**
   * Element count of the composite list at `pointerIndex`, read from its tag
   * alone (see {@link CapnpReader.readStructListLength}).
   *
   * @param pointerIndex - Pointer field index.
   * @returns The announced element count, `0` for a null or empty list.
   */
  getStructListLength(pointerIndex) {
    const ptr = this.pointerWord(pointerIndex);
    return ptr === null ? 0 : this.reader.readStructListLength(ptr);
  }
  getStruct(pointerIndex, dataWords, pointerWords) {
    const ptr = this.pointerWord(pointerIndex);
    if (ptr === null) {
      return new _StructReader(this.reader, 0, 0, 0);
    }
    return this.reader.structAt(ptr, dataWords, pointerWords);
  }
};

// dist/generated-wire.js
function encodeMessage(codec, value, caps = NO_CAPS) {
  const msg = new CapnpMessage();
  codec.write(msg.initRoot(codec.dataWords, codec.pointerCount), value, caps);
  return msg.finish();
}
function decodeMessage(codec, bytes, caps = NO_CAPS) {
  return codec.read(new CapnpReader(bytes).root(codec.dataWords, codec.pointerCount), caps);
}
function ord(table2, name, enumName) {
  const i = table2.indexOf(name);
  if (i < 0) {
    throw new Error(`unknown ${enumName} value: ${name}`);
  }
  return i;
}
function fromOrd(table2, ordinal, enumName) {
  const v = table2[ordinal];
  if (v === void 0) {
    throw new Error(`unknown ${enumName} ordinal: ${ordinal}`);
  }
  return v;
}
function fromOrdOr(table2, ordinal, fallback) {
  return table2[ordinal] ?? fallback;
}
function unknownUnion(struct, member) {
  return new Error(`unknown ${struct} union member: ${String(member)}`);
}
var EMPTY_BYTES = new Uint8Array(0);
var PluginErrorCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.code ?? "");
    s.setText(1, v.message ?? "");
    s.setText(2, v.details ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      code: s.getText(0),
      message: s.getText(1),
      details: s.getText(2)
    };
  }
};
var ObjectMetadataCodec = {
  dataWords: 2,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.size ?? 0));
    s.setText(1, v.contentType ?? "");
    s.setText(2, v.etag ?? "");
    s.setData(3, v.sha256 ?? EMPTY_BYTES);
    s.setUint64(1, BigInt(v.modifiedAtMs ?? 0));
    s.setText(4, v.versionId ?? "");
    s.setText(5, v.signature ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      size: Number(s.getUint64(0)),
      contentType: s.getText(1),
      etag: s.getText(2),
      sha256: s.getData(3),
      modifiedAtMs: Number(s.getUint64(1)),
      versionId: s.getText(4),
      signature: s.getText(5)
    };
  }
};
var ObjectInfoCodec = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.size ?? 0));
    s.setText(1, v.etag ?? "");
    s.setUint64(1, BigInt(v.modifiedAtMs ?? 0));
    s.setText(2, v.versionId ?? "");
    s.setText(3, v.signature ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      size: Number(s.getUint64(0)),
      etag: s.getText(1),
      modifiedAtMs: Number(s.getUint64(1)),
      versionId: s.getText(2),
      signature: s.getText(3)
    };
  }
};
var ListOptionsCodec = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.prefix ?? "");
    s.setText(1, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
    s.setBool(32, v.withSignatures ?? false);
    s.setUint64(1, BigInt(v.modifiedSinceMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      prefix: s.getText(0),
      cursor: s.getText(1),
      limit: s.getUint32(0),
      withSignatures: s.getBool(32),
      modifiedSinceMs: Number(s.getUint64(1))
    };
  }
};
var ListPageCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.objects ?? [];
      const items = s.initStructList(0, list.length, 2, 4);
      for (let i = 0; i < items.length; i++) {
        ObjectInfoCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    s.setBool(0, v.signaturesIncluded ?? false);
    s.setBool(1, v.modifiedSinceApplied ?? false);
  },
  read(s, caps) {
    return {
      objects: s.getStructList(0, 2, 4).map((item) => ObjectInfoCodec.read(item, caps)),
      nextCursor: s.getText(1),
      signaturesIncluded: s.getBool(0),
      modifiedSinceApplied: s.getBool(1)
    };
  }
};
var PutResultCodec = {
  dataWords: 3,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.bytesWritten ?? 0));
    s.setText(1, v.etag ?? "");
    s.setData(2, v.sha256 ?? EMPTY_BYTES);
    s.setUint64(1, BigInt(v.modifiedAtMs ?? 0));
    s.setText(3, v.versionId ?? "");
    s.setText(4, v.signature ?? "");
    s.setBool(128, v.conditionCheckedFirst ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      bytesWritten: Number(s.getUint64(0)),
      etag: s.getText(1),
      sha256: s.getData(2),
      modifiedAtMs: Number(s.getUint64(1)),
      versionId: s.getText(3),
      signature: s.getText(4),
      conditionCheckedFirst: s.getBool(128)
    };
  }
};
var CopyResultCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.bytesCopied ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      bytesCopied: Number(s.getUint64(0))
    };
  }
};
var MoveOptionsCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.noOverwrite ?? false);
    s.setText(0, v.ifSourceMatch ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      noOverwrite: s.getBool(0),
      ifSourceMatch: s.getText(0)
    };
  }
};
var MoveResultCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.atomic ?? false);
    s.setBool(1, v.alreadyMoved ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      atomic: s.getBool(0),
      alreadyMoved: s.getBool(1)
    };
  }
};
var KeyPairCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.from ?? "");
    s.setText(1, v.to ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      from: s.getText(0),
      to: s.getText(1)
    };
  }
};
var MoveManyTargetCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "pairs":
        s.setUint16(0, 0);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 0, 2);
          for (let i = 0; i < items.length; i++) {
            KeyPairCodec.write(items[i], list[i], caps);
          }
        }
        break;
      case "prefix":
        s.setUint16(0, 1);
        if (v.value != null) {
          KeyPairCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MoveManyTarget", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "pairs", value: s.getStructList(0, 0, 2).map((item) => KeyPairCodec.read(item, caps)) };
      case 1:
        return { kind: "prefix", value: KeyPairCodec.read(s.getStruct(0, 0, 2), caps) };
      default:
        throw unknownUnion("MoveManyTarget", disc);
    }
  }
};
var MoveManyRequestCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.target != null) {
      MoveManyTargetCodec.write(s.initStruct(0, 1, 1), v.target, caps);
    }
    s.setText(1, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
    if (v.options != null) {
      MoveOptionsCodec.write(s.initStruct(2, 1, 1), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      target: MoveManyTargetCodec.read(s.getStruct(0, 1, 1), caps),
      cursor: s.getText(1),
      limit: s.getUint32(0),
      options: MoveOptionsCodec.read(s.getStruct(2, 1, 1), caps)
    };
  }
};
var KeyOutcomeCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    if (v.error != null) {
      PluginErrorCodec.write(s.initStruct(1, 0, 3), v.error, caps);
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      error: PluginErrorCodec.read(s.getStruct(1, 0, 3), caps)
    };
  }
};
var MoveManyPageCodec = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        KeyOutcomeCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    s.setBool(0, v.atomic ?? false);
    s.setUint64(1, BigInt(v.objectsMoved ?? 0));
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 0, 2).map((item) => KeyOutcomeCodec.read(item, caps)),
      nextCursor: s.getText(1),
      atomic: s.getBool(0),
      objectsMoved: Number(s.getUint64(1))
    };
  }
};
var DeleteManyResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        KeyOutcomeCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 0, 2).map((item) => KeyOutcomeCodec.read(item, caps))
    };
  }
};
var HeadManyResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.objects ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        HeadOkCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      objects: s.getStructList(0, 1, 1).map((item) => HeadOkCodec.read(item, caps))
    };
  }
};
var TranslateKeysResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0)
    };
  }
};
var ChangesRequestCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      cursor: s.getText(0),
      limit: s.getUint32(0)
    };
  }
};
var ObjectChangeCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    s.setUint16(0, ord(OBJECT_CHANGE_KINDS, v.kind ?? OBJECT_CHANGE_KINDS[0], "ObjectChangeKind"));
    if (v.info != null) {
      ObjectInfoCodec.write(s.initStruct(1, 2, 4), v.info, caps);
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      kind: fromOrdOr(OBJECT_CHANGE_KINDS, s.getUint16(0), "changed"),
      info: ObjectInfoCodec.read(s.getStruct(1, 2, 4), caps)
    };
  }
};
var ChangesPageCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.changes ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        ObjectChangeCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(1, v.cursor ?? "");
    s.setBool(0, v.more ?? false);
    s.setBool(1, v.complete ?? false);
    s.setBool(2, v.liveWatch ?? false);
    s.setBool(3, v.feedOff ?? false);
  },
  read(s, caps) {
    return {
      changes: s.getStructList(0, 1, 2).map((item) => ObjectChangeCodec.read(item, caps)),
      cursor: s.getText(1),
      more: s.getBool(0),
      complete: s.getBool(1),
      liveWatch: s.getBool(2),
      feedOff: s.getBool(3)
    };
  }
};
var OidcClientTemplateCodec = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.clientId ?? "");
    s.setText(1, v.displayName ?? "");
    s.setText(2, v.callbackPath ?? "");
    s.setBool(0, v.publicClient ?? false);
    s.setTextList(3, v.defaultScopes ?? []);
    s.setBool(1, v.issueRefreshToken ?? false);
    s.setText(4, v.originConfigKey ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      clientId: s.getText(0),
      displayName: s.getText(1),
      callbackPath: s.getText(2),
      publicClient: s.getBool(0),
      defaultScopes: s.getTextList(3),
      issueRefreshToken: s.getBool(1),
      originConfigKey: s.getText(4)
    };
  }
};
var OidcClientsOkCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.clients ?? [];
      const items = s.initStructList(0, list.length, 1, 5);
      for (let i = 0; i < items.length; i++) {
        OidcClientTemplateCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      clients: s.getStructList(0, 1, 5).map((item) => OidcClientTemplateCodec.read(item, caps))
    };
  }
};
var OidcClientsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          OidcClientsOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OidcClientsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: OidcClientsOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("OidcClientsReply", disc);
    }
  }
};
var ExtensibleConfigCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.schemaVersion ?? 0);
    s.setText(0, v.mediaType ?? "");
    s.setData(1, v.payload ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      schemaVersion: s.getUint32(0),
      mediaType: s.getText(0),
      payload: s.getData(1)
    };
  }
};
var JobInvocationCodec = {
  dataWords: 3,
  pointerCount: 8,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.payloadSchemaVersion ?? 0);
    s.setText(0, v.invocationId ?? "");
    s.setText(1, v.commandType ?? "");
    s.setText(2, v.payloadJson ?? "");
    s.setText(3, v.idempotencyKey ?? "");
    s.setUint32(1, v.attempt ?? 0);
    s.setText(4, v.correlationId ?? "");
    s.setText(5, v.causationId ?? "");
    s.setUint64(1, BigInt(v.deadlineUnixMs ?? 0));
    s.setText(6, v.checkpointJson ?? "");
    s.setUint32(4, v.checkpointSchemaVersion ?? 0);
    s.setUint32(5, v.invocationSequence ?? 0);
    s.setText(7, v.stepId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      payloadSchemaVersion: s.getUint32(0),
      invocationId: s.getText(0),
      commandType: s.getText(1),
      payloadJson: s.getText(2),
      idempotencyKey: s.getText(3),
      attempt: s.getUint32(1),
      correlationId: s.getText(4),
      causationId: s.getText(5),
      deadlineUnixMs: Number(s.getUint64(1)),
      checkpointJson: s.getText(6),
      checkpointSchemaVersion: s.getUint32(4),
      invocationSequence: s.getUint32(5),
      stepId: s.getText(7)
    };
  }
};
var CompletedOutcomeCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
    s.setUint64(0, BigInt(v.bytesCopied ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0),
      bytesCopied: Number(s.getUint64(0))
    };
  }
};
var RetryableOutcomeCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
    s.setUint64(0, BigInt(v.retryAfterUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0),
      retryAfterUnixMs: Number(s.getUint64(0))
    };
  }
};
var RejectedOutcomeCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0)
    };
  }
};
var CancelledOutcomeCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0)
    };
  }
};
var SuspendedOutcomeCodec = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.checkpointJson ?? "");
    s.setUint32(0, v.checkpointSchemaVersion ?? 0);
    s.setUint64(1, BigInt(v.wakeAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      checkpointJson: s.getText(0),
      checkpointSchemaVersion: s.getUint32(0),
      wakeAtUnixMs: Number(s.getUint64(1))
    };
  }
};
var JobOutcomeCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "completed":
        s.setUint16(0, 0);
        if (v.value != null) {
          CompletedOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "retryable":
        s.setUint16(0, 1);
        if (v.value != null) {
          RetryableOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "rejected":
        s.setUint16(0, 2);
        if (v.value != null) {
          RejectedOutcomeCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "cancelled":
        s.setUint16(0, 3);
        if (v.value != null) {
          CancelledOutcomeCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "suspended":
        s.setUint16(0, 4);
        if (v.value != null) {
          SuspendedOutcomeCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("JobOutcome", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "completed", value: CompletedOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "retryable", value: RetryableOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 2:
        return { kind: "rejected", value: RejectedOutcomeCodec.read(s.getStruct(0, 0, 1), caps) };
      case 3:
        return { kind: "cancelled", value: CancelledOutcomeCodec.read(s.getStruct(0, 0, 1), caps) };
      case 4:
        return { kind: "suspended", value: SuspendedOutcomeCodec.read(s.getStruct(0, 2, 1), caps) };
      default:
        throw unknownUnion("JobOutcome", disc);
    }
  }
};
var DomainEventCodec = {
  dataWords: 4,
  pointerCount: 9,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.eventId ?? "");
    s.setText(1, v.eventType ?? "");
    s.setUint32(0, v.schemaVersion ?? 0);
    s.setUint64(1, BigInt(v.occurredAtUnixMs ?? 0));
    s.setText(2, v.accountId ?? "");
    s.setText(3, v.correlationId ?? "");
    s.setText(4, v.causationId ?? "");
    s.setText(5, v.deduplicationKey ?? "");
    s.setUint32(1, v.deliveryAttempt ?? 0);
    s.setData(6, v.payload ?? EMPTY_BYTES);
    s.setText(7, v.checkpointJson ?? "");
    s.setUint32(4, v.checkpointSchemaVersion ?? 0);
    s.setUint32(5, v.invocationSequence ?? 0);
    s.setBool(192, v.resumePending ?? false);
    s.setText(8, v.source ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      eventId: s.getText(0),
      eventType: s.getText(1),
      schemaVersion: s.getUint32(0),
      occurredAtUnixMs: Number(s.getUint64(1)),
      accountId: s.getText(2),
      correlationId: s.getText(3),
      causationId: s.getText(4),
      deduplicationKey: s.getText(5),
      deliveryAttempt: s.getUint32(1),
      payload: s.getData(6),
      checkpointJson: s.getText(7),
      checkpointSchemaVersion: s.getUint32(4),
      invocationSequence: s.getUint32(5),
      resumePending: s.getBool(192),
      source: s.getText(8)
    };
  }
};
var EventAckCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    return {
      dummy: void 0
    };
  }
};
var EventRetryCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.retryAtUnixMs ?? 0));
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      retryAtUnixMs: Number(s.getUint64(0)),
      reason: s.getText(0)
    };
  }
};
var EventRejectCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      reason: s.getText(0)
    };
  }
};
var EventDeadLetterCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      reason: s.getText(0)
    };
  }
};
var EventSuspendedCodec = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.checkpointJson ?? "");
    s.setUint32(0, v.checkpointSchemaVersion ?? 0);
    s.setUint64(1, BigInt(v.wakeAtUnixMs ?? 0));
    s.setText(1, v.wakeOnEventType ?? "");
    s.setText(2, v.wakeOnFilterJson ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      checkpointJson: s.getText(0),
      checkpointSchemaVersion: s.getUint32(0),
      wakeAtUnixMs: Number(s.getUint64(1)),
      wakeOnEventType: s.getText(1),
      wakeOnFilterJson: s.getText(2)
    };
  }
};
var EventResultCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ack":
        s.setUint16(0, 0);
        if (v.value != null) {
          EventAckCodec.write(s.initStruct(0, 0, 0), v.value, caps);
        }
        break;
      case "retry":
        s.setUint16(0, 1);
        if (v.value != null) {
          EventRetryCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "reject":
        s.setUint16(0, 2);
        if (v.value != null) {
          EventRejectCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "deadLetter":
        s.setUint16(0, 3);
        if (v.value != null) {
          EventDeadLetterCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "suspended":
        s.setUint16(0, 4);
        if (v.value != null) {
          EventSuspendedCodec.write(s.initStruct(0, 2, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventResult", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ack", value: EventAckCodec.read(s.getStruct(0, 0, 0), caps) };
      case 1:
        return { kind: "retry", value: EventRetryCodec.read(s.getStruct(0, 1, 1), caps) };
      case 2:
        return { kind: "reject", value: EventRejectCodec.read(s.getStruct(0, 0, 1), caps) };
      case 3:
        return { kind: "deadLetter", value: EventDeadLetterCodec.read(s.getStruct(0, 0, 1), caps) };
      case 4:
        return { kind: "suspended", value: EventSuspendedCodec.read(s.getStruct(0, 2, 3), caps) };
      default:
        throw unknownUnion("EventResult", disc);
    }
  }
};
var EventBatchCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.events ?? [];
      const items = s.initStructList(0, list.length, 4, 9);
      for (let i = 0; i < items.length; i++) {
        DomainEventCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      events: s.getStructList(0, 4, 9).map((item) => DomainEventCodec.read(item, caps))
    };
  }
};
var EventBatchReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 1, 1);
          for (let i = 0; i < items.length; i++) {
            EventResultCodec.write(items[i], list[i], caps);
          }
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventBatchReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: s.getStructList(0, 1, 1).map((item) => EventResultCodec.read(item, caps)) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EventBatchReply", disc);
    }
  }
};
var JobControllerCodec = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    if (v.invocation != null) {
      JobInvocationCodec.write(s.initStruct(0, 3, 8), v.invocation, caps);
    }
    if (v.input != null) {
      s.setCap(1, caps.exportCap(v.input));
    }
    if (v.output != null) {
      s.setCap(2, caps.exportCap(v.output));
    }
    if (v.progress != null) {
      s.setCap(3, caps.exportCap(v.progress));
    }
    if (v.cancel != null) {
      s.setCap(4, caps.exportCap(v.cancel));
    }
  },
  read(s, caps) {
    const out = {
      invocation: JobInvocationCodec.read(s.getStruct(0, 3, 8), caps)
    };
    const inputValue = caps.importCap(s.getCapIndex(1));
    if (!(inputValue == null)) {
      out.input = inputValue;
    }
    const outputValue = caps.importCap(s.getCapIndex(2));
    if (!(outputValue == null)) {
      out.output = outputValue;
    }
    const progressValue = caps.importCap(s.getCapIndex(3));
    if (!(progressValue == null)) {
      out.progress = progressValue;
    }
    const cancelValue = caps.importCap(s.getCapIndex(4));
    if (!(cancelValue == null)) {
      out.cancel = cancelValue;
    }
    return out;
  }
};
var HeadOkCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.meta != null) {
      ObjectMetadataCodec.write(s.initStruct(0, 2, 6), v.meta, caps);
    }
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      meta: ObjectMetadataCodec.read(s.getStruct(0, 2, 6), caps)
    };
  }
};
var HeadReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HeadOkCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HeadReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HeadOkCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HeadReply", disc);
    }
  }
};
var ListReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ListPageCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ListReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ListPageCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ListReply", disc);
    }
  }
};
var PutReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PutResultCodec.write(s.initStruct(0, 3, 5), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PutReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PutResultCodec.read(s.getStruct(0, 3, 5), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PutReply", disc);
    }
  }
};
var CopyReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CopyResultCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CopyReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CopyResultCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CopyReply", disc);
    }
  }
};
var MoveReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MoveResultCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MoveReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MoveResultCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MoveReply", disc);
    }
  }
};
var MoveManyReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MoveManyPageCodec.write(s.initStruct(0, 2, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MoveManyReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MoveManyPageCodec.read(s.getStruct(0, 2, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MoveManyReply", disc);
    }
  }
};
var DeleteManyReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DeleteManyResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DeleteManyReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DeleteManyResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DeleteManyReply", disc);
    }
  }
};
var HeadManyReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HeadManyResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HeadManyReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HeadManyResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HeadManyReply", disc);
    }
  }
};
var TranslateKeysReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          TranslateKeysResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("TranslateKeysReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: TranslateKeysResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("TranslateKeysReply", disc);
    }
  }
};
var ChangesReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ChangesPageCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ChangesReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ChangesPageCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ChangesReply", disc);
    }
  }
};
var EmptyReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EmptyReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok" };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EmptyReply", disc);
    }
  }
};
var HandleReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          JobOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HandleReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: JobOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HandleReply", disc);
    }
  }
};
var HealthOkCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.ok ?? false);
    s.setText(0, v.detail ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      ok: s.getBool(0),
      detail: s.getText(0)
    };
  }
};
var HealthReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HealthOkCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HealthReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HealthOkCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HealthReply", disc);
    }
  }
};
var AdapterSessionReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          s.setCap(0, caps.exportCap(v.value));
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("AdapterSessionReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: caps.importCap(s.getCapIndex(0)) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("AdapterSessionReply", disc);
    }
  }
};
var PersonalTitleRefCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.productId ?? "");
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(2, v.storeRef ?? "");
  },
  read(s, caps) {
    return {
      productId: s.getText(0),
      identifiers: s.getStructList(1, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      storeRef: s.getText(2)
    };
  }
};
var CliSchemaCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.commands ?? [];
      const items = s.initStructList(0, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        CliCommandSpecCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      commands: s.getStructList(0, 0, 3).map((item) => CliCommandSpecCodec.read(item, caps))
    };
  }
};
var CliCommandSpecCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    if (v.about !== void 0) {
      s.setText(1, v.about ?? "");
    }
    {
      const list = v.args ?? [];
      const items = s.initStructList(2, list.length, 1, 5);
      for (let i = 0; i < items.length; i++) {
        CliArgSpecCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    const out = {
      name: s.getText(0),
      args: s.getStructList(2, 1, 5).map((item) => CliArgSpecCodec.read(item, caps))
    };
    const aboutValue = s.getText(1);
    if (!(aboutValue === "")) {
      out.about = aboutValue;
    }
    return out;
  }
};
var CliArgSpecCodec = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    if (v.long !== void 0) {
      s.setText(1, v.long ?? "");
    }
    if (v.short !== void 0) {
      s.setText(2, v.short ?? "");
    }
    s.setUint16(0, ord(CLI_ARG_KINDS, v.kind ?? CLI_ARG_KINDS[0], "CliArgKind"));
    s.setBool(16, v.required ?? false);
    if (v.default !== void 0) {
      s.setText(3, v.default ?? "");
    }
    if (v.about !== void 0) {
      s.setText(4, v.about ?? "");
    }
    s.setBool(17, v.positional ?? false);
  },
  read(s, caps) {
    void caps;
    const out = {
      name: s.getText(0),
      kind: fromOrd(CLI_ARG_KINDS, s.getUint16(0), "CliArgKind"),
      required: s.getBool(16),
      positional: s.getBool(17)
    };
    const longValue = s.getText(1);
    if (!(longValue === "")) {
      out.long = longValue;
    }
    const shortValue = s.getText(2);
    if (!(shortValue === "")) {
      out.short = shortValue;
    }
    const defaultValue = s.getText(3);
    if (!(defaultValue === "")) {
      out.default = defaultValue;
    }
    const aboutValue = s.getText(4);
    if (!(aboutValue === "")) {
      out.about = aboutValue;
    }
    return out;
  }
};
var CliArgCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1)
    };
  }
};
var CliInvokeParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.command ?? "");
    {
      const list = v.args ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        CliArgCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      command: s.getText(0),
      args: s.getStructList(1, 0, 2).map((item) => CliArgCodec.read(item, caps))
    };
  }
};
var CliInvokeResultCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setInt32(0, v.exitCode ?? 0);
    s.setText(0, v.stdout ?? "");
    s.setText(1, v.stderr ?? "");
    if (v.payload != null) {
      ExtensibleConfigCodec.write(s.initStruct(2, 1, 2), v.payload, caps);
    }
  },
  read(s, caps) {
    return {
      exitCode: s.getInt32(0),
      stdout: s.getText(0),
      stderr: s.getText(1),
      payload: ExtensibleConfigCodec.read(s.getStruct(2, 1, 2), caps)
    };
  }
};
var CliSchemaReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CliSchemaCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CliSchemaReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CliSchemaCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CliSchemaReply", disc);
    }
  }
};
var CliInvokeReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CliInvokeResultCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CliInvokeReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CliInvokeResultCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CliInvokeReply", disc);
    }
  }
};
var DiagnoseResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.lines ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      lines: s.getTextList(0)
    };
  }
};
var DiagnoseReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DiagnoseResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DiagnoseReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DiagnoseResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DiagnoseReply", disc);
    }
  }
};
var SourceAccountCodec = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.accountId ?? "");
    s.setText(1, v.source ?? "");
    s.setText(2, v.marketplace ?? "");
    if (v.label !== void 0) {
      s.setText(3, v.label ?? "");
    }
    s.setBool(0, v.scanEnabled ?? false);
  },
  read(s, caps) {
    void caps;
    const out = {
      accountId: s.getText(0),
      source: s.getText(1),
      marketplace: s.getText(2),
      scanEnabled: s.getBool(0)
    };
    const labelValue = s.getText(3);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    return out;
  }
};
var LoginParamsCodec = {
  dataWords: 2,
  pointerCount: 11,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    s.setText(1, v.marketplace ?? "");
    if (v.label !== void 0) {
      s.setText(2, v.label ?? "");
    }
    if (v.email !== void 0) {
      s.setText(3, v.email ?? "");
    }
    if (v.password !== void 0) {
      s.setText(4, v.password ?? "");
    }
    s.setBool(0, v.force ?? false);
    if (v.callbackBind !== void 0) {
      s.setText(5, v.callbackBind ?? "");
    }
    if (v.callbackIpc !== void 0) {
      s.setText(6, v.callbackIpc ?? "");
    }
    if (v.callbackPublicBase !== void 0) {
      s.setText(7, v.callbackPublicBase ?? "");
    }
    s.setBool(1, v.external ?? false);
    if (v.responseUrl !== void 0) {
      s.setText(8, v.responseUrl ?? "");
    }
    s.setBool(2, v.showQr ?? false);
    if (v.timeoutSecs !== void 0) {
      s.setUint64(1, BigInt(v.timeoutSecs ?? 0));
    }
    if (v.extra != null) {
      ExtensibleConfigCodec.write(s.initStruct(9, 1, 2), v.extra, caps);
    }
    if (v.signIn != null) {
      SignInOfferCodec.write(s.initStruct(10, 0, 2), v.signIn, caps);
    }
  },
  read(s, caps) {
    const out = {
      pluginDataDir: s.getText(0),
      marketplace: s.getText(1),
      force: s.getBool(0),
      external: s.getBool(1),
      showQr: s.getBool(2),
      extra: ExtensibleConfigCodec.read(s.getStruct(9, 1, 2), caps),
      signIn: SignInOfferCodec.read(s.getStruct(10, 0, 2), caps)
    };
    const labelValue = s.getText(2);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    const emailValue = s.getText(3);
    if (!(emailValue === "")) {
      out.email = emailValue;
    }
    const passwordValue = s.getText(4);
    if (!(passwordValue === "")) {
      out.password = passwordValue;
    }
    const callbackBindValue = s.getText(5);
    if (!(callbackBindValue === "")) {
      out.callbackBind = callbackBindValue;
    }
    const callbackIpcValue = s.getText(6);
    if (!(callbackIpcValue === "")) {
      out.callbackIpc = callbackIpcValue;
    }
    const callbackPublicBaseValue = s.getText(7);
    if (!(callbackPublicBaseValue === "")) {
      out.callbackPublicBase = callbackPublicBaseValue;
    }
    const responseUrlValue = s.getText(8);
    if (!(responseUrlValue === "")) {
      out.responseUrl = responseUrlValue;
    }
    const timeoutSecsValue = Number(s.getUint64(1));
    if (!(timeoutSecsValue === 0)) {
      out.timeoutSecs = timeoutSecsValue;
    }
    return out;
  }
};
var SignInOfferCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.path ?? "");
    if (v.origin !== void 0) {
      s.setText(1, v.origin ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      path: s.getText(0)
    };
    const originValue = s.getText(1);
    if (!(originValue === "")) {
      out.origin = originValue;
    }
    return out;
  }
};
var SignInRequestCodec = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.sessionId ?? "");
    s.setText(1, v.method ?? "");
    s.setText(2, v.target ?? "");
    {
      const list = v.headers ?? [];
      const items = s.initStructList(3, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i], list[i], caps);
      }
    }
    s.setData(4, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      sessionId: s.getText(0),
      method: s.getText(1),
      target: s.getText(2),
      headers: s.getStructList(3, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
      body: s.getData(4)
    };
  }
};
var SignInResponseCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setUint16(0, v.status ?? 0);
    {
      const list = v.headers ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i], list[i], caps);
      }
    }
    s.setData(1, v.body ?? EMPTY_BYTES);
    s.setBool(16, v.finished ?? false);
    {
      const list = v.form ?? [];
      const items = s.initStructList(2, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        SignInFormCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      status: s.getUint16(0),
      headers: s.getStructList(0, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
      body: s.getData(1),
      finished: s.getBool(16),
      form: s.getStructList(2, 0, 6).map((item) => SignInFormCodec.read(item, caps))
    };
  }
};
var SignInFormCodec = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    s.setText(0, v.action ?? "");
    if (v.note !== void 0) {
      s.setText(1, v.note ?? "");
    }
    if (v.error !== void 0) {
      s.setText(2, v.error ?? "");
    }
    {
      const list = v.fields ?? [];
      const items = s.initStructList(3, list.length, 1, 4);
      for (let i = 0; i < items.length; i++) {
        SignInFieldCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(4, v.submitLabel ?? "");
    if (v.otherLabel !== void 0) {
      s.setText(5, v.otherLabel ?? "");
    }
  },
  read(s, caps) {
    const out = {
      action: s.getText(0),
      fields: s.getStructList(3, 1, 4).map((item) => SignInFieldCodec.read(item, caps)),
      submitLabel: s.getText(4)
    };
    const noteValue = s.getText(1);
    if (!(noteValue === "")) {
      out.note = noteValue;
    }
    const errorValue = s.getText(2);
    if (!(errorValue === "")) {
      out.error = errorValue;
    }
    const otherLabelValue = s.getText(5);
    if (!(otherLabelValue === "")) {
      out.otherLabel = otherLabelValue;
    }
    return out;
  }
};
var SignInFieldCodec = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setText(1, v.label ?? "");
    s.setUint16(0, ord(SIGN_IN_FIELD_KINDS, v.kind ?? SIGN_IN_FIELD_KINDS[0], "SignInFieldKind"));
    if (v.value !== void 0) {
      s.setText(2, v.value ?? "");
    }
    {
      const list = v.options ?? [];
      const items = s.initStructList(3, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        SignInFieldOptionCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    const out = {
      name: s.getText(0),
      label: s.getText(1),
      kind: fromOrd(SIGN_IN_FIELD_KINDS, s.getUint16(0), "SignInFieldKind"),
      options: s.getStructList(3, 0, 2).map((item) => SignInFieldOptionCodec.read(item, caps))
    };
    const valueValue = s.getText(2);
    if (!(valueValue === "")) {
      out.value = valueValue;
    }
    return out;
  }
};
var SignInFieldOptionCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.value ?? "");
    s.setText(1, v.label ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      value: s.getText(0),
      label: s.getText(1)
    };
  }
};
var SignInResponseReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SignInResponseCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SignInResponseReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SignInResponseCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SignInResponseReply", disc);
    }
  }
};
var LoginResultCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.account != null) {
      SourceAccountCodec.write(s.initStruct(0, 1, 4), v.account, caps);
    }
    if (v.credentials !== void 0) {
      s.setData(1, v.credentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out = {
      account: SourceAccountCodec.read(s.getStruct(0, 1, 4), caps)
    };
    const credentialsValue = s.getData(1);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  }
};
var LoginStartResultCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.sessionId ?? "");
    s.setText(1, v.url ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      sessionId: s.getText(0),
      url: s.getText(1)
    };
  }
};
var LoginCompleteParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.sessionId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      sessionId: s.getText(0)
    };
  }
};
var LoginReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          LoginResultCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("LoginReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: LoginResultCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("LoginReply", disc);
    }
  }
};
var LoginStartReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          LoginStartResultCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("LoginStartReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: LoginStartResultCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("LoginStartReply", disc);
    }
  }
};
var AccountCredentialCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.accountId ?? "");
    s.setData(1, v.credentials ?? EMPTY_BYTES);
    s.setBool(0, v.refreshKeptElsewhere ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      accountId: s.getText(0),
      credentials: s.getData(1),
      refreshKeptElsewhere: s.getBool(0)
    };
  }
};
var ScanParamsCodec = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    s.setText(1, v.accountId ?? "");
    s.setUint32(0, v.pageSize ?? 0);
    s.setBool(32, v.importEpisodes ?? false);
    s.setBool(33, v.importPlusTitles ?? false);
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
    s.setText(3, v.cursor ?? "");
    s.setText(4, v.syncToken ?? "");
  },
  read(s, caps) {
    return {
      pluginDataDir: s.getText(0),
      accountId: s.getText(1),
      pageSize: s.getUint32(0),
      importEpisodes: s.getBool(32),
      importPlusTitles: s.getBool(33),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps),
      cursor: s.getText(3),
      syncToken: s.getText(4)
    };
  }
};
var IdentifierCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(IDENTIFIER_SCHEMES, v.scheme ?? IDENTIFIER_SCHEMES[0], "IdentifierScheme"));
    s.setText(0, v.value ?? "");
    if (v.marketplace !== void 0) {
      s.setText(1, v.marketplace ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      scheme: fromOrd(IDENTIFIER_SCHEMES, s.getUint16(0), "IdentifierScheme"),
      value: s.getText(0)
    };
    const marketplaceValue = s.getText(1);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    return out;
  }
};
var CreditCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint16(0, ord(CREDIT_ROLES, v.role ?? CREDIT_ROLES[0], "CreditRole"));
    s.setUint16(1, ord(CREDIT_LEVELS, v.level ?? CREDIT_LEVELS[0], "CreditLevel"));
    if (v.storeContributorId !== void 0) {
      s.setText(1, v.storeContributorId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      name: s.getText(0),
      role: fromOrd(CREDIT_ROLES, s.getUint16(0), "CreditRole"),
      level: fromOrd(CREDIT_LEVELS, s.getUint16(1), "CreditLevel")
    };
    const storeContributorIdValue = s.getText(1);
    if (!(storeContributorIdValue === "")) {
      out.storeContributorId = storeContributorIdValue;
    }
    return out;
  }
};
var GenreLabelPieceCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    if (v.sourceId !== void 0) {
      s.setText(1, v.sourceId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      name: s.getText(0)
    };
    const sourceIdValue = s.getText(1);
    if (!(sourceIdValue === "")) {
      out.sourceId = sourceIdValue;
    }
    return out;
  }
};
var GenreLabelCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.path ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        GenreLabelPieceCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      path: s.getStructList(0, 0, 2).map((item) => GenreLabelPieceCodec.read(item, caps))
    };
  }
};
var SeriesEntryCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    if (v.position !== void 0) {
      s.setText(1, v.position ?? "");
    }
    if (v.storeSeriesId !== void 0) {
      s.setText(2, v.storeSeriesId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      name: s.getText(0)
    };
    const positionValue = s.getText(1);
    if (!(positionValue === "")) {
      out.position = positionValue;
    }
    const storeSeriesIdValue = s.getText(2);
    if (!(storeSeriesIdValue === "")) {
      out.storeSeriesId = storeSeriesIdValue;
    }
    return out;
  }
};
var ScanBookCodec = {
  dataWords: 3,
  pointerCount: 16,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    s.setText(1, v.productId ?? "");
    s.setText(2, v.title ?? "");
    if (v.marketplace !== void 0) {
      s.setText(3, v.marketplace ?? "");
    }
    if (v.publisher !== void 0) {
      s.setText(4, v.publisher ?? "");
    }
    if (v.lengthMinutes !== void 0) {
      s.setInt64(0, v.lengthMinutes ?? 0);
    }
    if (v.subtitle !== void 0) {
      s.setText(5, v.subtitle ?? "");
    }
    s.setUint16(4, ord(WORK_KINDS, v.workKind ?? WORK_KINDS[0], "WorkKind"));
    s.setUint16(5, ord(EXPRESSION_KINDS, v.expressionKind ?? EXPRESSION_KINDS[0], "ExpressionKind"));
    s.setUint16(6, ord(MEDIA_KINDS, v.mediaKind ?? MEDIA_KINDS[0], "MediaKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(6, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(7, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(8, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i], list[i], caps);
      }
    }
    if (v.parentProductId !== void 0) {
      s.setText(9, v.parentProductId ?? "");
    }
    if (v.language !== void 0) {
      s.setText(10, v.language ?? "");
    }
    s.setUint16(7, ord(ABRIDGEMENTS, v.abridgement ?? ABRIDGEMENTS[0], "Abridgement"));
    if (v.publishedAt !== void 0) {
      s.setText(11, v.publishedAt ?? "");
    }
    if (v.purchasedAt !== void 0) {
      s.setText(12, v.purchasedAt ?? "");
    }
    {
      const list = v.genres ?? [];
      const items = s.initStructList(13, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        GenreLabelCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint16(8, ord(EXPLICITNESSS, v.explicitness ?? EXPLICITNESSS[0], "Explicitness"));
    if (v.description !== void 0) {
      s.setText(14, v.description ?? "");
    }
    s.setUint16(9, ord(SCAN_ENTITLEMENTS, v.entitlement ?? SCAN_ENTITLEMENTS[0], "ScanEntitlement"));
    s.setUint16(10, ord(HOLDING_ACCESSS, v.access ?? HOLDING_ACCESSS[0], "HoldingAccess"));
    if (v.coverUrl !== void 0) {
      s.setText(15, v.coverUrl ?? "");
    }
  },
  read(s, caps) {
    const out = {
      accountId: s.getText(0),
      productId: s.getText(1),
      title: s.getText(2),
      workKind: fromOrd(WORK_KINDS, s.getUint16(4), "WorkKind"),
      expressionKind: fromOrd(EXPRESSION_KINDS, s.getUint16(5), "ExpressionKind"),
      mediaKind: fromOrd(MEDIA_KINDS, s.getUint16(6), "MediaKind"),
      identifiers: s.getStructList(6, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(7, 1, 2).map((item) => CreditCodec.read(item, caps)),
      seriesEntries: s.getStructList(8, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      abridgement: fromOrd(ABRIDGEMENTS, s.getUint16(7), "Abridgement"),
      genres: s.getStructList(13, 0, 1).map((item) => GenreLabelCodec.read(item, caps)),
      explicitness: fromOrd(EXPLICITNESSS, s.getUint16(8), "Explicitness"),
      entitlement: fromOrd(SCAN_ENTITLEMENTS, s.getUint16(9), "ScanEntitlement"),
      access: fromOrd(HOLDING_ACCESSS, s.getUint16(10), "HoldingAccess")
    };
    const marketplaceValue = s.getText(3);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    const publisherValue = s.getText(4);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const lengthMinutesValue = s.getInt64(0);
    if (!(lengthMinutesValue === 0n)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const subtitleValue = s.getText(5);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const parentProductIdValue = s.getText(9);
    if (!(parentProductIdValue === "")) {
      out.parentProductId = parentProductIdValue;
    }
    const languageValue = s.getText(10);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const publishedAtValue = s.getText(11);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const purchasedAtValue = s.getText(12);
    if (!(purchasedAtValue === "")) {
      out.purchasedAt = purchasedAtValue;
    }
    const descriptionValue = s.getText(14);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const coverUrlValue = s.getText(15);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    return out;
  }
};
var ScanPageCodec = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    {
      const list = v.books ?? [];
      const items = s.initStructList(0, list.length, 3, 16);
      for (let i = 0; i < items.length; i++) {
        ScanBookCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(1, v.removed ?? []);
    s.setText(2, v.nextCursor ?? "");
    s.setText(3, v.syncToken ?? "");
    s.setBool(0, v.complete ?? false);
    s.setUint32(1, v.storePages ?? 0);
    if (v.refreshedCredentials !== void 0) {
      s.setData(4, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out = {
      books: s.getStructList(0, 3, 16).map((item) => ScanBookCodec.read(item, caps)),
      removed: s.getTextList(1),
      nextCursor: s.getText(2),
      syncToken: s.getText(3),
      complete: s.getBool(0),
      storePages: s.getUint32(1)
    };
    const refreshedCredentialsValue = s.getData(4);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  }
};
var ScanReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ScanPageCodec.write(s.initStruct(0, 1, 5), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ScanReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ScanPageCodec.read(s.getStruct(0, 1, 5), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ScanReply", disc);
    }
  }
};
var FetchOptionsCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.downloadCover ?? false);
    s.setBool(1, v.downloadPdf ?? false);
    s.setText(0, v.coverSize ?? "");
    s.setText(1, v.chapterLayout ?? "");
    s.setBool(2, v.downloadClipsBookmarks ?? false);
    s.setUint32(1, v.downloadSpeedLimitKbps ?? 0);
    s.setBool(3, v.saveMetadataJson ?? false);
    s.setBool(4, v.recordsOnly ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      downloadCover: s.getBool(0),
      downloadPdf: s.getBool(1),
      coverSize: s.getText(0),
      chapterLayout: s.getText(1),
      downloadClipsBookmarks: s.getBool(2),
      downloadSpeedLimitKbps: s.getUint32(1),
      saveMetadataJson: s.getBool(3),
      recordsOnly: s.getBool(4)
    };
  }
};
var FetchTitleParamsCodec = {
  dataWords: 1,
  pointerCount: 8,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    s.setText(1, v.accountId ?? "");
    s.setText(2, v.titleId ?? "");
    if (v.credentials !== void 0) {
      s.setData(3, v.credentials ?? EMPTY_BYTES);
    }
    if (v.sourceConfig != null) {
      ExtensibleConfigCodec.write(s.initStruct(4, 1, 2), v.sourceConfig, caps);
    }
    if (v.fetch != null) {
      FetchOptionsCodec.write(s.initStruct(5, 1, 2), v.fetch, caps);
    }
    s.setBool(0, v.refreshKeptElsewhere ?? false);
    {
      const list = v.resume ?? [];
      const items = s.initStructList(6, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        FetchResumeCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.accountPermissions ?? [];
      const items = s.initStructList(7, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        AccountPermissionGrantCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    const out = {
      pluginDataDir: s.getText(0),
      accountId: s.getText(1),
      titleId: s.getText(2),
      sourceConfig: ExtensibleConfigCodec.read(s.getStruct(4, 1, 2), caps),
      fetch: FetchOptionsCodec.read(s.getStruct(5, 1, 2), caps),
      refreshKeptElsewhere: s.getBool(0),
      resume: s.getStructList(6, 1, 2).map((item) => FetchResumeCodec.read(item, caps)),
      accountPermissions: s.getStructList(7, 0, 2).map((item) => AccountPermissionGrantCodec.read(item, caps))
    };
    const credentialsValue = s.getData(3);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  }
};
var AccountPermissionGrantCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.permission ?? "");
    s.setText(1, v.service ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      permission: s.getText(0),
      service: s.getText(1)
    };
  }
};
var FetchResumeCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.offset ?? 0));
    if (v.validator !== void 0) {
      s.setText(1, v.validator ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      key: s.getText(0),
      offset: Number(s.getUint64(0))
    };
    const validatorValue = s.getText(1);
    if (!(validatorValue === "")) {
      out.validator = validatorValue;
    }
    return out;
  }
};
var ChapterMarkerCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.title ?? "");
    s.setUint64(0, BigInt(v.startMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      title: s.getText(0),
      startMs: Number(s.getUint64(0))
    };
  }
};
var SourceAccountsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.accounts ?? [];
      const items = s.initStructList(0, list.length, 1, 4);
      for (let i = 0; i < items.length; i++) {
        SourceAccountCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      accounts: s.getStructList(0, 1, 4).map((item) => SourceAccountCodec.read(item, caps))
    };
  }
};
var SourceAccountsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SourceAccountsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SourceAccountsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SourceAccountsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SourceAccountsReply", disc);
    }
  }
};
var SearchCatalogParamsCodec = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.query ?? "");
    s.setText(1, v.region ?? "");
    s.setUint32(0, v.limit ?? 0);
    s.setUint32(1, v.page ?? 0);
    s.setUint16(4, ord(CATALOG_SORTS, v.sort ?? CATALOG_SORTS[0], "CatalogSort"));
    s.setUint16(5, ord(CATALOG_FIELDS, v.field ?? CATALOG_FIELDS[0], "CatalogField"));
    if (v.language !== void 0) {
      s.setText(2, v.language ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      query: s.getText(0),
      region: s.getText(1),
      limit: s.getUint32(0),
      page: s.getUint32(1),
      sort: fromOrd(CATALOG_SORTS, s.getUint16(4), "CatalogSort"),
      field: fromOrd(CATALOG_FIELDS, s.getUint16(5), "CatalogField")
    };
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    return out;
  }
};
var ExpandCandidatesParamsCodec = {
  dataWords: 1,
  pointerCount: 10,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.source ?? "");
    s.setText(1, v.productId ?? "");
    s.setText(2, v.title ?? "");
    if (v.authors !== void 0) {
      s.setText(3, v.authors ?? "");
    }
    if (v.narrators !== void 0) {
      s.setText(4, v.narrators ?? "");
    }
    if (v.series !== void 0) {
      s.setText(5, v.series ?? "");
    }
    if (v.seriesAsin !== void 0) {
      s.setText(6, v.seriesAsin ?? "");
    }
    if (v.asin !== void 0) {
      s.setText(7, v.asin ?? "");
    }
    if (v.isbn !== void 0) {
      s.setText(8, v.isbn ?? "");
    }
    s.setText(9, v.region ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    const out = {
      source: s.getText(0),
      productId: s.getText(1),
      title: s.getText(2),
      region: s.getText(9),
      limit: s.getUint32(0)
    };
    const authorsValue = s.getText(3);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const narratorsValue = s.getText(4);
    if (!(narratorsValue === "")) {
      out.narrators = narratorsValue;
    }
    const seriesValue = s.getText(5);
    if (!(seriesValue === "")) {
      out.series = seriesValue;
    }
    const seriesAsinValue = s.getText(6);
    if (!(seriesAsinValue === "")) {
      out.seriesAsin = seriesAsinValue;
    }
    const asinValue = s.getText(7);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(8);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  }
};
var PurchaseHintParamsCodec = {
  dataWords: 1,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    if (v.productId !== void 0) {
      s.setText(0, v.productId ?? "");
    }
    if (v.title !== void 0) {
      s.setText(1, v.title ?? "");
    }
    if (v.authors !== void 0) {
      s.setText(2, v.authors ?? "");
    }
    if (v.asin !== void 0) {
      s.setText(3, v.asin ?? "");
    }
    if (v.isbn !== void 0) {
      s.setText(4, v.isbn ?? "");
    }
    s.setText(5, v.region ?? "");
    s.setBool(0, v.withPrice ?? false);
    s.setUint16(1, ord(PRICE_LOOKUPS, v.lookup ?? PRICE_LOOKUPS[0], "PriceLookup"));
  },
  read(s, caps) {
    void caps;
    const out = {
      region: s.getText(5),
      withPrice: s.getBool(0),
      lookup: fromOrd(PRICE_LOOKUPS, s.getUint16(1), "PriceLookup")
    };
    const productIdValue = s.getText(0);
    if (!(productIdValue === "")) {
      out.productId = productIdValue;
    }
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const authorsValue = s.getText(2);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const asinValue = s.getText(3);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(4);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  }
};
var ListDealsParamsCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    if (v.limit !== void 0) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out = {};
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  }
};
var CatalogDetailParamsCodec = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.isbn !== void 0) {
      s.setText(1, v.isbn ?? "");
    }
    if (v.asin !== void 0) {
      s.setText(2, v.asin ?? "");
    }
    if (v.region !== void 0) {
      s.setText(3, v.region ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      productId: s.getText(0)
    };
    const isbnValue = s.getText(1);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    const asinValue = s.getText(2);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const regionValue = s.getText(3);
    if (!(regionValue === "")) {
      out.region = regionValue;
    }
    return out;
  }
};
var RevokeAccountParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.accountId ?? "");
    if (v.credentials !== void 0) {
      s.setData(1, v.credentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      accountId: s.getText(0)
    };
    const credentialsValue = s.getData(1);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  }
};
var CatalogHitCodec = {
  dataWords: 12,
  pointerCount: 21,
  write(s, v, caps) {
    s.setText(0, v.productId ?? "");
    s.setText(1, v.title ?? "");
    if (v.url !== void 0) {
      s.setText(2, v.url ?? "");
    }
    if (v.coverUrl !== void 0) {
      s.setText(3, v.coverUrl ?? "");
    }
    s.setText(4, v.origin ?? "");
    if (v.subtitle !== void 0) {
      s.setText(5, v.subtitle ?? "");
    }
    if (v.description !== void 0) {
      s.setText(6, v.description ?? "");
    }
    if (v.publisher !== void 0) {
      s.setText(7, v.publisher ?? "");
    }
    if (v.lengthMinutes !== void 0) {
      s.setInt64(0, v.lengthMinutes ?? 0);
    }
    if (v.publishedAt !== void 0) {
      s.setText(8, v.publishedAt ?? "");
    }
    {
      const list = v.genres ?? [];
      const items = s.initStructList(9, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        GenreLabelCodec.write(items[i], list[i], caps);
      }
    }
    if (v.language !== void 0) {
      s.setText(10, v.language ?? "");
    }
    if (v.priceCents !== void 0) {
      s.setInt64(1, v.priceCents ?? 0);
    }
    if (v.currency !== void 0) {
      s.setText(11, v.currency ?? "");
    }
    if (v.priceLabel !== void 0) {
      s.setText(12, v.priceLabel ?? "");
    }
    if (v.ratingOverall !== void 0) {
      s.setFloat64(2, v.ratingOverall ?? 0);
    }
    if (v.ratingCount !== void 0) {
      s.setInt64(3, v.ratingCount ?? 0);
    }
    s.setUint16(16, ord(ABRIDGEMENTS, v.abridgement ?? ABRIDGEMENTS[0], "Abridgement"));
    s.setUint16(17, ord(WORK_KINDS, v.workKind ?? WORK_KINDS[0], "WorkKind"));
    s.setUint16(18, ord(EXPRESSION_KINDS, v.expressionKind ?? EXPRESSION_KINDS[0], "ExpressionKind"));
    s.setUint16(19, ord(MEDIA_KINDS, v.mediaKind ?? MEDIA_KINDS[0], "MediaKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(13, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(14, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(15, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i], list[i], caps);
      }
    }
    if (v.parentProductId !== void 0) {
      s.setText(16, v.parentProductId ?? "");
    }
    if (v.rankHint !== void 0) {
      s.setUint32(10, v.rankHint ?? 0);
    }
    s.setUint16(22, ord(EXPLICITNESSS, v.explicitness ?? EXPLICITNESSS[0], "Explicitness"));
    if (v.sampleUrl !== void 0) {
      s.setText(17, v.sampleUrl ?? "");
    }
    if (v.regularPriceCents !== void 0) {
      s.setInt64(6, v.regularPriceCents ?? 0);
    }
    if (v.regularPriceLabel !== void 0) {
      s.setText(18, v.regularPriceLabel ?? "");
    }
    if (v.saleEndsAt !== void 0) {
      s.setText(19, v.saleEndsAt ?? "");
    }
    if (v.creditPrice !== void 0) {
      s.setInt64(7, v.creditPrice ?? 0);
    }
    if (v.creditSale !== void 0) {
      s.setUint16(23, ord(CREDIT_SALES, v.creditSale ?? CREDIT_SALES[0], "CreditSale"));
    }
    if (v.memberPriceCents !== void 0) {
      s.setInt64(8, v.memberPriceCents ?? 0);
    }
    if (v.memberPriceLabel !== void 0) {
      s.setText(20, v.memberPriceLabel ?? "");
    }
    if (v.ratingPerformance !== void 0) {
      s.setFloat64(9, v.ratingPerformance ?? 0);
    }
    if (v.ratingStory !== void 0) {
      s.setFloat64(10, v.ratingStory ?? 0);
    }
    if (v.reviewCount !== void 0) {
      s.setInt64(11, v.reviewCount ?? 0);
    }
  },
  read(s, caps) {
    const out = {
      productId: s.getText(0),
      title: s.getText(1),
      origin: s.getText(4),
      genres: s.getStructList(9, 0, 1).map((item) => GenreLabelCodec.read(item, caps)),
      abridgement: fromOrd(ABRIDGEMENTS, s.getUint16(16), "Abridgement"),
      workKind: fromOrd(WORK_KINDS, s.getUint16(17), "WorkKind"),
      expressionKind: fromOrd(EXPRESSION_KINDS, s.getUint16(18), "ExpressionKind"),
      mediaKind: fromOrd(MEDIA_KINDS, s.getUint16(19), "MediaKind"),
      identifiers: s.getStructList(13, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(14, 1, 2).map((item) => CreditCodec.read(item, caps)),
      seriesEntries: s.getStructList(15, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      explicitness: fromOrd(EXPLICITNESSS, s.getUint16(22), "Explicitness")
    };
    const urlValue = s.getText(2);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const coverUrlValue = s.getText(3);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    const subtitleValue = s.getText(5);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const descriptionValue = s.getText(6);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const publisherValue = s.getText(7);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const lengthMinutesValue = s.getInt64(0);
    if (!(lengthMinutesValue === 0n)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const publishedAtValue = s.getText(8);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const languageValue = s.getText(10);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const priceCentsValue = s.getInt64(1);
    if (!(priceCentsValue === 0n)) {
      out.priceCents = priceCentsValue;
    }
    const currencyValue = s.getText(11);
    if (!(currencyValue === "")) {
      out.currency = currencyValue;
    }
    const priceLabelValue = s.getText(12);
    if (!(priceLabelValue === "")) {
      out.priceLabel = priceLabelValue;
    }
    const ratingOverallValue = s.getFloat64(2);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingCountValue = s.getInt64(3);
    if (!(ratingCountValue === 0n)) {
      out.ratingCount = ratingCountValue;
    }
    const parentProductIdValue = s.getText(16);
    if (!(parentProductIdValue === "")) {
      out.parentProductId = parentProductIdValue;
    }
    const rankHintValue = s.getUint32(10);
    if (!(rankHintValue === 0)) {
      out.rankHint = rankHintValue;
    }
    const sampleUrlValue = s.getText(17);
    if (!(sampleUrlValue === "")) {
      out.sampleUrl = sampleUrlValue;
    }
    const regularPriceCentsValue = s.getInt64(6);
    if (!(regularPriceCentsValue === 0n)) {
      out.regularPriceCents = regularPriceCentsValue;
    }
    const regularPriceLabelValue = s.getText(18);
    if (!(regularPriceLabelValue === "")) {
      out.regularPriceLabel = regularPriceLabelValue;
    }
    const saleEndsAtValue = s.getText(19);
    if (!(saleEndsAtValue === "")) {
      out.saleEndsAt = saleEndsAtValue;
    }
    const creditPriceValue = s.getInt64(7);
    if (!(creditPriceValue === 0n)) {
      out.creditPrice = creditPriceValue;
    }
    const creditSaleValue = fromOrd(CREDIT_SALES, s.getUint16(23), "CreditSale");
    if (!(creditSaleValue === "unknown")) {
      out.creditSale = creditSaleValue;
    }
    const memberPriceCentsValue = s.getInt64(8);
    if (!(memberPriceCentsValue === 0n)) {
      out.memberPriceCents = memberPriceCentsValue;
    }
    const memberPriceLabelValue = s.getText(20);
    if (!(memberPriceLabelValue === "")) {
      out.memberPriceLabel = memberPriceLabelValue;
    }
    const ratingPerformanceValue = s.getFloat64(9);
    if (!(ratingPerformanceValue === 0)) {
      out.ratingPerformance = ratingPerformanceValue;
    }
    const ratingStoryValue = s.getFloat64(10);
    if (!(ratingStoryValue === 0)) {
      out.ratingStory = ratingStoryValue;
    }
    const reviewCountValue = s.getInt64(11);
    if (!(reviewCountValue === 0n)) {
      out.reviewCount = reviewCountValue;
    }
    return out;
  }
};
var CatalogHitsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.hits ?? [];
      const items = s.initStructList(0, list.length, 12, 21);
      for (let i = 0; i < items.length; i++) {
        CatalogHitCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      hits: s.getStructList(0, 12, 21).map((item) => CatalogHitCodec.read(item, caps))
    };
  }
};
var CatalogHitsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CatalogHitsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CatalogHitsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CatalogHitsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CatalogHitsReply", disc);
    }
  }
};
var CatalogDetailCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.hit != null) {
      CatalogHitCodec.write(s.initStruct(0, 12, 21), v.hit, caps);
    }
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      hit: CatalogHitCodec.read(s.getStruct(0, 12, 21), caps)
    };
  }
};
var CatalogDetailReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CatalogDetailCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CatalogDetailReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CatalogDetailCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CatalogDetailReply", disc);
    }
  }
};
var ListReviewsParamsCodec = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.asin !== void 0) {
      s.setText(1, v.asin ?? "");
    }
    s.setText(2, v.region ?? "");
    s.setUint32(0, v.page ?? 0);
    s.setUint32(1, v.limit ?? 0);
    s.setUint16(4, ord(CUSTOMER_REVIEW_SORTS, v.sort ?? CUSTOMER_REVIEW_SORTS[0], "CustomerReviewSort"));
  },
  read(s, caps) {
    void caps;
    const out = {
      productId: s.getText(0),
      region: s.getText(2),
      page: s.getUint32(0),
      limit: s.getUint32(1),
      sort: fromOrd(CUSTOMER_REVIEW_SORTS, s.getUint16(4), "CustomerReviewSort")
    };
    const asinValue = s.getText(1);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    return out;
  }
};
var CustomerReviewCodec = {
  dataWords: 2,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    if (v.reviewId !== void 0) {
      s.setText(0, v.reviewId ?? "");
    }
    if (v.title !== void 0) {
      s.setText(1, v.title ?? "");
    }
    s.setText(2, v.body ?? "");
    if (v.authorName !== void 0) {
      s.setText(3, v.authorName ?? "");
    }
    if (v.ratingOverall !== void 0) {
      s.setUint32(0, v.ratingOverall ?? 0);
    }
    if (v.ratingPerformance !== void 0) {
      s.setUint32(1, v.ratingPerformance ?? 0);
    }
    if (v.ratingStory !== void 0) {
      s.setUint32(2, v.ratingStory ?? 0);
    }
    if (v.submittedAt !== void 0) {
      s.setText(4, v.submittedAt ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      body: s.getText(2)
    };
    const reviewIdValue = s.getText(0);
    if (!(reviewIdValue === "")) {
      out.reviewId = reviewIdValue;
    }
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const authorNameValue = s.getText(3);
    if (!(authorNameValue === "")) {
      out.authorName = authorNameValue;
    }
    const ratingOverallValue = s.getUint32(0);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingPerformanceValue = s.getUint32(1);
    if (!(ratingPerformanceValue === 0)) {
      out.ratingPerformance = ratingPerformanceValue;
    }
    const ratingStoryValue = s.getUint32(2);
    if (!(ratingStoryValue === 0)) {
      out.ratingStory = ratingStoryValue;
    }
    const submittedAtValue = s.getText(4);
    if (!(submittedAtValue === "")) {
      out.submittedAt = submittedAtValue;
    }
    return out;
  }
};
var CustomerReviewsCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.reviews ?? [];
      const items = s.initStructList(0, list.length, 2, 5);
      for (let i = 0; i < items.length; i++) {
        CustomerReviewCodec.write(items[i], list[i], caps);
      }
    }
    if (v.nextPage !== void 0) {
      s.setUint32(0, v.nextPage ?? 0);
    }
  },
  read(s, caps) {
    const out = {
      reviews: s.getStructList(0, 2, 5).map((item) => CustomerReviewCodec.read(item, caps))
    };
    const nextPageValue = s.getUint32(0);
    if (!(nextPageValue === 0)) {
      out.nextPage = nextPageValue;
    }
    return out;
  }
};
var CustomerReviewsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CustomerReviewsCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CustomerReviewsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CustomerReviewsCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CustomerReviewsReply", disc);
    }
  }
};
var ListSeriesParamsCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.storeSeriesId ?? "");
    if (v.name !== void 0) {
      s.setText(1, v.name ?? "");
    }
    s.setText(2, v.region ?? "");
    s.setUint32(0, v.page ?? 0);
    s.setUint32(1, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    const out = {
      storeSeriesId: s.getText(0),
      region: s.getText(2),
      page: s.getUint32(0),
      limit: s.getUint32(1)
    };
    const nameValue = s.getText(1);
    if (!(nameValue === "")) {
      out.name = nameValue;
    }
    return out;
  }
};
var ListContributorParamsCodec = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.storeContributorId ?? "");
    if (v.name !== void 0) {
      s.setText(1, v.name ?? "");
    }
    s.setUint16(0, ord(CREDIT_ROLES, v.role ?? CREDIT_ROLES[0], "CreditRole"));
    s.setText(2, v.region ?? "");
    s.setUint32(1, v.page ?? 0);
    s.setUint32(2, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    const out = {
      storeContributorId: s.getText(0),
      role: fromOrd(CREDIT_ROLES, s.getUint16(0), "CreditRole"),
      region: s.getText(2),
      page: s.getUint32(1),
      limit: s.getUint32(2)
    };
    const nameValue = s.getText(1);
    if (!(nameValue === "")) {
      out.name = nameValue;
    }
    return out;
  }
};
var EntityProfileCodec = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    if (v.name !== void 0) {
      s.setText(0, v.name ?? "");
    }
    if (v.description !== void 0) {
      s.setText(1, v.description ?? "");
    }
    if (v.imageUrl !== void 0) {
      s.setText(2, v.imageUrl ?? "");
    }
    if (v.url !== void 0) {
      s.setText(3, v.url ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {};
    const nameValue = s.getText(0);
    if (!(nameValue === "")) {
      out.name = nameValue;
    }
    const descriptionValue = s.getText(1);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const imageUrlValue = s.getText(2);
    if (!(imageUrlValue === "")) {
      out.imageUrl = imageUrlValue;
    }
    const urlValue = s.getText(3);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    return out;
  }
};
var EntityListingCodec = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.profile != null) {
      EntityProfileCodec.write(s.initStruct(0, 0, 4), v.profile, caps);
    }
    {
      const list = v.hits ?? [];
      const items = s.initStructList(1, list.length, 12, 21);
      for (let i = 0; i < items.length; i++) {
        CatalogHitCodec.write(items[i], list[i], caps);
      }
    }
    if (v.nextPage !== void 0) {
      s.setUint32(1, v.nextPage ?? 0);
    }
    if (v.total !== void 0) {
      s.setUint32(2, v.total ?? 0);
    }
  },
  read(s, caps) {
    const out = {
      found: s.getBool(0),
      profile: EntityProfileCodec.read(s.getStruct(0, 0, 4), caps),
      hits: s.getStructList(1, 12, 21).map((item) => CatalogHitCodec.read(item, caps))
    };
    const nextPageValue = s.getUint32(1);
    if (!(nextPageValue === 0)) {
      out.nextPage = nextPageValue;
    }
    const totalValue = s.getUint32(2);
    if (!(totalValue === 0)) {
      out.total = totalValue;
    }
    return out;
  }
};
var EntityListingReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          EntityListingCodec.write(s.initStruct(0, 2, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EntityListingReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: EntityListingCodec.read(s.getStruct(0, 2, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EntityListingReply", disc);
    }
  }
};
var FeedAttributionCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.label ?? "");
    if (v.url !== void 0) {
      s.setText(1, v.url ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      label: s.getText(0)
    };
    const urlValue = s.getText(1);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    return out;
  }
};
var FeedDescriptorCodec = {
  dataWords: 1,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.feedId ?? "");
    s.setText(1, v.title ?? "");
    if (v.subtitle !== void 0) {
      s.setText(2, v.subtitle ?? "");
    }
    s.setUint16(0, ord(FEED_KINDS, v.kind ?? FEED_KINDS[0], "FeedKind"));
    s.setTextList(3, v.regions ?? []);
    s.setTextList(4, v.languages ?? []);
    if (v.refreshEveryHours !== void 0) {
      s.setUint32(1, v.refreshEveryHours ?? 0);
    }
    if (v.attribution != null) {
      FeedAttributionCodec.write(s.initStruct(5, 0, 2), v.attribution, caps);
    }
    s.setUint16List(6, (v.mediaKinds ?? []).map((v2) => ord(MEDIA_KINDS, v2, "MediaKind")));
  },
  read(s, caps) {
    const out = {
      feedId: s.getText(0),
      title: s.getText(1),
      kind: fromOrd(FEED_KINDS, s.getUint16(0), "FeedKind"),
      regions: s.getTextList(3),
      languages: s.getTextList(4),
      attribution: FeedAttributionCodec.read(s.getStruct(5, 0, 2), caps),
      mediaKinds: s.getUint16List(6).map((v) => fromOrd(MEDIA_KINDS, v, "MediaKind"))
    };
    const subtitleValue = s.getText(2);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const refreshEveryHoursValue = s.getUint32(1);
    if (!(refreshEveryHoursValue === 0)) {
      out.refreshEveryHours = refreshEveryHoursValue;
    }
    return out;
  }
};
var FeedListCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.feeds ?? [];
      const items = s.initStructList(0, list.length, 1, 7);
      for (let i = 0; i < items.length; i++) {
        FeedDescriptorCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      feeds: s.getStructList(0, 1, 7).map((item) => FeedDescriptorCodec.read(item, caps))
    };
  }
};
var FeedListReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          FeedListCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FeedListReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: FeedListCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FeedListReply", disc);
    }
  }
};
var ReadFeedParamsCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.feedId ?? "");
    s.setText(1, v.region ?? "");
    s.setText(2, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      feedId: s.getText(0),
      region: s.getText(1),
      cursor: s.getText(2),
      limit: s.getUint32(0)
    };
  }
};
var FeedEntryCodec = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    s.setUint32(0, v.rank ?? 0);
    if (v.previousRank !== void 0) {
      s.setUint32(1, v.previousRank ?? 0);
    }
    if (v.weeksOnList !== void 0) {
      s.setUint32(2, v.weeksOnList ?? 0);
    }
    if (v.hit != null) {
      CatalogHitCodec.write(s.initStruct(0, 12, 21), v.hit, caps);
    }
  },
  read(s, caps) {
    const out = {
      rank: s.getUint32(0),
      hit: CatalogHitCodec.read(s.getStruct(0, 12, 21), caps)
    };
    const previousRankValue = s.getUint32(1);
    if (!(previousRankValue === 0)) {
      out.previousRank = previousRankValue;
    }
    const weeksOnListValue = s.getUint32(2);
    if (!(weeksOnListValue === 0)) {
      out.weeksOnList = weeksOnListValue;
    }
    return out;
  }
};
var FeedPageCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.listDate !== void 0) {
      s.setText(0, v.listDate ?? "");
    }
    {
      const list = v.entries ?? [];
      const items = s.initStructList(1, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        FeedEntryCodec.write(items[i], list[i], caps);
      }
    }
    if (v.nextCursor !== void 0) {
      s.setText(2, v.nextCursor ?? "");
    }
  },
  read(s, caps) {
    const out = {
      entries: s.getStructList(1, 2, 1).map((item) => FeedEntryCodec.read(item, caps))
    };
    const listDateValue = s.getText(0);
    if (!(listDateValue === "")) {
      out.listDate = listDateValue;
    }
    const nextCursorValue = s.getText(2);
    if (!(nextCursorValue === "")) {
      out.nextCursor = nextCursorValue;
    }
    return out;
  }
};
var FeedPageReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          FeedPageCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FeedPageReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: FeedPageCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FeedPageReply", disc);
    }
  }
};
var PurchaseHintCodec = {
  dataWords: 6,
  pointerCount: 9,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.title !== void 0) {
      s.setText(1, v.title ?? "");
    }
    if (v.url !== void 0) {
      s.setText(2, v.url ?? "");
    }
    if (v.priceCents !== void 0) {
      s.setInt64(0, v.priceCents ?? 0);
    }
    if (v.currency !== void 0) {
      s.setText(3, v.currency ?? "");
    }
    if (v.priceLabel !== void 0) {
      s.setText(4, v.priceLabel ?? "");
    }
    if (v.listPriceCents !== void 0) {
      s.setInt64(1, v.listPriceCents ?? 0);
    }
    if (v.listPriceLabel !== void 0) {
      s.setText(5, v.listPriceLabel ?? "");
    }
    if (v.memberPriceCents !== void 0) {
      s.setInt64(2, v.memberPriceCents ?? 0);
    }
    if (v.memberPriceLabel !== void 0) {
      s.setText(6, v.memberPriceLabel ?? "");
    }
    if (v.regularPriceCents !== void 0) {
      s.setInt64(3, v.regularPriceCents ?? 0);
    }
    if (v.regularPriceLabel !== void 0) {
      s.setText(7, v.regularPriceLabel ?? "");
    }
    if (v.saleEndsAt !== void 0) {
      s.setText(8, v.saleEndsAt ?? "");
    }
    if (v.creditPrice !== void 0) {
      s.setInt64(4, v.creditPrice ?? 0);
    }
    if (v.creditSale !== void 0) {
      s.setUint16(20, ord(CREDIT_SALES, v.creditSale ?? CREDIT_SALES[0], "CreditSale"));
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      productId: s.getText(0)
    };
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const urlValue = s.getText(2);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const priceCentsValue = s.getInt64(0);
    if (!(priceCentsValue === 0n)) {
      out.priceCents = priceCentsValue;
    }
    const currencyValue = s.getText(3);
    if (!(currencyValue === "")) {
      out.currency = currencyValue;
    }
    const priceLabelValue = s.getText(4);
    if (!(priceLabelValue === "")) {
      out.priceLabel = priceLabelValue;
    }
    const listPriceCentsValue = s.getInt64(1);
    if (!(listPriceCentsValue === 0n)) {
      out.listPriceCents = listPriceCentsValue;
    }
    const listPriceLabelValue = s.getText(5);
    if (!(listPriceLabelValue === "")) {
      out.listPriceLabel = listPriceLabelValue;
    }
    const memberPriceCentsValue = s.getInt64(2);
    if (!(memberPriceCentsValue === 0n)) {
      out.memberPriceCents = memberPriceCentsValue;
    }
    const memberPriceLabelValue = s.getText(6);
    if (!(memberPriceLabelValue === "")) {
      out.memberPriceLabel = memberPriceLabelValue;
    }
    const regularPriceCentsValue = s.getInt64(3);
    if (!(regularPriceCentsValue === 0n)) {
      out.regularPriceCents = regularPriceCentsValue;
    }
    const regularPriceLabelValue = s.getText(7);
    if (!(regularPriceLabelValue === "")) {
      out.regularPriceLabel = regularPriceLabelValue;
    }
    const saleEndsAtValue = s.getText(8);
    if (!(saleEndsAtValue === "")) {
      out.saleEndsAt = saleEndsAtValue;
    }
    const creditPriceValue = s.getInt64(4);
    if (!(creditPriceValue === 0n)) {
      out.creditPrice = creditPriceValue;
    }
    const creditSaleValue = fromOrd(CREDIT_SALES, s.getUint16(20), "CreditSale");
    if (!(creditSaleValue === "unknown")) {
      out.creditSale = creditSaleValue;
    }
    return out;
  }
};
var PurchaseHintResultCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.hint != null) {
      PurchaseHintCodec.write(s.initStruct(0, 6, 9), v.hint, caps);
    }
    {
      const list = v.records ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PricedRecordCodec.write(items[i], list[i], caps);
      }
    }
    s.setBool(1, v.incomplete ?? false);
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      hint: PurchaseHintCodec.read(s.getStruct(0, 6, 9), caps),
      records: s.getStructList(1, 0, 2).map((item) => PricedRecordCodec.read(item, caps)),
      incomplete: s.getBool(1)
    };
  }
};
var PricedRecordCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.record != null) {
      CatalogHitCodec.write(s.initStruct(0, 12, 21), v.record, caps);
    }
    if (v.hint != null) {
      PurchaseHintCodec.write(s.initStruct(1, 6, 9), v.hint, caps);
    }
  },
  read(s, caps) {
    return {
      record: CatalogHitCodec.read(s.getStruct(0, 12, 21), caps),
      hint: PurchaseHintCodec.read(s.getStruct(1, 6, 9), caps)
    };
  }
};
var PurchaseHintReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PurchaseHintResultCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PurchaseHintReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PurchaseHintResultCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PurchaseHintReply", disc);
    }
  }
};
var PurchaseHintsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.queries ?? [];
      const items = s.initStructList(0, list.length, 1, 6);
      for (let i = 0; i < items.length; i++) {
        PurchaseHintParamsCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      queries: s.getStructList(0, 1, 6).map((item) => PurchaseHintParamsCodec.read(item, caps))
    };
  }
};
var PurchaseHintsResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        PurchaseHintResultCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 1, 2).map((item) => PurchaseHintResultCodec.read(item, caps))
    };
  }
};
var PurchaseHintsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PurchaseHintsResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PurchaseHintsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PurchaseHintsResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PurchaseHintsReply", disc);
    }
  }
};
var QualityOfferCodec = {
  dataWords: 2,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(OFFERED_CODECS, v.codec ?? OFFERED_CODECS[0], "OfferedCodec"));
    s.setUint16(1, ord(OFFERED_AAC_PROFILES, v.aacProfile ?? OFFERED_AAC_PROFILES[0], "OfferedAacProfile"));
    if (v.bitrateKbps !== void 0) {
      s.setUint32(1, v.bitrateKbps ?? 0);
    }
    if (v.sampleRateHz !== void 0) {
      s.setUint32(2, v.sampleRateHz ?? 0);
    }
    if (v.channels !== void 0) {
      s.setUint32(3, v.channels ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      codec: fromOrd(OFFERED_CODECS, s.getUint16(0), "OfferedCodec"),
      aacProfile: fromOrd(OFFERED_AAC_PROFILES, s.getUint16(1), "OfferedAacProfile")
    };
    const bitrateKbpsValue = s.getUint32(1);
    if (!(bitrateKbpsValue === 0)) {
      out.bitrateKbps = bitrateKbpsValue;
    }
    const sampleRateHzValue = s.getUint32(2);
    if (!(sampleRateHzValue === 0)) {
      out.sampleRateHz = sampleRateHzValue;
    }
    const channelsValue = s.getUint32(3);
    if (!(channelsValue === 0)) {
      out.channels = channelsValue;
    }
    return out;
  }
};
var QualityOffersParamsCodec = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credentials !== void 0) {
      s.setData(1, v.credentials ?? EMPTY_BYTES);
    }
    if (v.sourceConfig != null) {
      ExtensibleConfigCodec.write(s.initStruct(2, 1, 2), v.sourceConfig, caps);
    }
    s.setTextList(3, v.titleIds ?? []);
    if (v.fetch != null) {
      FetchOptionsCodec.write(s.initStruct(4, 1, 2), v.fetch, caps);
    }
    s.setBool(0, v.refreshKeptElsewhere ?? false);
  },
  read(s, caps) {
    const out = {
      accountId: s.getText(0),
      sourceConfig: ExtensibleConfigCodec.read(s.getStruct(2, 1, 2), caps),
      titleIds: s.getTextList(3),
      fetch: FetchOptionsCodec.read(s.getStruct(4, 1, 2), caps),
      refreshKeptElsewhere: s.getBool(0)
    };
    const credentialsValue = s.getData(1);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  }
};
var TitleQualityOfferCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.offer != null) {
      QualityOfferCodec.write(s.initStruct(0, 2, 0), v.offer, caps);
    }
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      offer: QualityOfferCodec.read(s.getStruct(0, 2, 0), caps)
    };
  }
};
var QualityOffersResultCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.offers ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        TitleQualityOfferCodec.write(items[i], list[i], caps);
      }
    }
    if (v.refreshedCredentials !== void 0) {
      s.setData(1, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out = {
      offers: s.getStructList(0, 1, 1).map((item) => TitleQualityOfferCodec.read(item, caps))
    };
    const refreshedCredentialsValue = s.getData(1);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  }
};
var QualityOffersReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          QualityOffersResultCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QualityOffersReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: QualityOffersResultCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("QualityOffersReply", disc);
    }
  }
};
var ScanLibraryParamsCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.force ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      force: s.getBool(0)
    };
  }
};
var AuthenticateUserParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.username ?? "");
    s.setText(1, v.password ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      username: s.getText(0),
      password: s.getText(1)
    };
  }
};
var ExternalUserCodec = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.provider ?? "");
    s.setText(1, v.externalUserId ?? "");
    if (v.displayName !== void 0) {
      s.setText(2, v.displayName ?? "");
    }
    if (v.accessToken !== void 0) {
      s.setText(3, v.accessToken ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      provider: s.getText(0),
      externalUserId: s.getText(1)
    };
    const displayNameValue = s.getText(2);
    if (!(displayNameValue === "")) {
      out.displayName = displayNameValue;
    }
    const accessTokenValue = s.getText(3);
    if (!(accessTokenValue === "")) {
      out.accessToken = accessTokenValue;
    }
    return out;
  }
};
var ExternalUserReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ExternalUserCodec.write(s.initStruct(0, 0, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExternalUserReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ExternalUserCodec.read(s.getStruct(0, 0, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExternalUserReply", disc);
    }
  }
};
var EventPollResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.users ?? [];
      const items = s.initStructList(0, list.length, 0, 4);
      for (let i = 0; i < items.length; i++) {
        ExternalUserCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      users: s.getStructList(0, 0, 4).map((item) => ExternalUserCodec.read(item, caps))
    };
  }
};
var EventPollReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          EventPollResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventPollReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: EventPollResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EventPollReply", disc);
    }
  }
};
var ListeningProgressCodec = {
  dataWords: 6,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.externalUserId ?? "");
    s.setText(1, v.externalItemId ?? "");
    if (v.identityId !== void 0) {
      s.setInt64(0, v.identityId ?? 0);
    }
    if (v.title !== void 0) {
      s.setText(2, v.title ?? "");
    }
    if (v.authors !== void 0) {
      s.setText(3, v.authors ?? "");
    }
    if (v.asin !== void 0) {
      s.setText(4, v.asin ?? "");
    }
    if (v.isbn !== void 0) {
      s.setText(5, v.isbn ?? "");
    }
    if (v.progress !== void 0) {
      s.setFloat64(1, v.progress ?? 0);
    }
    if (v.currentTimeSeconds !== void 0) {
      s.setFloat64(2, v.currentTimeSeconds ?? 0);
    }
    if (v.durationSeconds !== void 0) {
      s.setFloat64(3, v.durationSeconds ?? 0);
    }
    s.setBool(256, v.isFinished ?? false);
    if (v.lastListenedAtUnixMs !== void 0) {
      s.setUint64(5, BigInt(v.lastListenedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      externalUserId: s.getText(0),
      externalItemId: s.getText(1),
      isFinished: s.getBool(256)
    };
    const identityIdValue = s.getInt64(0);
    if (!(identityIdValue === 0n)) {
      out.identityId = identityIdValue;
    }
    const titleValue = s.getText(2);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const authorsValue = s.getText(3);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const asinValue = s.getText(4);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(5);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    const progressValue = s.getFloat64(1);
    if (!(progressValue === 0)) {
      out.progress = progressValue;
    }
    const currentTimeSecondsValue = s.getFloat64(2);
    if (!(currentTimeSecondsValue === 0)) {
      out.currentTimeSeconds = currentTimeSecondsValue;
    }
    const durationSecondsValue = s.getFloat64(3);
    if (!(durationSecondsValue === 0)) {
      out.durationSeconds = durationSecondsValue;
    }
    const lastListenedAtUnixMsValue = Number(s.getUint64(5));
    if (!(lastListenedAtUnixMsValue === 0)) {
      out.lastListenedAtUnixMs = lastListenedAtUnixMsValue;
    }
    return out;
  }
};
var SyncListeningResultCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.items ?? [];
      const items = s.initStructList(0, list.length, 6, 6);
      for (let i = 0; i < items.length; i++) {
        ListeningProgressCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      items: s.getStructList(0, 6, 6).map((item) => ListeningProgressCodec.read(item, caps))
    };
  }
};
var SyncListeningReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SyncListeningResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SyncListeningReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SyncListeningResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SyncListeningReply", disc);
    }
  }
};
var QueueMessageCodec = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setUint64(0, BigInt(v.timestampUnixMs ?? 0));
    s.setData(1, v.body ?? EMPTY_BYTES);
    s.setText(2, v.contentType ?? "");
    s.setUint32(2, v.attempts ?? 0);
    s.setText(3, v.source ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
      timestampUnixMs: Number(s.getUint64(0)),
      body: s.getData(1),
      contentType: s.getText(2),
      attempts: s.getUint32(2),
      source: s.getText(3)
    };
  }
};
var QueueBatchCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.queue ?? "");
    {
      const list = v.messages ?? [];
      const items = s.initStructList(1, list.length, 2, 4);
      for (let i = 0; i < items.length; i++) {
        QueueMessageCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      queue: s.getText(0),
      messages: s.getStructList(1, 2, 4).map((item) => QueueMessageCodec.read(item, caps))
    };
  }
};
var QueueRetryCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.delaySeconds ?? 0);
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      delaySeconds: s.getUint32(0),
      reason: s.getText(0)
    };
  }
};
var QueueResultCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ack":
        s.setUint16(0, 0);
        break;
      case "retry":
        s.setUint16(0, 1);
        if (v.value != null) {
          QueueRetryCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QueueResult", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ack" };
      case 1:
        return { kind: "retry", value: QueueRetryCodec.read(s.getStruct(0, 1, 1), caps) };
      default:
        throw unknownUnion("QueueResult", disc);
    }
  }
};
var QueueBatchOkCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        QueueResultCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 1, 1).map((item) => QueueResultCodec.read(item, caps))
    };
  }
};
var QueueBatchReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          QueueBatchOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QueueBatchReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: QueueBatchOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("QueueBatchReply", disc);
    }
  }
};
var ScheduledControllerCodec = {
  dataWords: 3,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.cron ?? "");
    s.setUint64(0, BigInt(v.scheduledTime ?? 0));
    s.setText(1, v.fireId ?? "");
    s.setUint32(2, v.attempt ?? 0);
    s.setUint64(2, BigInt(v.deadlineUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      cron: s.getText(0),
      scheduledTime: Number(s.getUint64(0)),
      fireId: s.getText(1),
      attempt: s.getUint32(2),
      deadlineUnixMs: Number(s.getUint64(2))
    };
  }
};
var MetadataLookupParamsCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    if (v.marketplace !== void 0) {
      s.setText(1, v.marketplace ?? "");
    }
    if (v.limit !== void 0) {
      s.setUint32(0, v.limit ?? 0);
    }
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    const out = {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps)
    };
    const marketplaceValue = s.getText(1);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  }
};
var MetadataSearchParamsCodec = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.title ?? "");
    if (v.author !== void 0) {
      s.setText(1, v.author ?? "");
    }
    if (v.language !== void 0) {
      s.setText(2, v.language ?? "");
    }
    if (v.marketplace !== void 0) {
      s.setText(3, v.marketplace ?? "");
    }
    if (v.limit !== void 0) {
      s.setUint32(0, v.limit ?? 0);
    }
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(4, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    const out = {
      title: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(4, 1, 2), caps)
    };
    const authorValue = s.getText(1);
    if (!(authorValue === "")) {
      out.author = authorValue;
    }
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const marketplaceValue = s.getText(3);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  }
};
var MetadataChaptersParamsCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    if (v.marketplace !== void 0) {
      s.setText(1, v.marketplace ?? "");
    }
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    const out = {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps)
    };
    const marketplaceValue = s.getText(1);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    return out;
  }
};
var MetadataRecordCodec = {
  dataWords: 3,
  pointerCount: 12,
  write(s, v, caps) {
    s.setText(0, v.title ?? "");
    if (v.subtitle !== void 0) {
      s.setText(1, v.subtitle ?? "");
    }
    if (v.description !== void 0) {
      s.setText(2, v.description ?? "");
    }
    if (v.coverUrl !== void 0) {
      s.setText(3, v.coverUrl ?? "");
    }
    if (v.url !== void 0) {
      s.setText(4, v.url ?? "");
    }
    if (v.publisher !== void 0) {
      s.setText(5, v.publisher ?? "");
    }
    if (v.lengthMinutes !== void 0) {
      s.setUint32(0, v.lengthMinutes ?? 0);
    }
    if (v.publishedAt !== void 0) {
      s.setText(6, v.publishedAt ?? "");
    }
    {
      const list = v.genres ?? [];
      const items = s.initStructList(7, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        GenreLabelCodec.write(items[i], list[i], caps);
      }
    }
    if (v.language !== void 0) {
      s.setText(8, v.language ?? "");
    }
    s.setUint16(2, ord(ABRIDGEMENTS, v.abridgement ?? ABRIDGEMENTS[0], "Abridgement"));
    s.setUint16(3, ord(WORK_KINDS, v.workKind ?? WORK_KINDS[0], "WorkKind"));
    s.setUint16(4, ord(EXPRESSION_KINDS, v.expressionKind ?? EXPRESSION_KINDS[0], "ExpressionKind"));
    s.setUint16(5, ord(MEDIA_KINDS, v.mediaKind ?? MEDIA_KINDS[0], "MediaKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(9, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(10, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(11, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i], list[i], caps);
      }
    }
    if (v.ratingOverall !== void 0) {
      s.setFloat64(2, v.ratingOverall ?? 0);
    }
    if (v.ratingCount !== void 0) {
      s.setUint32(3, v.ratingCount ?? 0);
    }
  },
  read(s, caps) {
    const out = {
      title: s.getText(0),
      genres: s.getStructList(7, 0, 1).map((item) => GenreLabelCodec.read(item, caps)),
      abridgement: fromOrd(ABRIDGEMENTS, s.getUint16(2), "Abridgement"),
      workKind: fromOrd(WORK_KINDS, s.getUint16(3), "WorkKind"),
      expressionKind: fromOrd(EXPRESSION_KINDS, s.getUint16(4), "ExpressionKind"),
      mediaKind: fromOrd(MEDIA_KINDS, s.getUint16(5), "MediaKind"),
      identifiers: s.getStructList(9, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(10, 1, 2).map((item) => CreditCodec.read(item, caps)),
      seriesEntries: s.getStructList(11, 0, 3).map((item) => SeriesEntryCodec.read(item, caps))
    };
    const subtitleValue = s.getText(1);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const descriptionValue = s.getText(2);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const coverUrlValue = s.getText(3);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    const urlValue = s.getText(4);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const publisherValue = s.getText(5);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const lengthMinutesValue = s.getUint32(0);
    if (!(lengthMinutesValue === 0)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const publishedAtValue = s.getText(6);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const languageValue = s.getText(8);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const ratingOverallValue = s.getFloat64(2);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingCountValue = s.getUint32(3);
    if (!(ratingCountValue === 0)) {
      out.ratingCount = ratingCountValue;
    }
    return out;
  }
};
var MetadataRecordsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.records ?? [];
      const items = s.initStructList(0, list.length, 3, 12);
      for (let i = 0; i < items.length; i++) {
        MetadataRecordCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      records: s.getStructList(0, 3, 12).map((item) => MetadataRecordCodec.read(item, caps))
    };
  }
};
var MetadataRecordsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataRecordsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataRecordsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataRecordsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataRecordsReply", disc);
    }
  }
};
var MetadataChapterCodec = {
  dataWords: 3,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.title ?? "");
    s.setUint64(0, BigInt(v.startMs ?? 0));
    if (v.lengthMs !== void 0) {
      s.setUint64(1, BigInt(v.lengthMs ?? 0));
    }
    s.setUint32(4, v.depth ?? 0);
  },
  read(s, caps) {
    void caps;
    const out = {
      title: s.getText(0),
      startMs: Number(s.getUint64(0)),
      depth: s.getUint32(4)
    };
    const lengthMsValue = Number(s.getUint64(1));
    if (!(lengthMsValue === 0)) {
      out.lengthMs = lengthMsValue;
    }
    return out;
  }
};
var MetadataChaptersCodec = {
  dataWords: 4,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    {
      const list = v.chapters ?? [];
      const items = s.initStructList(0, list.length, 3, 1);
      for (let i = 0; i < items.length; i++) {
        MetadataChapterCodec.write(items[i], list[i], caps);
      }
    }
    if (v.brandIntroMs !== void 0) {
      s.setUint64(1, BigInt(v.brandIntroMs ?? 0));
    }
    if (v.brandOutroMs !== void 0) {
      s.setUint64(2, BigInt(v.brandOutroMs ?? 0));
    }
    if (v.runtimeMs !== void 0) {
      s.setUint64(3, BigInt(v.runtimeMs ?? 0));
    }
    s.setBool(1, v.accurate ?? false);
  },
  read(s, caps) {
    const out = {
      found: s.getBool(0),
      chapters: s.getStructList(0, 3, 1).map((item) => MetadataChapterCodec.read(item, caps)),
      accurate: s.getBool(1)
    };
    const brandIntroMsValue = Number(s.getUint64(1));
    if (!(brandIntroMsValue === 0)) {
      out.brandIntroMs = brandIntroMsValue;
    }
    const brandOutroMsValue = Number(s.getUint64(2));
    if (!(brandOutroMsValue === 0)) {
      out.brandOutroMs = brandOutroMsValue;
    }
    const runtimeMsValue = Number(s.getUint64(3));
    if (!(runtimeMsValue === 0)) {
      out.runtimeMs = runtimeMsValue;
    }
    return out;
  }
};
var MetadataChaptersReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataChaptersCodec.write(s.initStruct(0, 4, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataChaptersReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataChaptersCodec.read(s.getStruct(0, 4, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataChaptersReply", disc);
    }
  }
};
var MetadataEditionsParamsCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint16List(1, (v.mediaKinds ?? []).map((v2) => ord(MEDIA_KINDS, v2, "MediaKind")));
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    return {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      mediaKinds: s.getUint16List(1).map((v) => fromOrd(MEDIA_KINDS, v, "MediaKind")),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps)
    };
  }
};
var MetadataEditionGroupCodec = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    if (v.identifier != null) {
      IdentifierCodec.write(s.initStruct(0, 1, 2), v.identifier, caps);
    }
    {
      const list = v.workIdentifiers ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.editions ?? [];
      const items = s.initStructList(2, list.length, 3, 12);
      for (let i = 0; i < items.length; i++) {
        MetadataRecordCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.otherIdentifiers ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      identifier: IdentifierCodec.read(s.getStruct(0, 1, 2), caps),
      workIdentifiers: s.getStructList(1, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      editions: s.getStructList(2, 3, 12).map((item) => MetadataRecordCodec.read(item, caps)),
      otherIdentifiers: s.getStructList(3, 1, 2).map((item) => IdentifierCodec.read(item, caps))
    };
  }
};
var MetadataEditionsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.groups ?? [];
      const items = s.initStructList(0, list.length, 0, 4);
      for (let i = 0; i < items.length; i++) {
        MetadataEditionGroupCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      groups: s.getStructList(0, 0, 4).map((item) => MetadataEditionGroupCodec.read(item, caps))
    };
  }
};
var MetadataEditionsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataEditionsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataEditionsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataEditionsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataEditionsReply", disc);
    }
  }
};
var MetadataPassagesParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(1, v.languages ?? []);
  },
  read(s, caps) {
    return {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      languages: s.getTextList(1)
    };
  }
};
var MetadataPassageCodec = {
  dataWords: 1,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(PASSAGE_KINDS, v.kind ?? PASSAGE_KINDS[0], "PassageKind"));
    s.setText(0, v.language ?? "");
    s.setText(1, v.text ?? "");
    s.setText(2, v.sourceUrl ?? "");
    s.setText(3, v.revision ?? "");
    s.setText(4, v.licence ?? "");
    s.setText(5, v.title ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(PASSAGE_KINDS, s.getUint16(0), "PassageKind"),
      language: s.getText(0),
      text: s.getText(1),
      sourceUrl: s.getText(2),
      revision: s.getText(3),
      licence: s.getText(4),
      title: s.getText(5)
    };
  }
};
var MetadataPassagesCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.passages ?? [];
      const items = s.initStructList(0, list.length, 1, 6);
      for (let i = 0; i < items.length; i++) {
        MetadataPassageCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      passages: s.getStructList(0, 1, 6).map((item) => MetadataPassageCodec.read(item, caps))
    };
  }
};
var MetadataPassagesReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataPassagesCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataPassagesReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataPassagesCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataPassagesReply", disc);
    }
  }
};
var PersonIdCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.source ?? "");
    s.setText(1, v.value ?? "");
    if (v.marketplace !== void 0) {
      s.setText(2, v.marketplace ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      source: s.getText(0),
      value: s.getText(1)
    };
    const marketplaceValue = s.getText(2);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    return out;
  }
};
var MetadataPersonParamsCodec = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setUint16List(1, (v.roles ?? []).map((v2) => ord(CREDIT_ROLES, v2, "CreditRole")));
    {
      const list = v.ids ?? [];
      const items = s.initStructList(2, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        PersonIdCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.workIdentifiers ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(4, v.languages ?? []);
  },
  read(s, caps) {
    return {
      name: s.getText(0),
      roles: s.getUint16List(1).map((v) => fromOrd(CREDIT_ROLES, v, "CreditRole")),
      ids: s.getStructList(2, 0, 3).map((item) => PersonIdCodec.read(item, caps)),
      workIdentifiers: s.getStructList(3, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      languages: s.getTextList(4)
    };
  }
};
var PersonBiographyCodec = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.language ?? "");
    s.setText(1, v.text ?? "");
    s.setText(2, v.sourceName ?? "");
    if (v.sourceUrl !== void 0) {
      s.setText(3, v.sourceUrl ?? "");
    }
    if (v.revision !== void 0) {
      s.setText(4, v.revision ?? "");
    }
    if (v.licence !== void 0) {
      s.setText(5, v.licence ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      language: s.getText(0),
      text: s.getText(1),
      sourceName: s.getText(2)
    };
    const sourceUrlValue = s.getText(3);
    if (!(sourceUrlValue === "")) {
      out.sourceUrl = sourceUrlValue;
    }
    const revisionValue = s.getText(4);
    if (!(revisionValue === "")) {
      out.revision = revisionValue;
    }
    const licenceValue = s.getText(5);
    if (!(licenceValue === "")) {
      out.licence = licenceValue;
    }
    return out;
  }
};
var PersonPictureCodec = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.imageUrl ?? "");
    s.setText(1, v.sourceName ?? "");
    if (v.sourceUrl !== void 0) {
      s.setText(2, v.sourceUrl ?? "");
    }
    if (v.credit !== void 0) {
      s.setText(3, v.credit ?? "");
    }
    if (v.licence !== void 0) {
      s.setText(4, v.licence ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      imageUrl: s.getText(0),
      sourceName: s.getText(1)
    };
    const sourceUrlValue = s.getText(2);
    if (!(sourceUrlValue === "")) {
      out.sourceUrl = sourceUrlValue;
    }
    const creditValue = s.getText(3);
    if (!(creditValue === "")) {
      out.credit = creditValue;
    }
    const licenceValue = s.getText(4);
    if (!(licenceValue === "")) {
      out.licence = licenceValue;
    }
    return out;
  }
};
var MetadataPersonCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.biographies ?? [];
      const items = s.initStructList(0, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        PersonBiographyCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.pictures ?? [];
      const items = s.initStructList(1, list.length, 0, 5);
      for (let i = 0; i < items.length; i++) {
        PersonPictureCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      biographies: s.getStructList(0, 0, 6).map((item) => PersonBiographyCodec.read(item, caps)),
      pictures: s.getStructList(1, 0, 5).map((item) => PersonPictureCodec.read(item, caps))
    };
  }
};
var MetadataPersonReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataPersonCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataPersonReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataPersonCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataPersonReply", disc);
    }
  }
};
var MediaDownloadParamsCodec = {
  dataWords: 3,
  pointerCount: 2,
  write(s, v, caps) {
    s.setTextList(0, v.urls ?? []);
    s.setUint32(0, v.maxBytes ?? 0);
    {
      const list = v.conditions ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        DownloadConditionCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint16(2, ord(REMOTE_MEDIAS, v.media ?? REMOTE_MEDIAS[0], "RemoteMedia"));
    s.setUint64(1, BigInt(v.rangeStart ?? 0));
    s.setUint32(4, v.rangeLength ?? 0);
  },
  read(s, caps) {
    return {
      urls: s.getTextList(0),
      maxBytes: s.getUint32(0),
      conditions: s.getStructList(1, 0, 2).map((item) => DownloadConditionCodec.read(item, caps)),
      media: fromOrd(REMOTE_MEDIAS, s.getUint16(2), "RemoteMedia"),
      rangeStart: Number(s.getUint64(1)),
      rangeLength: s.getUint32(4)
    };
  }
};
var DownloadConditionCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    if (v.ifNoneMatch !== void 0) {
      s.setText(0, v.ifNoneMatch ?? "");
    }
    if (v.ifModifiedSince !== void 0) {
      s.setText(1, v.ifModifiedSince ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {};
    const ifNoneMatchValue = s.getText(0);
    if (!(ifNoneMatchValue === "")) {
      out.ifNoneMatch = ifNoneMatchValue;
    }
    const ifModifiedSinceValue = s.getText(1);
    if (!(ifModifiedSinceValue === "")) {
      out.ifModifiedSince = ifModifiedSinceValue;
    }
    return out;
  }
};
var DownloadResultCodec = {
  dataWords: 2,
  pointerCount: 9,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.url ?? "");
    s.setBool(0, v.stored ?? false);
    if (v.contentType !== void 0) {
      s.setText(1, v.contentType ?? "");
    }
    if (v.error !== void 0) {
      s.setText(2, v.error ?? "");
    }
    s.setBool(1, v.notModified ?? false);
    if (v.etag !== void 0) {
      s.setText(3, v.etag ?? "");
    }
    if (v.lastModified !== void 0) {
      s.setText(4, v.lastModified ?? "");
    }
    if (v.cacheControl !== void 0) {
      s.setText(5, v.cacheControl ?? "");
    }
    if (v.expires !== void 0) {
      s.setText(6, v.expires ?? "");
    }
    if (v.date !== void 0) {
      s.setText(7, v.date ?? "");
    }
    if (v.age !== void 0) {
      s.setText(8, v.age ?? "");
    }
    if (v.status !== void 0) {
      s.setUint16(1, v.status ?? 0);
    }
    if (v.completeLength !== void 0) {
      s.setUint64(1, BigInt(v.completeLength ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      url: s.getText(0),
      stored: s.getBool(0),
      notModified: s.getBool(1)
    };
    const contentTypeValue = s.getText(1);
    if (!(contentTypeValue === "")) {
      out.contentType = contentTypeValue;
    }
    const errorValue = s.getText(2);
    if (!(errorValue === "")) {
      out.error = errorValue;
    }
    const etagValue = s.getText(3);
    if (!(etagValue === "")) {
      out.etag = etagValue;
    }
    const lastModifiedValue = s.getText(4);
    if (!(lastModifiedValue === "")) {
      out.lastModified = lastModifiedValue;
    }
    const cacheControlValue = s.getText(5);
    if (!(cacheControlValue === "")) {
      out.cacheControl = cacheControlValue;
    }
    const expiresValue = s.getText(6);
    if (!(expiresValue === "")) {
      out.expires = expiresValue;
    }
    const dateValue = s.getText(7);
    if (!(dateValue === "")) {
      out.date = dateValue;
    }
    const ageValue = s.getText(8);
    if (!(ageValue === "")) {
      out.age = ageValue;
    }
    const statusValue = s.getUint16(1);
    if (!(statusValue === 0)) {
      out.status = statusValue;
    }
    const completeLengthValue = Number(s.getUint64(1));
    if (!(completeLengthValue === 0)) {
      out.completeLength = completeLengthValue;
    }
    return out;
  }
};
var DownloadResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.downloads ?? [];
      const items = s.initStructList(0, list.length, 2, 9);
      for (let i = 0; i < items.length; i++) {
        DownloadResultCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      downloads: s.getStructList(0, 2, 9).map((item) => DownloadResultCodec.read(item, caps))
    };
  }
};
var DownloadResultsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DownloadResultsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DownloadResultsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DownloadResultsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DownloadResultsReply", disc);
    }
  }
};
var MetadataFileRecordCodec = {
  dataWords: 2,
  pointerCount: 14,
  write(s, v, caps) {
    s.setUint16List(0, (v.present ?? []).map((v2) => ord(METADATA_FIELDS, v2, "MetadataField")));
    if (v.title !== void 0) {
      s.setText(1, v.title ?? "");
    }
    if (v.subtitle !== void 0) {
      s.setText(2, v.subtitle ?? "");
    }
    if (v.description !== void 0) {
      s.setText(3, v.description ?? "");
    }
    if (v.publisher !== void 0) {
      s.setText(4, v.publisher ?? "");
    }
    if (v.publishedAt !== void 0) {
      s.setText(5, v.publishedAt ?? "");
    }
    if (v.language !== void 0) {
      s.setText(6, v.language ?? "");
    }
    s.setTextList(7, v.genres ?? []);
    s.setTextList(8, v.tags ?? []);
    s.setUint16(0, ord(ABRIDGEMENTS, v.abridgement ?? ABRIDGEMENTS[0], "Abridgement"));
    s.setUint16(1, ord(EXPRESSION_KINDS, v.expressionKind ?? EXPRESSION_KINDS[0], "ExpressionKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(9, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(10, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint16List(11, (v.creditRoles ?? []).map((v2) => ord(CREDIT_ROLES, v2, "CreditRole")));
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(12, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.chapters ?? [];
      const items = s.initStructList(13, list.length, 3, 1);
      for (let i = 0; i < items.length; i++) {
        MetadataChapterCodec.write(items[i], list[i], caps);
      }
    }
    if (v.durationMs !== void 0) {
      s.setUint64(1, BigInt(v.durationMs ?? 0));
    }
    s.setUint16(2, ord(EXPLICITNESSS, v.explicitness ?? EXPLICITNESSS[0], "Explicitness"));
  },
  read(s, caps) {
    const out = {
      present: s.getUint16List(0).map((v) => fromOrd(METADATA_FIELDS, v, "MetadataField")),
      genres: s.getTextList(7),
      tags: s.getTextList(8),
      abridgement: fromOrd(ABRIDGEMENTS, s.getUint16(0), "Abridgement"),
      expressionKind: fromOrd(EXPRESSION_KINDS, s.getUint16(1), "ExpressionKind"),
      identifiers: s.getStructList(9, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(10, 1, 2).map((item) => CreditCodec.read(item, caps)),
      creditRoles: s.getUint16List(11).map((v) => fromOrd(CREDIT_ROLES, v, "CreditRole")),
      seriesEntries: s.getStructList(12, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      chapters: s.getStructList(13, 3, 1).map((item) => MetadataChapterCodec.read(item, caps)),
      explicitness: fromOrd(EXPLICITNESSS, s.getUint16(2), "Explicitness")
    };
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const subtitleValue = s.getText(2);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const descriptionValue = s.getText(3);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const publisherValue = s.getText(4);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const publishedAtValue = s.getText(5);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const languageValue = s.getText(6);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const durationMsValue = Number(s.getUint64(1));
    if (!(durationMsValue === 0)) {
      out.durationMs = durationMsValue;
    }
    return out;
  }
};
var MetadataFileParseParamsCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.dialect ?? "");
    s.setText(1, v.fileName ?? "");
    s.setData(2, v.bytes ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      dialect: s.getText(0),
      fileName: s.getText(1),
      bytes: s.getData(2)
    };
  }
};
var MetadataFileParsedCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.record != null) {
      MetadataFileRecordCodec.write(s.initStruct(0, 2, 14), v.record, caps);
    }
  },
  read(s, caps) {
    return {
      record: MetadataFileRecordCodec.read(s.getStruct(0, 2, 14), caps)
    };
  }
};
var MetadataFileParseReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataFileParsedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataFileParseReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataFileParsedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataFileParseReply", disc);
    }
  }
};
var MetadataAudioFileCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint64(0, BigInt(v.durationMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      durationMs: Number(s.getUint64(0))
    };
  }
};
var MetadataFileRenderParamsCodec = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.dialect ?? "");
    if (v.record != null) {
      MetadataFileRecordCodec.write(s.initStruct(1, 2, 14), v.record, caps);
    }
    s.setUint16List(2, (v.fields ?? []).map((v2) => ord(METADATA_FIELDS, v2, "MetadataField")));
    s.setData(3, v.existing ?? EMPTY_BYTES);
    {
      const list = v.audioFiles ?? [];
      const items = s.initStructList(4, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        MetadataAudioFileCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      dialect: s.getText(0),
      record: MetadataFileRecordCodec.read(s.getStruct(1, 2, 14), caps),
      fields: s.getUint16List(2).map((v) => fromOrd(METADATA_FIELDS, v, "MetadataField")),
      existing: s.getData(3),
      audioFiles: s.getStructList(4, 1, 1).map((item) => MetadataAudioFileCodec.read(item, caps))
    };
  }
};
var MetadataFileRenderedCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.bytes ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      bytes: s.getData(0)
    };
  }
};
var MetadataFileRenderReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataFileRenderedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataFileRenderReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataFileRenderedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataFileRenderReply", disc);
    }
  }
};
var NotificationFieldCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1)
    };
  }
};
var NotificationMessageCodec = {
  dataWords: 1,
  pointerCount: 12,
  write(s, v, caps) {
    s.setText(0, v.notificationId ?? "");
    s.setText(1, v.notificationType ?? "");
    s.setUint16(0, ord(NOTIFICATION_SEVERITYS, v.severity ?? NOTIFICATION_SEVERITYS[0], "NotificationSeverity"));
    s.setText(2, v.title ?? "");
    s.setText(3, v.text ?? "");
    if (v.markdown !== void 0) {
      s.setText(4, v.markdown ?? "");
    }
    if (v.html !== void 0) {
      s.setText(5, v.html ?? "");
    }
    if (v.link !== void 0) {
      s.setText(6, v.link ?? "");
    }
    {
      const list = v.fields ?? [];
      const items = s.initStructList(7, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        NotificationFieldCodec.write(items[i], list[i], caps);
      }
    }
    if (v.groupKey !== void 0) {
      s.setText(8, v.groupKey ?? "");
    }
    s.setUint16(1, ord(NOTIFICATION_ALERT_ACTIONS, v.alertAction ?? NOTIFICATION_ALERT_ACTIONS[0], "NotificationAlertAction"));
    if (v.alertKey !== void 0) {
      s.setText(9, v.alertKey ?? "");
    }
    s.setBool(32, v.sensitive ?? false);
    if (v.libraryOrigin !== void 0) {
      s.setText(10, v.libraryOrigin ?? "");
    }
    if (v.unsubscribeUrl !== void 0) {
      s.setText(11, v.unsubscribeUrl ?? "");
    }
  },
  read(s, caps) {
    const out = {
      notificationId: s.getText(0),
      notificationType: s.getText(1),
      severity: fromOrd(NOTIFICATION_SEVERITYS, s.getUint16(0), "NotificationSeverity"),
      title: s.getText(2),
      text: s.getText(3),
      fields: s.getStructList(7, 0, 2).map((item) => NotificationFieldCodec.read(item, caps)),
      alertAction: fromOrd(NOTIFICATION_ALERT_ACTIONS, s.getUint16(1), "NotificationAlertAction"),
      sensitive: s.getBool(32)
    };
    const markdownValue = s.getText(4);
    if (!(markdownValue === "")) {
      out.markdown = markdownValue;
    }
    const htmlValue = s.getText(5);
    if (!(htmlValue === "")) {
      out.html = htmlValue;
    }
    const linkValue = s.getText(6);
    if (!(linkValue === "")) {
      out.link = linkValue;
    }
    const groupKeyValue = s.getText(8);
    if (!(groupKeyValue === "")) {
      out.groupKey = groupKeyValue;
    }
    const alertKeyValue = s.getText(9);
    if (!(alertKeyValue === "")) {
      out.alertKey = alertKeyValue;
    }
    const libraryOriginValue = s.getText(10);
    if (!(libraryOriginValue === "")) {
      out.libraryOrigin = libraryOriginValue;
    }
    const unsubscribeUrlValue = s.getText(11);
    if (!(unsubscribeUrlValue === "")) {
      out.unsubscribeUrl = unsubscribeUrlValue;
    }
    return out;
  }
};
var NotifyDestinationCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(NOTIFY_DESTINATION_KINDS, v.kind ?? NOTIFY_DESTINATION_KINDS[0], "NotifyDestinationKind"));
    s.setText(0, v.destinationId ?? "");
    s.setText(1, v.addressJson ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(NOTIFY_DESTINATION_KINDS, s.getUint16(0), "NotifyDestinationKind"),
      destinationId: s.getText(0),
      addressJson: s.getText(1)
    };
  }
};
var MessageThemeLogoCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.png ?? EMPTY_BYTES);
    s.setUint16(0, v.width ?? 0);
    s.setUint16(1, v.height ?? 0);
    s.setText(1, v.alt ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      png: s.getData(0),
      width: s.getUint16(0),
      height: s.getUint16(1),
      alt: s.getText(1)
    };
  }
};
var MessageThemeCodec = {
  dataWords: 1,
  pointerCount: 14,
  write(s, v, caps) {
    s.setText(0, v.revision ?? "");
    s.setText(1, v.name ?? "");
    s.setText(2, v.page ?? "");
    s.setText(3, v.card ?? "");
    s.setText(4, v.panel ?? "");
    s.setText(5, v.text ?? "");
    s.setText(6, v.mutedText ?? "");
    s.setText(7, v.accent ?? "");
    s.setText(8, v.line ?? "");
    s.setText(9, v.buttonBackground ?? "");
    s.setText(10, v.buttonText ?? "");
    s.setText(11, v.headingFont ?? "");
    s.setText(12, v.bodyFont ?? "");
    s.setUint16(0, v.cornerRadiusPx ?? 0);
    if (v.logo != null) {
      MessageThemeLogoCodec.write(s.initStruct(13, 1, 2), v.logo, caps);
    }
  },
  read(s, caps) {
    return {
      revision: s.getText(0),
      name: s.getText(1),
      page: s.getText(2),
      card: s.getText(3),
      panel: s.getText(4),
      text: s.getText(5),
      mutedText: s.getText(6),
      accent: s.getText(7),
      line: s.getText(8),
      buttonBackground: s.getText(9),
      buttonText: s.getText(10),
      headingFont: s.getText(11),
      bodyFont: s.getText(12),
      cornerRadiusPx: s.getUint16(0),
      logo: MessageThemeLogoCodec.read(s.getStruct(13, 1, 2), caps)
    };
  }
};
var NotifySendParamsCodec = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    if (v.message != null) {
      NotificationMessageCodec.write(s.initStruct(0, 1, 12), v.message, caps);
    }
    if (v.destination != null) {
      NotifyDestinationCodec.write(s.initStruct(1, 1, 2), v.destination, caps);
    }
    s.setTextList(2, v.recipients ?? []);
    if (v.theme != null) {
      MessageThemeCodec.write(s.initStruct(3, 1, 14), v.theme, caps);
    }
  },
  read(s, caps) {
    return {
      message: NotificationMessageCodec.read(s.getStruct(0, 1, 12), caps),
      destination: NotifyDestinationCodec.read(s.getStruct(1, 1, 2), caps),
      recipients: s.getTextList(2),
      theme: MessageThemeCodec.read(s.getStruct(3, 1, 14), caps)
    };
  }
};
var NotifyRecipientResultCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.recipient ?? "");
    s.setText(1, v.label ?? "");
    s.setUint16(0, ord(NOTIFY_SEND_STATES, v.state ?? NOTIFY_SEND_STATES[0], "NotifySendState"));
    if (v.code !== void 0) {
      s.setText(2, v.code ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      recipient: s.getText(0),
      label: s.getText(1),
      state: fromOrd(NOTIFY_SEND_STATES, s.getUint16(0), "NotifySendState")
    };
    const codeValue = s.getText(2);
    if (!(codeValue === "")) {
      out.code = codeValue;
    }
    return out;
  }
};
var NotifySentCodec = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    if (v.providerId !== void 0) {
      s.setText(0, v.providerId ?? "");
    }
    if (v.place !== void 0) {
      s.setText(1, v.place ?? "");
    }
    s.setUint16(0, ord(NOTIFY_SEND_STATES, v.state ?? NOTIFY_SEND_STATES[0], "NotifySendState"));
    if (v.messageId !== void 0) {
      s.setText(2, v.messageId ?? "");
    }
    {
      const list = v.recipients ?? [];
      const items = s.initStructList(3, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        NotifyRecipientResultCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    const out = {
      state: fromOrd(NOTIFY_SEND_STATES, s.getUint16(0), "NotifySendState"),
      recipients: s.getStructList(3, 1, 3).map((item) => NotifyRecipientResultCodec.read(item, caps))
    };
    const providerIdValue = s.getText(0);
    if (!(providerIdValue === "")) {
      out.providerId = providerIdValue;
    }
    const placeValue = s.getText(1);
    if (!(placeValue === "")) {
      out.place = placeValue;
    }
    const messageIdValue = s.getText(2);
    if (!(messageIdValue === "")) {
      out.messageId = messageIdValue;
    }
    return out;
  }
};
var NotifySendReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifySentCodec.write(s.initStruct(0, 1, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifySendReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifySentCodec.read(s.getStruct(0, 1, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifySendReply", disc);
    }
  }
};
var NotifyValidateParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.addressJson ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      addressJson: s.getText(0)
    };
  }
};
var NotifyValidatedCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.addressJson ?? "");
    if (v.label !== void 0) {
      s.setText(1, v.label ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      addressJson: s.getText(0)
    };
    const labelValue = s.getText(1);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    return out;
  }
};
var NotifyValidateReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifyValidatedCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifyValidateReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifyValidatedCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifyValidateReply", disc);
    }
  }
};
var NotifyDeliverabilityParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.message != null) {
      NotificationMessageCodec.write(s.initStruct(0, 1, 12), v.message, caps);
    }
    if (v.theme != null) {
      MessageThemeCodec.write(s.initStruct(1, 1, 14), v.theme, caps);
    }
  },
  read(s, caps) {
    return {
      message: NotificationMessageCodec.read(s.getStruct(0, 1, 12), caps),
      theme: MessageThemeCodec.read(s.getStruct(1, 1, 14), caps)
    };
  }
};
var NotifyDeliverabilityCheckCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.service ?? "");
    s.setUint16(0, ord(NOTIFY_CHECK_OUTCOMES, v.outcome ?? NOTIFY_CHECK_OUTCOMES[0], "NotifyCheckOutcome"));
    s.setText(1, v.summary ?? "");
    if (v.reportUrl !== void 0) {
      s.setText(2, v.reportUrl ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      service: s.getText(0),
      outcome: fromOrd(NOTIFY_CHECK_OUTCOMES, s.getUint16(0), "NotifyCheckOutcome"),
      summary: s.getText(1)
    };
    const reportUrlValue = s.getText(2);
    if (!(reportUrlValue === "")) {
      out.reportUrl = reportUrlValue;
    }
    return out;
  }
};
var NotifyDeliverabilityAdviceCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(NOTIFY_CHECK_OUTCOMES, v.outcome ?? NOTIFY_CHECK_OUTCOMES[0], "NotifyCheckOutcome"));
    s.setText(0, v.title ?? "");
    s.setText(1, v.detail ?? "");
    s.setTextList(2, v.sources ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      outcome: fromOrd(NOTIFY_CHECK_OUTCOMES, s.getUint16(0), "NotifyCheckOutcome"),
      title: s.getText(0),
      detail: s.getText(1),
      sources: s.getTextList(2)
    };
  }
};
var NotifyDeliverabilityReportCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.checks ?? [];
      const items = s.initStructList(0, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        NotifyDeliverabilityCheckCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.advice ?? [];
      const items = s.initStructList(1, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        NotifyDeliverabilityAdviceCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      checks: s.getStructList(0, 1, 3).map((item) => NotifyDeliverabilityCheckCodec.read(item, caps)),
      advice: s.getStructList(1, 1, 3).map((item) => NotifyDeliverabilityAdviceCodec.read(item, caps))
    };
  }
};
var NotifyDeliverabilityReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifyDeliverabilityReportCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifyDeliverabilityReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifyDeliverabilityReportCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifyDeliverabilityReply", disc);
    }
  }
};
var AiModelCodec = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.modelId ?? "");
    s.setUint16(0, ord(AI_TASKS, v.task ?? AI_TASKS[0], "AiTask"));
    s.setText(1, v.revision ?? "");
    if (v.dimensions !== void 0) {
      s.setUint32(1, v.dimensions ?? 0);
    }
    if (v.maxTokens !== void 0) {
      s.setUint32(2, v.maxTokens ?? 0);
    }
    s.setTextList(2, v.languages ?? []);
    if (v.maxAudioMs !== void 0) {
      s.setUint32(3, v.maxAudioMs ?? 0);
    }
    s.setBool(16, v.wordTimes ?? false);
  },
  read(s, caps) {
    void caps;
    const out = {
      modelId: s.getText(0),
      task: fromOrd(AI_TASKS, s.getUint16(0), "AiTask"),
      revision: s.getText(1),
      languages: s.getTextList(2),
      wordTimes: s.getBool(16)
    };
    const dimensionsValue = s.getUint32(1);
    if (!(dimensionsValue === 0)) {
      out.dimensions = dimensionsValue;
    }
    const maxTokensValue = s.getUint32(2);
    if (!(maxTokensValue === 0)) {
      out.maxTokens = maxTokensValue;
    }
    const maxAudioMsValue = s.getUint32(3);
    if (!(maxAudioMsValue === 0)) {
      out.maxAudioMs = maxAudioMsValue;
    }
    return out;
  }
};
var AiModelListCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.models ?? [];
      const items = s.initStructList(0, list.length, 2, 3);
      for (let i = 0; i < items.length; i++) {
        AiModelCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      models: s.getStructList(0, 2, 3).map((item) => AiModelCodec.read(item, caps))
    };
  }
};
var AiModelsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          AiModelListCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("AiModelsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: AiModelListCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("AiModelsReply", disc);
    }
  }
};
var AiEmbedTextCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.text ?? "");
    s.setUint16(0, ord(AI_TEXT_ROLES, v.role ?? AI_TEXT_ROLES[0], "AiTextRole"));
  },
  read(s, caps) {
    void caps;
    return {
      text: s.getText(0),
      role: fromOrd(AI_TEXT_ROLES, s.getUint16(0), "AiTextRole")
    };
  }
};
var AiTextEmbeddingsInputCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.texts ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        AiEmbedTextCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      texts: s.getStructList(0, 1, 1).map((item) => AiEmbedTextCodec.read(item, caps))
    };
  }
};
var AiTextEmbeddingsOutputCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.dimensions ?? 0);
    s.setData(0, v.vectors ?? EMPTY_BYTES);
    s.setText(1, v.revision ?? "");
    s.setUint32List(2, v.fallbacks ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      dimensions: s.getUint32(0),
      vectors: s.getData(0),
      revision: s.getText(1),
      fallbacks: s.getUint32List(2)
    };
  }
};
var AiSpeechToTextInputCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.audio ?? EMPTY_BYTES);
    if (v.language !== void 0) {
      s.setText(1, v.language ?? "");
    }
    s.setTextList(2, v.hints ?? []);
  },
  read(s, caps) {
    void caps;
    const out = {
      audio: s.getData(0),
      hints: s.getTextList(2)
    };
    const languageValue = s.getText(1);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    return out;
  }
};
var AiSpeechWordCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.text ?? "");
    s.setUint32(0, v.startMs ?? 0);
    s.setUint32(1, v.endMs ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      text: s.getText(0),
      startMs: s.getUint32(0),
      endMs: s.getUint32(1)
    };
  }
};
var AiSpeechToTextOutputCodec = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.text ?? "");
    {
      const list = v.words ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        AiSpeechWordCodec.write(items[i], list[i], caps);
      }
    }
    if (v.language !== void 0) {
      s.setText(2, v.language ?? "");
    }
    s.setText(3, v.revision ?? "");
    if (v.confidence !== void 0) {
      s.setUint32(0, v.confidence ?? 0);
    }
  },
  read(s, caps) {
    const out = {
      text: s.getText(0),
      words: s.getStructList(1, 1, 1).map((item) => AiSpeechWordCodec.read(item, caps)),
      revision: s.getText(3)
    };
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const confidenceValue = s.getUint32(0);
    if (!(confidenceValue === 0)) {
      out.confidence = confidenceValue;
    }
    return out;
  }
};
var AiInputCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.textEmbeddings != null) {
      AiTextEmbeddingsInputCodec.write(s.initStruct(0, 0, 1), v.textEmbeddings, caps);
    }
    if (v.speechToText != null) {
      AiSpeechToTextInputCodec.write(s.initStruct(1, 0, 3), v.speechToText, caps);
    }
  },
  read(s, caps) {
    return {
      textEmbeddings: AiTextEmbeddingsInputCodec.read(s.getStruct(0, 0, 1), caps),
      speechToText: AiSpeechToTextInputCodec.read(s.getStruct(1, 0, 3), caps)
    };
  }
};
var AiOutputCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.textEmbeddings != null) {
      AiTextEmbeddingsOutputCodec.write(s.initStruct(0, 1, 3), v.textEmbeddings, caps);
    }
    if (v.speechToText != null) {
      AiSpeechToTextOutputCodec.write(s.initStruct(1, 1, 4), v.speechToText, caps);
    }
  },
  read(s, caps) {
    return {
      textEmbeddings: AiTextEmbeddingsOutputCodec.read(s.getStruct(0, 1, 3), caps),
      speechToText: AiSpeechToTextOutputCodec.read(s.getStruct(1, 1, 4), caps)
    };
  }
};
var AiRunParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.model ?? "");
    if (v.input != null) {
      AiInputCodec.write(s.initStruct(1, 0, 2), v.input, caps);
    }
  },
  read(s, caps) {
    return {
      model: s.getText(0),
      input: AiInputCodec.read(s.getStruct(1, 0, 2), caps)
    };
  }
};
var AiRunOkCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.output != null) {
      AiOutputCodec.write(s.initStruct(0, 0, 2), v.output, caps);
    }
    if (v.model !== void 0) {
      s.setText(1, v.model ?? "");
    }
  },
  read(s, caps) {
    const out = {
      output: AiOutputCodec.read(s.getStruct(0, 0, 2), caps)
    };
    const modelValue = s.getText(1);
    if (!(modelValue === "")) {
      out.model = modelValue;
    }
    return out;
  }
};
var AiRunReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          AiRunOkCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("AiRunReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: AiRunOkCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("AiRunReply", disc);
    }
  }
};
var SocketFrameCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "text":
        s.setUint16(0, 0);
        s.setText(0, v.value ?? "");
        break;
      case "binary":
        s.setUint16(0, 1);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      default:
        throw unknownUnion("SocketFrame", v.kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "text", value: s.getText(0) };
      case 1:
        return { kind: "binary", value: s.getData(0) };
      default:
        throw unknownUnion("SocketFrame", disc);
    }
  }
};
var SocketMessageReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SocketMessageOkCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SocketMessageReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SocketMessageOkCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SocketMessageReply", disc);
    }
  }
};
var SocketMessageOkCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.pollEvents ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      pollEvents: s.getBool(0)
    };
  }
};
var SocketMessageCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.socket ?? "");
    if (v.frame != null) {
      SocketFrameCodec.write(s.initStruct(1, 1, 1), v.frame, caps);
    }
    s.setData(2, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      socket: s.getText(0),
      frame: SocketFrameCodec.read(s.getStruct(1, 1, 1), caps),
      attachment: s.getData(2)
    };
  }
};
var SocketClosedCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.socket ?? "");
    s.setUint16(0, v.code ?? 0);
    if (v.reason !== void 0) {
      s.setText(1, v.reason ?? "");
    }
    s.setBool(16, v.clean ?? false);
    s.setData(2, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    const out = {
      socket: s.getText(0),
      code: s.getUint16(0),
      clean: s.getBool(16),
      attachment: s.getData(2)
    };
    const reasonValue = s.getText(1);
    if (!(reasonValue === "")) {
      out.reason = reasonValue;
    }
    return out;
  }
};
var OriginHeaderCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1)
    };
  }
};
var IngressStartedCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.origin ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      origin: s.getText(0)
    };
  }
};
var IngressStartReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          IngressStartedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("IngressStartReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: IngressStartedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("IngressStartReply", disc);
    }
  }
};
var WebhookHeaderCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1)
    };
  }
};
var IngressHealthCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.serving ?? false);
    if (v.detail !== void 0) {
      s.setText(0, v.detail ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      serving: s.getBool(0)
    };
    const detailValue = s.getText(0);
    if (!(detailValue === "")) {
      out.detail = detailValue;
    }
    return out;
  }
};
var IngressHealthReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          IngressHealthCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("IngressHealthReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: IngressHealthCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("IngressHealthReply", disc);
    }
  }
};
var WebhookDeliveredCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint32(0, v.waiting ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      waiting: s.getUint32(0)
    };
  }
};
var WebhookRequestCodec = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setUint64(0, BigInt(v.receivedAtUnixMs ?? 0));
    s.setUint64(1, BigInt(v.deadlineUnixMs ?? 0));
    {
      const list = v.headers ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        WebhookHeaderCodec.write(items[i], list[i], caps);
      }
    }
    s.setData(2, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      name: s.getText(0),
      receivedAtUnixMs: Number(s.getUint64(0)),
      deadlineUnixMs: Number(s.getUint64(1)),
      headers: s.getStructList(1, 0, 2).map((item) => WebhookHeaderCodec.read(item, caps)),
      body: s.getData(2)
    };
  }
};
var WebhookResponseCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, v.status ?? 0);
    if (v.contentType !== void 0) {
      s.setText(0, v.contentType ?? "");
    }
    s.setData(1, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    const out = {
      status: s.getUint16(0),
      body: s.getData(1)
    };
    const contentTypeValue = s.getText(0);
    if (!(contentTypeValue === "")) {
      out.contentType = contentTypeValue;
    }
    return out;
  }
};
var WebhookRespondReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WebhookResponseCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WebhookRespondReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WebhookResponseCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WebhookRespondReply", disc);
    }
  }
};
var ProvisionGrantCodec = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(PROVISION_GRANT_KINDS, v.kind ?? PROVISION_GRANT_KINDS[0], "ProvisionGrantKind"));
    if (v.token !== void 0) {
      s.setText(0, v.token ?? "");
    }
    if (v.expiresAtUnixMs !== void 0) {
      s.setUint64(1, BigInt(v.expiresAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      kind: fromOrd(PROVISION_GRANT_KINDS, s.getUint16(0), "ProvisionGrantKind")
    };
    const tokenValue = s.getText(0);
    if (!(tokenValue === "")) {
      out.token = tokenValue;
    }
    const expiresAtUnixMsValue = Number(s.getUint64(1));
    if (!(expiresAtUnixMsValue === 0)) {
      out.expiresAtUnixMs = expiresAtUnixMsValue;
    }
    return out;
  }
};
var ProvisionRequestCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.grant != null) {
      ProvisionGrantCodec.write(s.initStruct(0, 2, 1), v.grant, caps);
    }
    s.setText(1, v.inputsJson ?? "");
  },
  read(s, caps) {
    return {
      grant: ProvisionGrantCodec.read(s.getStruct(0, 2, 1), caps),
      inputsJson: s.getText(1)
    };
  }
};
var ProvisionedSecretCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      value: s.getText(1)
    };
  }
};
var ProvisionedCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.settingsJson ?? "");
    {
      const list = v.secrets ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ProvisionedSecretCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(2, v.summary ?? []);
  },
  read(s, caps) {
    return {
      settingsJson: s.getText(0),
      secrets: s.getStructList(1, 0, 2).map((item) => ProvisionedSecretCodec.read(item, caps)),
      summary: s.getTextList(2)
    };
  }
};
var ProvisionReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ProvisionedCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ProvisionReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ProvisionedCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ProvisionReply", disc);
    }
  }
};
var RefreshCredentialsParamsCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    s.setData(1, v.credentials ?? EMPTY_BYTES);
    if (v.sourceConfig != null) {
      ExtensibleConfigCodec.write(s.initStruct(2, 1, 2), v.sourceConfig, caps);
    }
    s.setUint64(0, BigInt(v.refreshWithinMs ?? 0));
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credentials: s.getData(1),
      sourceConfig: ExtensibleConfigCodec.read(s.getStruct(2, 1, 2), caps),
      refreshWithinMs: Number(s.getUint64(0))
    };
  }
};
var RefreshCredentialsResultCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.refreshedCredentials !== void 0) {
      s.setData(0, v.refreshedCredentials ?? EMPTY_BYTES);
    }
    if (v.validUntilUnixMs !== void 0) {
      s.setUint64(0, BigInt(v.validUntilUnixMs ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out = {};
    const refreshedCredentialsValue = s.getData(0);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    const validUntilUnixMsValue = Number(s.getUint64(0));
    if (!(validUntilUnixMsValue === 0)) {
      out.validUntilUnixMs = validUntilUnixMsValue;
    }
    return out;
  }
};
var RefreshCredentialsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          RefreshCredentialsResultCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("RefreshCredentialsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: RefreshCredentialsResultCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("RefreshCredentialsReply", disc);
    }
  }
};
var DeprovisionRequestCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.grant != null) {
      ProvisionGrantCodec.write(s.initStruct(0, 2, 1), v.grant, caps);
    }
  },
  read(s, caps) {
    return {
      grant: ProvisionGrantCodec.read(s.getStruct(0, 2, 1), caps)
    };
  }
};
var EventPollParamsCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.ackFollows ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      ackFollows: s.getBool(0)
    };
  }
};
var EventAckParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.externalUserIds ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      externalUserIds: s.getTextList(0)
    };
  }
};
var ListeningSessionsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.cursor ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      cursor: s.getText(0)
    };
  }
};
var ListeningSessionCodec = {
  dataWords: 3,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.sessionId ?? "");
    s.setText(1, v.externalUserId ?? "");
    if (v.asin !== void 0) {
      s.setText(2, v.asin ?? "");
    }
    if (v.isbn !== void 0) {
      s.setText(3, v.isbn ?? "");
    }
    s.setUint64(0, BigInt(v.startedAtUnixMs ?? 0));
    s.setUint64(1, BigInt(v.endedAtUnixMs ?? 0));
    s.setFloat64(2, v.listenedSeconds ?? 0);
  },
  read(s, caps) {
    void caps;
    const out = {
      sessionId: s.getText(0),
      externalUserId: s.getText(1),
      startedAtUnixMs: Number(s.getUint64(0)),
      endedAtUnixMs: Number(s.getUint64(1)),
      listenedSeconds: s.getFloat64(2)
    };
    const asinValue = s.getText(2);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(3);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  }
};
var ListeningSessionsResultCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.items ?? [];
      const items = s.initStructList(0, list.length, 3, 4);
      for (let i = 0; i < items.length; i++) {
        ListeningSessionCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(1, v.cursor ?? "");
    s.setBool(0, v.more ?? false);
  },
  read(s, caps) {
    return {
      items: s.getStructList(0, 3, 4).map((item) => ListeningSessionCodec.read(item, caps)),
      cursor: s.getText(1),
      more: s.getBool(0)
    };
  }
};
var ListeningSessionsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ListeningSessionsResultCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ListeningSessionsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ListeningSessionsResultCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ListeningSessionsReply", disc);
    }
  }
};
var ObservabilityBatchCodec = {
  dataWords: 5,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(OBSERVABILITY_SIGNALS, v.signal ?? OBSERVABILITY_SIGNALS[0], "ObservabilitySignal"));
    s.setUint16(1, ord(OBSERVABILITY_ENCODINGS, v.encoding ?? OBSERVABILITY_ENCODINGS[0], "ObservabilityEncoding"));
    s.setData(0, v.body ?? EMPTY_BYTES);
    s.setUint32(1, v.recordCount ?? 0);
    s.setUint32(2, v.attempt ?? 0);
    if (v.droppedRecords !== void 0) {
      s.setUint64(2, BigInt(v.droppedRecords ?? 0));
    }
    s.setUint16(6, ord(METRICS_TEMPORALITYS, v.temporality ?? METRICS_TEMPORALITYS[0], "MetricsTemporality"));
    s.setUint64(3, BigInt(v.firstTimeUnixNano ?? 0));
    s.setUint64(4, BigInt(v.lastTimeUnixNano ?? 0));
  },
  read(s, caps) {
    void caps;
    const out = {
      signal: fromOrd(OBSERVABILITY_SIGNALS, s.getUint16(0), "ObservabilitySignal"),
      encoding: fromOrd(OBSERVABILITY_ENCODINGS, s.getUint16(1), "ObservabilityEncoding"),
      body: s.getData(0),
      recordCount: s.getUint32(1),
      attempt: s.getUint32(2),
      temporality: fromOrd(METRICS_TEMPORALITYS, s.getUint16(6), "MetricsTemporality"),
      firstTimeUnixNano: s.getUint64(3),
      lastTimeUnixNano: s.getUint64(4)
    };
    const droppedRecordsValue = Number(s.getUint64(2));
    if (!(droppedRecordsValue === 0)) {
      out.droppedRecords = droppedRecordsValue;
    }
    return out;
  }
};
var ObservabilityPartialCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.rejectedRecords ?? 0));
    if (v.message !== void 0) {
      s.setText(0, v.message ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      rejectedRecords: Number(s.getUint64(0))
    };
    const messageValue = s.getText(0);
    if (!(messageValue === "")) {
      out.message = messageValue;
    }
    return out;
  }
};
var ObservabilityRetryCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.retryAfterMs !== void 0) {
      s.setUint32(0, v.retryAfterMs ?? 0);
    }
    if (v.message !== void 0) {
      s.setText(0, v.message ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {};
    const retryAfterMsValue = s.getUint32(0);
    if (!(retryAfterMsValue === 0)) {
      out.retryAfterMs = retryAfterMsValue;
    }
    const messageValue = s.getText(0);
    if (!(messageValue === "")) {
      out.message = messageValue;
    }
    return out;
  }
};
var ObservabilityOutcomeCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        break;
      case "partial":
        s.setUint16(0, 1);
        if (v.value != null) {
          ObservabilityPartialCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "retry":
        s.setUint16(0, 2);
        if (v.value != null) {
          ObservabilityRetryCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "failed":
        s.setUint16(0, 3);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("ObservabilityOutcome", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok" };
      case 1:
        return { kind: "partial", value: ObservabilityPartialCodec.read(s.getStruct(0, 1, 1), caps) };
      case 2:
        return { kind: "retry", value: ObservabilityRetryCodec.read(s.getStruct(0, 1, 1), caps) };
      case 3:
        return { kind: "failed", value: s.getText(0) };
      default:
        throw unknownUnion("ObservabilityOutcome", disc);
    }
  }
};
var ObservabilityReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ObservabilityOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ObservabilityReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ObservabilityOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ObservabilityReply", disc);
    }
  }
};
var ObservabilityQueryCodec = {
  dataWords: 3,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.sql ?? "");
    s.setUint64(0, BigInt(v.startTimeUnixNano ?? 0));
    s.setUint64(1, BigInt(v.endTimeUnixNano ?? 0));
    s.setUint32(4, v.maxRows ?? 0);
    {
      const list = v.extraRows ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ObservabilityHotTableCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(2, v.skipKeys ?? []);
    s.setTextList(3, v.pagedOutKeys ?? []);
  },
  read(s, caps) {
    return {
      sql: s.getText(0),
      startTimeUnixNano: s.getUint64(0),
      endTimeUnixNano: s.getUint64(1),
      maxRows: s.getUint32(4),
      extraRows: s.getStructList(1, 0, 2).map((item) => ObservabilityHotTableCodec.read(item, caps)),
      skipKeys: s.getTextList(2),
      pagedOutKeys: s.getTextList(3)
    };
  }
};
var ObservabilityHotRequestCodec = {
  dataWords: 3,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.tables ?? []);
    s.setUint64(0, BigInt(v.startTimeUnixNano ?? 0));
    s.setUint64(1, BigInt(v.endTimeUnixNano ?? 0));
    s.setUint32(4, v.maxBytes ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      tables: s.getTextList(0),
      startTimeUnixNano: s.getUint64(0),
      endTimeUnixNano: s.getUint64(1),
      maxBytes: s.getUint32(4)
    };
  }
};
var ObservabilityHotTableCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setData(1, v.parquet ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      parquet: s.getData(1)
    };
  }
};
var ObservabilityHotRowsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.tables ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ObservabilityHotTableCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(1, v.skipKeys ?? []);
  },
  read(s, caps) {
    return {
      tables: s.getStructList(0, 0, 2).map((item) => ObservabilityHotTableCodec.read(item, caps)),
      skipKeys: s.getTextList(1)
    };
  }
};
var ObservabilityHotReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "rows":
        s.setUint16(0, 0);
        if (v.value != null) {
          ObservabilityHotRowsCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "pagedOut":
        s.setUint16(0, 1);
        break;
      case "err":
        s.setUint16(0, 2);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "pagedOutFiles":
        s.setUint16(0, 3);
        if (v.value != null) {
          ObservabilityPagedOutFilesCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ObservabilityHotReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "rows", value: ObservabilityHotRowsCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "pagedOut" };
      case 2:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      case 3:
        return { kind: "pagedOutFiles", value: ObservabilityPagedOutFilesCodec.read(s.getStruct(0, 0, 1), caps) };
      default:
        throw unknownUnion("ObservabilityHotReply", disc);
    }
  }
};
var ObservabilityPagedOutFilesCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0)
    };
  }
};
var ObservabilityRowsCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.columns ?? []);
    s.setData(1, v.rows ?? EMPTY_BYTES);
    s.setBool(0, v.truncated ?? false);
    s.setTextList(2, v.omittedKeys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      columns: s.getTextList(0),
      rows: s.getData(1),
      truncated: s.getBool(0),
      omittedKeys: s.getTextList(2)
    };
  }
};
var ObservabilityQueryReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ObservabilityRowsCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ObservabilityQueryReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ObservabilityRowsCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ObservabilityQueryReply", disc);
    }
  }
};
var PersonalFieldsCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.position ?? false);
    s.setBool(1, v.finished ?? false);
    s.setBool(2, v.ratings ?? false);
    s.setBool(3, v.review ?? false);
    s.setBool(4, v.readingStatus ?? false);
    s.setBool(5, v.readingDates ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      position: s.getBool(0),
      finished: s.getBool(1),
      ratings: s.getBool(2),
      review: s.getBool(3),
      readingStatus: s.getBool(4),
      readingDates: s.getBool(5)
    };
  }
};
var ReadPersonalStateParamsCodec = {
  dataWords: 0,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(1, 1, 2), v.credential, caps);
    }
    s.setTextList(2, v.productIds ?? []);
    s.setText(3, v.syncToken ?? "");
    s.setText(4, v.cursor ?? "");
    if (v.fields != null) {
      PersonalFieldsCodec.write(s.initStruct(5, 1, 0), v.fields, caps);
    }
    {
      const list = v.titles ?? [];
      const items = s.initStructList(6, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        PersonalTitleRefCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(1, 1, 2), caps),
      productIds: s.getTextList(2),
      syncToken: s.getText(3),
      cursor: s.getText(4),
      fields: PersonalFieldsCodec.read(s.getStruct(5, 1, 0), caps),
      titles: s.getStructList(6, 0, 3).map((item) => PersonalTitleRefCodec.read(item, caps))
    };
  }
};
var PersonalStateEntryCodec = {
  dataWords: 11,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.positionMs !== void 0) {
      s.setUint64(0, BigInt(v.positionMs ?? 0));
    }
    if (v.positionChangedAtUnixMs !== void 0) {
      s.setUint64(1, BigInt(v.positionChangedAtUnixMs ?? 0));
    }
    if (v.runtimeMs !== void 0) {
      s.setUint64(2, BigInt(v.runtimeMs ?? 0));
    }
    s.setUint16(12, ord(FINISHED_STATES, v.finished ?? FINISHED_STATES[0], "FinishedState"));
    if (v.finishedChangedAtUnixMs !== void 0) {
      s.setUint64(4, BigInt(v.finishedChangedAtUnixMs ?? 0));
    }
    if (v.ratingOverall !== void 0) {
      s.setUint32(7, v.ratingOverall ?? 0);
    }
    if (v.ratingPerformance !== void 0) {
      s.setUint32(10, v.ratingPerformance ?? 0);
    }
    if (v.ratingStory !== void 0) {
      s.setUint32(11, v.ratingStory ?? 0);
    }
    if (v.ratingsChangedAtUnixMs !== void 0) {
      s.setUint64(6, BigInt(v.ratingsChangedAtUnixMs ?? 0));
    }
    if (v.reviewTitle !== void 0) {
      s.setText(1, v.reviewTitle ?? "");
    }
    if (v.reviewText !== void 0) {
      s.setText(2, v.reviewText ?? "");
    }
    if (v.reviewChangedAtUnixMs !== void 0) {
      s.setUint64(7, BigInt(v.reviewChangedAtUnixMs ?? 0));
    }
    if (v.ratingSteps !== void 0) {
      s.setUint32(16, v.ratingSteps ?? 0);
    }
    s.setUint16(13, ord(READING_STATUSS, v.readingStatus ?? READING_STATUSS[0], "ReadingStatus"));
    if (v.readingStatusChangedAtUnixMs !== void 0) {
      s.setUint64(9, BigInt(v.readingStatusChangedAtUnixMs ?? 0));
    }
    if (v.startedOn !== void 0) {
      s.setText(3, v.startedOn ?? "");
    }
    if (v.finishedOn !== void 0) {
      s.setText(4, v.finishedOn ?? "");
    }
    if (v.readingDatesChangedAtUnixMs !== void 0) {
      s.setUint64(10, BigInt(v.readingDatesChangedAtUnixMs ?? 0));
    }
    if (v.storeRef !== void 0) {
      s.setText(5, v.storeRef ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      productId: s.getText(0),
      finished: fromOrd(FINISHED_STATES, s.getUint16(12), "FinishedState"),
      readingStatus: fromOrd(READING_STATUSS, s.getUint16(13), "ReadingStatus")
    };
    const positionMsValue = Number(s.getUint64(0));
    if (!(positionMsValue === 0)) {
      out.positionMs = positionMsValue;
    }
    const positionChangedAtUnixMsValue = Number(s.getUint64(1));
    if (!(positionChangedAtUnixMsValue === 0)) {
      out.positionChangedAtUnixMs = positionChangedAtUnixMsValue;
    }
    const runtimeMsValue = Number(s.getUint64(2));
    if (!(runtimeMsValue === 0)) {
      out.runtimeMs = runtimeMsValue;
    }
    const finishedChangedAtUnixMsValue = Number(s.getUint64(4));
    if (!(finishedChangedAtUnixMsValue === 0)) {
      out.finishedChangedAtUnixMs = finishedChangedAtUnixMsValue;
    }
    const ratingOverallValue = s.getUint32(7);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingPerformanceValue = s.getUint32(10);
    if (!(ratingPerformanceValue === 0)) {
      out.ratingPerformance = ratingPerformanceValue;
    }
    const ratingStoryValue = s.getUint32(11);
    if (!(ratingStoryValue === 0)) {
      out.ratingStory = ratingStoryValue;
    }
    const ratingsChangedAtUnixMsValue = Number(s.getUint64(6));
    if (!(ratingsChangedAtUnixMsValue === 0)) {
      out.ratingsChangedAtUnixMs = ratingsChangedAtUnixMsValue;
    }
    const reviewTitleValue = s.getText(1);
    if (!(reviewTitleValue === "")) {
      out.reviewTitle = reviewTitleValue;
    }
    const reviewTextValue = s.getText(2);
    if (!(reviewTextValue === "")) {
      out.reviewText = reviewTextValue;
    }
    const reviewChangedAtUnixMsValue = Number(s.getUint64(7));
    if (!(reviewChangedAtUnixMsValue === 0)) {
      out.reviewChangedAtUnixMs = reviewChangedAtUnixMsValue;
    }
    const ratingStepsValue = s.getUint32(16);
    if (!(ratingStepsValue === 0)) {
      out.ratingSteps = ratingStepsValue;
    }
    const readingStatusChangedAtUnixMsValue = Number(s.getUint64(9));
    if (!(readingStatusChangedAtUnixMsValue === 0)) {
      out.readingStatusChangedAtUnixMs = readingStatusChangedAtUnixMsValue;
    }
    const startedOnValue = s.getText(3);
    if (!(startedOnValue === "")) {
      out.startedOn = startedOnValue;
    }
    const finishedOnValue = s.getText(4);
    if (!(finishedOnValue === "")) {
      out.finishedOn = finishedOnValue;
    }
    const readingDatesChangedAtUnixMsValue = Number(s.getUint64(10));
    if (!(readingDatesChangedAtUnixMsValue === 0)) {
      out.readingDatesChangedAtUnixMs = readingDatesChangedAtUnixMsValue;
    }
    const storeRefValue = s.getText(5);
    if (!(storeRefValue === "")) {
      out.storeRef = storeRefValue;
    }
    return out;
  }
};
var ReadPersonalStateResultCodec = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    {
      const list = v.entries ?? [];
      const items = s.initStructList(0, list.length, 11, 6);
      for (let i = 0; i < items.length; i++) {
        PersonalStateEntryCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    s.setText(2, v.syncToken ?? "");
    if (v.refreshedCredentials !== void 0) {
      s.setData(3, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out = {
      entries: s.getStructList(0, 11, 6).map((item) => PersonalStateEntryCodec.read(item, caps)),
      nextCursor: s.getText(1),
      syncToken: s.getText(2)
    };
    const refreshedCredentialsValue = s.getData(3);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  }
};
var ReadPersonalStateReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ReadPersonalStateResultCodec.write(s.initStruct(0, 0, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ReadPersonalStateReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ReadPersonalStateResultCodec.read(s.getStruct(0, 0, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ReadPersonalStateReply", disc);
    }
  }
};
var ListWantedTitlesParamsCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(1, 1, 2), v.credential, caps);
    }
    s.setText(2, v.cursor ?? "");
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(1, 1, 2), caps),
      cursor: s.getText(2)
    };
  }
};
var WantedTitleCodec = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    s.setText(0, v.storeRef ?? "");
    s.setText(1, v.title ?? "");
    s.setTextList(2, v.authors ?? []);
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.otherIdentifiers ?? [];
      const items = s.initStructList(4, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i], list[i], caps);
      }
    }
    if (v.coverUrl !== void 0) {
      s.setText(5, v.coverUrl ?? "");
    }
  },
  read(s, caps) {
    const out = {
      storeRef: s.getText(0),
      title: s.getText(1),
      authors: s.getTextList(2),
      identifiers: s.getStructList(3, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      otherIdentifiers: s.getStructList(4, 1, 2).map((item) => IdentifierCodec.read(item, caps))
    };
    const coverUrlValue = s.getText(5);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    return out;
  }
};
var WantedTitlesCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.titles ?? [];
      const items = s.initStructList(0, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        WantedTitleCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    if (v.refreshedCredentials !== void 0) {
      s.setData(2, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out = {
      titles: s.getStructList(0, 0, 6).map((item) => WantedTitleCodec.read(item, caps)),
      nextCursor: s.getText(1)
    };
    const refreshedCredentialsValue = s.getData(2);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  }
};
var WantedTitlesReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WantedTitlesCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WantedTitlesReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WantedTitlesCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WantedTitlesReply", disc);
    }
  }
};
var PersonalStateChangeCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.fields != null) {
      PersonalFieldsCodec.write(s.initStruct(0, 1, 0), v.fields, caps);
    }
    if (v.entry != null) {
      PersonalStateEntryCodec.write(s.initStruct(1, 11, 6), v.entry, caps);
    }
  },
  read(s, caps) {
    return {
      fields: PersonalFieldsCodec.read(s.getStruct(0, 1, 0), caps),
      entry: PersonalStateEntryCodec.read(s.getStruct(1, 11, 6), caps)
    };
  }
};
var WritePersonalStateParamsCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(1, 1, 2), v.credential, caps);
    }
    {
      const list = v.changes ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PersonalStateChangeCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(1, 1, 2), caps),
      changes: s.getStructList(2, 0, 2).map((item) => PersonalStateChangeCodec.read(item, caps))
    };
  }
};
var PersonalWriteOutcomeCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    s.setUint16(0, ord(PERSONAL_WRITE_STATUSS, v.status ?? PERSONAL_WRITE_STATUSS[0], "PersonalWriteStatus"));
    if (v.code !== void 0) {
      s.setText(1, v.code ?? "");
    }
    if (v.message !== void 0) {
      s.setText(2, v.message ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out = {
      productId: s.getText(0),
      status: fromOrd(PERSONAL_WRITE_STATUSS, s.getUint16(0), "PersonalWriteStatus")
    };
    const codeValue = s.getText(1);
    if (!(codeValue === "")) {
      out.code = codeValue;
    }
    const messageValue = s.getText(2);
    if (!(messageValue === "")) {
      out.message = messageValue;
    }
    return out;
  }
};
var WritePersonalStateResultCodec = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    {
      const list = v.outcomes ?? [];
      const items = s.initStructList(0, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        PersonalWriteOutcomeCodec.write(items[i], list[i], caps);
      }
    }
    if (v.refreshedCredentials !== void 0) {
      s.setData(1, v.refreshedCredentials ?? EMPTY_BYTES);
    }
    if (v.stopCode !== void 0) {
      s.setText(2, v.stopCode ?? "");
    }
    if (v.stopMessage !== void 0) {
      s.setText(3, v.stopMessage ?? "");
    }
    if (v.stopRetryAfterMs !== void 0) {
      s.setUint64(0, BigInt(v.stopRetryAfterMs ?? 0));
    }
  },
  read(s, caps) {
    const out = {
      outcomes: s.getStructList(0, 1, 3).map((item) => PersonalWriteOutcomeCodec.read(item, caps))
    };
    const refreshedCredentialsValue = s.getData(1);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    const stopCodeValue = s.getText(2);
    if (!(stopCodeValue === "")) {
      out.stopCode = stopCodeValue;
    }
    const stopMessageValue = s.getText(3);
    if (!(stopMessageValue === "")) {
      out.stopMessage = stopMessageValue;
    }
    const stopRetryAfterMsValue = Number(s.getUint64(0));
    if (!(stopRetryAfterMsValue === 0)) {
      out.stopRetryAfterMs = stopRetryAfterMsValue;
    }
    return out;
  }
};
var WritePersonalStateReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WritePersonalStateResultCodec.write(s.initStruct(0, 1, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WritePersonalStateReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WritePersonalStateResultCodec.read(s.getStruct(0, 1, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WritePersonalStateReply", disc);
    }
  }
};
var FetchedStreamCodec = {
  dataWords: 4,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    s.setUint16(0, ord(FETCHED_FILE_ROLES, v.role ?? FETCHED_FILE_ROLES[0], "FetchedFileRole"));
    if (v.contentType !== void 0) {
      s.setText(1, v.contentType ?? "");
    }
    if (v.title !== void 0) {
      s.setText(2, v.title ?? "");
    }
    if (v.durationMs !== void 0) {
      s.setUint64(1, BigInt(v.durationMs ?? 0));
    }
    if (v.size !== void 0) {
      s.setUint64(2, BigInt(v.size ?? 0));
    }
    s.setUint64(3, BigInt(v.startOffset ?? 0));
    if (v.body != null) {
      s.setCap(3, caps.exportCap(v.body));
    }
    if (v.validator !== void 0) {
      s.setText(4, v.validator ?? "");
    }
  },
  read(s, caps) {
    const out = {
      key: s.getText(0),
      role: fromOrd(FETCHED_FILE_ROLES, s.getUint16(0), "FetchedFileRole"),
      startOffset: Number(s.getUint64(3))
    };
    const contentTypeValue = s.getText(1);
    if (!(contentTypeValue === "")) {
      out.contentType = contentTypeValue;
    }
    const titleValue = s.getText(2);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const durationMsValue = Number(s.getUint64(1));
    if (!(durationMsValue === 0)) {
      out.durationMs = durationMsValue;
    }
    const sizeValue = Number(s.getUint64(2));
    if (!(sizeValue === 0)) {
      out.size = sizeValue;
    }
    const bodyValue = caps.importCap(s.getCapIndex(3));
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    const validatorValue = s.getText(4);
    if (!(validatorValue === "")) {
      out.validator = validatorValue;
    }
    return out;
  }
};
var PlainFetchCodec = {
  dataWords: 3,
  pointerCount: 4,
  write(s, v, caps) {
    s.setUint16(0, ord(MEDIA_KINDS, v.mediaKind ?? MEDIA_KINDS[0], "MediaKind"));
    {
      const list = v.files ?? [];
      const items = s.initStructList(0, list.length, 4, 5);
      for (let i = 0; i < items.length; i++) {
        FetchedStreamCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.chapters ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        ChapterMarkerCodec.write(items[i], list[i], caps);
      }
    }
    if (v.pdfUrl !== void 0) {
      s.setText(2, v.pdfUrl ?? "");
    }
    if (v.refreshedCredentials !== void 0) {
      s.setData(3, v.refreshedCredentials ?? EMPTY_BYTES);
    }
    s.setUint16(1, ord(CHAPTER_KINDS, v.chapterKind ?? CHAPTER_KINDS[0], "ChapterKind"));
    if (v.leadInCutMs !== void 0) {
      s.setUint64(1, BigInt(v.leadInCutMs ?? 0));
    }
    if (v.tailCutMs !== void 0) {
      s.setUint64(2, BigInt(v.tailCutMs ?? 0));
    }
  },
  read(s, caps) {
    const out = {
      mediaKind: fromOrd(MEDIA_KINDS, s.getUint16(0), "MediaKind"),
      files: s.getStructList(0, 4, 5).map((item) => FetchedStreamCodec.read(item, caps)),
      chapters: s.getStructList(1, 1, 1).map((item) => ChapterMarkerCodec.read(item, caps)),
      chapterKind: fromOrd(CHAPTER_KINDS, s.getUint16(1), "ChapterKind")
    };
    const pdfUrlValue = s.getText(2);
    if (!(pdfUrlValue === "")) {
      out.pdfUrl = pdfUrlValue;
    }
    const refreshedCredentialsValue = s.getData(3);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    const leadInCutMsValue = Number(s.getUint64(1));
    if (!(leadInCutMsValue === 0)) {
      out.leadInCutMs = leadInCutMsValue;
    }
    const tailCutMsValue = Number(s.getUint64(2));
    if (!(tailCutMsValue === 0)) {
      out.tailCutMs = tailCutMsValue;
    }
    return out;
  }
};
var FetchTitleReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PlainFetchCodec.write(s.initStruct(0, 3, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FetchTitleReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PlainFetchCodec.read(s.getStruct(0, 3, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FetchTitleReply", disc);
    }
  }
};
var DbValueCodec = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "null":
        s.setUint16(1, 0);
        s.setUint16(0, ord(DB_TYPES, v.value ?? DB_TYPES[0], "DbType"));
        break;
      case "boolean":
        s.setUint16(1, 1);
        s.setBool(0, v.value ?? false);
        break;
      case "int64":
        s.setUint16(1, 2);
        s.setInt64(1, v.value ?? 0);
        break;
      case "float64":
        s.setUint16(1, 3);
        s.setFloat64(1, v.value ?? 0);
        break;
      case "text":
        s.setUint16(1, 4);
        s.setText(0, v.value ?? "");
        break;
      case "bytes":
        s.setUint16(1, 5);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      default:
        throw unknownUnion("DbValue", v.kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(1);
    switch (disc) {
      case 0:
        return { kind: "null", value: fromOrd(DB_TYPES, s.getUint16(0), "DbType") };
      case 1:
        return { kind: "boolean", value: s.getBool(0) };
      case 2:
        return { kind: "int64", value: s.getInt64(1) };
      case 3:
        return { kind: "float64", value: s.getFloat64(1) };
      case 4:
        return { kind: "text", value: s.getText(0) };
      case 5:
        return { kind: "bytes", value: s.getData(0) };
      default:
        throw unknownUnion("DbValue", disc);
    }
  }
};
var DbColumnCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint16(0, ord(DB_TYPES, v.dbType ?? DB_TYPES[0], "DbType"));
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      dbType: fromOrd(DB_TYPES, s.getUint16(0), "DbType")
    };
  }
};
var DbRowCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.values ?? [];
      const items = s.initStructList(0, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      values: s.getStructList(0, 2, 1).map((item) => DbValueCodec.read(item, caps))
    };
  }
};
var DbParameterSetCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.values ?? [];
      const items = s.initStructList(0, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      values: s.getStructList(0, 2, 1).map((item) => DbValueCodec.read(item, caps))
    };
  }
};
var SqlSpanCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.start ?? 0);
    s.setUint32(1, v.end ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      start: s.getUint32(0),
      end: s.getUint32(1)
    };
  }
};
var TextCollateSiteCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.span != null) {
      SqlSpanCodec.write(s.initStruct(0, 1, 0), v.span, caps);
    }
  },
  read(s, caps) {
    return {
      span: SqlSpanCodec.read(s.getStruct(0, 1, 0), caps)
    };
  }
};
var IntegerArithSiteCodec = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.full != null) {
      SqlSpanCodec.write(s.initStruct(0, 1, 0), v.full, caps);
    }
    if (v.lhs != null) {
      SqlSpanCodec.write(s.initStruct(1, 1, 0), v.lhs, caps);
    }
    if (v.rhs != null) {
      SqlSpanCodec.write(s.initStruct(2, 1, 0), v.rhs, caps);
    }
    s.setUint16(0, ord(INTEGER_ARITH_KINDS, v.kind ?? INTEGER_ARITH_KINDS[0], "IntegerArithKind"));
  },
  read(s, caps) {
    return {
      full: SqlSpanCodec.read(s.getStruct(0, 1, 0), caps),
      lhs: SqlSpanCodec.read(s.getStruct(1, 1, 0), caps),
      rhs: SqlSpanCodec.read(s.getStruct(2, 1, 0), caps),
      kind: fromOrd(INTEGER_ARITH_KINDS, s.getUint16(0), "IntegerArithKind")
    };
  }
};
var PhysicalAccessCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setText(1, v.column ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      column: s.getText(1)
    };
  }
};
var ResolvedAssignmentCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setText(1, v.column ?? "");
    s.setUint16(0, ord(RESOLVED_SQL_TYPES, v.dest ?? RESOLVED_SQL_TYPES[0], "ResolvedSqlType"));
    s.setUint16(1, ord(RESOLVED_SQL_TYPES, v.source ?? RESOLVED_SQL_TYPES[0], "ResolvedSqlType"));
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      column: s.getText(1),
      dest: fromOrd(RESOLVED_SQL_TYPES, s.getUint16(0), "ResolvedSqlType"),
      source: fromOrd(RESOLVED_SQL_TYPES, s.getUint16(1), "ResolvedSqlType")
    };
  }
};
var NamedSqlTypeCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint16(0, ord(RESOLVED_SQL_TYPES, v.sqlType ?? RESOLVED_SQL_TYPES[0], "ResolvedSqlType"));
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      sqlType: fromOrd(RESOLVED_SQL_TYPES, s.getUint16(0), "ResolvedSqlType")
    };
  }
};
var ColumnReferenceCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.refTable ?? "");
    s.setTextList(1, v.refColumns ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      refTable: s.getText(0),
      refColumns: s.getTextList(1)
    };
  }
};
var OptionalColumnReferenceCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "none":
        s.setUint16(0, 0);
        break;
      case "some":
        s.setUint16(0, 1);
        if (v.value != null) {
          ColumnReferenceCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OptionalColumnReference", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "none" };
      case 1:
        return { kind: "some", value: ColumnReferenceCodec.read(s.getStruct(0, 0, 2), caps) };
      default:
        throw unknownUnion("OptionalColumnReference", disc);
    }
  }
};
var ForeignKeyConstraintCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.columns ?? []);
    s.setText(1, v.refTable ?? "");
    s.setTextList(2, v.refColumns ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      columns: s.getTextList(0),
      refTable: s.getText(1),
      refColumns: s.getTextList(2)
    };
  }
};
var TableConstraintCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "primaryKey":
        s.setUint16(0, 0);
        s.setTextList(0, v.value ?? []);
        break;
      case "unique":
        s.setUint16(0, 1);
        s.setTextList(0, v.value ?? []);
        break;
      case "check":
        s.setUint16(0, 2);
        s.setText(0, v.value ?? "");
        break;
      case "foreignKey":
        s.setUint16(0, 3);
        if (v.value != null) {
          ForeignKeyConstraintCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("TableConstraint", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "primaryKey", value: s.getTextList(0) };
      case 1:
        return { kind: "unique", value: s.getTextList(0) };
      case 2:
        return { kind: "check", value: s.getText(0) };
      case 3:
        return { kind: "foreignKey", value: ForeignKeyConstraintCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("TableConstraint", disc);
    }
  }
};
var CreateTableSchemaCodec = {
  dataWords: 0,
  pointerCount: 10,
  write(s, v, caps) {
    s.setText(0, v.table ?? "");
    {
      const list = v.columns ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        NamedSqlTypeCodec.write(items[i], list[i], caps);
      }
    }
    s.setText(2, v.identityColumn ?? "");
    s.setBoolList(3, v.columnNotNull ?? []);
    s.setBoolList(4, v.columnUnique ?? []);
    s.setBoolList(5, v.columnPrimaryKey ?? []);
    s.setTextList(6, v.columnDefaults ?? []);
    s.setTextList(7, v.columnChecks ?? []);
    {
      const list = v.columnReferences ?? [];
      const items = s.initStructList(8, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        OptionalColumnReferenceCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.tableConstraints ?? [];
      const items = s.initStructList(9, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        TableConstraintCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      table: s.getText(0),
      columns: s.getStructList(1, 1, 1).map((item) => NamedSqlTypeCodec.read(item, caps)),
      identityColumn: s.getText(2),
      columnNotNull: s.getBoolList(3),
      columnUnique: s.getBoolList(4),
      columnPrimaryKey: s.getBoolList(5),
      columnDefaults: s.getTextList(6),
      columnChecks: s.getTextList(7),
      columnReferences: s.getStructList(8, 1, 1).map((item) => OptionalColumnReferenceCodec.read(item, caps)),
      tableConstraints: s.getStructList(9, 1, 1).map((item) => TableConstraintCodec.read(item, caps))
    };
  }
};
var SchemaCreateCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.schema != null) {
      CreateTableSchemaCodec.write(s.initStruct(0, 0, 10), v.schema, caps);
    }
    s.setText(1, v.fingerprint ?? "");
    s.setBool(0, v.noop ?? false);
  },
  read(s, caps) {
    return {
      schema: CreateTableSchemaCodec.read(s.getStruct(0, 0, 10), caps),
      fingerprint: s.getText(1),
      noop: s.getBool(0)
    };
  }
};
var SchemaActionCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "none":
        s.setUint16(0, 0);
        break;
      case "create":
        s.setUint16(0, 1);
        if (v.value != null) {
          SchemaCreateCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "drop":
        s.setUint16(0, 2);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("SchemaAction", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "none" };
      case 1:
        return { kind: "create", value: SchemaCreateCodec.read(s.getStruct(0, 1, 2), caps) };
      case 2:
        return { kind: "drop", value: s.getText(0) };
      default:
        throw unknownUnion("SchemaAction", disc);
    }
  }
};
var ResolvedStatementCodec = {
  dataWords: 0,
  pointerCount: 8,
  write(s, v, caps) {
    s.setText(0, v.statementHash ?? "");
    {
      const list = v.outputColumns ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        NamedSqlTypeCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.physicalAccesses ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PhysicalAccessCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.assignments ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        ResolvedAssignmentCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.textCollateSites ?? [];
      const items = s.initStructList(4, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        TextCollateSiteCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.integerArithSites ?? [];
      const items = s.initStructList(5, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        IntegerArithSiteCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(6, v.functions ?? []);
    if (v.schemaAction != null) {
      SchemaActionCodec.write(s.initStruct(7, 1, 1), v.schemaAction, caps);
    }
  },
  read(s, caps) {
    return {
      statementHash: s.getText(0),
      outputColumns: s.getStructList(1, 1, 1).map((item) => NamedSqlTypeCodec.read(item, caps)),
      physicalAccesses: s.getStructList(2, 0, 2).map((item) => PhysicalAccessCodec.read(item, caps)),
      assignments: s.getStructList(3, 1, 2).map((item) => ResolvedAssignmentCodec.read(item, caps)),
      textCollateSites: s.getStructList(4, 0, 1).map((item) => TextCollateSiteCodec.read(item, caps)),
      integerArithSites: s.getStructList(5, 1, 3).map((item) => IntegerArithSiteCodec.read(item, caps)),
      functions: s.getTextList(6),
      schemaAction: SchemaActionCodec.read(s.getStruct(7, 1, 1), caps)
    };
  }
};
var AdapterReceiptCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.guestLen ?? 0);
    s.setText(0, v.guestHash ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      guestLen: s.getUint32(0),
      guestHash: s.getText(0)
    };
  }
};
var AdapterStatementCodec = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.sql ?? "");
    {
      const list = v.parameters ?? [];
      const items = s.initStructList(1, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint16(0, ord(DB_STATEMENT_KINDS, v.kind ?? DB_STATEMENT_KINDS[0], "DbStatementKind"));
    s.setUint32(1, v.maxRows ?? 0);
    s.setUint16(1, ord(DB_RESULT_SELECTIONS, v.resultSelection ?? DB_RESULT_SELECTIONS[0], "DbResultSelection"));
    if (v.proof != null) {
      ResolvedStatementCodec.write(s.initStruct(2, 0, 8), v.proof, caps);
    }
    {
      const list = v.parameterSets ?? [];
      const items = s.initStructList(3, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        DbParameterSetCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      sql: s.getText(0),
      parameters: s.getStructList(1, 2, 1).map((item) => DbValueCodec.read(item, caps)),
      kind: fromOrd(DB_STATEMENT_KINDS, s.getUint16(0), "DbStatementKind"),
      maxRows: s.getUint32(1),
      resultSelection: fromOrd(DB_RESULT_SELECTIONS, s.getUint16(1), "DbResultSelection"),
      proof: ResolvedStatementCodec.read(s.getStruct(2, 0, 8), caps),
      parameterSets: s.getStructList(3, 0, 1).map((item) => DbParameterSetCodec.read(item, caps))
    };
  }
};
var AdapterExecuteRequestCodec = {
  dataWords: 2,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.operationId ?? "");
    s.setText(1, v.requestHash ?? "");
    {
      const list = v.statements ?? [];
      const items = s.initStructList(2, list.length, 1, 4);
      for (let i = 0; i < items.length; i++) {
        AdapterStatementCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint64(0, BigInt(v.deadlineUnixMs ?? 0));
    s.setUint16(4, ord(ISOLATION_REQS, v.isolation ?? ISOLATION_REQS[0], "IsolationReq"));
    if (v.receipt != null) {
      AdapterReceiptCodec.write(s.initStruct(3, 1, 1), v.receipt, caps);
    }
    {
      const list = v.commitNotices ?? [];
      const items = s.initStructList(4, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        DbCommitNoticeCodec.write(items[i], list[i], caps);
      }
    }
    s.setTextList(5, v.locks ?? []);
    s.setUint32List(6, v.skipLockedStatements ?? []);
  },
  read(s, caps) {
    return {
      operationId: s.getText(0),
      requestHash: s.getText(1),
      statements: s.getStructList(2, 1, 4).map((item) => AdapterStatementCodec.read(item, caps)),
      deadlineUnixMs: Number(s.getUint64(0)),
      isolation: fromOrd(ISOLATION_REQS, s.getUint16(4), "IsolationReq"),
      receipt: AdapterReceiptCodec.read(s.getStruct(3, 1, 1), caps),
      commitNotices: s.getStructList(4, 0, 2).map((item) => DbCommitNoticeCodec.read(item, caps)),
      locks: s.getTextList(5),
      skipLockedStatements: s.getUint32List(6)
    };
  }
};
var DbCommitNoticeCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.channel ?? "");
    s.setUint32List(1, v.statements ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      channel: s.getText(0),
      statements: s.getUint32List(1)
    };
  }
};
var DbSubscriptionCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0)
    };
  }
};
var DbSubscriptionReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbSubscriptionCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbSubscriptionReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbSubscriptionCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbSubscriptionReply", disc);
    }
  }
};
var DbNotificationsCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.channels ?? []);
    s.setBool(0, v.resynced ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      channels: s.getTextList(0),
      resynced: s.getBool(0)
    };
  }
};
var DbNotificationsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbNotificationsCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbNotificationsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbNotificationsCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbNotificationsReply", disc);
    }
  }
};
var StatementResultCodec = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.rows ?? [];
      const items = s.initStructList(0, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        DbRowCodec.write(items[i], list[i], caps);
      }
    }
    {
      const list = v.columns ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        DbColumnCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint64(0, BigInt(v.rowsAffected ?? 0));
  },
  read(s, caps) {
    return {
      rows: s.getStructList(0, 0, 1).map((item) => DbRowCodec.read(item, caps)),
      columns: s.getStructList(1, 1, 1).map((item) => DbColumnCodec.read(item, caps)),
      rowsAffected: Number(s.getUint64(0))
    };
  }
};
var DbTimingCodec = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.attemptElapsedUs ?? 0));
    s.setUint64(1, BigInt(v.dbExecutionUs ?? 0));
    s.setText(0, v.dbTimingSource ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      attemptElapsedUs: Number(s.getUint64(0)),
      dbExecutionUs: Number(s.getUint64(1)),
      dbTimingSource: s.getText(0)
    };
  }
};
var ExecuteReplyCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.operationId ?? "");
    {
      const list = v.statements ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        StatementResultCodec.write(items[i], list[i], caps);
      }
    }
    if (v.timing != null) {
      DbTimingCodec.write(s.initStruct(2, 2, 1), v.timing, caps);
    }
  },
  read(s, caps) {
    return {
      operationId: s.getText(0),
      statements: s.getStructList(1, 1, 2).map((item) => StatementResultCodec.read(item, caps)),
      timing: DbTimingCodec.read(s.getStruct(2, 2, 1), caps)
    };
  }
};
var ExecuteResultReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ExecuteReplyCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExecuteResultReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ExecuteReplyCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExecuteResultReply", disc);
    }
  }
};
var ExecuteStreamHeadCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.operationId ?? "");
    s.setUint32(0, v.statementCount ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      operationId: s.getText(0),
      statementCount: s.getUint32(0)
    };
  }
};
var ExecuteStreamStatementCodec = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    s.setUint32(0, v.index ?? 0);
    {
      const list = v.columns ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        DbColumnCodec.write(items[i], list[i], caps);
      }
    }
    s.setUint64(1, BigInt(v.rowsAffected ?? 0));
  },
  read(s, caps) {
    return {
      index: s.getUint32(0),
      columns: s.getStructList(0, 1, 1).map((item) => DbColumnCodec.read(item, caps)),
      rowsAffected: Number(s.getUint64(1))
    };
  }
};
var ExecuteStreamFrameCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "head":
        s.setUint16(0, 0);
        if (v.value != null) {
          ExecuteStreamHeadCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "statement":
        s.setUint16(0, 1);
        if (v.value != null) {
          ExecuteStreamStatementCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      case "rows":
        s.setUint16(0, 2);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 0, 1);
          for (let i = 0; i < items.length; i++) {
            DbRowCodec.write(items[i], list[i], caps);
          }
        }
        break;
      case "end":
        s.setUint16(0, 3);
        if (v.value != null) {
          DbTimingCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 4);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExecuteStreamFrame", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "head", value: ExecuteStreamHeadCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "statement", value: ExecuteStreamStatementCodec.read(s.getStruct(0, 2, 1), caps) };
      case 2:
        return { kind: "rows", value: s.getStructList(0, 0, 1).map((item) => DbRowCodec.read(item, caps)) };
      case 3:
        return { kind: "end", value: DbTimingCodec.read(s.getStruct(0, 2, 1), caps) };
      case 4:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExecuteStreamFrame", disc);
    }
  }
};
var ExecuteStreamReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "inline":
        s.setUint16(0, 0);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      case "stream":
        s.setUint16(0, 1);
        if (v.value != null) {
          s.setCap(0, caps.exportCap(v.value));
        }
        break;
      case "err":
        s.setUint16(0, 2);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExecuteStreamReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "inline", value: s.getData(0) };
      case 1:
        return { kind: "stream", value: caps.importCap(s.getCapIndex(0)) };
      case 2:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExecuteStreamReply", disc);
    }
  }
};
var DbCapabilitiesCodec = {
  dataWords: 11,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.sqlContractVersion ?? 0);
    s.setBool(32, v.atomicBatch ?? false);
    s.setBool(33, v.returning ?? false);
    s.setBool(34, v.affectedRows ?? false);
    s.setBool(35, v.schemaMigrations ?? false);
    s.setBool(36, v.cancellation ?? false);
    s.setBool(37, v.timing ?? false);
    s.setUint32(2, v.maxBinds ?? 0);
    s.setUint32(3, v.maxStatements ?? 0);
    s.setUint32(4, v.maxResultRows ?? 0);
    s.setUint32(5, v.maxPayloadBytes ?? 0);
    s.setUint32(6, v.maxResultBytes ?? 0);
    s.setUint32(7, v.maxCellBytes ?? 0);
    s.setUint32(8, v.maxRequestBytes ?? 0);
    s.setUint32(9, v.maxAtomicResultBytes ?? 0);
    s.setBool(38, v.pluginDatabases ?? false);
    s.setUint32(10, v.maxFunctionArgs ?? 0);
    s.setUint32(11, v.maxSchemaColumns ?? 0);
    s.setUint32(12, v.maxPatternBytes ?? 0);
    s.setUint32(13, v.maxLoweredStatementBytes ?? 0);
    s.setBool(39, v.consistentBackupRead ?? false);
    s.setBool(40, v.atomicUnitRestore ?? false);
    s.setUint32(14, v.maxStreamedResultBytes ?? 0);
    s.setUint32(15, v.maxStreamedResultRows ?? 0);
    s.setBool(41, v.nativeSubscriptions ?? false);
    s.setUint32(16, v.maxSessionHandles ?? 0);
    s.setUint32(17, v.maxTransactionMillis ?? 0);
    s.setUint32(18, v.maxSnapshotMillis ?? 0);
    s.setUint32(19, v.maxAdapterHandles ?? 0);
    s.setUint32(20, v.maxParameterSets ?? 0);
    s.setBool(42, v.bulkInsert ?? false);
    s.setBool(43, v.nativeTransactionLocks ?? false);
    s.setBool(44, v.skipLockedClaims ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      sqlContractVersion: s.getUint32(0),
      atomicBatch: s.getBool(32),
      returning: s.getBool(33),
      affectedRows: s.getBool(34),
      schemaMigrations: s.getBool(35),
      cancellation: s.getBool(36),
      timing: s.getBool(37),
      maxBinds: s.getUint32(2),
      maxStatements: s.getUint32(3),
      maxResultRows: s.getUint32(4),
      maxPayloadBytes: s.getUint32(5),
      maxResultBytes: s.getUint32(6),
      maxCellBytes: s.getUint32(7),
      maxRequestBytes: s.getUint32(8),
      maxAtomicResultBytes: s.getUint32(9),
      pluginDatabases: s.getBool(38),
      maxFunctionArgs: s.getUint32(10),
      maxSchemaColumns: s.getUint32(11),
      maxPatternBytes: s.getUint32(12),
      maxLoweredStatementBytes: s.getUint32(13),
      consistentBackupRead: s.getBool(39),
      atomicUnitRestore: s.getBool(40),
      maxStreamedResultBytes: s.getUint32(14),
      maxStreamedResultRows: s.getUint32(15),
      nativeSubscriptions: s.getBool(41),
      maxSessionHandles: s.getUint32(16),
      maxTransactionMillis: s.getUint32(17),
      maxSnapshotMillis: s.getUint32(18),
      maxAdapterHandles: s.getUint32(19),
      maxParameterSets: s.getUint32(20),
      bulkInsert: s.getBool(42),
      nativeTransactionLocks: s.getBool(43),
      skipLockedClaims: s.getBool(44)
    };
  }
};
var DbBootstrapReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbBootstrapCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbBootstrapReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbBootstrapCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbBootstrapReply", disc);
    }
  }
};
var DbBootstrapCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.engine ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      engine: s.getText(0)
    };
  }
};
var DbCapabilitiesReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbCapabilitiesCodec.write(s.initStruct(0, 11, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbCapabilitiesReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbCapabilitiesCodec.read(s.getStruct(0, 11, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbCapabilitiesReply", disc);
    }
  }
};
var IdentityHighWaterCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setInt64(0, v.last ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      last: s.getInt64(0)
    };
  }
};
var IdentityExportReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 1, 1);
          for (let i = 0; i < items.length; i++) {
            IdentityHighWaterCodec.write(items[i], list[i], caps);
          }
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("IdentityExportReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: s.getStructList(0, 1, 1).map((item) => IdentityHighWaterCodec.read(item, caps)) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("IdentityExportReply", disc);
    }
  }
};
var DbUnitHandleCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setBool(0, v.replacesInPlace ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
      replacesInPlace: s.getBool(0)
    };
  }
};
var DbUnitHandleReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbUnitHandleCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbUnitHandleReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbUnitHandleCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbUnitHandleReply", disc);
    }
  }
};
var StagedUnitCommitCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.unitRef ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      unitRef: s.getText(0)
    };
  }
};
var StagedUnitCommitReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          StagedUnitCommitCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("StagedUnitCommitReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: StagedUnitCommitCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("StagedUnitCommitReply", disc);
    }
  }
};
var UserRelationsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        s.setTextList(0, v.value ?? []);
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("UserRelationsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: s.getTextList(0) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("UserRelationsReply", disc);
    }
  }
};
var PluginMigrationOpCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "schema":
        s.setUint16(0, 0);
        s.setText(0, v.value ?? "");
        break;
      case "data":
        s.setUint16(0, 1);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("PluginMigrationOp", v.kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "schema", value: s.getText(0) };
      case 1:
        return { kind: "data", value: s.getText(0) };
      default:
        throw unknownUnion("PluginMigrationOp", disc);
    }
  }
};
var PluginMigrationCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.id ?? "");
    {
      const list = v.operations ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        PluginMigrationOpCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      id: s.getText(0),
      operations: s.getStructList(1, 1, 1).map((item) => PluginMigrationOpCodec.read(item, caps))
    };
  }
};
var PluginMigrationsOkCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.migrations ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PluginMigrationCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      migrations: s.getStructList(0, 0, 2).map((item) => PluginMigrationCodec.read(item, caps))
    };
  }
};
var PluginMigrationsReplyCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PluginMigrationsOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PluginMigrationsReply", v.kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PluginMigrationsOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PluginMigrationsReply", disc);
    }
  }
};
var DestinationHeadParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0)
    };
  }
};
var DestinationHeadResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HeadReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HeadReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationListParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.options != null) {
      ListOptionsCodec.write(s.initStruct(0, 2, 2), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      options: ListOptionsCodec.read(s.getStruct(0, 2, 2), caps)
    };
  }
};
var DestinationListResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ListReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationCopyParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.from ?? "");
    s.setText(1, v.to ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      from: s.getText(0),
      to: s.getText(1)
    };
  }
};
var DestinationCopyResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CopyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CopyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationDeleteParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0)
    };
  }
};
var DestinationDeleteResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationCommitParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.commitToken ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      commitToken: s.getText(1)
    };
  }
};
var DestinationCommitResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PutReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PutReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationAbortStageParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.commitToken ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      commitToken: s.getText(1)
    };
  }
};
var DestinationAbortStageResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationMoveParamsCodec = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.from ?? "");
    s.setText(1, v.to ?? "");
    if (v.options != null) {
      MoveOptionsCodec.write(s.initStruct(2, 1, 1), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      from: s.getText(0),
      to: s.getText(1),
      options: MoveOptionsCodec.read(s.getStruct(2, 1, 1), caps)
    };
  }
};
var DestinationMoveResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MoveReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MoveReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationMoveManyParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      MoveManyRequestCodec.write(s.initStruct(0, 1, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: MoveManyRequestCodec.read(s.getStruct(0, 1, 3), caps)
    };
  }
};
var DestinationMoveManyResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MoveManyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MoveManyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationDeleteManyParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0)
    };
  }
};
var DestinationDeleteManyResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DeleteManyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DeleteManyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationHeadManyParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0)
    };
  }
};
var DestinationHeadManyResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HeadManyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HeadManyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationChangesParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ChangesRequestCodec.write(s.initStruct(0, 1, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ChangesRequestCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationChangesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ChangesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ChangesReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationTranslateKeysParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0)
    };
  }
};
var DestinationTranslateKeysResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      TranslateKeysReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: TranslateKeysReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DestinationDeleteIfMatchParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.etag ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      etag: s.getText(1)
    };
  }
};
var DestinationDeleteIfMatchResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var JobRunnerJobParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.controller != null) {
      JobControllerCodec.write(s.initStruct(0, 0, 5), v.controller, caps);
    }
  },
  read(s, caps) {
    return {
      controller: JobControllerCodec.read(s.getStruct(0, 0, 5), caps)
    };
  }
};
var JobRunnerJobResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HandleReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var EventConsumerEventParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      EventBatchCodec.write(s.initStruct(0, 0, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: EventBatchCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var EventConsumerEventResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EventBatchReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EventBatchReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ScheduledHandlerScheduledParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.controller != null) {
      ScheduledControllerCodec.write(s.initStruct(0, 3, 2), v.controller, caps);
    }
    if (v.cancel != null) {
      s.setCap(1, caps.exportCap(v.cancel));
    }
  },
  read(s, caps) {
    const out = {
      controller: ScheduledControllerCodec.read(s.getStruct(0, 3, 2), caps)
    };
    const cancelValue = caps.importCap(s.getCapIndex(1));
    if (!(cancelValue == null)) {
      out.cancel = cancelValue;
    }
    return out;
  }
};
var ScheduledHandlerScheduledResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var QueueConsumerQueueParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      QueueBatchCodec.write(s.initStruct(0, 0, 2), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: QueueBatchCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var QueueConsumerQueueResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      QueueBatchReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: QueueBatchReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var SocketHandlerMessageParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      SocketMessageCodec.write(s.initStruct(0, 0, 3), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: SocketMessageCodec.read(s.getStruct(0, 0, 3), caps)
    };
  }
};
var SocketHandlerMessageResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SocketMessageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SocketMessageReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var SocketHandlerClosedParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      SocketClosedCodec.write(s.initStruct(0, 1, 3), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: SocketClosedCodec.read(s.getStruct(0, 1, 3), caps)
    };
  }
};
var SocketHandlerClosedResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var IngressStartParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var IngressStartResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IngressStartReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IngressStartReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var IngressHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var IngressHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IngressHealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IngressHealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var IngressStopParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var IngressStopResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ProvisioningProvisionParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ProvisionRequestCodec.write(s.initStruct(0, 0, 2), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ProvisionRequestCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var ProvisioningProvisionResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ProvisionReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ProvisionReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ProvisioningDeprovisionParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      DeprovisionRequestCodec.write(s.initStruct(0, 0, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: DeprovisionRequestCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var ProvisioningDeprovisionResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var ObservabilityDestinationHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationLogsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps)
    };
  }
};
var ObservabilityDestinationLogsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationTracesParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps)
    };
  }
};
var ObservabilityDestinationTracesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationMetricsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps)
    };
  }
};
var ObservabilityDestinationMetricsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationQueryParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ObservabilityQueryCodec.write(s.initStruct(0, 3, 4), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ObservabilityQueryCodec.read(s.getStruct(0, 3, 4), caps)
    };
  }
};
var ObservabilityDestinationQueryResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityQueryReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityQueryReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationHotRowsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ObservabilityHotRequestCodec.write(s.initStruct(0, 3, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ObservabilityHotRequestCodec.read(s.getStruct(0, 3, 1), caps)
    };
  }
};
var ObservabilityDestinationHotRowsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityHotReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityHotReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationDataPointsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps)
    };
  }
};
var ObservabilityDestinationDataPointsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ObservabilityDestinationTailParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps)
    };
  }
};
var ObservabilityDestinationTailResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var WebhookHandlerDeliveredParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      WebhookDeliveredCodec.write(s.initStruct(0, 1, 1), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: WebhookDeliveredCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var WebhookHandlerDeliveredResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var WebhookHandlerRespondParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      WebhookRequestCodec.write(s.initStruct(0, 2, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: WebhookRequestCodec.read(s.getStruct(0, 2, 3), caps)
    };
  }
};
var WebhookHandlerRespondResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WebhookRespondReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WebhookRespondReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceLoginParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      LoginParamsCodec.write(s.initStruct(0, 2, 11), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: LoginParamsCodec.read(s.getStruct(0, 2, 11), caps)
    };
  }
};
var ContentSourceLoginResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LoginReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LoginReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceScanParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ScanParamsCodec.write(s.initStruct(0, 1, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ScanParamsCodec.read(s.getStruct(0, 1, 5), caps)
    };
  }
};
var ContentSourceScanResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ScanReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ScanReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceFetchTitleParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      FetchTitleParamsCodec.write(s.initStruct(0, 1, 8), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: FetchTitleParamsCodec.read(s.getStruct(0, 1, 8), caps)
    };
  }
};
var ContentSourceFetchTitleResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FetchTitleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FetchTitleReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListAccountsParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var ContentSourceListAccountsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SourceAccountsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SourceAccountsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceLoginStartParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      LoginParamsCodec.write(s.initStruct(0, 2, 11), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: LoginParamsCodec.read(s.getStruct(0, 2, 11), caps)
    };
  }
};
var ContentSourceLoginStartResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LoginStartReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LoginStartReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceLoginCompleteParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      LoginCompleteParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: LoginCompleteParamsCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var ContentSourceLoginCompleteResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LoginReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LoginReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceSearchCatalogParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      SearchCatalogParamsCodec.write(s.initStruct(0, 2, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: SearchCatalogParamsCodec.read(s.getStruct(0, 2, 3), caps)
    };
  }
};
var ContentSourceSearchCatalogResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogHitsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogHitsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceExpandCandidatesParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ExpandCandidatesParamsCodec.write(s.initStruct(0, 1, 10), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ExpandCandidatesParamsCodec.read(s.getStruct(0, 1, 10), caps)
    };
  }
};
var ContentSourceExpandCandidatesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogHitsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogHitsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourcePurchaseHintParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      PurchaseHintParamsCodec.write(s.initStruct(0, 1, 6), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: PurchaseHintParamsCodec.read(s.getStruct(0, 1, 6), caps)
    };
  }
};
var ContentSourcePurchaseHintResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PurchaseHintReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PurchaseHintReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListDealsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListDealsParamsCodec.write(s.initStruct(0, 1, 0), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListDealsParamsCodec.read(s.getStruct(0, 1, 0), caps)
    };
  }
};
var ContentSourceListDealsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogHitsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogHitsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var ContentSourceHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceDiagnoseParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var ContentSourceDiagnoseResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DiagnoseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DiagnoseReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceCatalogDetailParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      CatalogDetailParamsCodec.write(s.initStruct(0, 0, 4), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: CatalogDetailParamsCodec.read(s.getStruct(0, 0, 4), caps)
    };
  }
};
var ContentSourceCatalogDetailResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogDetailReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogDetailReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceRevokeAccountParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      RevokeAccountParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: RevokeAccountParamsCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var ContentSourceRevokeAccountResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourcePurchaseHintsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      PurchaseHintsParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: PurchaseHintsParamsCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var ContentSourcePurchaseHintsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PurchaseHintsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PurchaseHintsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceQualityOffersParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      QualityOffersParamsCodec.write(s.initStruct(0, 1, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: QualityOffersParamsCodec.read(s.getStruct(0, 1, 5), caps)
    };
  }
};
var ContentSourceQualityOffersResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      QualityOffersReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: QualityOffersReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceRefreshCredentialsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      RefreshCredentialsParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: RefreshCredentialsParamsCodec.read(s.getStruct(0, 1, 3), caps)
    };
  }
};
var ContentSourceRefreshCredentialsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      RefreshCredentialsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: RefreshCredentialsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceLoginRequestParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      SignInRequestCodec.write(s.initStruct(0, 0, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: SignInRequestCodec.read(s.getStruct(0, 0, 5), caps)
    };
  }
};
var ContentSourceLoginRequestResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SignInResponseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SignInResponseReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListSeriesParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListSeriesParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListSeriesParamsCodec.read(s.getStruct(0, 1, 3), caps)
    };
  }
};
var ContentSourceListSeriesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EntityListingReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EntityListingReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListContributorParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListContributorParamsCodec.write(s.initStruct(0, 2, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListContributorParamsCodec.read(s.getStruct(0, 2, 3), caps)
    };
  }
};
var ContentSourceListContributorResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EntityListingReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EntityListingReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListFeedsParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var ContentSourceListFeedsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FeedListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FeedListReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceReadFeedParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ReadFeedParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ReadFeedParamsCodec.read(s.getStruct(0, 1, 3), caps)
    };
  }
};
var ContentSourceReadFeedResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FeedPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FeedPageReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceReadPersonalStateParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ReadPersonalStateParamsCodec.write(s.initStruct(0, 0, 7), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ReadPersonalStateParamsCodec.read(s.getStruct(0, 0, 7), caps)
    };
  }
};
var ContentSourceReadPersonalStateResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ReadPersonalStateReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ReadPersonalStateReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceWritePersonalStateParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      WritePersonalStateParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: WritePersonalStateParamsCodec.read(s.getStruct(0, 0, 3), caps)
    };
  }
};
var ContentSourceWritePersonalStateResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WritePersonalStateReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WritePersonalStateReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListWantedTitlesParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListWantedTitlesParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListWantedTitlesParamsCodec.read(s.getStruct(0, 0, 3), caps)
    };
  }
};
var ContentSourceListWantedTitlesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WantedTitlesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WantedTitlesReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var ContentSourceListReviewsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListReviewsParamsCodec.write(s.initStruct(0, 2, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListReviewsParamsCodec.read(s.getStruct(0, 2, 3), caps)
    };
  }
};
var ContentSourceListReviewsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CustomerReviewsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CustomerReviewsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var RemoteLibraryHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryStartParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var RemoteLibraryStartResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryStopParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var RemoteLibraryStopResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryDiagnoseParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var RemoteLibraryDiagnoseResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DiagnoseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DiagnoseReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryScanLibraryParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ScanLibraryParamsCodec.write(s.initStruct(0, 1, 0), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ScanLibraryParamsCodec.read(s.getStruct(0, 1, 0), caps)
    };
  }
};
var RemoteLibraryScanLibraryResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibrarySyncListeningParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var RemoteLibrarySyncListeningResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SyncListeningReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SyncListeningReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryPollEventsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      EventPollParamsCodec.write(s.initStruct(0, 1, 0), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: EventPollParamsCodec.read(s.getStruct(0, 1, 0), caps)
    };
  }
};
var RemoteLibraryPollEventsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EventPollReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EventPollReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryAckEventsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      EventAckParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: EventAckParamsCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var RemoteLibraryAckEventsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var RemoteLibraryListeningSessionsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListeningSessionsParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListeningSessionsParamsCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var RemoteLibraryListeningSessionsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ListeningSessionsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ListeningSessionsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var PluginCliDescribeParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var PluginCliDescribeResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CliSchemaReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CliSchemaReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var PluginCliInvokeParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      CliInvokeParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: CliInvokeParamsCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var PluginCliInvokeResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CliInvokeReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CliInvokeReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var OidcClientsParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var OidcClientsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      OidcClientsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: OidcClientsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var OidcAuthenticateUserParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      AuthenticateUserParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: AuthenticateUserParamsCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var OidcAuthenticateUserResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExternalUserReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExternalUserReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var MetadataProviderHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderLookupParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataLookupParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataLookupParamsCodec.read(s.getStruct(0, 1, 3), caps)
    };
  }
};
var MetadataProviderLookupResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataRecordsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataRecordsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderSearchParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataSearchParamsCodec.write(s.initStruct(0, 1, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataSearchParamsCodec.read(s.getStruct(0, 1, 5), caps)
    };
  }
};
var MetadataProviderSearchResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataRecordsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataRecordsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderChaptersParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataChaptersParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataChaptersParamsCodec.read(s.getStruct(0, 0, 3), caps)
    };
  }
};
var MetadataProviderChaptersResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataChaptersReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataChaptersReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderEditionsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataEditionsParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataEditionsParamsCodec.read(s.getStruct(0, 0, 3), caps)
    };
  }
};
var MetadataProviderEditionsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataEditionsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataEditionsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderPassagesParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataPassagesParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataPassagesParamsCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var MetadataProviderPassagesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataPassagesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataPassagesReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataProviderPersonParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataPersonParamsCodec.write(s.initStruct(0, 0, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataPersonParamsCodec.read(s.getStruct(0, 0, 5), caps)
    };
  }
};
var MetadataProviderPersonResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataPersonReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataPersonReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MediaDownloaderHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var MediaDownloaderHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MediaDownloaderDownloadMediaParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.params != null) {
      MediaDownloadParamsCodec.write(s.initStruct(0, 3, 2), v.params, caps);
    }
    if (v.sink != null) {
      s.setCap(1, caps.exportCap(v.sink));
    }
  },
  read(s, caps) {
    const out = {
      params: MediaDownloadParamsCodec.read(s.getStruct(0, 3, 2), caps)
    };
    const sinkValue = caps.importCap(s.getCapIndex(1));
    if (!(sinkValue == null)) {
      out.sink = sinkValue;
    }
    return out;
  }
};
var MediaDownloaderDownloadMediaResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DownloadResultsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DownloadResultsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataFilesHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var MetadataFilesHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataFilesParseParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataFileParseParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataFileParseParamsCodec.read(s.getStruct(0, 0, 3), caps)
    };
  }
};
var MetadataFilesParseResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataFileParseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataFileParseReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var MetadataFilesRenderParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataFileRenderParamsCodec.write(s.initStruct(0, 0, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataFileRenderParamsCodec.read(s.getStruct(0, 0, 5), caps)
    };
  }
};
var MetadataFilesRenderResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataFileRenderReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataFileRenderReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var NotifierHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var NotifierHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var NotifierSendParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifySendParamsCodec.write(s.initStruct(0, 0, 4), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifySendParamsCodec.read(s.getStruct(0, 0, 4), caps)
    };
  }
};
var NotifierSendResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifySendReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifySendReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var NotifierValidateDestinationParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifyValidateParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifyValidateParamsCodec.read(s.getStruct(0, 0, 1), caps)
    };
  }
};
var NotifierValidateDestinationResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifyValidateReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifyValidateReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var NotifierCheckDeliverabilityParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifyDeliverabilityParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifyDeliverabilityParamsCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var NotifierCheckDeliverabilityResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifyDeliverabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifyDeliverabilityReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AiModelsHealthParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AiModelsHealthResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AiModelsModelsParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AiModelsModelsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AiModelsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AiModelsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AiModelsRunParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      AiRunParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: AiRunParamsCodec.read(s.getStruct(0, 0, 2), caps)
    };
  }
};
var AiModelsRunResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AiRunReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AiRunReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DatabaseOpenSessionParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var DatabaseOpenSessionResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AdapterSessionReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AdapterSessionReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var DatabaseDropUnitParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.unitRef ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      unitRef: s.getText(0)
    };
  }
};
var DatabaseDropUnitResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionCapabilitiesParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionCapabilitiesResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbCapabilitiesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbCapabilitiesReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionExecuteParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      AdapterExecuteRequestCodec.write(s.initStruct(0, 2, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: AdapterExecuteRequestCodec.read(s.getStruct(0, 2, 7), caps)
    };
  }
};
var AdapterDatabaseSessionExecuteResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteResultReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteResultReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionCloseParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionCloseResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionBootstrapParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionBootstrapResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbBootstrapReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbBootstrapReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionExportIdentityParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionExportIdentityResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IdentityExportReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IdentityExportReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionImportIdentityParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.rows ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        IdentityHighWaterCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      rows: s.getStructList(0, 1, 1).map((item) => IdentityHighWaterCodec.read(item, caps))
    };
  }
};
var AdapterDatabaseSessionImportIdentityResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionListUserRelationsParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionListUserRelationsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      UserRelationsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: UserRelationsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionPrepareUnitRestoreParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionPrepareUnitRestoreResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionDropUserRelationsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.names ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      names: s.getTextList(0)
    };
  }
};
var AdapterDatabaseSessionDropUserRelationsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionAssertRestoreConstraintsParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionAssertRestoreConstraintsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionExecuteStreamedParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      AdapterExecuteRequestCodec.write(s.initStruct(0, 2, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: AdapterExecuteRequestCodec.read(s.getStruct(0, 2, 7), caps)
    };
  }
};
var AdapterDatabaseSessionExecuteStreamedResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteStreamReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteStreamReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionOpenReadViewParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionOpenReadViewResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionOpenStagedUnitParamsCodec = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  }
};
var AdapterDatabaseSessionOpenStagedUnitResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionExecuteOnHandleParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.handle ?? "");
    if (v.request != null) {
      AdapterExecuteRequestCodec.write(s.initStruct(1, 2, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      handle: s.getText(0),
      request: AdapterExecuteRequestCodec.read(s.getStruct(1, 2, 7), caps)
    };
  }
};
var AdapterDatabaseSessionExecuteOnHandleResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteResultReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteResultReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionExportHandleIdentityParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionExportHandleIdentityResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IdentityExportReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IdentityExportReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionImportHandleIdentityParamsCodec = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.handle ?? "");
    {
      const list = v.rows ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        IdentityHighWaterCodec.write(items[i], list[i], caps);
      }
    }
  },
  read(s, caps) {
    return {
      handle: s.getText(0),
      rows: s.getStructList(1, 1, 1).map((item) => IdentityHighWaterCodec.read(item, caps))
    };
  }
};
var AdapterDatabaseSessionImportHandleIdentityResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionAssertHandleConstraintsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionAssertHandleConstraintsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionCommitStagedUnitParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionCommitStagedUnitResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      StagedUnitCommitReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: StagedUnitCommitReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionCloseHandleParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionCloseHandleResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionSubscribeParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.channels ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      channels: s.getTextList(0)
    };
  }
};
var AdapterDatabaseSessionSubscribeResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbSubscriptionReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbSubscriptionReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionAwaitNotificationsParamsCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.subscription ?? "");
    s.setUint32(0, v.waitMs ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      subscription: s.getText(0),
      waitMs: s.getUint32(0)
    };
  }
};
var AdapterDatabaseSessionAwaitNotificationsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbNotificationsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbNotificationsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionUnsubscribeParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.subscription ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      subscription: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionUnsubscribeResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionOpenSnapshotParamsCodec = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.lifetimeMillis ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      lifetimeMillis: s.getUint32(0)
    };
  }
};
var AdapterDatabaseSessionOpenSnapshotResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionBeginTransactionParamsCodec = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.lifetimeMillis ?? 0);
    s.setText(0, v.label ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      lifetimeMillis: s.getUint32(0),
      label: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionBeginTransactionResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionCommitTransactionParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionCommitTransactionResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var AdapterDatabaseSessionRollbackTransactionParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0)
    };
  }
};
var AdapterDatabaseSessionRollbackTransactionResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};
var PluginWorkerDatabaseMigrationsParamsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.binding ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      binding: s.getText(0)
    };
  }
};
var PluginWorkerDatabaseMigrationsResultsCodec = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PluginMigrationsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PluginMigrationsReplyCodec.read(s.getStruct(0, 1, 1), caps)
    };
  }
};

// dist/db-value.js
var KINDS = /* @__PURE__ */ new Set(["null", "boolean", "int64", "float64", "text", "bytes"]);
var TYPES = new Set(DB_TYPES);
function requirePortableText(text2) {
  if (text2.includes("\0")) {
    throw new Error("BookclerkSQL TEXT cannot contain U+0000 (use BYTES/BLOB for binary)");
  }
  return text2;
}
var I64_MIN = -0x8000000000000000n;
var I64_MAX = 0x7fffffffffffffffn;
var DB_TYPE_FROM_ORD = DB_TYPES;
var DB_TYPE_ORD = Object.fromEntries(DB_TYPES.map((ty, ord2) => [ty, ord2]));
function parseDbValue(raw) {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error("DbValue must be an object");
  }
  const obj = raw;
  if (typeof obj.kind !== "string" || !KINDS.has(obj.kind)) {
    throw new Error(`unknown DbValue union member: ${String(obj.kind)}`);
  }
  switch (obj.kind) {
    case "null":
      if (typeof obj.value !== "string" || !TYPES.has(obj.value)) {
        throw new Error("typed null requires a DbType");
      }
      return { kind: "null", value: obj.value };
    case "boolean":
      if (typeof obj.value !== "boolean") {
        throw new Error("boolean DbValue requires a boolean");
      }
      return { kind: "boolean", value: obj.value };
    case "int64":
      return { kind: "int64", value: parseInt64(obj.value) };
    case "float64":
      if (typeof obj.value !== "number" || !Number.isFinite(obj.value)) {
        throw new Error("float64 value is not finite");
      }
      return { kind: "float64", value: obj.value };
    case "text":
      if (typeof obj.value !== "string") {
        throw new Error("text DbValue requires a string");
      }
      requirePortableText(obj.value);
      return { kind: "text", value: obj.value };
    case "bytes":
      return { kind: "bytes", value: parseBytes(obj.value) };
    default:
      throw new Error(`unknown DbValue union member: ${obj.kind}`);
  }
}
function encodeDbValue(value) {
  const msg = new CapnpMessage();
  const root = msg.initRoot(2, 1);
  writeDbValue(root, value);
  return msg.finish();
}
function decodeDbValue(bytes) {
  const reader = new CapnpReader(bytes);
  return readDbValue(reader.root(2, 1));
}
function writeDbValue(root, value) {
  switch (value.kind) {
    case "null":
      root.setUint16(0, DB_TYPE_ORD[value.value]);
      root.setUint16(1, 0);
      return;
    case "boolean":
      root.setBool(0, value.value);
      root.setUint16(1, 1);
      return;
    case "int64":
      if (value.value < I64_MIN || value.value > I64_MAX) {
        throw new Error("int64 DbValue is out of range");
      }
      root.setInt64(1, value.value);
      root.setUint16(1, 2);
      return;
    case "float64":
      if (!Number.isFinite(value.value)) {
        throw new Error("float64 value is not finite");
      }
      root.setFloat64(1, value.value);
      root.setUint16(1, 3);
      return;
    case "text":
      requirePortableText(value.value);
      root.setUint16(1, 4);
      root.setText(0, value.value);
      return;
    case "bytes":
      root.setUint16(1, 5);
      root.setData(0, value.value);
      return;
    default: {
      const _exhaustive = value;
      throw new Error(`unknown DbValue union member: ${JSON.stringify(_exhaustive)}`);
    }
  }
}
function readDbValue(root) {
  const disc = root.getUint16(1);
  switch (disc) {
    case 0: {
      const ty = DB_TYPE_FROM_ORD[root.getUint16(0)];
      if (ty === void 0) {
        throw new Error("unknown DbType");
      }
      return { kind: "null", value: ty };
    }
    case 1:
      return { kind: "boolean", value: root.getBool(0) };
    case 2:
      return { kind: "int64", value: root.getInt64(1) };
    case 3: {
      const n = root.getFloat64(1);
      if (!Number.isFinite(n)) {
        throw new Error("float64 value is not finite");
      }
      return { kind: "float64", value: n };
    }
    case 4:
      return { kind: "text", value: requirePortableText(root.getText(0)) };
    case 5:
      return { kind: "bytes", value: root.getData(0) };
    default:
      throw new Error(`unknown DbValue union member: ${disc}`);
  }
}
function parseInt64(raw) {
  let n;
  if (typeof raw === "bigint") {
    n = raw;
  } else if (typeof raw === "number") {
    if (!Number.isInteger(raw) || !Number.isFinite(raw)) {
      throw new Error("int64 DbValue requires an integer");
    }
    n = BigInt(raw);
  } else if (typeof raw === "string") {
    if (!/^-?\d+$/.test(raw)) {
      throw new Error("int64 DbValue requires an integer");
    }
    n = BigInt(raw);
  } else {
    throw new Error("int64 DbValue requires an integer");
  }
  if (n < I64_MIN || n > I64_MAX) {
    throw new Error("int64 DbValue is out of range");
  }
  return n;
}
function parseBytes(raw) {
  if (raw instanceof Uint8Array) {
    return raw;
  }
  if (typeof raw !== "string") {
    throw new Error("bytes DbValue requires bytes");
  }
  if (!raw.startsWith("b64:")) {
    throw new Error("bytes DbValue requires bytes");
  }
  return decodeBase64(raw.slice(4));
}
function decodeBase64(b64) {
  const bin = globalThis.atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

// dist/db-stream.js
var ROWS_FRAME = 2;
function streamsResults(caps) {
  return caps.maxStreamedResultBytes > 0 && caps.maxStreamedResultRows > 0;
}
function executeStreamLimits(caps) {
  if (streamsResults(caps)) {
    return {
      maxBytes: caps.maxStreamedResultBytes,
      bytesLimit: "maxStreamedResultBytes",
      maxRows: caps.maxStreamedResultRows,
      rowsLimit: "maxStreamedResultRows"
    };
  }
  return {
    maxBytes: caps.maxAtomicResultBytes,
    bytesLimit: "maxAtomicResultBytes",
    maxRows: caps.maxResultRows,
    rowsLimit: "maxResultRows"
  };
}
function rawStreamCeiling(limits) {
  return limits.maxBytes + Math.floor(limits.maxBytes / 8) + MAX_STREAM_WINDOW_BYTES;
}
var ExecuteStreamDecoder = class {
  #limits;
  #retainRows;
  /** Bytes not yet consumed: `#buf[0, #len)`; the rest is spare capacity. */
  #buf = new Uint8Array(0);
  /** Bytes of `#buf` in use. */
  #len = 0;
  #seen = 0;
  #state = { kind: "awaitingHead" };
  #columns = [];
  /**
   * @param limits - Budget the stream is held to.
   * @param options - `retainRows: false` counts rows against the budget but
   *   drops them from the collected reply (for `iterate()`).
   */
  constructor(limits, options = {}) {
    this.#limits = limits;
    this.#retainRows = options.retainRows ?? true;
  }
  /**
   * Whether the final frame (`end` or `err`) has been decoded.
   *
   * @returns True once the stream is complete.
   */
  get finished() {
    return this.#state.kind === "finished";
  }
  /**
   * Columns of the statement whose rows are arriving.
   *
   * @returns The open statement's columns, or an empty list between statements.
   */
  get columns() {
    return this.#columns;
  }
  /**
   * Feeds the next bytes of the stream.
   *
   * @param bytes - Any slice of the frame sequence.
   * @returns The frames completed by these bytes, in order.
   * @throws `PluginError` `limit_exceeded` when the stream exceeds the byte
   *   or row budget, `invalid_params` when a frame is malformed or out of
   *   sequence or bytes follow the final frame.
   */
  push(bytes) {
    try {
      return this.#push(bytes);
    } catch (err) {
      if (err instanceof PluginError) {
        this.#columns = [];
        this.#state = { kind: "finished", outcome: { err } };
      }
      throw err;
    }
  }
  /**
   * `push` before its failure is latched.
   *
   * @param bytes - Any slice of the frame sequence.
   * @returns The frames completed by these bytes, in order.
   * @throws See {@link ExecuteStreamDecoder.push}.
   */
  #push(bytes) {
    const frames = [];
    if (bytes.byteLength === 0) {
      return frames;
    }
    if (this.finished) {
      throw PluginError.fromWire("invalid_params", "streamed reply carries bytes after its final frame");
    }
    this.#seen += bytes.byteLength;
    const ceiling = rawStreamCeiling(this.#limits);
    if (this.#seen > ceiling) {
      throw this.#bytesExceeded(this.#seen);
    }
    this.#append(bytes);
    let at = 0;
    while (this.#len - at >= 8) {
      const view = new DataView(this.#buf.buffer, this.#buf.byteOffset + at, 8);
      if (view.getUint32(0, true) !== 0) {
        throw PluginError.fromWire("invalid_params", "streamed reply frame is not a single-segment Cap'n message");
      }
      const frameLen = view.getUint32(4, true) * 8 + 8;
      if (frameLen > ceiling) {
        throw this.#bytesExceeded(frameLen);
      }
      if (this.#len - at < frameLen) {
        break;
      }
      const frame2 = decodeFrame(this.#buf.slice(at, at + frameLen), ceiling, (count) => this.#admitRows(count));
      at += frameLen;
      this.#apply(frame2);
      frames.push(frame2);
      if (this.finished) {
        if (this.#len > at) {
          throw PluginError.fromWire("invalid_params", "streamed reply carries bytes after its final frame");
        }
        break;
      }
    }
    this.#consume(at);
    return frames;
  }
  /**
   * Appends `bytes` to the unconsumed remainder.
   *
   * The backing store grows geometrically, so a frame that arrives in many
   * small chunks is copied a bounded number of times rather than once per
   * chunk. A push onto an empty remainder is held as is, without a copy.
   *
   * @param bytes - The pushed bytes.
   */
  #append(bytes) {
    if (this.#len === 0) {
      this.#buf = bytes;
      this.#len = bytes.byteLength;
      return;
    }
    const need = this.#len + bytes.byteLength;
    if (need > this.#buf.byteLength) {
      const grown = new Uint8Array(Math.max(need, this.#buf.byteLength * 2));
      grown.set(this.#buf.subarray(0, this.#len), 0);
      this.#buf = grown;
    }
    this.#buf.set(bytes, this.#len);
    this.#len = need;
  }
  /**
   * Drops the first `at` bytes of the remainder.
   *
   * A remainder consumed whole releases its backing store, so a completed
   * decoder an author keeps does not pin the last chunk it was pushed.
   *
   * @param at - Bytes consumed from the front.
   */
  #consume(at) {
    if (at === 0) {
      return;
    }
    if (at === this.#len) {
      this.#buf = new Uint8Array(0);
      this.#len = 0;
      return;
    }
    const rest = this.#buf.slice(at, this.#len);
    this.#buf = rest;
    this.#len = rest.byteLength;
  }
  /**
   * Takes the reassembled reply once the stream has ended.
   *
   * @returns The reply the frames described.
   * @throws The adapter's `PluginError` when the stream ended with `err`, and
   *   `unavailable` when it ended before its final frame.
   */
  finish() {
    if (this.#state.kind !== "finished") {
      throw PluginError.fromWire("unavailable", "streamed reply ended before its final frame");
    }
    const outcome = this.#state.outcome;
    if ("err" in outcome) {
      throw outcome.err;
    }
    return outcome.ok;
  }
  /**
   * The typed error for a stream over its byte budget.
   *
   * @param used - Bytes seen or declared.
   * @returns `limit_exceeded` naming the budget's capability field.
   */
  #bytesExceeded(used) {
    return PluginError.limitExceeded({
      limit: this.#limits.bytesLimit,
      cap: this.#limits.maxBytes,
      used
    });
  }
  /**
   * The error for a frame out of sequence.
   *
   * @param message - What the stream did, completing "streamed reply …".
   * @returns `invalid_params`.
   */
  #sequence(message) {
    return PluginError.fromWire("invalid_params", `streamed reply ${message}`);
  }
  /**
   * Admits a rows frame by its row count before any of its cells decode, so
   * a frame past the row cap (or out of sequence) is refused without
   * materializing the rows it carries.
   *
   * @param count - Rows the frame announces.
   * @throws `PluginError` `invalid_params` when no statement is open,
   *   `limit_exceeded` when the rows would pass the statement's row cap.
   */
  #admitRows(count) {
    const state = this.#state;
    if (state.kind !== "inReply" || !state.open) {
      throw this.#sequence("carries rows before a statement frame");
    }
    const used = state.openRows + count;
    if (this.#limits.maxRows > 0 && used > this.#limits.maxRows) {
      throw PluginError.limitExceeded({
        limit: this.#limits.rowsLimit,
        cap: this.#limits.maxRows,
        used
      });
    }
  }
  /**
   * Advances the sequence by one decoded frame: opens the reply on `head`,
   * a statement on `statement`, counts (and keeps, when retained) `rows`,
   * and closes the reply on `end` or `err`.
   *
   * @param frame - The frame just decoded.
   * @throws `PluginError` `invalid_params` when the frame is out of sequence
   *   or a cell is not a valid `DbValue`, `limit_exceeded` past the row cap.
   */
  #apply(frame2) {
    const state = this.#state;
    if (frame2.kind === "err") {
      this.#columns = [];
      this.#state = {
        kind: "finished",
        outcome: {
          err: PluginError.fromWire(frame2.value.code, frame2.value.message, frame2.value.details)
        }
      };
      return;
    }
    if (state.kind === "awaitingHead") {
      if (frame2.kind !== "head") {
        throw this.#sequence(`opens with a ${frame2.kind} frame instead of head`);
      }
      this.#state = {
        kind: "inReply",
        operationId: frame2.value.operationId,
        statementCount: frame2.value.statementCount,
        nextIndex: 0,
        statements: [],
        open: void 0,
        openRows: 0
      };
      return;
    }
    if (state.kind === "finished") {
      throw this.#sequence("carries a frame after its final frame");
    }
    switch (frame2.kind) {
      case "head":
        throw this.#sequence("carries a second head frame");
      case "statement": {
        if (frame2.value.index !== state.nextIndex) {
          throw this.#sequence(`statement frame ${frame2.value.index} arrived where ${state.nextIndex} was expected`);
        }
        if (state.nextIndex >= state.statementCount) {
          throw this.#sequence(`carries more statements than its head announced`);
        }
        if (state.open) {
          state.statements.push(state.open);
        }
        state.open = {
          rows: [],
          columns: frame2.value.columns,
          rowsAffected: frame2.value.rowsAffected
        };
        state.openRows = 0;
        state.nextIndex += 1;
        this.#columns = frame2.value.columns;
        return;
      }
      case "rows": {
        const open = state.open;
        if (!open) {
          throw this.#sequence("carries rows before a statement frame");
        }
        for (const row of frame2.value) {
          if (row.values.length !== open.columns.length) {
            throw this.#sequence(`carries a row of ${row.values.length} cells for ${open.columns.length} columns`);
          }
          for (const cell of row.values) {
            validateCell(cell);
          }
        }
        state.openRows += frame2.value.length;
        if (this.#limits.maxRows > 0 && state.openRows > this.#limits.maxRows) {
          throw PluginError.limitExceeded({
            limit: this.#limits.rowsLimit,
            cap: this.#limits.maxRows,
            used: state.openRows
          });
        }
        if (this.#retainRows) {
          for (const row of frame2.value) {
            open.rows.push(row);
          }
        }
        return;
      }
      case "end": {
        if (state.open) {
          state.statements.push(state.open);
          state.open = void 0;
        }
        if (state.statements.length !== state.statementCount) {
          throw this.#sequence(`ended with ${state.statements.length} statements; its head announced ${state.statementCount}`);
        }
        this.#columns = [];
        this.#state = {
          kind: "finished",
          outcome: {
            ok: {
              operationId: state.operationId,
              statements: state.statements,
              timing: frame2.value
            }
          }
        };
        return;
      }
    }
  }
};
function decodeExecuteStream(bytes, limits) {
  const decoder = new ExecuteStreamDecoder(limits);
  decoder.push(bytes);
  return decoder.finish();
}
async function collectExecuteStream(chunks, limits) {
  const decoder = new ExecuteStreamDecoder(limits);
  for await (const chunk of chunks) {
    decoder.push(chunk);
  }
  return decoder.finish();
}
async function* streamChunks(body) {
  if (!body) {
    return;
  }
  const reader = body.getReader();
  let drained = false;
  try {
    for (; ; ) {
      const { done, value } = await reader.read();
      if (done) {
        drained = true;
        return;
      }
      if (value) {
        yield value;
      }
    }
  } finally {
    if (!drained) {
      await reader.cancel().catch(() => void 0);
    }
    reader.releaseLock();
  }
}
function validateCell(cell) {
  if (cell.kind === "float64" && !Number.isFinite(cell.value)) {
    throw PluginError.fromWire("invalid_params", "streamed reply float64 cell is not finite");
  }
  if (cell.kind === "text" && cell.value.includes("\0")) {
    throw PluginError.fromWire("invalid_params", "streamed reply TEXT cell contains U+0000");
  }
}
function decodeFrame(bytes, ceiling, admitRows) {
  const words = Math.min(Math.floor(bytes.byteLength / 8) + 16, Math.floor(Math.max(ceiling, MAX_SCALAR_BYTES) / 8));
  try {
    const reader = new CapnpReader(bytes, words);
    const root = reader.root(ExecuteStreamFrameCodec.dataWords, ExecuteStreamFrameCodec.pointerCount);
    if (root.getUint16(0) === ROWS_FRAME) {
      admitRows(root.getStructListLength(0));
    }
    return ExecuteStreamFrameCodec.read(root, NO_CAPS);
  } catch (err) {
    if (err instanceof PluginError) {
      throw err;
    }
    throw PluginError.fromWire("invalid_params", `streamed reply frame does not decode: ${err instanceof Error ? err.message : String(err)}`);
  }
}

// dist/guest-sql.js
function identStart(c) {
  const code = c.charCodeAt(0);
  return code >= 65 && code <= 90 || code >= 97 && code <= 122 || c === "_";
}
function identCont(c) {
  return identStart(c) || c >= "0" && c <= "9";
}
function skipWsComments(sql, start) {
  let i = start;
  while (i < sql.length) {
    while (i < sql.length && /\s/.test(sql[i])) {
      i += 1;
    }
    if (sql[i] === "-" && sql[i + 1] === "-") {
      i += 2;
      while (i < sql.length && sql[i] !== "\n") {
        i += 1;
      }
      continue;
    }
    if (sql[i] === "/" && sql[i + 1] === "*") {
      i += 2;
      while (i + 1 < sql.length && !(sql[i] === "*" && sql[i + 1] === "/")) {
        i += 1;
      }
      i = Math.min(i + 2, sql.length);
      continue;
    }
    break;
  }
  return i;
}
function keywordAt(sql, i, kw) {
  if (i + kw.length > sql.length) {
    return false;
  }
  if (sql.slice(i, i + kw.length).toLowerCase() !== kw.toLowerCase()) {
    return false;
  }
  const beforeOk = i === 0 || !identCont(sql[i - 1]);
  const after = sql[i + kw.length] ?? " ";
  return beforeOk && !identCont(after);
}
function skipIdentOrQuoted(sql, i) {
  const c = sql[i];
  if (c === void 0) {
    return null;
  }
  if (c === '"' || c === "`" || c === "[") {
    const end = c === "[" ? "]" : c;
    let j = i + 1;
    while (j < sql.length) {
      if (sql[j] === end) {
        if (end !== "]" && sql[j + 1] === end) {
          j += 2;
          continue;
        }
        return j + 1;
      }
      j += 1;
    }
    return null;
  }
  if (identStart(c)) {
    let j = i + 1;
    while (j < sql.length && identCont(sql[j])) {
      j += 1;
    }
    return j;
  }
  return null;
}
function skipBalancedParens(sql, start) {
  if (sql[start] !== "(") {
    return null;
  }
  let depth = 0;
  let end = null;
  forEachUnquoted(sql.slice(start), (slice, idx) => {
    if (end !== null) {
      return 1;
    }
    const c = slice[idx];
    if (c === "(") {
      depth += 1;
    } else if (c === ")") {
      depth -= 1;
      if (depth === 0) {
        end = start + idx + 1;
      }
    }
    return 1;
  });
  return end;
}
function sqlAfterLeadingCtes(sql) {
  let i = skipWsComments(sql, 0);
  if (!keywordAt(sql, i, "WITH")) {
    return sql;
  }
  i += 4;
  i = skipWsComments(sql, i);
  if (keywordAt(sql, i, "RECURSIVE")) {
    i += 9;
    i = skipWsComments(sql, i);
  }
  for (; ; ) {
    const next = skipIdentOrQuoted(sql, i);
    if (next === null) {
      return sql;
    }
    i = skipWsComments(sql, next);
    if (sql[i] === "(") {
      const after = skipBalancedParens(sql, i);
      if (after === null) {
        return sql;
      }
      i = skipWsComments(sql, after);
    }
    if (!keywordAt(sql, i, "AS")) {
      return sql;
    }
    i = skipWsComments(sql, i + 2);
    if (keywordAt(sql, i, "NOT")) {
      const afterNot = skipWsComments(sql, i + 3);
      if (keywordAt(sql, afterNot, "MATERIALIZED")) {
        i = skipWsComments(sql, afterNot + 12);
      }
    } else if (keywordAt(sql, i, "MATERIALIZED")) {
      i = skipWsComments(sql, i + 12);
    }
    if (sql[i] !== "(") {
      return sql;
    }
    const afterBody = skipBalancedParens(sql, i);
    if (afterBody === null) {
      return sql;
    }
    i = skipWsComments(sql, afterBody);
    if (sql[i] === ",") {
      i = skipWsComments(sql, i + 1);
      continue;
    }
    return sql.slice(i);
  }
}
function forEachUnquoted(sql, step) {
  let i = 0;
  let inS = false;
  let inD = false;
  let inLine = false;
  let inBlock = false;
  while (i < sql.length) {
    const c = sql[i];
    if (inLine) {
      if (c === "\n") {
        inLine = false;
      }
      i += 1;
      continue;
    }
    if (inBlock) {
      if (c === "*" && sql[i + 1] === "/") {
        inBlock = false;
        i += 2;
        continue;
      }
      i += 1;
      continue;
    }
    if (inS) {
      if (c === "'") {
        if (sql[i + 1] === "'") {
          i += 2;
          continue;
        }
        inS = false;
      }
      i += 1;
      continue;
    }
    if (inD) {
      if (c === '"') {
        if (sql[i + 1] === '"') {
          i += 2;
          continue;
        }
        inD = false;
      }
      i += 1;
      continue;
    }
    if (c === "-" && sql[i + 1] === "-") {
      inLine = true;
      i += 2;
      continue;
    }
    if (c === "/" && sql[i + 1] === "*") {
      inBlock = true;
      i += 2;
      continue;
    }
    if (c === "'") {
      inS = true;
      i += 1;
      continue;
    }
    if (c === '"') {
      inD = true;
      i += 1;
      continue;
    }
    const n = Math.max(1, step(sql, i));
    i += n;
  }
}
function forEachTopLevelKeyword(sql, onKeyword) {
  let depth = 0;
  forEachUnquoted(sql, (slice, idx) => {
    const c = slice[idx];
    if (c === "(") {
      depth += 1;
      return 1;
    }
    if (c === ")") {
      depth = Math.max(0, depth - 1);
      return 1;
    }
    if (depth === 0 && identStart(c)) {
      let j = idx + 1;
      while (j < slice.length && identCont(slice[j])) {
        j += 1;
      }
      onKeyword(idx, slice.slice(idx, j));
      return j - idx;
    }
    return 1;
  });
}
function hasTopLevelKeyword(sql, keyword) {
  const want = keyword.toUpperCase();
  let found = false;
  forEachTopLevelKeyword(sql, (_, kw) => {
    if (kw.toUpperCase() === want) {
      found = true;
    }
  });
  return found;
}
function firstTopLevelKeyword(sql) {
  let first;
  forEachTopLevelKeyword(sql, (_, kw) => {
    if (first === void 0) {
      first = kw.toUpperCase();
    }
  });
  return first;
}
function guestStatementKind(sql) {
  const main = sqlAfterLeadingCtes(sql);
  if (hasTopLevelKeyword(main, "RETURNING")) {
    return "returning";
  }
  const verb = firstTopLevelKeyword(main);
  if (verb === "SELECT" || verb === "VALUES") {
    return "select";
  }
  return "execute";
}
function splitExecQueries(query) {
  return query.split("\n").map((line) => line.trim()).filter((line) => line.length > 0).map((line) => stripTrailingSemicolons(line).trim()).filter((line) => line.length > 0);
}
function stripTrailingSemicolons(line) {
  let end = line.length;
  while (end > 0 && line[end - 1] === ";") {
    end -= 1;
  }
  return line.slice(0, end);
}

// dist/db-execute.js
var KIND_FROM = DB_STATEMENT_KINDS;
var KIND_ORD = Object.fromEntries(DB_STATEMENT_KINDS.map((kind, ord2) => [kind, ord2]));
var SELECT_FROM = DB_RESULT_SELECTIONS;
var SELECT_ORD = Object.fromEntries(DB_RESULT_SELECTIONS.map((sel, ord2) => [sel, ord2]));
var COL_TYPE_FROM = DB_TYPES;
var COL_TYPE_ORD = Object.fromEntries(DB_TYPES.map((ty, ord2) => [ty, ord2]));
var MAX_WRITE_KEY_BYTES = 256;
var WriteChunksError = class extends PluginError {
  /** Statements committed before the failure; resume with `from: next`. */
  next;
  /**
   * @param next - Statements committed before the failure.
   * @param cause - The failed batch's error, whose code, message and details
   *   this error carries.
   */
  constructor(next, cause) {
    super(cause.wireCode, cause.message, cause.details);
    this.name = "WriteChunksError";
    this.next = next;
  }
};
async function writeChunksOperationId(key, offset) {
  const bytes = new TextEncoder().encode(`bookclerk-write-chunks\0${key}\0${String(offset)}`);
  let hex2;
  if (globalThis.crypto?.subtle) {
    hex2 = hexBytes(new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", bytes)));
  } else {
    const { createHash } = await import("node:crypto");
    hex2 = createHash("sha256").update(bytes).digest("hex");
  }
  return `${hex2.slice(0, 8)}-${hex2.slice(8, 12)}-${hex2.slice(12, 16)}-${hex2.slice(16, 20)}-${hex2.slice(20, 32)}`;
}
function encodeExecuteRequest(request) {
  if (request.statements.length === 0) {
    throw new Error("execute statements must be non-empty");
  }
  const msg = new CapnpMessage();
  const root = msg.initRoot(4, 3);
  root.setText(0, request.operationId);
  root.setText(1, request.requestHash);
  root.setUint64(3, BigInt(request.deadlineUnixMs));
  const stmtPtrs = request.statements.some(isExecuteMany) ? 3 : 2;
  const stmts = root.initStructList(2, request.statements.length, 1, stmtPtrs);
  for (let i = 0; i < request.statements.length; i++) {
    writeStatement(stmts[i], request.statements[i], stmtPtrs);
  }
  return msg.finish();
}
function decodeExecuteRequest(bytes) {
  const reader = new CapnpReader(bytes);
  const root = reader.root(4, 3);
  const stmtStructs = root.getStructList(2, 1, 2);
  if (stmtStructs.length === 0) {
    throw new Error("execute statements must be non-empty");
  }
  return {
    operationId: root.getText(0),
    requestHash: root.getText(1),
    statements: stmtStructs.map(readStatement),
    deadlineUnixMs: Number(root.getUint64(3))
  };
}
function encodeExecuteReply(reply) {
  const msg = new CapnpMessage();
  const root = msg.initRoot(0, 3);
  writeExecuteReply(root, reply);
  return msg.finish();
}
function encodeExecuteResultReply(outcome) {
  const msg = new CapnpMessage();
  const root = msg.initRoot(1, 1);
  if ("ok" in outcome) {
    root.setUint16(0, 0);
    writeExecuteReply(root.initStruct(0, 0, 3), outcome.ok);
  } else {
    root.setUint16(0, 1);
    const err = root.initStruct(0, 0, 3);
    err.setText(0, outcome.err.code);
    err.setText(1, outcome.err.message);
    err.setText(2, outcome.err.details ?? "");
  }
  return msg.finish();
}
function decodeExecuteResultReply(bytes) {
  const root = new CapnpReader(bytes).root(1, 1);
  const disc = root.getUint16(0);
  if (disc === 0) {
    return readExecuteReply(root.getStruct(0, 0, 3));
  }
  if (disc === 1) {
    const err = root.getStruct(0, 0, 3);
    throw PluginError.fromWire(err.getText(0), err.getText(1), err.getText(2));
  }
  throw new Error("unknown ExecuteResultReply union member");
}
function encodeDbCapabilitiesReply(outcome) {
  return encodeMessage(DbCapabilitiesReplyCodec, "ok" in outcome ? { kind: "ok", value: outcome.ok } : {
    kind: "err",
    value: {
      code: outcome.err.code,
      message: outcome.err.message,
      details: outcome.err.details ?? ""
    }
  });
}
function decodeDbCapabilitiesReply(bytes) {
  const reply = decodeMessage(DbCapabilitiesReplyCodec, bytes);
  if (reply.kind === "ok") {
    return reply.value;
  }
  throw PluginError.fromWire(reply.value.code, reply.value.message, reply.value.details);
}
function statementResultToD1Result(stmt, timing) {
  const changes = stmt.rowsAffected;
  const durationMs = timing.dbExecutionUs / 1e3;
  const results = stmt.columns.length > 0 ? stmt.rows.map((row) => {
    const obj = {};
    for (let i = 0; i < stmt.columns.length; i++) {
      obj[stmt.columns[i].name] = row.values[i];
    }
    return obj;
  }) : null;
  return {
    success: true,
    results,
    meta: {
      duration: durationMs,
      changes,
      last_row_id: 0,
      changed_db: changes > 0,
      rows_read: stmt.rows.length,
      rows_written: changes
    }
  };
}
function executeReplyToD1Results(reply) {
  return reply.statements.map((stmt) => statementResultToD1Result(stmt, reply.timing));
}
function rowMapFromStatement(result) {
  if (result.rows.length === 0) {
    return null;
  }
  const row = {};
  for (let i = 0; i < result.columns.length; i++) {
    row[result.columns[i].name] = result.rows[0].values[i];
  }
  return row;
}
function columnValueFromRow(row, colName) {
  if (colName in row) {
    return row[colName];
  }
  const lower = colName.toLowerCase();
  for (const [name, value] of Object.entries(row)) {
    if (name.toLowerCase() === lower) {
      return value;
    }
  }
  throw new Error(`column ${colName} not found in first() result`);
}
function writeExecuteReply(root, reply) {
  root.setText(0, reply.operationId);
  const stmts = root.initStructList(1, reply.statements.length, 1, 2);
  for (let i = 0; i < reply.statements.length; i++) {
    writeStatementResult(stmts[i], reply.statements[i]);
  }
  const timing = root.initStruct(2, 2, 1);
  timing.setUint64(0, BigInt(reply.timing.attemptElapsedUs));
  timing.setUint64(1, BigInt(reply.timing.dbExecutionUs));
  timing.setText(0, reply.timing.dbTimingSource);
}
function readExecuteReply(root) {
  return {
    operationId: root.getText(0),
    statements: root.getStructList(1, 1, 2).map(readStatementResult),
    timing: (() => {
      const t = root.getStruct(2, 2, 1);
      return {
        attemptElapsedUs: Number(t.getUint64(0)),
        dbExecutionUs: Number(t.getUint64(1)),
        dbTimingSource: t.getText(0)
      };
    })()
  };
}
function writeStatementResult(s, stmt) {
  s.setUint64(0, BigInt(stmt.rowsAffected));
  const rows = s.initStructList(0, stmt.rows.length, 0, 1);
  for (let i = 0; i < stmt.rows.length; i++) {
    const cells = rows[i].initStructList(0, stmt.rows[i].values.length, 2, 1);
    for (let j = 0; j < stmt.rows[i].values.length; j++) {
      writeDbValue(cells[j], stmt.rows[i].values[j]);
    }
  }
  const cols = s.initStructList(1, stmt.columns.length, 1, 1);
  for (let i = 0; i < stmt.columns.length; i++) {
    cols[i].setText(0, stmt.columns[i].name);
    cols[i].setUint16(0, COL_TYPE_ORD[stmt.columns[i].dbType]);
  }
}
function readStatementResult(s) {
  const columns = s.getStructList(1, 1, 1).map((c) => {
    const ty = COL_TYPE_FROM[c.getUint16(0)];
    if (ty === void 0) {
      throw new Error("unknown DbType");
    }
    return { name: c.getText(0), dbType: ty };
  });
  const rows = s.getStructList(0, 0, 1).map((row) => ({
    values: row.getStructList(0, 2, 1).map(readDbValue)
  }));
  return {
    rows,
    columns,
    rowsAffected: Number(s.getUint64(0))
  };
}
function createDatabaseBinding(transport, options = {}) {
  let cachedLimits;
  const sessionLimits = () => {
    if (cachedLimits === void 0) {
      try {
        cachedLimits = transport.limits === void 0 ? Promise.resolve(null) : transport.limits().catch(() => null);
      } catch {
        cachedLimits = Promise.resolve(null);
      }
    }
    return cachedLimits;
  };
  const requestFor = async (batch, retry) => {
    if (!Array.isArray(batch) || batch.length === 0) {
      throw new Error("execute statements must be non-empty");
    }
    const request = await executeRequestFromBatch(batch, options, retry);
    const encoded = encodeExecuteRequest(request);
    const cap = tighterCap(options.maxRequestBytes ?? 0, (await sessionLimits())?.maxRequestBytes ?? 0);
    if (cap > 0 && encoded.byteLength > cap) {
      throw PluginError.limitExceeded({
        limit: "maxRequestBytes",
        cap,
        used: encoded.byteLength
      });
    }
    return request;
  };
  const openStreamed = async (request) => {
    if (transport.executeStreamed === void 0) {
      return void 0;
    }
    const caps = await sessionLimits();
    if (caps === null || !streamsResults(caps)) {
      return void 0;
    }
    let body;
    try {
      body = await transport.executeStreamed(request);
    } catch (err) {
      if (err instanceof PluginError && err.wireCode === "unsupported") {
        return void 0;
      }
      throw err;
    }
    const chunks = body instanceof Uint8Array ? (async function* one() {
      yield body;
    })() : streamChunks(body);
    return { chunks, caps };
  };
  const runExecute = async (batch, retry) => {
    const request = await requestFor(batch, retry);
    const streamed = await openStreamed(request);
    if (streamed === void 0) {
      return replyFor(request, await transport.execute(request));
    }
    const decoder = new ExecuteStreamDecoder(executeStreamLimits(streamed.caps));
    for await (const chunk of streamed.chunks) {
      decoder.push(chunk);
    }
    let reply;
    try {
      reply = decoder.finish();
    } catch (err) {
      if (err instanceof PluginError && err.wireCode === "unsupported") {
        return replyFor(request, await transport.execute(request));
      }
      throw err;
    }
    return replyFor(request, reply);
  };
  const inlineRows = async function* (request) {
    const reply = replyFor(request, await transport.execute(request));
    const result = reply.statements[0];
    if (result) {
      for (const row of result.rows) {
        yield rowMap(result.columns, row);
      }
    }
  };
  const iterateRows = async function* (batch, retry) {
    const request = await requestFor(batch, retry);
    const streamed = await openStreamed(request);
    if (streamed === void 0) {
      yield* inlineRows(request);
      return;
    }
    const decoder = new ExecuteStreamDecoder(executeStreamLimits(streamed.caps), {
      retainRows: false
    });
    const fallsBackInline = (err, yielded2) => !yielded2 && err instanceof PluginError && err.wireCode === "unsupported";
    let columns = [];
    let yielded = false;
    for await (const chunk of streamed.chunks) {
      let frames;
      try {
        frames = decoder.push(chunk);
      } catch (err) {
        if (fallsBackInline(err, yielded)) {
          yield* inlineRows(request);
          return;
        }
        throw err;
      }
      for (const frame2 of frames) {
        if (frame2.kind === "head") {
          checkReplyIdentity(request, frame2.value.operationId, frame2.value.statementCount);
        } else if (frame2.kind === "statement") {
          columns = frame2.value.columns;
        } else if (frame2.kind === "rows") {
          for (const row of frame2.value) {
            yielded = true;
            yield rowMap(columns, row);
          }
        }
      }
    }
    try {
      decoder.finish();
    } catch (err) {
      if (fallsBackInline(err, yielded)) {
        yield* inlineRows(request);
        return;
      }
      throw err;
    }
  };
  const binding = {
    prepare(sql) {
      return makePrepared(binding, sql, [], options.maxResultRows ?? 0, defaultIntent(options));
    },
    batch(statements, opts) {
      const typed = statements.map((s) => s._asTyped());
      return runExecute(typed, opts?.retry).then(executeReplyToD1Results);
    },
    exec(query, opts) {
      const queries = splitExecQueries(query);
      if (queries.length === 0) {
        return Promise.reject(new Error("exec query is empty"));
      }
      const prepared = queries.map((sql) => binding.prepare(sql));
      return binding.batch(prepared, opts).then((results) => ({
        count: results.length,
        duration: results.reduce((sum, r) => sum + r.meta.duration, 0)
      }));
    },
    execute(batch, opts) {
      return runExecute(batch, opts?.retry);
    },
    limits() {
      if (transport.limits === void 0) {
        return Promise.reject(PluginError.fromWire("unsupported", "GuestDatabase.limits is not available on this host"));
      }
      return sessionLimits().then(async (caps) => {
        if (caps !== null) {
          return caps;
        }
        const fetched = await transport.limits();
        cachedLimits = Promise.resolve(fetched);
        return fetched;
      });
    },
    async *chunk(statements, opts) {
      const explicit = opts?.maxStatements !== void 0 && opts.maxRequestBytes !== void 0;
      const caps = explicit ? null : await sessionLimits();
      const maxStatements = opts?.maxStatements ?? caps?.maxStatements ?? 0;
      const maxRequestBytes = opts?.maxRequestBytes ?? tighterCap(caps?.maxRequestBytes ?? 0, options.maxRequestBytes ?? 0);
      if (!explicit && maxStatements <= 0 && maxRequestBytes <= 0) {
        throw PluginError.fromWire("unsupported", "chunk needs the session limits (GuestDatabase.limits) or explicit maxStatements / maxRequestBytes");
      }
      const typed = statements.map((stmt) => stmt._asTyped());
      for (const indexes of chunkIndexes(typed, maxStatements, maxRequestBytes)) {
        yield indexes.map((i) => statements[i]);
      }
    },
    async writeChunks(statements, opts) {
      const from = opts.from ?? 0;
      const fail = (next2, err) => new WriteChunksError(next2, err instanceof PluginError ? err : PluginError.fromWire("internal", String(err)));
      const keyBytes = new TextEncoder().encode(opts.key).byteLength;
      if (keyBytes === 0 || keyBytes > MAX_WRITE_KEY_BYTES) {
        throw fail(from, PluginError.fromWire("invalid_params", `writeChunks key must be 1 to ${String(MAX_WRITE_KEY_BYTES)} bytes`));
      }
      if (!Number.isInteger(from) || from < 0 || from > statements.length) {
        throw fail(from, PluginError.fromWire("invalid_params", `writeChunks from ${String(from)} is not within the ${String(statements.length)} statements`));
      }
      const caps = {};
      if (opts.maxStatements !== void 0) {
        caps.maxStatements = opts.maxStatements;
      }
      if (opts.maxRequestBytes !== void 0) {
        caps.maxRequestBytes = opts.maxRequestBytes;
      }
      const batches = [];
      try {
        for await (const b of binding.chunk(statements.slice(from), caps)) {
          batches.push(b);
        }
      } catch (err) {
        throw fail(from, err);
      }
      let next = from;
      for (const b of batches) {
        try {
          if (opts.stop?.(next) === true) {
            return { next, done: false };
          }
          await binding.batch(b, {
            retry: { operationId: await writeChunksOperationId(opts.key, next), requestHash: "" }
          });
        } catch (err) {
          throw fail(next, err);
        }
        next += b.length;
      }
      return { next, done: true };
    }
  };
  binding._iterateRows = iterateRows;
  return binding;
}
function tighterCap(a, b) {
  if (a > 0 && b > 0) {
    return Math.min(a, b);
  }
  return a > 0 ? a : b;
}
function checkReplyIdentity(request, operationId, statementCount) {
  if (request.operationId !== "" && operationId !== request.operationId) {
    throw PluginError.fromWire("invalid_params", `reply answers operation ${operationId}, not ${request.operationId}`);
  }
  if (statementCount !== request.statements.length) {
    throw PluginError.fromWire("invalid_params", `reply carries ${statementCount} results for ${request.statements.length} statements`);
  }
}
function replyFor(request, reply) {
  checkReplyIdentity(request, reply.operationId, reply.statements.length);
  for (let i = 0; i < reply.statements.length; i++) {
    const maxRows = request.statements[i]?.maxRows ?? 0;
    const rows = reply.statements[i]?.rows.length ?? 0;
    if (maxRows > 0 && rows > maxRows) {
      throw PluginError.fromWire("invalid_params", `reply carries ${rows} rows for statement ${i}, which asked for at most ${maxRows}`);
    }
  }
  return reply;
}
function rowMap(columns, row) {
  const out = {};
  for (let i = 0; i < columns.length; i++) {
    const value = row.values[i];
    if (value !== void 0) {
      out[columns[i].name] = value;
    }
  }
  return out;
}
function chunkIndexes(typed, maxStatements, maxRequestBytes) {
  if (typed.length === 0) {
    return [];
  }
  const base = encodeExecuteRequest({
    operationId: RETRY_ID_PLACEHOLDER,
    requestHash: RETRY_HASH_PLACEHOLDER,
    statements: [PROBE_STATEMENT],
    deadlineUnixMs: 0
  }).byteLength - PROBE_STATEMENT_BYTES;
  const sizes = typed.map((stmt) => encodeExecuteRequest({
    operationId: "",
    requestHash: "",
    statements: [PROBE_STATEMENT, stmt],
    deadlineUnixMs: 0
  }).byteLength - PROBE_REQUEST_BYTES);
  const fits = (run2) => maxRequestBytes <= 0 || encodeExecuteRequest({
    operationId: RETRY_ID_PLACEHOLDER,
    requestHash: RETRY_HASH_PLACEHOLDER,
    statements: run2.map((i) => typed[i]),
    deadlineUnixMs: 0
  }).byteLength <= maxRequestBytes;
  const out = [];
  const emit = (run2) => {
    if (run2.length <= 1 || fits(run2)) {
      out.push(run2);
      return;
    }
    const half = Math.ceil(run2.length / 2);
    emit(run2.slice(0, half));
    emit(run2.slice(half));
  };
  let run = [];
  let bytes = base;
  for (let i = 0; i < typed.length; i++) {
    const size = sizes[i];
    const overStatements = maxStatements > 0 && run.length >= maxStatements;
    const overBytes = maxRequestBytes > 0 && run.length > 0 && bytes + size > maxRequestBytes;
    if (overStatements || overBytes) {
      emit(run);
      run = [];
      bytes = base;
    }
    run.push(i);
    bytes += size;
  }
  if (run.length > 0) {
    emit(run);
  }
  return out;
}
var RETRY_ID_PLACEHOLDER = "00000000-0000-4000-8000-000000000000";
var RETRY_HASH_PLACEHOLDER = "0".repeat(64);
var PROBE_STATEMENT = {
  sql: "",
  parameters: [],
  kind: "select",
  maxRows: 0,
  resultSelection: "rows"
};
var PROBE_REQUEST_BYTES = encodeExecuteRequest({
  operationId: "",
  requestHash: "",
  statements: [PROBE_STATEMENT],
  deadlineUnixMs: 0
}).byteLength;
var PROBE_STATEMENT_BYTES = encodeExecuteRequest({
  operationId: "",
  requestHash: "",
  statements: [PROBE_STATEMENT, PROBE_STATEMENT],
  deadlineUnixMs: 0
}).byteLength - PROBE_REQUEST_BYTES;
function defaultIntent(options) {
  return {
    resultSelection: "rows",
    maxRows: options.maxResultRows ?? 0
  };
}
function makePrepared(binding, sql, parameters, defaultAllRows, intent, sets) {
  const stmt = {
    _intent: intent,
    bind(...values) {
      return makePrepared(binding, sql, values, defaultAllRows, intent);
    },
    bindEach(rows) {
      if (rows.length === 0) {
        throw PluginError.fromWire("invalid_params", "bindEach needs at least one row");
      }
      return makePrepared(binding, sql, [], defaultAllRows, intent, rows.map((row) => [...row]));
    },
    asRun() {
      return makePrepared(binding, sql, parameters, defaultAllRows, { resultSelection: "affectedRows", maxRows: 0 }, sets);
    },
    asFirst() {
      return makePrepared(binding, sql, parameters, defaultAllRows, { resultSelection: "rows", maxRows: 1 }, sets);
    },
    asAll() {
      return makePrepared(binding, sql, parameters, defaultAllRows, { resultSelection: "rows", maxRows: defaultAllRows }, sets);
    },
    run(options) {
      return binding.execute([this.asAll()._asTyped()], options).then((reply) => statementResultToD1Result(reply.statements[0], reply.timing));
    },
    first(colName, options) {
      return binding.execute([this.asFirst()._asTyped()], options).then((reply) => {
        const result = reply.statements[0];
        if (!result) {
          return null;
        }
        const row = rowMapFromStatement(result);
        if (row === null) {
          return null;
        }
        if (colName !== void 0) {
          return columnValueFromRow(row, colName);
        }
        return row;
      });
    },
    raw(options) {
      return binding.execute([this.asAll()._asTyped()], options).then((reply) => {
        const result = reply.statements[0];
        if (!result) {
          return [];
        }
        return result.rows.map((row) => row.values);
      });
    },
    all(options) {
      return binding.execute([this.asAll()._asTyped()], options).then((reply) => statementResultToD1Result(reply.statements[0], reply.timing));
    },
    iterate(options) {
      const typed = [this.asAll()._asTyped()];
      const streamedRows = binding._iterateRows;
      if (streamedRows !== void 0) {
        return streamedRows(typed, options?.retry);
      }
      return (async function* inline() {
        const reply = await binding.execute(typed, options);
        const result = reply.statements[0];
        if (result) {
          for (const row of result.rows) {
            yield rowMap(result.columns, row);
          }
        }
      })();
    },
    _asTyped() {
      const used = intent ?? defaultIntent({ maxResultRows: defaultAllRows });
      const typed = {
        sql,
        parameters,
        kind: used.resultSelection === "affectedRows" || used.resultSelection === "discard" ? "execute" : guestStatementKind(sql),
        maxRows: used.maxRows,
        resultSelection: used.resultSelection
      };
      if (sets !== void 0) {
        typed.parameterSets = sets;
      }
      return typed;
    }
  };
  return stmt;
}
async function executeRequestFromBatch(batch, options, retry) {
  const token = retry ?? options.retry;
  return {
    operationId: token?.operationId ?? options.operationId ?? newOperationId(),
    requestHash: token?.requestHash ?? options.requestHash ?? "",
    statements: batch,
    deadlineUnixMs: options.deadlineUnixMs ?? 0
  };
}
async function canonicalExecuteRequestHash(request) {
  const canonical = {
    ...request,
    operationId: "",
    requestHash: "",
    deadlineUnixMs: 0
  };
  const bytes = new Uint8Array(encodeExecuteRequest(canonical));
  if (globalThis.crypto?.subtle) {
    const digest = await globalThis.crypto.subtle.digest("SHA-256", bytes);
    return hexBytes(new Uint8Array(digest));
  }
  const { createHash } = await import("node:crypto");
  return createHash("sha256").update(bytes).digest("hex");
}
function hexBytes(bytes) {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
function newOperationId() {
  if (typeof globalThis.crypto?.randomUUID === "function") {
    return globalThis.crypto.randomUUID();
  }
  return `op-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}
function isExecuteMany(stmt) {
  return (stmt.parameterSets?.length ?? 0) > 0;
}
function writeStatement(s, stmt, pointerWords) {
  s.setText(0, stmt.sql);
  s.setUint16(0, KIND_ORD[stmt.kind]);
  s.setUint16(1, SELECT_ORD[stmt.resultSelection]);
  s.setUint32(1, stmt.maxRows);
  const params = s.initStructList(1, stmt.parameters.length, 2, 1);
  for (let i = 0; i < stmt.parameters.length; i++) {
    writeDbValue(params[i], stmt.parameters[i]);
  }
  const sets = stmt.parameterSets ?? [];
  if (pointerWords > 2 && sets.length > 0) {
    const setStructs = s.initStructList(2, sets.length, 0, 1);
    for (let i = 0; i < sets.length; i++) {
      const set = sets[i];
      const values = setStructs[i].initStructList(0, set.length, 2, 1);
      for (let j = 0; j < set.length; j++) {
        writeDbValue(values[j], set[j]);
      }
    }
  }
}
function readStatement(s) {
  const kind = KIND_FROM[s.getUint16(0)];
  const selectionRaw = s.getUint16(1);
  const selection = SELECT_FROM[selectionRaw] ?? "rows";
  if (kind === void 0) {
    throw new Error("unknown DbStatementKind");
  }
  const stmt = {
    sql: s.getText(0),
    parameters: s.getStructList(1, 2, 1).map(readDbValue),
    kind,
    maxRows: s.getUint32(1),
    resultSelection: selection
  };
  const sets = s.getStructList(2, 0, 1).map((set) => set.getStructList(0, 2, 1).map(readDbValue));
  if (sets.length > 0) {
    stmt.parameterSets = sets;
  }
  return stmt;
}

// dist/db-adapter.js
var GUEST_RECEIPT_WRAP_PREFIX = 1;
var GUEST_RECEIPT_PRIOR_INDEX = 0;
var GUEST_RECEIPT_STUB_SUFFIX = 1;
var GUEST_REPLAY_PAYLOAD_MAX_BYTES = 65536;
var GUEST_READ_ONLY_REPLAY_PAYLOAD = '{"readOnly":true}';
var GUEST_RECEIPT_RESULT_LOST = "guest receipt committed without payload; original response lost";
var GUEST_RECEIPT_CLAIM_LOST = "guest receipt claimed by a concurrent attempt; retry to replay it";
var STREAM_FRAME_TARGET_BYTES = 64 * 1024;
var STATUS_CLAIMED = "claimed";
var FINALIZE_SQL = "UPDATE bookclerk_receipts SET payload = ?, status = 'ok' WHERE operation_id = ? AND status IN ('claimed', 'applied')";
async function executeAdapterBatch(request, begin, options) {
  return inTransaction(begin, (txn) => runAdapterBatch(request, txn, options));
}
function streamsIncrementally(request) {
  return request.receipt.guestLen === 0 && (request.locks ?? []).length === 0 && request.statements.length > 0 && request.statements.every((s) => s.kind === "select" && s.resultSelection === "rows");
}
async function executeAdapterBatchStreamed(request, begin, options) {
  if (streamsIncrementally(request)) {
    const small = await readWithin(readBatchFrames(request, begin, options), MAX_SCALAR_BYTES);
    return small ?? (() => streamReadBatch(request, begin, options));
  }
  return inTransaction(begin, async (txn) => {
    const reply = await runAdapterBatch(request, txn, options);
    const frames = encodeExecuteStream(reply, STREAM_FRAME_TARGET_BYTES);
    decodeExecuteStream(frames, options.limits);
    requireReplyWithinBudget(reply, options.limits);
    return frames;
  });
}
async function readWithin(chunks, maxBytes) {
  const parts = [];
  let total = 0;
  for await (const part of chunks) {
    total += part.byteLength;
    if (total > maxBytes)
      return void 0;
    parts.push(part);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.byteLength;
  }
  return out;
}
function streamReadBatch(request, begin, options) {
  return framesStream(readBatchFrames(request, begin, options));
}
async function* readBatchFrames(request, begin, options) {
  const started = Date.now();
  const { limits } = options;
  let txn;
  let finished = false;
  let sent = 0;
  const counted = (part, header = 0) => {
    sent += Math.max(0, part.byteLength - header);
    if (limits.maxBytes > 0 && sent > limits.maxBytes) {
      throw PluginError.limitExceeded({
        limit: limits.bytesLimit,
        cap: limits.maxBytes,
        used: sent
      });
    }
    return part;
  };
  try {
    yield counted(frame({
      kind: "head",
      value: { operationId: request.operationId, statementCount: request.statements.length }
    }));
    txn = await begin();
    for (const [index, statement] of request.statements.entries()) {
      const result = txn.stream ? await txn.stream(statement) : await statementCursor(txn.run(statement));
      yield counted(frame({ kind: "statement", value: { index, columns: result.columns, rowsAffected: 0 } }));
      let rows = 0;
      for await (const page of result.rows) {
        rows += page.length;
        if (limits.maxRows > 0 && rows > limits.maxRows) {
          throw PluginError.limitExceeded({
            limit: limits.rowsLimit,
            cap: limits.maxRows,
            used: rows
          });
        }
        for (const row of page) {
          if (row.values.length !== result.columns.length) {
            throw PluginError.fromWire("invalid_params", `statement ${index} row has ${row.values.length} cells for ${result.columns.length} columns`);
          }
          row.values.forEach(validateCell);
        }
        for (const part of rowsFrames(page))
          yield counted(part, ROWS_FRAME_HEADER_BYTES);
      }
    }
    const elapsed = Math.max(0, Date.now() - started) * 1e3;
    const end = frame({
      kind: "end",
      value: {
        attemptElapsedUs: elapsed,
        dbExecutionUs: elapsed,
        dbTimingSource: options.timingSource
      }
    });
    await txn.commit();
    finished = true;
    yield end;
  } catch (err) {
    yield frame({ kind: "err", value: settledFailure(err) });
  } finally {
    if (txn && !finished) {
      try {
        await txn.rollback();
      } catch {
      }
    }
  }
}
async function statementCursor(result) {
  const done = await result;
  return {
    columns: done.columns,
    rows: (async function* () {
      yield done.rows;
    })()
  };
}
function rowsFrames(rows) {
  const parts = [];
  const push = (part) => {
    parts.push(part);
  };
  let start = 0;
  let size = 0;
  rows.forEach((row, i) => {
    const estimate = rowSizeEstimate(row);
    if (size > 0 && size + estimate > STREAM_FRAME_TARGET_BYTES) {
      pushRowsFrames(push, rows.slice(start, i));
      start = i;
      size = 0;
    }
    size += estimate;
  });
  pushRowsFrames(push, rows.slice(start));
  return parts;
}
function framesStream(chunks) {
  return new ReadableStream({
    type: "bytes",
    async pull(controller) {
      for (; ; ) {
        const next = await chunks.next();
        if (next.done) {
          controller.close();
          controller.byobRequest?.respond(0);
          return;
        }
        if (next.value.byteLength > 0) {
          controller.enqueue(new Uint8Array(next.value));
          return;
        }
      }
    },
    async cancel() {
      await chunks.return?.(void 0);
    }
  });
}
function requireReplyWithinBudget(reply, limits) {
  if (limits.maxBytes === 0) {
    return;
  }
  const used = encodeExecuteReply(reply).length;
  if (used > limits.maxBytes) {
    throw PluginError.limitExceeded({ limit: limits.bytesLimit, cap: limits.maxBytes, used });
  }
}
async function inTransaction(begin, body) {
  const txn = await begin();
  let result;
  try {
    result = await body(txn);
    await txn.commit();
  } catch (err) {
    try {
      await txn.rollback();
    } catch {
    }
    throw err;
  }
  return result;
}
async function runAdapterBatch(request, txn, options) {
  const started = Date.now();
  const total = request.statements.length;
  const guestLen = request.receipt.guestLen;
  const guestHash = request.receipt.guestHash;
  const statements = [];
  const locks = request.locks ?? [];
  if (locks.length > 0) {
    if (txn.lock === void 0) {
      throw PluginError.fromWire("unsupported", "this adapter takes no transaction locks (AdapterTransaction.lock)");
    }
    await txn.lock(locks);
  }
  const skipLocked = new Set(request.skipLockedStatements ?? []);
  for (const [index, statement] of request.statements.entries()) {
    const runClaim = skipLocked.has(index) ? txn.runSkipLocked : void 0;
    statements.push(await (runClaim !== void 0 ? runClaim.call(txn, statement) : runStatement(txn, statement)));
    if (guestLen > 0 && shouldSkipRemainingGuestWork(statements, total, guestHash)) {
      while (statements.length < total) {
        statements.push(affected(0));
      }
      break;
    }
  }
  const timing = () => {
    const elapsed = Math.max(0, Date.now() - started) * 1e3;
    return {
      attemptElapsedUs: elapsed,
      dbExecutionUs: elapsed,
      dbTimingSource: options.timingSource
    };
  };
  for (const result of statements) {
    for (const row of result.rows) {
      row.values.forEach(validateCell);
    }
  }
  if (guestLen > 0) {
    const prior = statements[GUEST_RECEIPT_PRIOR_INDEX];
    const stub = statements[statements.length - 1];
    if (prior !== void 0 && prior.rows.length === 0 && stub?.rowsAffected === 0) {
      throw PluginError.fromWire("unavailable", GUEST_RECEIPT_CLAIM_LOST);
    }
    const partial = {
      operationId: request.operationId,
      statements,
      timing: timing()
    };
    const readOnly = guestBatchIsReadOnly(request.statements, guestLen);
    for (const statement of guestReceiptFinalizeStatements(partial, guestLen, guestHash, readOnly)) {
      await txn.run(statement);
    }
  }
  return { operationId: request.operationId, statements, timing: timing() };
}
async function runStatement(txn, statement) {
  const sets = statement.parameterSets ?? [];
  if (sets.length === 0) {
    return txn.run(statement);
  }
  const checkRows = (rows) => {
    if (statement.maxRows > 0 && rows > statement.maxRows) {
      throw PluginError.limitExceeded({
        limit: "maxResultRows",
        cap: statement.maxRows,
        used: rows
      });
    }
  };
  if (txn.runMany !== void 0) {
    const result = await txn.runMany(statement);
    checkRows(result.rows.length);
    return result;
  }
  const folded = { rows: [], columns: [], rowsAffected: 0 };
  for (const set of sets) {
    const result = await txn.run({ ...statement, parameters: set.values, parameterSets: [] });
    folded.rowsAffected += result.rowsAffected;
    if (folded.columns.length === 0) {
      folded.columns = result.columns;
    }
    folded.rows.push(...result.rows);
    checkRows(folded.rows.length);
  }
  return folded;
}
function guestBatchIsReadOnly(statements, guestLen) {
  const end = GUEST_RECEIPT_WRAP_PREFIX + guestLen;
  if (guestLen === 0 || end > statements.length) {
    return false;
  }
  return statements.slice(GUEST_RECEIPT_WRAP_PREFIX, end).every((s) => s.kind === "select");
}
function guestReceiptFinalizeStatements(partial, guestLen, guestHash, readOnly) {
  const expected = GUEST_RECEIPT_WRAP_PREFIX + guestLen + GUEST_RECEIPT_STUB_SUFFIX;
  if (partial.statements.length !== expected) {
    throw PluginError.fromWire("internal", `guest atomic receipt wrap returned ${partial.statements.length} statements; expected ${expected}`);
  }
  const prior = partial.statements[GUEST_RECEIPT_PRIOR_INDEX];
  const priorHash = prior ? receiptHash(prior) : void 0;
  if (prior && priorHash !== void 0) {
    if (priorHash !== guestHash) {
      return [];
    }
    if (receiptText(prior, "payload", 3) !== void 0) {
      return [];
    }
    const claimed = receiptText(prior, "status", 2) === STATUS_CLAIMED;
    const stubAffected = partial.statements[partial.statements.length - 1]?.rowsAffected ?? 0;
    if (!claimed && stubAffected === 0) {
      throw PluginError.fromWire("unavailable", GUEST_RECEIPT_RESULT_LOST);
    }
    if (claimed && stubAffected === 0) {
      return [];
    }
  }
  const payload = readOnly ? GUEST_READ_ONLY_REPLAY_PAYLOAD : guestReplayPayload({
    operationId: partial.operationId,
    statements: partial.statements.slice(GUEST_RECEIPT_WRAP_PREFIX, GUEST_RECEIPT_WRAP_PREFIX + guestLen),
    timing: partial.timing
  });
  return [
    {
      sql: FINALIZE_SQL,
      parameters: [
        { kind: "text", value: payload },
        { kind: "text", value: partial.operationId }
      ],
      kind: "execute",
      maxRows: 0,
      resultSelection: "affectedRows"
    }
  ];
}
function shouldSkipRemainingGuestWork(results, total, guestHash) {
  if (results.length !== GUEST_RECEIPT_WRAP_PREFIX || total <= GUEST_RECEIPT_WRAP_PREFIX) {
    return false;
  }
  const prior = results[GUEST_RECEIPT_PRIOR_INDEX];
  const priorHash = prior ? receiptHash(prior) : void 0;
  if (!prior || priorHash === void 0) {
    return false;
  }
  const sameHash = priorHash === guestHash;
  const resumesClaim = sameHash && receiptText(prior, "status", 2) === STATUS_CLAIMED;
  const readOnlyReplay = sameHash && receiptText(prior, "payload", 3) === GUEST_READ_ONLY_REPLAY_PAYLOAD;
  return !resumesClaim && !readOnlyReplay;
}
function guestReplayPayload(reply) {
  const statements = reply.statements.map(statementJson).join(",");
  const t = reply.timing;
  const text2 = `{"operation_id":${JSON.stringify(reply.operationId)},"statements":[${statements}],"timing":{"attemptElapsedUs":${uint(t.attemptElapsedUs)},"dbExecutionUs":${uint(t.dbExecutionUs)},"dbTimingSource":${JSON.stringify(t.dbTimingSource)}}}`;
  const bytes = new TextEncoder().encode(text2).byteLength;
  if (bytes > GUEST_REPLAY_PAYLOAD_MAX_BYTES) {
    throw PluginError.fromWire("internal", `guest replay payload is ${bytes} bytes; max is ${GUEST_REPLAY_PAYLOAD_MAX_BYTES}`);
  }
  return text2;
}
function encodeExecuteStream(reply, frameTargetBytes = STREAM_FRAME_TARGET_BYTES, maxBytes = Number.POSITIVE_INFINITY) {
  const parts = [];
  let total = 0;
  const push = (part) => {
    total += part.byteLength;
    if (total > maxBytes) {
      throw PluginError.limitExceeded({ limit: "maxScalarBytes", cap: maxBytes, used: total });
    }
    parts.push(part);
  };
  push(frame({
    kind: "head",
    value: { operationId: reply.operationId, statementCount: reply.statements.length }
  }));
  reply.statements.forEach((stmt, index) => {
    push(frame({
      kind: "statement",
      value: { index, columns: stmt.columns, rowsAffected: stmt.rowsAffected }
    }));
    let start = 0;
    let size = 0;
    stmt.rows.forEach((row, i) => {
      const estimate = rowSizeEstimate(row);
      if (size > 0 && size + estimate > frameTargetBytes) {
        pushRowsFrames(push, stmt.rows.slice(start, i));
        start = i;
        size = 0;
      }
      size += estimate;
    });
    pushRowsFrames(push, stmt.rows.slice(start));
  });
  push(frame({ kind: "end", value: reply.timing }));
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.byteLength;
  }
  return out;
}
function pushRowsFrames(push, rows) {
  if (rows.length === 0) {
    return;
  }
  const encoded = frame({ kind: "rows", value: rows });
  if (encoded.byteLength > MAX_SCALAR_BYTES && rows.length > 1) {
    const mid = Math.floor(rows.length / 2);
    pushRowsFrames(push, rows.slice(0, mid));
    pushRowsFrames(push, rows.slice(mid));
    return;
  }
  push(encoded);
}
function frame(value) {
  return encodeMessage(ExecuteStreamFrameCodec, value);
}
var ROWS_FRAME_HEADER_BYTES = frame({ kind: "rows", value: [] }).byteLength;
function rowSizeEstimate(row) {
  let size = 16;
  for (const value of row.values) {
    if (value.kind === "text") {
      size += new TextEncoder().encode(value.value).byteLength + 24;
    } else if (value.kind === "bytes") {
      size += value.value.byteLength + 24;
    } else {
      size += 24;
    }
  }
  return size;
}
function receiptHash(prior) {
  const cell = receiptCell(prior, "request_hash", 1);
  return cell?.kind === "text" ? cell.value : void 0;
}
function receiptText(prior, column, fallback) {
  const cell = receiptCell(prior, column, fallback);
  return cell?.kind === "text" && cell.value !== "" ? cell.value : void 0;
}
function receiptCell(prior, column, fallback) {
  const row = prior.rows[0];
  if (!row) {
    return void 0;
  }
  const named2 = prior.columns.findIndex((c) => c.name.toLowerCase() === column);
  return row.values[named2 >= 0 ? named2 : fallback];
}
function affected(n) {
  return { rows: [], columns: [], rowsAffected: n };
}
function statementJson(stmt) {
  const rows = stmt.rows.map((row) => `{"values":[${row.values.map(valueJson).join(",")}]}`);
  const columns = stmt.columns.map(columnJson);
  return `{"rows":[${rows.join(",")}],"columns":[${columns.join(",")}],"rowsAffected":${uint(stmt.rowsAffected)}}`;
}
function columnJson(column) {
  return `{"name":${JSON.stringify(column.name)},"dbType":${JSON.stringify(column.dbType)}}`;
}
function valueJson(value) {
  switch (value.kind) {
    case "null":
      return `{"kind":"null","value":${JSON.stringify(value.value)}}`;
    case "boolean":
      return `{"kind":"boolean","value":${value.value ? "true" : "false"}}`;
    case "int64":
      return `{"kind":"int64","value":${BigInt(value.value).toString()}}`;
    case "float64":
      if (!Number.isFinite(value.value)) {
        throw PluginError.fromWire("internal", "guest replay payload has a non-finite float");
      }
      return `{"kind":"float64","value":${Object.is(value.value, -0) ? "-0.0" : JSON.stringify(value.value)}}`;
    case "text":
      return `{"kind":"text","value":${JSON.stringify(value.value)}}`;
    case "bytes":
      return `{"kind":"bytes","value":[${Array.from(value.value).join(",")}]}`;
  }
}
function uint(n) {
  if (!Number.isSafeInteger(n) || n < 0) {
    throw PluginError.fromWire("internal", `guest replay payload counter ${n} is not a u64`);
  }
  return String(n);
}

// dist/db-stream-reply.js
function prepareStreamedFrames(value) {
  if (value instanceof Uint8Array) {
    if (value.byteLength <= MAX_SCALAR_BYTES)
      return value;
    const bytes = value;
    const [ref] = registerFetchReply([{ open: () => bytes, startOffset: 0 }], void 0, void 0, true);
    if (!ref)
      throw PluginError.fromWire("internal", "no streamed frames registered");
    return { fetchStream: ref.id, pinned: true };
  }
  if (typeof value === "function") {
    const make = value;
    return { fetchStream: registerFetchStream(async () => bodyOf(await make()), 0).id };
  }
  throw PluginError.fromWire("internal", "executeStreamed must return a Uint8Array of frames or a function that makes them");
}
function adoptStreamedFrames(crossed, open, release) {
  if (crossed instanceof Uint8Array)
    return crossed;
  const marker = crossed;
  const id = marker?.fetchStream;
  if (typeof id !== "string" || !id) {
    throw PluginError.fromWire("internal", "executeStreamed must return a Uint8Array of frames or a function that makes them");
  }
  let refs;
  try {
    refs = registerFetchReply([{ open: () => open(id), startOffset: 0, remoteId: id }], release, /* @__PURE__ */ new Set([id]), marker?.pinned === true);
  } catch (err) {
    if (release)
      void release([id]).catch(() => void 0);
    throw err;
  }
  const [ref] = refs;
  if (!ref)
    throw PluginError.fromWire("internal", "no streamed frames registered");
  return ref;
}
function bodyOf(source) {
  if (source instanceof Uint8Array || source instanceof ReadableStream)
    return source;
  if (source && typeof source[Symbol.asyncIterator] === "function") {
    return framesStream(source[Symbol.asyncIterator]());
  }
  throw PluginError.fromWire("internal", "streamed frames must be a ReadableStream, an async iterable or a Uint8Array");
}

// dist/plugin.js
import { WorkerEntrypoint, RpcTarget } from "cloudflare:workers";

// dist/activity.js
var ACTIVITY_METHODS = [
  "list",
  "change",
  "patrons",
  "linkUrl",
  "linked",
  "unlink",
  "redeemCode"
];
function activityTransport(post) {
  return {
    list: (query) => post("/activity/list", query),
    change: (edit) => post("/activity/change", edit),
    patrons: (params) => post("/patrons/list", params),
    linkUrl: (params) => post("/patrons/link", params),
    linked: (externalId) => post("/patrons/linked", { externalId }),
    unlink: (externalId) => post("/patrons/unlink", { externalId }),
    redeemCode: (params) => post("/patrons/redeem", params)
  };
}
function activityBinding(call3, scopes) {
  const lister = (kind) => async (options = {}) => {
    const page = await call3("list", { ...options, kind });
    const entries = page.entries.filter((entry) => entry.kind === kind).map((entry) => entry.value);
    return page.cursor ? { entries, cursor: page.cursor } : { entries };
  };
  const change = async (patronId, change2) => {
    const edit = { patronId, change: change2 };
    return (await call3("change", edit)).outcome;
  };
  const changer = (kind) => ({ patronId, ...value }) => change(patronId, { kind, value });
  const approved = (area) => scopes.includes(`activity.${area}:read`) || scopes.includes(`activity.${area}:write`);
  const binding = {};
  if (approved("wishlist")) {
    binding.wishlist = Object.freeze({
      list: lister("wish"),
      add: changer("addWish"),
      remove: ({ patronId, book }) => change(patronId, { kind: "removeWish", value: book })
    });
  }
  if (approved("follows")) {
    binding.follows = Object.freeze({
      list: lister("follow"),
      add: changer("addFollow"),
      remove: changer("removeFollow")
    });
  }
  if (approved("progress")) {
    binding.progress = Object.freeze({
      list: lister("progress"),
      listStatuses: lister("readingStatus"),
      setPosition: changer("setPosition"),
      setFinished: changer("setFinished"),
      setStatus: changer("setReadingStatus")
    });
  }
  if (approved("ratings")) {
    binding.ratings = Object.freeze({
      list: lister("rating"),
      save: changer("setRating"),
      remove: changer("removeRating")
    });
  }
  if (approved("reviews")) {
    binding.reviews = Object.freeze({
      list: lister("review"),
      save: changer("setReview"),
      remove: changer("removeReview")
    });
  }
  return Object.keys(binding).length > 0 ? Object.freeze(binding) : void 0;
}
function patronsBinding(call3, scopes) {
  if (!scopes.includes("patrons:read") && !scopes.includes("patrons:write"))
    return void 0;
  return Object.freeze({
    list: async (params = {}) => await call3("patrons", params),
    linkUrl: async (params) => await call3("linkUrl", params),
    linked: async (externalId) => (await call3("linked", externalId)).patronId || void 0,
    unlink: async (externalId) => {
      await call3("unlink", externalId);
    },
    redeemCode: async (params) => (await call3("redeemCode", params)).patronId || void 0
  });
}

// dist/library.js
var LIBRARY_METHODS = [
  "books",
  "book",
  "names",
  "downloads",
  "requestDownload",
  "holdings",
  "stores",
  "shelves",
  "shelf",
  "fingerprints",
  "fingerprint",
  "listings"
];
function fromBase64(text2) {
  return Uint8Array.from(atob(text2), (character2) => character2.charCodeAt(0));
}
function libraryTransport(post) {
  return {
    books: (search) => post("/library/search", search),
    book: (lookup) => post("/library/get", lookup),
    names: (query) => post("/library/names", query),
    downloads: (query) => post("/library/downloads", query),
    requestDownload: (ask) => post("/library/request", ask),
    holdings: (query) => post("/library/holdings", query),
    stores: (search) => post("/discover/search", search),
    shelves: (patronId) => post("/discover/shelves", { patronId }),
    shelf: (query) => post("/discover/shelf", query),
    fingerprints: (query) => post("/library/fingerprints", query),
    listings: (query) => post("/library/listings", query),
    fingerprint: async (read) => {
      const answer = await post("/library/fingerprint", read);
      return { bytes: fromBase64(answer.bytes ?? ""), size: answer.size };
    }
  };
}
function libraryBinding(call3, scopes) {
  const binding = {};
  if (scopes.includes("library.books:read")) {
    binding.books = Object.freeze({
      search: async (search = {}) => await call3("books", search),
      get: async (lookup) => await call3("book", lookup),
      names: async (query) => await call3("names", query)
    });
  }
  if (scopes.includes("library.downloads:read") || scopes.includes("library.downloads:write")) {
    binding.downloads = Object.freeze({
      list: async (query = {}) => await call3("downloads", { ...query, state: query.state ?? "all" }),
      request: async (ask) => (await call3("requestDownload", ask)).outcome
    });
  }
  if (scopes.includes("library.holdings:read")) {
    binding.holdings = Object.freeze({
      list: async (query = {}) => await call3("holdings", query)
    });
  }
  if (scopes.includes("library.fingerprints:read")) {
    binding.fingerprints = Object.freeze({
      list: async (query = {}) => await call3("fingerprints", query),
      get: async (read) => await call3("fingerprint", { ...read, offset: read.offset ?? 0 })
    });
  }
  if (scopes.includes("library.listings:read")) {
    binding.listings = Object.freeze({
      list: async (query = {}) => await call3("listings", query)
    });
  }
  return Object.keys(binding).length > 0 ? Object.freeze(binding) : void 0;
}
function discoverBinding(call3, scopes) {
  const binding = {};
  if (scopes.includes("discover.search:read")) {
    binding.search = async (search) => await call3("stores", search);
  }
  if (scopes.includes("discover.shelves:read")) {
    binding.shelves = Object.freeze({
      list: async (patronId) => (await call3("shelves", patronId)).shelves,
      get: async (query) => await call3("shelf", query)
    });
  }
  return Object.keys(binding).length > 0 ? Object.freeze(binding) : void 0;
}

// dist/metrics-datasets.js
var METRICS_WRITE_CHUNK_BYTES = 1024 * 1024;
var METRICS_DATASET_METHODS = ["writeDataPoints"];
var UTF82 = new TextEncoder();
function bytesOf(value) {
  return value instanceof ArrayBuffer ? new Uint8Array(value) : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
}
function base64(bytes) {
  let text2 = "";
  for (let i = 0; i < bytes.length; i += 32768) {
    text2 += String.fromCharCode(...bytes.subarray(i, i + 32768));
  }
  return btoa(text2);
}
function wireValue(value, what, at) {
  if (value === null || value === void 0)
    return [null, 0];
  if (typeof value === "string")
    return [value, UTF82.encode(value).length];
  if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) {
    const bytes = bytesOf(value);
    return [{ b64: base64(bytes) }, bytes.length];
  }
  throw PluginError.fromWire("invalid_params", `${what}${at} must be a string, an ArrayBuffer or null`);
}
function wireDataPoint(point) {
  const input = point ?? {};
  const blobs = input.blobs ?? [];
  const doubles = input.doubles ?? [];
  const indexes = input.indexes ?? [];
  if (!Array.isArray(blobs) || !Array.isArray(doubles) || !Array.isArray(indexes)) {
    throw PluginError.fromWire("invalid_params", "blobs, doubles and indexes must be arrays");
  }
  if (blobs.length > MAX_DATA_POINT_BLOBS) {
    throw PluginError.fromWire("invalid_params", `a data point has ${blobs.length} blobs; max is ${MAX_DATA_POINT_BLOBS}`);
  }
  if (doubles.length > MAX_DATA_POINT_DOUBLES) {
    throw PluginError.fromWire("invalid_params", `a data point has ${doubles.length} doubles; max is ${MAX_DATA_POINT_DOUBLES}`);
  }
  if (indexes.length > MAX_DATA_POINT_INDEXES) {
    throw PluginError.fromWire("invalid_params", `a data point has ${indexes.length} indexes; max is ${MAX_DATA_POINT_INDEXES}`);
  }
  doubles.forEach((value, at) => {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw PluginError.fromWire("invalid_params", `double${at + 1} must be a finite number`);
    }
  });
  let blobBytes = 0;
  const wireBlobs = blobs.map((value, at) => {
    const [wire, size] = wireValue(value, "blob", at + 1);
    blobBytes += size;
    return wire;
  });
  if (blobBytes > MAX_DATA_POINT_BLOB_BYTES) {
    throw PluginError.fromWire("invalid_params", `a data point's blobs are ${blobBytes} bytes; max is ${MAX_DATA_POINT_BLOB_BYTES}`);
  }
  const wireIndexes = indexes.map((value, at) => {
    const [wire, size] = wireValue(value, "index", at + 1);
    if (size > MAX_DATA_POINT_INDEX_BYTES) {
      throw PluginError.fromWire("invalid_params", `a data point's index is ${size} bytes; max is ${MAX_DATA_POINT_INDEX_BYTES}`);
    }
    return wire;
  });
  return { blobs: wireBlobs, doubles: [...doubles], indexes: wireIndexes };
}
function metricsWriteBodies(points) {
  const bodies = [];
  let chunk = [];
  let size = 0;
  for (const point of points) {
    const text2 = JSON.stringify(point);
    if (chunk.length > 0 && size + text2.length > METRICS_WRITE_CHUNK_BYTES) {
      bodies.push(`{"points":[${chunk.join(",")}]}`);
      chunk = [];
      size = 0;
    }
    chunk.push(text2);
    size += text2.length + 1;
  }
  if (chunk.length > 0)
    bodies.push(`{"points":[${chunk.join(",")}]}`);
  return bodies;
}
var pendingSends = /* @__PURE__ */ new Set();
async function drainDataPointSends() {
  while (pendingSends.size > 0) {
    await Promise.allSettled([...pendingSends]);
  }
}
function metricsDatasetBinding(send, budget, waitUntil) {
  let buffer = [];
  let scheduled = false;
  const flush = async () => {
    scheduled = false;
    const points = buffer;
    buffer = [];
    if (points.length === 0)
      return;
    try {
      await send(points);
    } catch (err) {
      console.warn(`metrics dataset write failed: ${String(err)}`);
    }
  };
  return Object.freeze({
    writeDataPoint(point) {
      const wire = wireDataPoint(point);
      if (budget.written >= MAX_DATA_POINTS_PER_INVOCATION) {
        throw PluginError.fromWire("limit_exceeded", `maxDataPointsPerInvocation: ${MAX_DATA_POINTS_PER_INVOCATION} data points per invocation`);
      }
      budget.written += 1;
      buffer.push(wire);
      if (!scheduled) {
        scheduled = true;
        const sent = Promise.resolve().then(flush);
        pendingSends.add(sent);
        void sent.finally(() => pendingSends.delete(sent));
        waitUntil?.(sent);
      }
    }
  });
}

// dist/invoke.js
var InvokeError = class extends PluginError {
  /** HTTP status the bridge answers with. */
  status;
  constructor(status, code, message) {
    super(code, message);
    this.name = "InvokeError";
    this.status = status;
  }
};
function okValue(value) {
  return { kind: "ok", value };
}
function okPass(value) {
  return { kind: "ok", value };
}
function okEmpty() {
  return { kind: "ok" };
}
function named(stub, ctx, method, args) {
  return stub.bookclerkInvoke(ctx, method, ...args);
}
function spec(entry) {
  return entry;
}
function withParams(stub, method, params, results, ok) {
  return spec({
    params,
    results,
    stub,
    call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), method, [p.params]),
    ok
  });
}
function withoutParams(stub, method, params, results, ok) {
  return spec({
    params,
    results,
    stub,
    call: (s, _p, cx) => named(s, cx.host.bindContext(cx.ctx), method, []),
    ok
  });
}
var asList = (value) => Array.isArray(value) ? value : [];
function hintResult(value) {
  if (value != null && typeof value === "object" && ("records" in value || "incomplete" in value)) {
    const answer = value;
    return {
      found: answer.hint != null,
      // The wire leaves `hint` unset when not found.
      hint: answer.hint ?? void 0,
      records: Array.isArray(answer.records) ? answer.records : [],
      incomplete: answer.incomplete === true
    };
  }
  return {
    found: value != null,
    hint: value ?? void 0,
    records: [],
    incomplete: false
  };
}
var okListeningSessions = (value) => {
  const page = value ?? {};
  return okValue({
    items: asList(page.items),
    cursor: page.cursor ?? "",
    more: page.more === true
  });
};
var okHits = (value) => okValue({ hits: asList(value) });
var okRecords = (value) => {
  if (!Array.isArray(value)) {
    throw PluginError.fromWire("internal", "metadata provider must return a MetadataRecord[]");
  }
  return okValue({ records: value });
};
var okDownloadResults = (value) => {
  if (!Array.isArray(value)) {
    throw PluginError.fromWire("internal", "media downloader must return a DownloadResult[]");
  }
  return okValue({ downloads: value });
};
var okFileRecord = (value) => {
  if (value === null || typeof value !== "object" || !Array.isArray(value.present)) {
    throw PluginError.fromWire("internal", "metadata file dialect must return a MetadataFileRecord");
  }
  return okValue({ record: value });
};
var okFileBytes = (value) => {
  if (typeof value === "string") {
    return okValue({ bytes: new TextEncoder().encode(value) });
  }
  if (!(value instanceof Uint8Array)) {
    throw PluginError.fromWire("internal", "metadata file dialect must render a Uint8Array or string");
  }
  return okValue({ bytes: value });
};
var okFeedList = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.feeds)) {
    throw PluginError.fromWire("internal", "listFeeds must return an object with a feeds list");
  }
  return okPass(value);
};
var okFeedPage = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.entries)) {
    throw PluginError.fromWire("internal", "readFeed must return an object with an entries list");
  }
  return okPass(value);
};
var okPersonalEntries = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.entries)) {
    throw PluginError.fromWire("internal", "readPersonalState must return an object with an entries list");
  }
  return okPass(value);
};
var okPersonalOutcomes = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.outcomes)) {
    throw PluginError.fromWire("internal", "writePersonalState must return an object with an outcomes list");
  }
  return okPass(value);
};
var okWantedTitles = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.titles)) {
    throw PluginError.fromWire("internal", "listWantedTitles must return an object with a titles list");
  }
  return okPass(value);
};
var okEditions = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.groups)) {
    throw PluginError.fromWire("internal", "editions must return an object with a groups list");
  }
  return okPass(value);
};
var okPassages = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.passages)) {
    throw PluginError.fromWire("internal", "passages must return an object with a passages list");
  }
  return okPass(value);
};
var okPerson = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.biographies) || !Array.isArray(v.pictures)) {
    throw PluginError.fromWire("internal", "person must return an object with biographies and pictures lists");
  }
  return okPass(value);
};
var okAiModels = (value) => {
  const v = value ?? {};
  if (!Array.isArray(v.models)) {
    throw PluginError.fromWire("internal", "models must return an object with a models list");
  }
  return okValue({ models: v.models });
};
var okProvisioned = (value) => {
  const out = value ?? {};
  return okValue({
    settingsJson: typeof out.settingsJson === "string" ? out.settingsJson : "{}",
    secrets: asList(out.secrets).map((secret) => ({
      key: String(secret.key ?? ""),
      value: String(secret.value ?? "")
    })),
    summary: asList(out.summary).map(String)
  });
};
var NO_VECTORS = {
  dimensions: 0,
  vectors: new Uint8Array(),
  revision: "",
  fallbacks: []
};
var NO_SPEECH = { text: "", words: [], revision: "" };
var okAiRun = (value) => {
  const output = (value ?? {}).output;
  const heard = output?.speechToText;
  if (heard && !output?.textEmbeddings) {
    if (typeof heard.text !== "string") {
      throw PluginError.fromWire("internal", "run must return output.speechToText with text");
    }
    const speechToText = {
      text: heard.text,
      words: asList(heard.words).map((word) => ({
        text: String(word.text ?? ""),
        startMs: Number(word.startMs),
        endMs: Number(word.endMs)
      })),
      revision: String(heard.revision ?? "")
    };
    if (heard.language)
      speechToText.language = String(heard.language);
    if (heard.confidence)
      speechToText.confidence = Number(heard.confidence);
    return okValue({ output: { textEmbeddings: NO_VECTORS, speechToText } });
  }
  const out = output?.textEmbeddings;
  if (!out || !(out.vectors instanceof Uint8Array)) {
    throw PluginError.fromWire("internal", "run must return output.textEmbeddings with vectors as a Uint8Array, or output.speechToText");
  }
  return okValue({
    output: {
      textEmbeddings: {
        dimensions: Number(out.dimensions),
        vectors: out.vectors,
        revision: String(out.revision ?? ""),
        fallbacks: Array.isArray(out.fallbacks) ? out.fallbacks.map(Number) : []
      },
      speechToText: NO_SPEECH
    }
  });
};
var okNotifySent = (value) => {
  const v = value ?? {};
  const id = (raw) => raw === void 0 || raw === null ? "" : String(raw);
  const providerId = id(v.providerId);
  const messageId = id(v.messageId);
  const place = id(v.place);
  return okValue({
    ...providerId ? { providerId } : {},
    ...messageId ? { messageId } : {},
    ...place ? { place } : {},
    state: v.state ?? "accepted",
    recipients: asList(v.recipients)
  });
};
var okNotifyValidated = (value) => {
  const v = value ?? {};
  if (typeof v.addressJson !== "string") {
    throw PluginError.fromWire("internal", "validateDestination must return an object with an addressJson string");
  }
  const label = typeof v.label === "string" ? v.label : "";
  return okValue(label ? { addressJson: v.addressJson, label } : { addressJson: v.addressJson });
};
var okNotifyDeliverabilityReport = (value) => {
  const v = value ?? {};
  return okValue({
    checks: asList(v.checks),
    advice: asList(v.advice)
  });
};
var okLines = (value) => okValue({ lines: asList(value).map((l) => String(l)) });
var okHealth = (value) => {
  const v = value ?? {};
  return okValue({ ok: Boolean(v.ok), detail: String(v.detail ?? "") });
};
var okObservabilityOutcome = (value) => {
  const v = value ?? {};
  const inner = v.value ?? {};
  const message = inner.message === void 0 || inner.message === null ? void 0 : String(inner.message);
  switch (v.kind) {
    case "ok":
      return okValue({ kind: "ok" });
    case "partial":
      return okValue({
        kind: "partial",
        value: {
          rejectedRecords: Math.max(0, Math.trunc(Number(inner.rejectedRecords) || 0)),
          message
        }
      });
    case "retry": {
      const wait = Number(inner.retryAfterMs);
      return okValue({
        kind: "retry",
        value: {
          retryAfterMs: Number.isFinite(wait) && wait > 0 ? Math.trunc(wait) : void 0,
          message
        }
      });
    }
    case "failed":
      return okValue({ kind: "failed", value: String(v.value ?? "") });
    default:
      throw new PluginError("internal", "an observability handler must return an ObservabilityOutcome");
  }
};
function observabilitySpec(method, params, results) {
  return spec({
    params,
    results,
    stub: "observabilityDestination",
    call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), method, [p.batch]),
    ok: okObservabilityOutcome
  });
}
var okObservabilityHotReply = (value) => {
  const v = value ?? {};
  if (v.kind === "pagedOut")
    return { kind: "pagedOut" };
  if (v.kind === "err") {
    const e = v.value ?? {};
    return {
      kind: "err",
      value: {
        code: typeof e.code === "string" ? e.code : "internal",
        message: typeof e.message === "string" ? e.message : "",
        details: typeof e.details === "string" ? e.details : wireDetails(e)
      }
    };
  }
  if (v.kind === "pagedOutFiles") {
    const keys = v.value?.keys;
    if (!Array.isArray(keys) || !keys.every((k) => typeof k === "string")) {
      throw new PluginError("internal", "hotRows answered pagedOutFiles with a value that is not { keys: string[] }");
    }
    return { kind: "pagedOutFiles", value: { keys } };
  }
  if (v.kind === "rows") {
    const malformed = (what) => new PluginError("internal", `hotRows answered rows with ${what}`);
    if (typeof v.value !== "object" || v.value === null || Array.isArray(v.value)) {
      throw malformed("a value that is not { tables, skipKeys }");
    }
    const rows = v.value;
    if (rows.tables !== void 0 && !Array.isArray(rows.tables)) {
      throw malformed("tables that is not a list");
    }
    if (rows.skipKeys !== void 0 && !Array.isArray(rows.skipKeys)) {
      throw malformed("skipKeys that is not a list");
    }
    return {
      kind: "rows",
      value: {
        tables: asList(rows.tables).map((entry) => {
          const t = entry ?? {};
          if (typeof t.table !== "string" || !(t.parquet instanceof Uint8Array)) {
            throw malformed("a table that is not { table: string, parquet: Uint8Array }");
          }
          return { table: t.table, parquet: t.parquet };
        }),
        skipKeys: asList(rows.skipKeys).map((k) => {
          if (typeof k !== "string")
            throw malformed("a skip key that is not a string");
          return k;
        })
      }
    };
  }
  throw new PluginError("internal", 'hotRows must answer { kind: "rows" }, { kind: "pagedOutFiles" }, { kind: "pagedOut" } or { kind: "err" }');
};
var okObservabilityRows = (value) => {
  const v = value ?? {};
  const rows = v.rows instanceof Uint8Array ? v.rows : new TextEncoder().encode(typeof v.rows === "string" ? v.rows : JSON.stringify(v.rows ?? []));
  return okValue({
    columns: asList(v.columns).map((c) => String(c)),
    rows,
    truncated: Boolean(v.truncated),
    omittedKeys: asList(v.omittedKeys).map((k) => String(k))
  });
};
function queueResult(outcome) {
  switch (outcome.kind) {
    case "ack":
      return { kind: "ack" };
    case "retry":
      return {
        kind: "retry",
        value: {
          delaySeconds: Number(outcome.delaySeconds) || 0,
          reason: String(outcome.reason ?? "")
        }
      };
    default:
      return { kind: "retry", value: { delaySeconds: 0, reason: "unknown queue outcome" } };
  }
}
function eventResult(outcome) {
  switch (outcome.kind) {
    case "ack":
      return { kind: "ack", value: { dummy: void 0 } };
    case "retry":
      return {
        kind: "retry",
        value: {
          retryAtUnixMs: Number(outcome.retryAtUnixMs) || 0,
          reason: String(outcome.reason ?? "")
        }
      };
    case "reject":
      return { kind: "reject", value: { reason: String(outcome.reason ?? "") } };
    case "deadLetter":
      return { kind: "deadLetter", value: { reason: String(outcome.reason ?? "") } };
    case "suspended":
      return {
        kind: "suspended",
        value: {
          checkpointJson: String(outcome.checkpointJson ?? ""),
          checkpointSchemaVersion: Number(outcome.checkpointSchemaVersion) || 0,
          wakeAtUnixMs: Number(outcome.wakeAtUnixMs) || 0,
          wakeOnEventType: String(outcome.wakeOnEventType ?? ""),
          wakeOnFilterJson: String(outcome.wakeOnFilterJson ?? "")
        }
      };
    default:
      throw PluginError.fromWire("internal", `unknown event outcome ${String(outcome.kind)}`);
  }
}
function jobOutcome(record) {
  switch (record.kind) {
    case "completed":
      return {
        kind: "completed",
        value: {
          message: String(record.message ?? ""),
          bytesCopied: Number(record.bytesCopied) || 0
        }
      };
    case "retryable":
      return {
        kind: "retryable",
        value: {
          message: String(record.message ?? ""),
          retryAfterUnixMs: Number(record.retryAfterUnixMs) || 0
        }
      };
    case "rejected":
      return { kind: "rejected", value: { message: String(record.message ?? "") } };
    case "cancelled":
      return { kind: "cancelled", value: { message: String(record.message ?? "") } };
    case "suspended":
      return {
        kind: "suspended",
        value: {
          checkpointJson: String(record.checkpoint?.json ?? ""),
          checkpointSchemaVersion: Number(record.checkpoint?.schemaVersion) || 0,
          wakeAtUnixMs: Number(record.wakeAtUnixMs) || 0
        }
      };
    default:
      throw PluginError.fromWire("internal", `unknown job outcome ${String(record.kind)}`);
  }
}
function wireMigration(migration) {
  const ops = Array.isArray(migration?.operations) ? migration.operations : [];
  return {
    id: String(migration?.id ?? ""),
    operations: ops.map((op) => {
      const o = op ?? {};
      if (typeof o.schema === "string")
        return { kind: "schema", value: o.schema };
      if (typeof o.data === "string")
        return { kind: "data", value: o.data };
      if (o.kind === "schema" || o.kind === "data")
        return { kind: o.kind, value: String(o.value ?? "") };
      throw PluginError.fromWire("invalid_params", `migration \`${String(migration?.id)}\` has an op without schema/data`);
    })
  };
}
function listOptions(options) {
  return {
    prefix: options?.prefix || void 0,
    cursor: options?.cursor || void 0,
    limit: options?.limit || void 0,
    withSignatures: options?.withSignatures || void 0,
    modifiedSinceMs: options?.modifiedSinceMs || void 0
  };
}
function moveOptions(options) {
  return {
    noOverwrite: options?.noOverwrite || void 0,
    ifSourceMatch: options?.ifSourceMatch || void 0
  };
}
function moveManyRequest(request) {
  const target = request?.target ?? { kind: "pairs", value: [] };
  if (target.kind === "pairs" && target.value.length > MAX_BATCH_KEYS) {
    throw new PluginError("payload_too_large", `moveMany of ${target.value.length} pairs`);
  }
  return {
    target,
    cursor: request?.cursor || void 0,
    limit: request?.limit || void 0,
    options: moveOptions(request?.options)
  };
}
function batchKeys(keys) {
  const list = keys ?? [];
  if (list.length === 0) {
    throw new PluginError("invalid_params", "a batch call needs at least one key");
  }
  if (list.length > MAX_BATCH_KEYS) {
    throw new PluginError("payload_too_large", `batch of ${list.length} keys`);
  }
  return list.map(String);
}
function wireOutcomes(outcomes) {
  return outcomes.map((o) => ({
    key: String(o.key ?? ""),
    error: {
      code: o.error ? String(o.error.code ?? "") || "internal" : "",
      message: o.error ? String(o.error.message ?? "") : "",
      details: ""
    }
  }));
}
function sessionCall(method) {
  return (s, p, cx) => {
    if (!cx.target) {
      throw new InvokeError(400, "invalid_params", `AdapterDatabaseSession.${method} requires X-Bookclerk-Target`);
    }
    const params = p;
    const args = sessionArgs(method, params);
    const reply = named(s, cx.host.bindContext(cx.ctx), "session", [cx.target, method, ...args]);
    return method === "commitTransaction" ? reply.catch(lostCommitReply) : reply;
  };
}
var ABI_ERROR_CODE_SET = new Set(PLUGIN_ERROR_CODES);
function lostCommitReply(err) {
  if (err instanceof PluginError && ABI_ERROR_CODE_SET.has(err.wireCode))
    throw err;
  throw PluginError.fromWire("outcome_unknown", `the commit reply was lost (${err instanceof Error ? err.message : String(err)}); the transaction may or may not have committed`);
}
function sessionArgs(method, params) {
  switch (method) {
    case "execute":
    case "executeStreamed":
      return [params.request];
    case "importIdentity":
      return [params.rows];
    case "dropUserRelations":
      return [params.names];
    case "executeOnHandle":
      return [String(params.handle ?? ""), params.request];
    case "importHandleIdentity":
      return [String(params.handle ?? ""), params.rows];
    case "exportHandleIdentity":
    case "assertHandleConstraints":
    case "commitStagedUnit":
    case "closeHandle":
    case "commitTransaction":
    case "rollbackTransaction":
      return [String(params.handle ?? "")];
    case "subscribe":
      return [params.channels];
    case "awaitNotifications":
      return [String(params.subscription ?? ""), Number(params.waitMs ?? 0)];
    case "unsubscribe":
      return [String(params.subscription ?? "")];
    case "openSnapshot":
      return [Number(params.lifetimeMillis ?? 0)];
    case "beginTransaction":
      return [Number(params.lifetimeMillis ?? 0), String(params.label ?? "")];
    default:
      return [];
  }
}
function session(method, params, results, ok) {
  return spec({ params, results, stub: "databaseAdapter", call: sessionCall(method), ok });
}
var METHODS = {
  PluginWorker: {
    databaseMigrations: spec({
      params: PluginWorkerDatabaseMigrationsParamsCodec,
      results: PluginWorkerDatabaseMigrationsResultsCodec,
      stub: "author",
      call: (s, p) => s.bookclerkDatabaseMigrations(String(p.binding ?? "")),
      ok: (value) => okValue({ migrations: asList(value).map(wireMigration) })
    })
  },
  ContentSource: {
    login: withParams("storefront", "login", ContentSourceLoginParamsCodec, ContentSourceLoginResultsCodec, okPass),
    scan: withParams("storefront", "scan", ContentSourceScanParamsCodec, ContentSourceScanResultsCodec, okPass),
    fetchTitle: spec({
      params: ContentSourceFetchTitleParamsCodec,
      results: ContentSourceFetchTitleResultsCodec,
      stub: "storefront",
      call: async (s, p, cx) => {
        const marked = await named(s, cx.host.bindContext(cx.ctx), "fetchTitle", [
          p.params
        ]);
        const opener = {};
        return adoptFetchReply(
          marked,
          // The storefront settles the open: its failure arrives as data, with
          // its code and details, and is thrown again here.
          // A body that breaks after sending bytes loses its error on the
          // hop too, so it is read back from the storefront by id.
          async (id) => withRemoteFailure(openedFetchBody(await named(s, opener, "openFetchStream", [id])), () => named(s, opener, "fetchStreamFailure", [id])),
          async (ids) => {
            await named(s, opener, "releaseFetchStreams", [ids]);
          }
        );
      },
      ok: okPass
    }),
    listAccounts: withoutParams("storefront", "listAccounts", ContentSourceListAccountsParamsCodec, ContentSourceListAccountsResultsCodec, (value) => okValue({ accounts: asList(value) })),
    loginStart: withParams("storefront", "loginStart", ContentSourceLoginStartParamsCodec, ContentSourceLoginStartResultsCodec, okPass),
    loginComplete: withParams("storefront", "loginComplete", ContentSourceLoginCompleteParamsCodec, ContentSourceLoginCompleteResultsCodec, okPass),
    loginRequest: withParams("storefront", "loginRequest", ContentSourceLoginRequestParamsCodec, ContentSourceLoginRequestResultsCodec, okPass),
    searchCatalog: withParams("storefront", "searchCatalog", ContentSourceSearchCatalogParamsCodec, ContentSourceSearchCatalogResultsCodec, okHits),
    expandCandidates: withParams("storefront", "expandCandidates", ContentSourceExpandCandidatesParamsCodec, ContentSourceExpandCandidatesResultsCodec, okHits),
    purchaseHint: withParams("storefront", "purchaseHint", ContentSourcePurchaseHintParamsCodec, ContentSourcePurchaseHintResultsCodec, (value) => okValue(hintResult(value))),
    purchaseHints: withParams("storefront", "purchaseHints", ContentSourcePurchaseHintsParamsCodec, ContentSourcePurchaseHintsResultsCodec, (value) => okValue({
      results: asList(value).map(hintResult)
    })),
    listDeals: withParams("storefront", "listDeals", ContentSourceListDealsParamsCodec, ContentSourceListDealsResultsCodec, okHits),
    health: withoutParams("storefront", "health", ContentSourceHealthParamsCodec, ContentSourceHealthResultsCodec, okHealth),
    diagnose: withoutParams("storefront", "diagnose", ContentSourceDiagnoseParamsCodec, ContentSourceDiagnoseResultsCodec, okLines),
    catalogDetail: withParams("storefront", "catalogDetail", ContentSourceCatalogDetailParamsCodec, ContentSourceCatalogDetailResultsCodec, (value) => okValue({ found: value != null, hit: value ?? void 0 })),
    revokeAccount: withParams("storefront", "revokeAccount", ContentSourceRevokeAccountParamsCodec, ContentSourceRevokeAccountResultsCodec, okEmpty),
    qualityOffers: withParams("storefront", "qualityOffers", ContentSourceQualityOffersParamsCodec, ContentSourceQualityOffersResultsCodec, okPass),
    refreshCredentials: withParams("storefront", "refreshCredentials", ContentSourceRefreshCredentialsParamsCodec, ContentSourceRefreshCredentialsResultsCodec, okPass),
    listSeries: withParams("storefront", "listSeries", ContentSourceListSeriesParamsCodec, ContentSourceListSeriesResultsCodec, okPass),
    listReviews: withParams("storefront", "listReviews", ContentSourceListReviewsParamsCodec, ContentSourceListReviewsResultsCodec, okPass),
    listContributor: withParams("storefront", "listContributor", ContentSourceListContributorParamsCodec, ContentSourceListContributorResultsCodec, okPass),
    listFeeds: withoutParams("storefront", "listFeeds", ContentSourceListFeedsParamsCodec, ContentSourceListFeedsResultsCodec, okFeedList),
    readFeed: withParams("storefront", "readFeed", ContentSourceReadFeedParamsCodec, ContentSourceReadFeedResultsCodec, okFeedPage),
    readPersonalState: withParams("storefront", "readPersonalState", ContentSourceReadPersonalStateParamsCodec, ContentSourceReadPersonalStateResultsCodec, okPersonalEntries),
    writePersonalState: withParams("storefront", "writePersonalState", ContentSourceWritePersonalStateParamsCodec, ContentSourceWritePersonalStateResultsCodec, okPersonalOutcomes),
    listWantedTitles: withParams("storefront", "listWantedTitles", ContentSourceListWantedTitlesParamsCodec, ContentSourceListWantedTitlesResultsCodec, okWantedTitles)
  },
  Destination: {
    head: spec({
      params: DestinationHeadParamsCodec,
      results: DestinationHeadResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "head", [String(p.key ?? "")]),
      ok: (value) => {
        const meta = value ?? null;
        return okValue({
          found: meta != null,
          meta: meta ?? void 0
        });
      }
    }),
    list: spec({
      params: DestinationListParamsCodec,
      results: DestinationListResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "list", [listOptions(p.options)]),
      ok: okPass
    }),
    copy: spec({
      params: DestinationCopyParamsCodec,
      results: DestinationCopyResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "copy", [String(p.from ?? ""), String(p.to ?? "")]),
      ok: okPass
    }),
    delete: spec({
      params: DestinationDeleteParamsCodec,
      results: DestinationDeleteResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "delete", [String(p.key ?? "")]),
      ok: okEmpty
    }),
    deleteIfMatch: spec({
      params: DestinationDeleteIfMatchParamsCodec,
      results: DestinationDeleteIfMatchResultsCodec,
      stub: "storage",
      call: (s, p, cx) => {
        if (!p.key || !p.etag)
          throw PluginError.fromWire("invalid_params", "deleteIfMatch requires a key and identity");
        return named(s, cx.host.bindContext(cx.ctx), "deleteIfMatch", [p.key, p.etag]);
      },
      ok: okEmpty
    }),
    commit: spec({
      params: DestinationCommitParamsCodec,
      results: DestinationCommitResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "commit", [
        String(p.key ?? ""),
        String(p.commitToken ?? "")
      ]),
      ok: okPass
    }),
    abortStage: spec({
      params: DestinationAbortStageParamsCodec,
      results: DestinationAbortStageResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "abortStage", [
        String(p.key ?? ""),
        String(p.commitToken ?? "")
      ]),
      ok: okEmpty
    }),
    move: spec({
      params: DestinationMoveParamsCodec,
      results: DestinationMoveResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "move", [
        String(p.from ?? ""),
        String(p.to ?? ""),
        moveOptions(p.options)
      ]),
      ok: okPass
    }),
    moveMany: spec({
      params: DestinationMoveManyParamsCodec,
      results: DestinationMoveManyResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "moveMany", [moveManyRequest(p.request)]),
      ok: (value) => {
        const page = value ?? { results: [] };
        return okValue({
          results: wireOutcomes(asList(page.results)),
          nextCursor: page.nextCursor ?? "",
          atomic: page.atomic ?? false,
          objectsMoved: page.objectsMoved ?? 0
        });
      }
    }),
    deleteMany: spec({
      params: DestinationDeleteManyParamsCodec,
      results: DestinationDeleteManyResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "deleteMany", [batchKeys(p.keys)]),
      ok: (value) => okValue({ results: wireOutcomes(asList(value)) })
    }),
    headMany: spec({
      params: DestinationHeadManyParamsCodec,
      results: DestinationHeadManyResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "headMany", [batchKeys(p.keys)]),
      ok: (value) => okValue({
        objects: asList(value).map((meta) => ({
          found: meta != null,
          meta: meta ?? void 0
        }))
      })
    }),
    translateKeys: spec({
      params: DestinationTranslateKeysParamsCodec,
      results: DestinationTranslateKeysResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "translateKeys", [batchKeys(p.keys)]),
      ok: (value) => okValue({ keys: asList(value).map(String) })
    }),
    changes: spec({
      params: DestinationChangesParamsCodec,
      results: DestinationChangesResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "changes", [
        {
          cursor: p.request?.cursor || void 0,
          limit: p.request?.limit || void 0
        }
      ]),
      ok: okPass
    })
  },
  RemoteLibrary: {
    health: withoutParams("remoteLibrary", "health", RemoteLibraryHealthParamsCodec, RemoteLibraryHealthResultsCodec, okHealth),
    start: withoutParams("remoteLibrary", "start", RemoteLibraryStartParamsCodec, RemoteLibraryStartResultsCodec, okEmpty),
    stop: withoutParams("remoteLibrary", "stop", RemoteLibraryStopParamsCodec, RemoteLibraryStopResultsCodec, okEmpty),
    diagnose: withoutParams("remoteLibrary", "diagnose", RemoteLibraryDiagnoseParamsCodec, RemoteLibraryDiagnoseResultsCodec, okLines),
    scanLibrary: withParams("remoteLibrary", "scanLibrary", RemoteLibraryScanLibraryParamsCodec, RemoteLibraryScanLibraryResultsCodec, okEmpty),
    syncListening: withoutParams("remoteLibrary", "syncListening", RemoteLibrarySyncListeningParamsCodec, RemoteLibrarySyncListeningResultsCodec, (value) => okValue({ items: asList(value) })),
    pollEvents: withParams("remoteLibrary", "pollEvents", RemoteLibraryPollEventsParamsCodec, RemoteLibraryPollEventsResultsCodec, (value) => okValue({ users: asList(value) })),
    ackEvents: withParams("remoteLibrary", "ackEvents", RemoteLibraryAckEventsParamsCodec, RemoteLibraryAckEventsResultsCodec, okEmpty),
    listeningSessions: withParams("remoteLibrary", "listeningSessions", RemoteLibraryListeningSessionsParamsCodec, RemoteLibraryListeningSessionsResultsCodec, okListeningSessions)
  },
  EventConsumer: {
    event: spec({
      params: EventConsumerEventParamsCodec,
      results: EventConsumerEventResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkEvent(cx.host.bindContext(cx.ctx), {
        events: Array.isArray(p.batch?.events) ? p.batch.events : []
      }),
      ok: (value) => okValue(asList(value).map(eventResult))
    })
  },
  QueueConsumer: {
    queue: spec({
      params: QueueConsumerQueueParamsCodec,
      results: QueueConsumerQueueResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkQueue(cx.host.bindContext(cx.ctx), {
        queue: String(p.batch?.queue ?? ""),
        messages: Array.isArray(p.batch?.messages) ? p.batch.messages : []
      }),
      ok: (value) => okValue({ results: asList(value).map(queueResult) })
    })
  },
  ScheduledHandler: {
    scheduled: spec({
      params: ScheduledHandlerScheduledParamsCodec,
      results: ScheduledHandlerScheduledResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkScheduled(cx.host.bindContext(cx.ctx), p.controller ?? {}, p.cancel ?? null),
      ok: okEmpty
    })
  },
  SocketHandler: {
    message: spec({
      params: SocketHandlerMessageParamsCodec,
      results: SocketHandlerMessageResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkSocketMessage(cx.host.bindContext(cx.ctx), p.event ?? {}),
      ok: (value) => okValue({
        pollEvents: value?.pollEvents === true
      })
    }),
    closed: spec({
      params: SocketHandlerClosedParamsCodec,
      results: SocketHandlerClosedResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkSocketClosed(cx.host.bindContext(cx.ctx), p.event ?? {}),
      ok: okEmpty
    })
  },
  WebhookHandler: {
    delivered: spec({
      params: WebhookHandlerDeliveredParamsCodec,
      results: WebhookHandlerDeliveredResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkWebhookDelivered(cx.host.bindContext(cx.ctx), p.event ?? {}),
      ok: okEmpty
    }),
    respond: spec({
      params: WebhookHandlerRespondParamsCodec,
      results: WebhookHandlerRespondResultsCodec,
      stub: "author",
      call: (s, p, cx) => s.bookclerkWebhookRequest(cx.host.bindContext(cx.ctx), p.request ?? {}),
      ok: (value) => okValue(value)
    })
  },
  JobRunner: {
    job: spec({
      params: JobRunnerJobParamsCodec,
      results: JobRunnerJobResultsCodec,
      stub: "author",
      call: (s, p, cx) => {
        const controller = p.controller ?? {};
        const granted = {
          input: controller.input ?? null,
          output: controller.output ?? null,
          progress: controller.progress ?? null,
          cancel: controller.cancel ?? null
        };
        return s.bookclerkJob(cx.host.bindContext(cx.ctx), controller.invocation ?? {}, granted);
      },
      ok: (value) => okValue(jobOutcome(value))
    })
  },
  PluginCli: {
    describe: withoutParams("cli", "describe", PluginCliDescribeParamsCodec, PluginCliDescribeResultsCodec, okPass),
    invoke: withParams("cli", "invoke", PluginCliInvokeParamsCodec, PluginCliInvokeResultsCodec, okPass)
  },
  Oidc: {
    clients: withoutParams("oidc", "clients", OidcClientsParamsCodec, OidcClientsResultsCodec, (value) => okValue({ clients: asList(value) })),
    authenticateUser: withParams("oidc", "authenticateUser", OidcAuthenticateUserParamsCodec, OidcAuthenticateUserResultsCodec, okPass)
  },
  MetadataProvider: {
    health: withoutParams("metadata", "health", MetadataProviderHealthParamsCodec, MetadataProviderHealthResultsCodec, okHealth),
    lookup: withParams("metadata", "lookup", MetadataProviderLookupParamsCodec, MetadataProviderLookupResultsCodec, okRecords),
    search: withParams("metadata", "search", MetadataProviderSearchParamsCodec, MetadataProviderSearchResultsCodec, okRecords),
    chapters: withParams("metadata", "chapters", MetadataProviderChaptersParamsCodec, MetadataProviderChaptersResultsCodec, okPass),
    editions: withParams("metadata", "editions", MetadataProviderEditionsParamsCodec, MetadataProviderEditionsResultsCodec, okEditions),
    passages: withParams("metadata", "passages", MetadataProviderPassagesParamsCodec, MetadataProviderPassagesResultsCodec, okPassages),
    person: withParams("metadata", "person", MetadataProviderPersonParamsCodec, MetadataProviderPersonResultsCodec, okPerson)
  },
  MediaDownloader: {
    health: withoutParams("mediaDownload", "health", MediaDownloaderHealthParamsCodec, MediaDownloaderHealthResultsCodec, okHealth),
    downloadMedia: spec({
      params: MediaDownloaderDownloadMediaParamsCodec,
      results: MediaDownloaderDownloadMediaResultsCodec,
      stub: "mediaDownload",
      call: (s, p, cx) => {
        if (!p.sink) {
          throw PluginError.fromWire("invalid_params", "downloadMedia needs a sink");
        }
        return named(s, cx.host.bindContext(cx.ctx), "downloadMedia", [p.params, p.sink]);
      },
      ok: okDownloadResults
    })
  },
  AiModels: {
    health: withoutParams("ai", "health", AiModelsHealthParamsCodec, AiModelsHealthResultsCodec, okHealth),
    models: withoutParams("ai", "models", AiModelsModelsParamsCodec, AiModelsModelsResultsCodec, okAiModels),
    run: withParams("ai", "run", AiModelsRunParamsCodec, AiModelsRunResultsCodec, okAiRun)
  },
  Provisioning: {
    provision: spec({
      params: ProvisioningProvisionParamsCodec,
      results: ProvisioningProvisionResultsCodec,
      stub: "provisioning",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "provision", [p.request ?? {}]),
      ok: okProvisioned
    }),
    deprovision: spec({
      params: ProvisioningDeprovisionParamsCodec,
      results: ProvisioningDeprovisionResultsCodec,
      stub: "provisioning",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "deprovision", [p.request ?? {}]),
      ok: okEmpty
    })
  },
  Notifier: {
    health: withoutParams("notifier", "health", NotifierHealthParamsCodec, NotifierHealthResultsCodec, okHealth),
    send: withParams("notifier", "send", NotifierSendParamsCodec, NotifierSendResultsCodec, okNotifySent),
    validateDestination: withParams("notifier", "validateDestination", NotifierValidateDestinationParamsCodec, NotifierValidateDestinationResultsCodec, okNotifyValidated),
    checkDeliverability: withParams("notifier", "checkDeliverability", NotifierCheckDeliverabilityParamsCodec, NotifierCheckDeliverabilityResultsCodec, okNotifyDeliverabilityReport)
  },
  ObservabilityDestination: {
    health: withoutParams("observabilityDestination", "health", ObservabilityDestinationHealthParamsCodec, ObservabilityDestinationHealthResultsCodec, okHealth),
    logs: observabilitySpec("logs", ObservabilityDestinationLogsParamsCodec, ObservabilityDestinationLogsResultsCodec),
    traces: observabilitySpec("traces", ObservabilityDestinationTracesParamsCodec, ObservabilityDestinationTracesResultsCodec),
    metrics: observabilitySpec("metrics", ObservabilityDestinationMetricsParamsCodec, ObservabilityDestinationMetricsResultsCodec),
    dataPoints: observabilitySpec("dataPoints", ObservabilityDestinationDataPointsParamsCodec, ObservabilityDestinationDataPointsResultsCodec),
    tail: observabilitySpec("tail", ObservabilityDestinationTailParamsCodec, ObservabilityDestinationTailResultsCodec),
    query: spec({
      params: ObservabilityDestinationQueryParamsCodec,
      results: ObservabilityDestinationQueryResultsCodec,
      stub: "observabilityDestination",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "query", [p.request]),
      ok: okObservabilityRows
    }),
    hotRows: spec({
      params: ObservabilityDestinationHotRowsParamsCodec,
      results: ObservabilityDestinationHotRowsResultsCodec,
      stub: "observabilityDestination",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "hotRows", [p.request]),
      ok: okObservabilityHotReply
    })
  },
  MetadataFiles: {
    health: withoutParams("metadataFiles", "health", MetadataFilesHealthParamsCodec, MetadataFilesHealthResultsCodec, okHealth),
    parse: withParams("metadataFiles", "parse", MetadataFilesParseParamsCodec, MetadataFilesParseResultsCodec, okFileRecord),
    render: withParams("metadataFiles", "render", MetadataFilesRenderParamsCodec, MetadataFilesRenderResultsCodec, okFileBytes)
  },
  Ingress: {
    start: withoutParams("ingress", "start", IngressStartParamsCodec, IngressStartResultsCodec, okPass),
    health: withoutParams("ingress", "health", IngressHealthParamsCodec, IngressHealthResultsCodec, okPass),
    stop: withoutParams("ingress", "stop", IngressStopParamsCodec, IngressStopResultsCodec, okEmpty)
  },
  Database: {
    openSession: spec({
      params: DatabaseOpenSessionParamsCodec,
      results: DatabaseOpenSessionResultsCodec,
      stub: "databaseAdapter",
      call: async (s, _p, cx) => {
        const id = await named(s, cx.host.bindContext(cx.ctx), "openSession", []);
        if (typeof id !== "string" || !id) {
          throw PluginError.fromWire("internal", "openSession returned no session id");
        }
        return id;
      },
      // The session id is exported through the reply CapTable as `adapterSession`.
      ok: (value) => okValue(value)
    }),
    dropUnit: spec({
      params: DatabaseDropUnitParamsCodec,
      results: DatabaseDropUnitResultsCodec,
      stub: "databaseAdapter",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "dropUnit", [String(p.unitRef ?? "")]),
      ok: okEmpty
    })
  },
  AdapterDatabaseSession: {
    // An isolate adapter's streamed frames travel inside one invoke reply,
    // so a streamed budget above one scalar could not be delivered; the
    // advertisement is clamped so the host's budget is one the adapter can
    // honour before it commits.
    capabilities: session("capabilities", AdapterDatabaseSessionCapabilitiesParamsCodec, AdapterDatabaseSessionCapabilitiesResultsCodec, (value) => okValue(value)),
    execute: session("execute", AdapterDatabaseSessionExecuteParamsCodec, AdapterDatabaseSessionExecuteResultsCodec, (value) => okValue(value)),
    close: session("close", AdapterDatabaseSessionCloseParamsCodec, AdapterDatabaseSessionCloseResultsCodec, okEmpty),
    bootstrap: session("bootstrap", AdapterDatabaseSessionBootstrapParamsCodec, AdapterDatabaseSessionBootstrapResultsCodec, (value) => okValue(value)),
    exportIdentity: session("exportIdentity", AdapterDatabaseSessionExportIdentityParamsCodec, AdapterDatabaseSessionExportIdentityResultsCodec, (value) => okValue(asList(value))),
    importIdentity: session("importIdentity", AdapterDatabaseSessionImportIdentityParamsCodec, AdapterDatabaseSessionImportIdentityResultsCodec, okEmpty),
    listUserRelations: session("listUserRelations", AdapterDatabaseSessionListUserRelationsParamsCodec, AdapterDatabaseSessionListUserRelationsResultsCodec, (value) => okValue(asList(value).map((n) => String(n)))),
    prepareUnitRestore: session("prepareUnitRestore", AdapterDatabaseSessionPrepareUnitRestoreParamsCodec, AdapterDatabaseSessionPrepareUnitRestoreResultsCodec, okEmpty),
    dropUserRelations: session("dropUserRelations", AdapterDatabaseSessionDropUserRelationsParamsCodec, AdapterDatabaseSessionDropUserRelationsResultsCodec, okEmpty),
    assertRestoreConstraints: session("assertRestoreConstraints", AdapterDatabaseSessionAssertRestoreConstraintsParamsCodec, AdapterDatabaseSessionAssertRestoreConstraintsResultsCodec, okEmpty),
    // Frames within one scalar travel inline in the invoke reply. Larger
    // frames, and frames the adapter makes on the host's read, stay in the
    // adapter's isolate behind a marker and go out as a `ByteSource` the
    // launcher reads from `GET /fetch/stream`, opened through the adapter's
    // own `openFetchStream` (and dropped there through `releaseFetchStreams`).
    executeStreamed: spec({
      params: AdapterDatabaseSessionExecuteStreamedParamsCodec,
      results: AdapterDatabaseSessionExecuteStreamedResultsCodec,
      stub: "databaseAdapter",
      call: async (s, p, cx) => {
        const crossed = await sessionCall("executeStreamed")(s, p, cx);
        const opener = {};
        return adoptStreamedFrames(crossed, async (id) => withRemoteFailure(openedFetchBody(await named(s, opener, "openFetchStream", [id])), () => named(s, opener, "fetchStreamFailure", [id])), async (ids) => {
          await named(s, opener, "releaseFetchStreams", [ids]);
        });
      },
      ok: (value) => streamReply(value)
    }),
    openReadView: session("openReadView", AdapterDatabaseSessionOpenReadViewParamsCodec, AdapterDatabaseSessionOpenReadViewResultsCodec, (value) => okValue(value)),
    openStagedUnit: session("openStagedUnit", AdapterDatabaseSessionOpenStagedUnitParamsCodec, AdapterDatabaseSessionOpenStagedUnitResultsCodec, (value) => okValue(value)),
    executeOnHandle: session("executeOnHandle", AdapterDatabaseSessionExecuteOnHandleParamsCodec, AdapterDatabaseSessionExecuteOnHandleResultsCodec, (value) => okValue(value)),
    exportHandleIdentity: session("exportHandleIdentity", AdapterDatabaseSessionExportHandleIdentityParamsCodec, AdapterDatabaseSessionExportHandleIdentityResultsCodec, (value) => okValue(asList(value))),
    importHandleIdentity: session("importHandleIdentity", AdapterDatabaseSessionImportHandleIdentityParamsCodec, AdapterDatabaseSessionImportHandleIdentityResultsCodec, okEmpty),
    assertHandleConstraints: session("assertHandleConstraints", AdapterDatabaseSessionAssertHandleConstraintsParamsCodec, AdapterDatabaseSessionAssertHandleConstraintsResultsCodec, okEmpty),
    commitStagedUnit: session("commitStagedUnit", AdapterDatabaseSessionCommitStagedUnitParamsCodec, AdapterDatabaseSessionCommitStagedUnitResultsCodec, (value) => okValue(value)),
    closeHandle: session("closeHandle", AdapterDatabaseSessionCloseHandleParamsCodec, AdapterDatabaseSessionCloseHandleResultsCodec, okEmpty),
    subscribe: session("subscribe", AdapterDatabaseSessionSubscribeParamsCodec, AdapterDatabaseSessionSubscribeResultsCodec, (value) => okValue(value)),
    awaitNotifications: session("awaitNotifications", AdapterDatabaseSessionAwaitNotificationsParamsCodec, AdapterDatabaseSessionAwaitNotificationsResultsCodec, (value) => okValue(value)),
    unsubscribe: session("unsubscribe", AdapterDatabaseSessionUnsubscribeParamsCodec, AdapterDatabaseSessionUnsubscribeResultsCodec, okEmpty),
    openSnapshot: session("openSnapshot", AdapterDatabaseSessionOpenSnapshotParamsCodec, AdapterDatabaseSessionOpenSnapshotResultsCodec, (value) => okValue(value)),
    beginTransaction: session("beginTransaction", AdapterDatabaseSessionBeginTransactionParamsCodec, AdapterDatabaseSessionBeginTransactionResultsCodec, (value) => okValue(value)),
    commitTransaction: session("commitTransaction", AdapterDatabaseSessionCommitTransactionParamsCodec, AdapterDatabaseSessionCommitTransactionResultsCodec, okEmpty),
    rollbackTransaction: session("rollbackTransaction", AdapterDatabaseSessionRollbackTransactionParamsCodec, AdapterDatabaseSessionRollbackTransactionResultsCodec, okEmpty)
  }
};
var CAP_KINDS = /* @__PURE__ */ new Set([
  "source",
  "destination",
  "progress",
  "cancellation"
]);
function requestCapTable(caps, host, stop) {
  const resolved = /* @__PURE__ */ new Map();
  return {
    exportCap() {
      throw new InvokeError(400, "invalid_params", "request message cannot export capabilities");
    },
    importCap(index) {
      if (index === null)
        return null;
      if (resolved.has(index))
        return resolved.get(index);
      const descriptor = caps[index];
      if (!descriptor || typeof descriptor !== "object" || typeof descriptor.kind !== "string") {
        throw new InvokeError(400, "invalid_params", `capability index ${index} has no descriptor`);
      }
      if (!CAP_KINDS.has(descriptor.kind)) {
        throw new InvokeError(400, "invalid_params", `unsupported request capability kind ${descriptor.kind}`);
      }
      const value = host.importCap(descriptor, stop);
      if (value === void 0) {
        throw new InvokeError(400, "invalid_params", `unsupported request capability kind ${descriptor.kind}`);
      }
      resolved.set(index, value);
      return value;
    }
  };
}
function replyCapTable(caps) {
  return {
    exportCap(value) {
      if (value instanceof FetchStreamRef) {
        caps.push({ kind: "fetchStream", id: value.id });
        return caps.length - 1;
      }
      if (typeof value !== "string" || !value) {
        throw PluginError.fromWire("internal", "reply capability is not an isolate object id");
      }
      caps.push({ kind: "adapterSession", id: value });
      return caps.length - 1;
    },
    importCap() {
      throw new InvokeError(500, "internal", "reply message cannot import capabilities");
    }
  };
}
function streamReply(value) {
  if (value instanceof FetchStreamRef) {
    return { kind: "stream", value };
  }
  if (!(value instanceof Uint8Array)) {
    throw new InvokeError(500, "internal", "executeStreamed must return a Uint8Array of frames");
  }
  if (value.byteLength > MAX_SCALAR_BYTES) {
    return {
      kind: "err",
      value: wireError(PluginError.limitExceeded({
        limit: "maxScalarBytes",
        cap: MAX_SCALAR_BYTES,
        used: value.byteLength
      }))
    };
  }
  return { kind: "inline", value };
}
function wireError(err) {
  const e = err;
  const code = e && typeof e === "object" ? typeof e.wireCode === "string" ? e.wireCode : typeof e.code === "string" ? e.code : "internal" : "internal";
  const message = err instanceof Error ? err.message : typeof err === "string" ? err : String(err);
  return { code, message, details: wireDetails(err) };
}
function wireDetails(err) {
  if (err instanceof PluginError)
    return err.detailsText;
  const details = err?.details;
  if (details === null || typeof details !== "object" || Array.isArray(details))
    return "";
  try {
    return JSON.stringify(details) ?? "";
  } catch {
    return "";
  }
}
function resolveStub(entry, host) {
  if (entry.stub === "author") {
    const author = host.author();
    if (!author)
      throw new InvokeError(500, "unavailable", "PLUGIN binding missing");
    return author;
  }
  const stub = host.named(entry.stub);
  if (!stub)
    throw new InvokeError(404, "unsupported", `${entry.stub} entrypoint not exported`);
  return stub;
}
async function dispatchInvoke(iface, method, context, caps, target, body, host) {
  const table2 = Object.hasOwn(METHODS, iface) ? METHODS[iface] : void 0;
  const entry = table2 && Object.hasOwn(table2, method) ? table2[method] : void 0;
  if (!entry) {
    throw new InvokeError(400, "invalid_params", `unknown /invoke method ${iface}.${method}`);
  }
  const stop = new AbortController();
  let params;
  try {
    params = decodeMessage(entry.params, body, requestCapTable(caps, host, stop.signal));
  } catch (err) {
    stop.abort();
    if (err instanceof InvokeError)
      throw err;
    throw new InvokeError(400, "invalid_params", `malformed ${iface}.${method} params: ${wireError(err).message}`);
  }
  let reply;
  try {
    const stub = resolveStub(entry, host);
    const cx = { host, ctx: context, target, stop };
    try {
      reply = entry.ok(await entry.call(stub, params, cx));
    } catch (err) {
      if (err instanceof InvokeError)
        throw err;
      reply = { kind: "err", value: wireError(err) };
    }
  } finally {
    stop.abort();
  }
  const replyCaps = [];
  const bytes = encodeMessage(entry.results, { result: reply }, replyCapTable(replyCaps));
  return { body: bytes, caps: replyCaps };
}

// dist/plugin-migrations.js
var utf8 = new TextEncoder();
function utf8Bytes(value) {
  return utf8.encode(value).byteLength;
}
function opSql(op) {
  if (op && typeof op === "object") {
    if ("schema" in op && typeof op.schema === "string") {
      return op.schema;
    }
    if ("data" in op && typeof op.data === "string") {
      return op.data;
    }
    if ("value" in op && typeof op.value === "string") {
      return op.value;
    }
  }
  return "";
}
function requirePluginMigrationRegistration(migrations) {
  if (!Array.isArray(migrations)) {
    return [];
  }
  if (migrations.length > MAX_LIST_PAGE) {
    throw migrationTooLarge(`plugin migration count ${migrations.length} exceeds maxListPage (${MAX_LIST_PAGE})`);
  }
  let total = 0;
  let totalOps = 0;
  for (const migration of migrations) {
    const ops = Array.isArray(migration.operations) ? migration.operations : [];
    if (ops.length > MAX_PLUGIN_MIGRATION_OPS) {
      throw migrationTooLarge(`plugin migration \`${migration.id}\` has ${ops.length} operations; exceeds maxPluginMigrationOps (${MAX_PLUGIN_MIGRATION_OPS})`);
    }
    totalOps += ops.length;
    if (totalOps > MAX_PLUGIN_MIGRATION_TOTAL_OPS) {
      throw migrationTooLarge(`plugin migration registration has ${totalOps} operations; exceeds maxPluginMigrationTotalOps (${MAX_PLUGIN_MIGRATION_TOTAL_OPS})`);
    }
    total += utf8Bytes(String(migration.id ?? ""));
    if (total > MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES) {
      throw migrationTooLarge(`plugin migration registration is ${total} bytes; exceeds maxPluginMigrationRegistrationBytes (${MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES})`);
    }
    for (const op of ops) {
      const n = utf8Bytes(opSql(op));
      if (n > MAX_SCALAR_BYTES) {
        throw migrationTooLarge(`plugin migration \`${migration.id}\` SQL is ${n} bytes; exceeds maxScalarBytes (${MAX_SCALAR_BYTES})`);
      }
      total += n;
      if (total > MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES) {
        throw migrationTooLarge(`plugin migration registration is ${total} bytes; exceeds maxPluginMigrationRegistrationBytes (${MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES})`);
      }
    }
  }
  return migrations;
}
var PLUGIN_MIGRATION_APPLY_OVERHEAD = 3;
var HOST_MIN_STATEMENTS = 100;
function requirePluginMigrationApplyFits(migrations, maxStatements = HOST_MIN_STATEMENTS) {
  if (!Array.isArray(migrations) || maxStatements === 0) {
    return Array.isArray(migrations) ? migrations : [];
  }
  for (const migration of migrations) {
    const operations = Array.isArray(migration.operations) ? migration.operations.length : 0;
    const batch = operations + PLUGIN_MIGRATION_APPLY_OVERHEAD;
    if (batch > maxStatements) {
      const err = PluginError.limitExceeded({
        limit: "maxStatements",
        cap: maxStatements,
        used: batch
      });
      err.message = `${err.message}; plugin migration \`${migration.id}\` applies ${operations} operations plus ${PLUGIN_MIGRATION_APPLY_OVERHEAD} host statements in one batch: split it into migrations of at most ${Math.max(0, maxStatements - PLUGIN_MIGRATION_APPLY_OVERHEAD)} operations`;
      throw err;
    }
  }
  return migrations;
}
function migrationTooLarge(message) {
  const err = new Error(message);
  err.code = "payload_too_large";
  err.wireCode = "payload_too_large";
  return err;
}

// dist/sockets.js
function toBase64(bytes) {
  let bin = "";
  for (let i = 0; i < bytes.length; i++)
    bin += String.fromCharCode(bytes[i]);
  return btoa(bin);
}
function fromBase642(text2) {
  if (typeof text2 !== "string" || text2 === "")
    return new Uint8Array();
  const bin = atob(text2);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++)
    out[i] = bin.charCodeAt(i);
  return out;
}
function sendBytes(data) {
  if (typeof data === "string")
    return null;
  if (data instanceof ArrayBuffer)
    return new Uint8Array(data);
  if (ArrayBuffer.isView(data))
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  throw PluginError.fromWire("invalid_params", "a socket message must be a string or bytes");
}
function routeFrame(data) {
  const bytes = sendBytes(data);
  const size = bytes ? bytes.byteLength : new TextEncoder().encode(data).byteLength;
  if (size > MAX_SOCKET_FRAME_BYTES) {
    throw PluginError.fromWire("payload_too_large", `socket message of ${size} bytes exceeds ${MAX_SOCKET_FRAME_BYTES}`);
  }
  return bytes ? { binary: toBase64(bytes) } : { text: data };
}
function socketMessageData(frame2) {
  if (frame2 && frame2.kind === "binary") {
    const bytes = frame2.value instanceof Uint8Array ? frame2.value : new Uint8Array();
    return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  }
  return frame2 && typeof frame2.value === "string" ? frame2.value : "";
}
function routeMatch(match) {
  if (typeof match === "string" || match instanceof ArrayBuffer || ArrayBuffer.isView(match)) {
    return { exact: routeFrame(match) };
  }
  const members = match?.json;
  if (typeof members !== "object" || members === null || Array.isArray(members)) {
    throw PluginError.fromWire("invalid_params", "a heartbeat matcher is a message or { json: { ... } }");
  }
  return { json: JSON.stringify(members) };
}
function heartbeatBody(heartbeat) {
  if (heartbeat === null || heartbeat === void 0)
    return { intervalMs: 0 };
  const intervalMs = Number(heartbeat.intervalMs);
  if (!Number.isInteger(intervalMs) || intervalMs <= 0) {
    throw PluginError.fromWire("invalid_params", "a heartbeat interval is a whole number of milliseconds");
  }
  return {
    intervalMs,
    frame: routeFrame(heartbeat.message),
    acks: (heartbeat.acks ?? []).map(routeMatch),
    requests: (heartbeat.requests ?? []).map(routeMatch)
  };
}
function encodeAttachment(value) {
  if (value === null || value === void 0)
    return new Uint8Array();
  let text2;
  try {
    text2 = JSON.stringify(value);
  } catch (err) {
    throw PluginError.fromWire("invalid_params", `socket attachment is not JSON: ${String(err)}`);
  }
  if (text2 === void 0) {
    throw PluginError.fromWire("invalid_params", "socket attachment is not JSON");
  }
  const bytes = new TextEncoder().encode(text2);
  if (bytes.byteLength > MAX_SOCKET_ATTACHMENT_BYTES) {
    throw PluginError.fromWire("payload_too_large", `socket attachment of ${bytes.byteLength} bytes exceeds ${MAX_SOCKET_ATTACHMENT_BYTES}`);
  }
  return bytes;
}
function decodeAttachment(bytes) {
  if (bytes.byteLength === 0)
    return null;
  const text2 = new TextDecoder().decode(bytes);
  try {
    return JSON.parse(text2);
  } catch {
    return text2;
  }
}
async function call(transport, op, body) {
  if (!transport) {
    throw PluginError.fromWire("unavailable", "SOCKETS is not granted to this invocation");
  }
  const reply = await transport.call(op, body);
  if ("err" in reply) {
    throw PluginError.fromWire(reply.err.code || "internal", reply.err.message || "");
  }
  return reply.ok ?? {};
}
var HostSocket = class {
  id;
  url;
  protocol;
  #transport;
  #attachment;
  /**
   * @param transport - The adapter's grant.
   * @param fields - Socket id, URL, subprotocol and attachment.
   */
  constructor(transport, fields) {
    this.id = String(fields.socket ?? "");
    this.url = typeof fields.url === "string" ? fields.url : "";
    this.protocol = typeof fields.protocol === "string" ? fields.protocol : "";
    this.#transport = transport;
    this.#attachment = fields.attachment instanceof Uint8Array ? fields.attachment : fromBase642(fields.attachment);
  }
  async send(message) {
    await call(this.#transport, "send", { socket: this.id, frame: routeFrame(message) });
  }
  async close(code, reason) {
    await call(this.#transport, "close", {
      socket: this.id,
      code: Math.max(0, Math.floor(Number(code ?? 0) || 0)),
      reason: String(reason ?? "")
    });
  }
  async serializeAttachment(value) {
    const bytes = encodeAttachment(value);
    await call(this.#transport, "attachment", { socket: this.id, attachment: toBase64(bytes) });
    this.#attachment = bytes;
  }
  async setHeartbeat(heartbeat) {
    await call(this.#transport, "heartbeat", { socket: this.id, ...heartbeatBody(heartbeat) });
  }
  deserializeAttachment() {
    return decodeAttachment(this.#attachment);
  }
};
function hostWebSocketOf(transport, fields) {
  return new HostSocket(transport, fields);
}
function connectBody(url, options) {
  const headers = options?.headers;
  const pairs = Array.isArray(headers) ? headers : Object.entries(headers ?? {});
  return {
    url: String(url ?? ""),
    protocols: (options?.protocols ?? []).map(String),
    headers: pairs.map(([name, value]) => ({ name: String(name), value: String(value) })),
    autoResponses: (options?.autoResponses ?? []).map((pair) => ({
      request: routeFrame(pair.request),
      response: routeFrame(pair.response)
    })),
    attachment: toBase64(encodeAttachment(options?.attachment)),
    trustAnchors: (options?.trustAnchors ?? []).map((anchor) => typeof anchor === "string" ? pemBody(anchor) : toBase64(anchor)),
    serverName: String(options?.serverName ?? "")
  };
}
function pemBody(pem) {
  const match = /-----BEGIN CERTIFICATE-----([A-Za-z0-9+/=\s]+)-----END CERTIFICATE-----/.exec(pem);
  if (!match) {
    throw new PluginError("invalid_params", "a trust anchor PEM holds no CERTIFICATE block");
  }
  return match[1].replace(/\s+/g, "");
}
function socketsBinding(transport) {
  return Object.freeze({
    async connect(url, options) {
      const info = await call(transport, "connect", connectBody(url, options));
      return new HostSocket(transport, info);
    },
    async getWebSockets() {
      const reply = await call(transport, "list", {});
      const sockets = Array.isArray(reply.sockets) ? reply.sockets : [];
      return sockets.map((info) => new HostSocket(transport, info));
    },
    getWebSocket(id) {
      return new HostSocket(transport, { socket: String(id ?? "") });
    }
  });
}

// dist/origin.js
var ORIGIN_FRAME_PREFIX_BYTES = 4;
var MAX_ORIGIN_FRAME_HEAD_BYTES = 2 * (MAX_ORIGIN_HEADER_BYTES + MAX_ORIGIN_TARGET_BYTES) + 16 * 1024;
var HOP_BY_HOP = /* @__PURE__ */ new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade"
]);
var IGNORED = /* @__PURE__ */ new Set([
  "host",
  "forwarded",
  "x-forwarded-for",
  "x-forwarded-host",
  "x-forwarded-proto",
  "x-real-ip"
]);
function originTarget(url) {
  const parsed = new URL(url);
  return `${parsed.pathname}${parsed.search}`;
}
function requestHeaders(headers) {
  const out = [];
  headers.forEach((value, name) => {
    const lower = name.toLowerCase();
    if (HOP_BY_HOP.has(lower) || IGNORED.has(lower))
      return;
    out.push({ name: lower, value });
  });
  return out;
}
function bytesOf2(text2) {
  if (typeof text2 !== "string" || !text2)
    return new Uint8Array();
  const binary = atob(text2);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++)
    out[i] = binary.charCodeAt(i);
  return out;
}
function base64Of(bytes) {
  let binary = "";
  for (const byte of bytes)
    binary += String.fromCharCode(byte);
  return btoa(binary);
}
function connectResultOf(answer, sockets) {
  const socket = answer.socket;
  if (socket && typeof socket === "object") {
    return { socket: hostWebSocketOf(sockets, socket) };
  }
  const refused = answer.refused;
  if (refused && typeof refused === "object" && typeof refused.status === "number") {
    const headers = new Headers();
    if (Array.isArray(refused.headers)) {
      for (const field of refused.headers) {
        if (typeof field?.name === "string" && typeof field.value === "string") {
          headers.append(field.name, field.value);
        }
      }
    }
    const nullBody = [204, 205, 304].includes(refused.status);
    return {
      response: new Response(nullBody ? null : bytesOf2(refused.body), {
        status: refused.status,
        headers
      })
    };
  }
  throw PluginError.fromWire("internal", "the origin's upgrade answer is neither a socket nor a refusal");
}
function originBinding(transport, sockets) {
  return Object.freeze({
    async connect(request, options) {
      const head = {
        method: request.method,
        target: originTarget(request.url),
        headers: requestHeaders(request.headers),
        ...options?.clientAddress ? { clientAddress: options.clientAddress } : {}
      };
      const attachment = base64Of(encodeAttachment(options?.attachment));
      const reply = await transport.connect(head, attachment);
      if ("err" in reply)
        throw PluginError.fromWire(reply.err.code, reply.err.message);
      return connectResultOf(reply.ok, sockets);
    },
    async fetch(request, options) {
      const head = {
        method: request.method,
        target: originTarget(request.url),
        headers: requestHeaders(request.headers),
        ...options?.clientAddress ? { clientAddress: options.clientAddress } : {}
      };
      const reply = await transport.fetch(head, request.body);
      if ("err" in reply)
        throw PluginError.fromWire(reply.err.code, reply.err.message);
      const headers = new Headers();
      for (const field of reply.ok.headers)
        headers.append(field.name, field.value);
      const nullBody = [101, 204, 205, 304].includes(reply.ok.status);
      return new Response(nullBody ? null : reply.ok.body, { status: reply.ok.status, headers });
    }
  });
}
function encodeOriginFrame(head) {
  const json = new TextEncoder().encode(JSON.stringify(head));
  if (json.length > MAX_ORIGIN_FRAME_HEAD_BYTES) {
    throw PluginError.fromWire("invalid_params", "origin request head is too large");
  }
  const out = new Uint8Array(ORIGIN_FRAME_PREFIX_BYTES + json.length);
  new DataView(out.buffer).setUint32(0, json.length, false);
  out.set(json, ORIGIN_FRAME_PREFIX_BYTES);
  return out;
}
function framedBody(frame2, body) {
  const reader = body?.getReader();
  let sentHead = false;
  return new ReadableStream({
    async pull(controller) {
      if (!sentHead) {
        sentHead = true;
        controller.enqueue(frame2);
        return;
      }
      if (!reader) {
        controller.close();
        return;
      }
      const { done, value } = await reader.read();
      if (done)
        controller.close();
      else
        controller.enqueue(value);
    },
    async cancel(reason) {
      await reader?.cancel(reason);
    }
  });
}
async function readOriginResponse(body) {
  const reader = body.getReader();
  let buffered = new Uint8Array(0);
  let need = -1;
  for (; ; ) {
    if (need < 0 && buffered.length >= ORIGIN_FRAME_PREFIX_BYTES) {
      need = new DataView(buffered.buffer, buffered.byteOffset, buffered.length).getUint32(0, false);
      if (need > MAX_ORIGIN_FRAME_HEAD_BYTES) {
        await reader.cancel();
        throw PluginError.fromWire("internal", "origin response head is too large");
      }
    }
    if (need >= 0 && buffered.length >= ORIGIN_FRAME_PREFIX_BYTES + need)
      break;
    const { done, value } = await reader.read();
    if (done)
      throw PluginError.fromWire("internal", "origin response ended inside its head");
    const next = new Uint8Array(buffered.length + value.length);
    next.set(buffered);
    next.set(value, buffered.length);
    buffered = next;
  }
  const end = ORIGIN_FRAME_PREFIX_BYTES + need;
  const head = parseResponseHead(new TextDecoder().decode(buffered.subarray(4, end)));
  const rest = buffered.slice(end);
  const out = new ReadableStream({
    start(controller) {
      if (rest.length > 0)
        controller.enqueue(rest);
    },
    async pull(controller) {
      const { done, value } = await reader.read();
      if (done)
        controller.close();
      else
        controller.enqueue(value);
    },
    async cancel(reason) {
      await reader.cancel(reason);
    }
  });
  return { ...head, body: out };
}
function parseResponseHead(text2) {
  let value;
  try {
    value = JSON.parse(text2);
  } catch {
    throw PluginError.fromWire("internal", "origin response head is not JSON");
  }
  const record = value ?? {};
  const status = record.status;
  if (typeof status !== "number" || !Number.isInteger(status) || status < 100 || status > 599) {
    throw PluginError.fromWire("internal", "origin response head has no valid status");
  }
  const headers = [];
  for (const field of Array.isArray(record.headers) ? record.headers : []) {
    const f = field ?? {};
    if (typeof f.name !== "string" || typeof f.value !== "string") {
      throw PluginError.fromWire("internal", "origin response head has a malformed header");
    }
    headers.push({ name: f.name, value: f.value });
  }
  return { status, headers };
}
async function grantedOriginFetch(granted, auth, head, body) {
  let frame2;
  try {
    frame2 = encodeOriginFrame(head);
  } catch (err) {
    return { err: errorOf(err) };
  }
  let resp;
  try {
    resp = await granted.fetch("http://granted/origin/fetch", {
      method: "POST",
      headers: { ...auth, "content-type": "application/octet-stream" },
      body: framedBody(frame2, body),
      // Node's fetch needs this for a streamed body; workerd ignores it.
      duplex: "half"
    });
  } catch (err) {
    return { err: { code: "unavailable", message: `origin fetch: ${messageOf(err)}` } };
  }
  if (resp.status !== 200 || !resp.body) {
    const value = await resp.json().catch(() => null);
    return {
      err: {
        code: value?.error?.code || "internal",
        message: value?.error?.message || `origin fetch HTTP ${resp.status}`
      }
    };
  }
  try {
    return { ok: await readOriginResponse(resp.body) };
  } catch (err) {
    return { err: errorOf(err) };
  }
}
async function grantedOriginConnect(granted, auth, head, attachment) {
  let resp;
  try {
    resp = await granted.fetch("http://granted/origin/connect", {
      method: "POST",
      headers: { ...auth, "content-type": "application/json" },
      body: JSON.stringify({ request: head, attachment })
    });
  } catch (err) {
    return { err: { code: "unavailable", message: `origin connect: ${messageOf(err)}` } };
  }
  const value = await resp.json().catch(() => null);
  if (resp.status !== 200 || !value || typeof value !== "object") {
    const error = value?.error ?? null;
    return {
      err: {
        code: error?.code || "internal",
        message: error?.message || `origin connect HTTP ${resp.status}`
      }
    };
  }
  return { ok: value };
}
function errorOf(err) {
  if (err instanceof PluginError)
    return { code: err.code, message: err.message };
  return { code: "internal", message: messageOf(err) };
}
function messageOf(err) {
  return err instanceof Error ? err.message : String(err);
}

// dist/webhooks.js
var DEFAULT_WEBHOOK_PULL_BATCH = 10;
function checkWebhookName(name) {
  const text2 = String(name ?? "");
  if (text2.length === 0 || text2.length > MAX_WEBHOOK_NAME_BYTES || !/^[a-z0-9][a-z0-9-]*$/.test(text2)) {
    throw PluginError.fromWire("invalid_params", "malformed webhook name");
  }
  return text2;
}
function checkLeases(leases) {
  const list = Array.isArray(leases) ? leases.map(String) : [];
  if (list.length > MAX_WEBHOOK_PULL_BATCH) {
    throw PluginError.fromWire("invalid_params", `a webhook ack names at most ${MAX_WEBHOOK_PULL_BATCH} leases in each list`);
  }
  for (const lease of list) {
    if (lease.length === 0 || lease.length > MAX_WEBHOOK_LEASE_ID_BYTES || !/^[A-Za-z0-9_-]+$/.test(lease)) {
      throw PluginError.fromWire("invalid_params", "malformed webhook lease id");
    }
  }
  return list;
}
function fromBase643(text2) {
  if (typeof text2 !== "string" || text2 === "")
    return new Uint8Array();
  const bin = atob(text2);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++)
    out[i] = bin.charCodeAt(i);
  return out;
}
async function call2(transport, op, body) {
  const reply = await transport.call(op, body);
  if ("err" in reply) {
    throw PluginError.fromWire(reply.err.code || "internal", reply.err.message || "");
  }
  return reply.ok ?? {};
}
function headersOf(wire) {
  const headers = {};
  if (Array.isArray(wire)) {
    for (const header of wire) {
      if (header && typeof header.name === "string") {
        headers[header.name] = String(header.value ?? "");
      }
    }
  }
  return Object.freeze(headers);
}
function incomingWebhookRequest(wire) {
  return Object.freeze({
    name: String(wire?.name ?? ""),
    timestamp: new Date(Number(wire?.receivedAtUnixMs ?? 0) || 0),
    deadline: new Date(Number(wire?.deadlineUnixMs ?? 0) || 0),
    headers: headersOf(wire?.headers),
    body: wire?.body instanceof Uint8Array ? wire.body : new Uint8Array()
  });
}
async function webhookResponseOf(response) {
  if (!(response instanceof Response)) {
    throw PluginError.fromWire("invalid_params", "webhookRequest must return a Response");
  }
  const body = new Uint8Array(await response.arrayBuffer());
  if (body.byteLength > MAX_WEBHOOK_RESPONSE_BYTES) {
    throw PluginError.fromWire("payload_too_large", `webhook response of ${body.byteLength} bytes exceeds ${MAX_WEBHOOK_RESPONSE_BYTES}`);
  }
  const contentType = response.headers.get("content-type");
  return { status: response.status, ...contentType ? { contentType } : {}, body };
}
function messageOf2(wire) {
  return Object.freeze({
    leaseId: String(wire.leaseId ?? ""),
    timestamp: new Date(Number(wire.receivedAtUnixMs ?? 0) || 0),
    attempts: Number(wire.attempt ?? 0) || 0,
    headers: headersOf(wire.headers),
    body: fromBase643(wire.body)
  });
}
function webhooksBinding(transport) {
  return Object.freeze({
    async url(name) {
      const reply = await call2(transport, "url", { name: checkWebhookName(name) });
      return typeof reply.url === "string" && reply.url !== "" ? reply.url : null;
    },
    async pull(name, options) {
      const batchSize = Math.floor(Number(options?.batchSize ?? DEFAULT_WEBHOOK_PULL_BATCH));
      if (!(batchSize >= 1 && batchSize <= MAX_WEBHOOK_PULL_BATCH)) {
        throw PluginError.fromWire("invalid_params", `webhook batch size must be 1..=${MAX_WEBHOOK_PULL_BATCH}`);
      }
      const visibilityTimeoutMs = Math.floor(Number(options?.visibilityTimeoutMs ?? 0));
      if (!(visibilityTimeoutMs >= 0 && visibilityTimeoutMs <= MAX_WEBHOOK_VISIBILITY_MS)) {
        throw PluginError.fromWire("invalid_params", `webhook visibility timeout must be at most ${MAX_WEBHOOK_VISIBILITY_MS} ms`);
      }
      const reply = await call2(transport, "pull", {
        name: checkWebhookName(name),
        batchSize,
        visibilityTimeoutMs
      });
      const deliveries = Array.isArray(reply.deliveries) ? reply.deliveries : [];
      return { messages: deliveries.map(messageOf2), missed: reply.missed === true };
    },
    async ack(name, leases) {
      const acks = checkLeases(leases?.acks);
      const retries = checkLeases(leases?.retries);
      if (retries.some((lease) => acks.includes(lease))) {
        throw PluginError.fromWire("invalid_params", "a webhook lease is both acknowledged and retried");
      }
      await call2(transport, "ack", { name: checkWebhookName(name), acks, retries });
    }
  });
}

// dist/plugin.js
function unsupported(method) {
  return PluginError.fromWire("unsupported", `${method} not implemented`);
}
var ABI_ERROR_CODES = new Set(PLUGIN_ERROR_CODES);
function untypedCommitFailure(err) {
  const e = err;
  const code = e && typeof e === "object" ? typeof e.wireCode === "string" ? e.wireCode : typeof e.code === "string" ? e.code : void 0 : void 0;
  if (code !== void 0 && ABI_ERROR_CODES.has(code))
    return err;
  return PluginError.fromWire("outcome_unknown", `commit failed without a typed answer (${errorMessage(err)}); the transaction may or may not have committed`);
}
async function settleAuthorCall(target, allowed, method, args) {
  const fn = typeof method === "string" && allowed.includes(method) ? target[method] : void 0;
  if (typeof fn !== "function") {
    return { err: settledFailure(unsupported(String(method))) };
  }
  try {
    return {
      ok: await fn.apply(target, Array.isArray(args) ? args : [])
    };
  } catch (err) {
    return { err: settledFailure(err) };
  } finally {
    await drainDataPointSends();
  }
}
function utf8Bytes2(value) {
  return new TextEncoder().encode(String(value ?? "")).byteLength;
}
function errorMessage(err) {
  return err instanceof Error ? err.message : String(err);
}
function schemaMigrationOp(sql) {
  return { schema: sql };
}
function dataMigrationOp(sql) {
  return { data: sql };
}
var Destination = class extends RpcTarget {
  /**
   * Metadata without a body; `null` when the key is missing.
   *
   * @param _key - Object key.
   * @returns Metadata or `null` when the key is missing.
   */
  head(_key) {
    return Promise.reject(unsupported("head"));
  }
  /**
   * One page of keys under `options.prefix`.
   *
   * @param _options - Prefix, cursor, and limit.
   * @returns One page of object keys.
   */
  list(_options) {
    return Promise.reject(unsupported("list"));
  }
  /**
   * Streamed read. The body is a transferred stream, not a scalar.
   *
   * @param _key - Object key.
   * @param _options - Optional byte range.
   * @returns Metadata plus a transferred body stream.
   */
  get(_key, _options) {
    return Promise.reject(unsupported("get"));
  }
  /**
   * Streamed write. `body` ownership is transferred to the destination.
   *
   * @param _key - Object key.
   * @param _body - Byte stream.
   * @param _options - Optional content type / length.
   * @returns Bytes written and optional etag / sha256.
   */
  put(_key, _body, _options) {
    return Promise.reject(unsupported("put"));
  }
  /**
   * Server-side copy when the backend supports it.
   *
   * @param _from - Source key.
   * @param _to - Destination key.
   * @returns Bytes copied.
   */
  copy(_from, _to) {
    return Promise.reject(unsupported("copy"));
  }
  /**
   * Delete a key (no-op if missing).
   *
   * @param _key - Object key.
   * @returns Resolves when the delete is complete.
   */
  delete(_key) {
    return Promise.reject(unsupported("delete"));
  }
  /**
   * Finalize a destination-side staged object.
   *
   * @param _key - Object key.
   * @param _commitToken - Idempotency / commit token.
   * @returns Published object metadata.
   */
  commit(_key, _commitToken) {
    return Promise.reject(unsupported("commit"));
  }
  /**
   * Abort a destination-side staged object.
   *
   * @param _key - Object key.
   * @param _commitToken - Staging token to discard.
   * @returns Rejects with typed `unsupported` unless overridden.
   */
  abortStage(_key, _commitToken) {
    return Promise.reject(unsupported("abortStage"));
  }
  /**
   * Move one object (declare `storage.move`). Repeating a finished move
   * resolves with `alreadyMoved`.
   *
   * @param _from - Source key.
   * @param _to - Target key.
   * @param _options - Overwrite and source preconditions.
   * @returns How the move was done.
   */
  move(_from, _to, _options) {
    return Promise.reject(unsupported("move"));
  }
  /**
   * Move a set of objects or a whole prefix, one page per call (declare
   * `storage.moveMany`). Safe to repeat.
   *
   * @param _request - Pairs or prefix, cursor, and options.
   * @returns Per-key outcomes and the continuation.
   */
  moveMany(_request) {
    return Promise.reject(unsupported("moveMany"));
  }
  /**
   * Delete only the listed version of a key, enforced by the provider.
   *
   * @param _key - Source key.
   * @param _etag - Nonempty identity from the listing or probe.
   * @returns Resolves after the identified object is gone.
   */
  deleteIfMatch(_key, _etag) {
    return Promise.reject(unsupported("deleteIfMatch"));
  }
  /**
   * Remove up to `MAX_BATCH_KEYS` objects (declare `storage.deleteMany`).
   *
   * @param _keys - Object keys.
   * @returns One outcome per key, in order; a missing key succeeds.
   */
  deleteMany(_keys) {
    return Promise.reject(unsupported("deleteMany"));
  }
  /**
   * Probe up to `MAX_BATCH_KEYS` objects (declare `storage.headMany`).
   *
   * @param _keys - Object keys.
   * @returns One entry per key, in order; `null` when missing.
   */
  headMany(_keys) {
    return Promise.reject(unsupported("headMany"));
  }
  /**
   * Keys changed since a cursor (declare `storage.changes`).
   *
   * @param _request - Cursor and page size.
   * @returns One page of changes.
   */
  changes(_request) {
    return Promise.reject(unsupported("changes"));
  }
  /**
   * Translate up to `MAX_BATCH_KEYS` host keys into the keys this
   * destination stores them under (declare `storage.translateKeys`). A host
   * key is `/`-joined segments, none empty, `.`, `..` or holding `\` or a
   * control character; return a relative key with the same properties. The
   * same host key must always translate to the same key. Without the
   * feature the host stores each host key as written.
   *
   * @param _keys - Host keys.
   * @returns One translated key per host key, in order.
   */
  translateKeys(_keys) {
    return Promise.reject(unsupported("translateKeys"));
  }
};
var Source = class extends RpcTarget {
  /**
   * Opens `key` for streamed reading.
   *
   * @param _key - Object key.
   * @returns Metadata plus a transferred body stream.
   */
  open(_key) {
    return Promise.reject(unsupported("open"));
  }
};
var ProgressSink = class extends RpcTarget {
  /**
   * Reports `percent` in `0..=100` and an operator-facing `message`.
   *
   * @param _percent - Completion percent.
   * @param _message - Operator-facing status.
   * @returns Resolves when the host records progress.
   */
  report(_percent, _message) {
    return Promise.reject(unsupported("report"));
  }
};
var AdapterDatabaseSession = class extends RpcTarget {
  /**
   * Typed SQL-contract advertisement.
   *
   * @returns Guest `DbCapabilities`.
   */
  capabilities() {
    return Promise.reject(unsupported("capabilities"));
  }
  /**
   * Typed atomic batch (`ExecuteRequest` → `ExecuteReply`).
   *
   * @param _request - Cap'n `ExecuteRequest` (structured Workers RPC object).
   * @returns `ExecuteReply`.
   */
  execute(_request) {
    return Promise.reject(unsupported("execute"));
  }
  /**
   * The same atomic batch as {@link AdapterDatabaseSession.execute}, answered
   * as `ExecuteStreamFrame` messages counted against the advertised
   * `maxStreamedResultBytes` / `maxStreamedResultRows`; optional. Adapters
   * that advertise `0` for both leave the default, which answers
   * `unsupported`.
   *
   * Return the frames whole as a `Uint8Array`, or a {@link StreamedFrames}
   * function the SDK calls when the host reads the reply, so a read runs and
   * leaves the isolate while the host drains it. Frames past one scalar
   * (`MAX_SCALAR_BYTES`) travel as a stream either way. A batch that writes
   * must commit before it answers, so no tentative row is ever sent.
   * `executeAdapterBatchStreamed` does both: it answers a small read-only
   * batch inline, streams a larger one, and commits any other batch, with
   * its replay receipt, first.
   *
   * @param _request - Proven statements plus isolation and receipt.
   * @returns The frames, or a function that makes them on the host's read.
   */
  executeStreamed(_request) {
    return Promise.reject(unsupported("executeStreamed"));
  }
  /**
   * Close the adapter session.
   *
   * @returns Resolves when the session is closed.
   */
  close() {
    return Promise.resolve();
  }
  /**
   * Bootstrap-only diagnostic metadata (`DbBootstrap`); optional.
   *
   * @returns Engine identity for diagnostics.
   */
  bootstrap() {
    return Promise.reject(unsupported("bootstrap"));
  }
  /**
   * Identity high-water marks for a logical export; optional.
   *
   * @returns One row per identity column.
   */
  exportIdentity() {
    return Promise.reject(unsupported("exportIdentity"));
  }
  /**
   * Restore identity high-water marks after a logical import; optional.
   *
   * @param _rows - Rows from an earlier {@link AdapterDatabaseSession.exportIdentity}.
   * @returns Resolves when the marks are applied.
   */
  importIdentity(_rows) {
    return Promise.reject(unsupported("importIdentity"));
  }
  /**
   * Names of user relations the host may drop before a restore; optional.
   *
   * @returns Relation names.
   */
  listUserRelations() {
    return Promise.reject(unsupported("listUserRelations"));
  }
  /**
   * Prepare the engine for a unit restore (disable constraints, …); optional.
   *
   * @returns Resolves when the engine is ready for the restore.
   */
  prepareUnitRestore() {
    return Promise.reject(unsupported("prepareUnitRestore"));
  }
  /**
   * Drop the named user relations; optional.
   *
   * @param _names - Relation names from {@link AdapterDatabaseSession.listUserRelations}.
   * @returns Resolves when the relations are gone.
   */
  dropUserRelations(_names) {
    return Promise.reject(unsupported("dropUserRelations"));
  }
  /**
   * Re-check constraints after a unit restore; optional.
   *
   * @returns Resolves when every constraint holds.
   */
  assertRestoreConstraints() {
    return Promise.reject(unsupported("assertRestoreConstraints"));
  }
  /**
   * Open one consistent, read-only view of this unit for backup capture;
   * optional. Every read through {@link AdapterDatabaseSession.executeOnHandle}
   * and {@link AdapterDatabaseSession.exportHandleIdentity} must see the same
   * point in time. Adapters that advertise `consistentBackupRead` implement
   * it their own way (a read transaction, an exported copy).
   *
   * @returns The opened view; `replacesInPlace` is `false`.
   */
  openReadView() {
    return Promise.reject(unsupported("openReadView"));
  }
  /**
   * Open a fresh, empty staging unit beside the live one for restore;
   * optional. Writes land only in the staging unit until
   * {@link AdapterDatabaseSession.commitStagedUnit}. Adapters that advertise
   * `atomicUnitRestore` implement it.
   *
   * @returns The staging unit and whether committing replaces the live unit in place.
   */
  openStagedUnit() {
    return Promise.reject(unsupported("openStagedUnit"));
  }
  /**
   * Run one atomic batch on a read view (reads only) or a staged unit.
   *
   * @param _handle - `DbUnitHandle.id` from this session.
   * @param _request - Proven statements plus isolation and receipt.
   * @returns `ExecuteReply`.
   */
  executeOnHandle(_handle, _request) {
    return Promise.reject(unsupported("executeOnHandle"));
  }
  /**
   * Identity high-water marks as the handle sees them.
   *
   * @param _handle - `DbUnitHandle.id` from this session.
   * @returns One row per identity column.
   */
  exportHandleIdentity(_handle) {
    return Promise.reject(unsupported("exportHandleIdentity"));
  }
  /**
   * Apply identity high-water marks to a staged unit.
   *
   * @param _handle - Staged `DbUnitHandle.id` from this session.
   * @param _rows - High-water rows to apply.
   * @returns Resolves when the marks are applied.
   */
  importHandleIdentity(_handle, _rows) {
    return Promise.reject(unsupported("importHandleIdentity"));
  }
  /**
   * Fail unless every constraint of the staged unit holds.
   *
   * @param _handle - Staged `DbUnitHandle.id` from this session.
   * @returns Resolves when every constraint holds.
   */
  assertHandleConstraints(_handle) {
    return Promise.reject(unsupported("assertHandleConstraints"));
  }
  /**
   * Atomically make the staged unit the live unit and close the handle:
   * afterwards either the whole restored unit is live or the old one still is.
   *
   * @param _handle - Staged `DbUnitHandle.id` from this session.
   * @returns `unitRef` is empty for an in-place swap, else the new unit's identity.
   */
  commitStagedUnit(_handle) {
    return Promise.reject(unsupported("commitStagedUnit"));
  }
  /**
   * Release a read view, a snapshot or a transaction (rolling it back), or
   * discard an uncommitted staged unit. Unknown or already-closed handles
   * are success.
   *
   * @param _handle - `DbUnitHandle.id` from this session.
   * @returns Resolves when the handle is released.
   */
  closeHandle(_handle) {
    return Promise.resolve();
  }
  /**
   * Start listening for commit hints on `channels`; optional. Adapters that
   * advertise `nativeSubscriptions` implement it: the reply comes only once
   * the subscription is listening, so a commit after it is never missed.
   * Channels are 1 to 32 bytes of `a`-`z`, `0`-`9` and `_`, starting with a
   * letter, at most `MAX_SUBSCRIPTION_CHANNELS` of them.
   *
   * @param _channels - The channels to hear, as the host names them.
   * @returns The subscription, already listening.
   */
  subscribe(_channels) {
    return Promise.reject(unsupported("subscribe"));
  }
  /**
   * Wait up to `waitMs` (at most `MAX_NOTIFICATION_WAIT_MS`) for hints on a
   * subscription. Answers at once with what arrived since the last answer,
   * each channel once, or with empty `channels` when the wait ends; sets
   * `resynced` when hints may have been lost (a reconnected listener), so
   * the host re-reads everything.
   *
   * @param _subscription - `DbSubscription.id` from this session.
   * @param _waitMs - Longest wait, in milliseconds.
   * @returns The channels heard, and whether the host must reconcile.
   */
  awaitNotifications(_subscription, _waitMs) {
    return Promise.reject(unsupported("awaitNotifications"));
  }
  /**
   * Stop a subscription. Unknown or already-closed ids are success.
   *
   * @param _subscription - `DbSubscription.id` from this session.
   * @returns Resolves when the subscription is gone.
   */
  unsubscribe(_subscription) {
    return Promise.resolve();
  }
  /**
   * Open a read-only snapshot fixed at one point in time before this
   * returns; batches through {@link AdapterDatabaseSession.executeOnHandle}
   * may only `SELECT`, and the adapter ends the snapshot when its lifetime
   * passes. Optional: adapters that advertise `maxSnapshotMillis` override
   * it; the default answers `unsupported`.
   *
   * @param _lifetimeMillis - Requested lifetime (`0` = 30 s), clamped to `maxSnapshotMillis`.
   * @returns The snapshot handle, unguessable and scoped to this session.
   */
  openSnapshot(_lifetimeMillis) {
    return Promise.reject(unsupported("openSnapshot"));
  }
  /**
   * Begin a serializable read-write transaction pinned to one connection.
   * Batches through {@link AdapterDatabaseSession.executeOnHandle} run in
   * order inside it; when the lifetime passes before commit is sent, the
   * adapter rolls back and refuses further calls. Optional: adapters that
   * advertise `maxTransactionMillis` override it; the default answers
   * `unsupported`.
   *
   * @param _lifetimeMillis - Requested lifetime (`0` = 2 s), clamped to `maxTransactionMillis`.
   * @param _label - Host operation name, for the adapter's logs only.
   * @returns The transaction handle, unguessable and scoped to this session.
   */
  beginTransaction(_lifetimeMillis, _label) {
    return Promise.reject(unsupported("beginTransaction"));
  }
  /**
   * Commit a transaction and close its handle. Resolving means committed;
   * reject with `outcome_unknown` when commit was sent but its result never
   * came back, `transaction_aborted` for a retryable confirmed rollback
   * (serialization failure or deadlock), and any other error for a
   * confirmed rollback of this commit. A handle the session no longer holds
   * answers `not_found`, which never resolves an earlier `outcome_unknown`
   * for it: the host reconciles that from its receipt.
   *
   * @param _handle - Transaction `DbUnitHandle.id` from this session.
   * @returns Resolves once the commit is confirmed.
   */
  commitTransaction(_handle) {
    return Promise.reject(unsupported("commitTransaction"));
  }
  /**
   * Roll a transaction back and close its handle. Unknown, expired or
   * already-closed transactions are success.
   *
   * @param _handle - Transaction `DbUnitHandle.id` from this session.
   * @returns Resolves when the transaction is rolled back.
   */
  rollbackTransaction(_handle) {
    return Promise.resolve();
  }
};
function scopeGranted(granted, scope) {
  return granted.includes(scope) || granted.includes(scope.replace(/@.*(?=:)/, ""));
}
var EVENTS_METHODS = ["publish", "read"];
var NOTIFY_METHODS = ["raise", "report"];
var AI_METHODS = ["run"];
var QUEUE_METHODS = ["send", "sendBatch"];
var KV_METHODS = ["get", "getWithMetadata", "put", "delete", "list"];
var BUCKET_METHODS = ["head", "list", "get", "put", "delete"];
function unwrapGrantedReply(reply) {
  if (reply && typeof reply === "object") {
    if ("err" in reply && reply.err && typeof reply.err === "object") {
      return throwGranted(reply.err);
    }
    if ("ok" in reply)
      return reply.ok;
  }
  throw PluginError.fromWire("internal", "granted binding reply has neither ok nor err");
}
function throwGranted(err) {
  throw PluginError.fromWire(typeof err.code === "string" && err.code ? err.code : "internal", typeof err.message === "string" ? err.message : "", typeof err.details === "string" ? err.details : "");
}
function settledBinding(transport, methods) {
  const binding = {};
  for (const method of methods) {
    binding[method] = async (...args) => unwrapGrantedReply(await transport.settle(method, args));
  }
  return Object.freeze(binding);
}
function decodeExtensibleConfig(cfg) {
  if (cfg == null)
    return {};
  if (typeof cfg !== "object")
    return {};
  const record = cfg;
  const payload = record.payload;
  let text2 = "";
  if (payload instanceof Uint8Array) {
    text2 = new TextDecoder().decode(payload);
  } else if (payload instanceof ArrayBuffer) {
    text2 = new TextDecoder().decode(new Uint8Array(payload));
  } else if (typeof payload === "string") {
    text2 = payload;
  } else if (payload && typeof payload === "object" && !("schemaVersion" in record)) {
    return payload;
  }
  const mediaType = String(record.mediaType ?? "");
  if (!text2.trim())
    return {};
  if (mediaType === "" || /json/i.test(mediaType)) {
    try {
      const parsed = JSON.parse(text2);
      return parsed === null || typeof parsed !== "object" ? {} : parsed;
    } catch {
      return {};
    }
  }
  return { mediaType, text: text2 };
}
function jsonPayload(value) {
  return {
    schemaVersion: 1,
    mediaType: "application/json",
    payload: new TextEncoder().encode(JSON.stringify(value ?? null))
  };
}
function cliArgs(params) {
  const out = {};
  for (const arg of params?.args ?? []) {
    if (arg && typeof arg.name === "string")
      out[arg.name] = String(arg.value ?? "");
  }
  return out;
}
function invocationEnv(rawEnv, context, waitUntil) {
  const merged = { ...rawEnv ?? {} };
  if (context && typeof context === "object") {
    if (context.config !== void 0)
      merged.CONFIG = decodeExtensibleConfig(context.config);
    if (context.secrets !== void 0)
      merged.SECRETS = decodeExtensibleConfig(context.secrets);
    if (context.storage)
      merged.WORK_FS = context.storage;
    if (context.events) {
      const scopes = Array.isArray(context.scopes) ? context.scopes : [];
      merged.EVENTS = {
        ...settledBinding(context.events, EVENTS_METHODS),
        granted: (scope) => scopeGranted(scopes, scope)
      };
    }
    if (context.notify) {
      merged.NOTIFY = settledBinding(context.notify, NOTIFY_METHODS);
    }
    if (context.bindings) {
      const { bindings } = context;
      const call3 = async (method, argument) => unwrapGrantedReply(await bindings.settle(method, [argument]));
      const scopes = Array.isArray(context.scopes) ? context.scopes : [];
      const doings = activityBinding(call3, scopes);
      if (doings)
        merged.ACTIVITY = doings;
      const patrons = patronsBinding(call3, scopes);
      if (patrons)
        merged.PATRONS = patrons;
      const library = libraryBinding(call3, scopes);
      if (library)
        merged.LIBRARY = library;
      const discover = discoverBinding(call3, scopes);
      if (discover)
        merged.DISCOVER = discover;
    }
    if (context.ai)
      merged.AI = settledBinding(context.ai, AI_METHODS);
    if (Array.isArray(context.databases)) {
      for (const entry of context.databases) {
        if (!entry || typeof entry.name !== "string" || !entry.name)
          continue;
        if (entry.database) {
          merged[entry.name] = entry.database;
        } else if (entry.transport) {
          merged[entry.name] = transportDatabase(entry.transport);
        }
      }
    }
    if (Array.isArray(context.queues)) {
      for (const entry of context.queues) {
        if (!entry || typeof entry.name !== "string" || !entry.name || !entry.queue)
          continue;
        merged[entry.name] = settledBinding(entry.queue, QUEUE_METHODS);
      }
    }
    if (Array.isArray(context.kv)) {
      for (const entry of context.kv) {
        if (!entry || typeof entry.name !== "string" || !entry.name || !entry.kv)
          continue;
        merged[entry.name] = settledBinding(entry.kv, KV_METHODS);
      }
    }
    if (Array.isArray(context.buckets)) {
      for (const entry of context.buckets) {
        if (!entry || typeof entry.name !== "string" || !entry.name || !entry.bucket)
          continue;
        merged[entry.name] = settledBinding(entry.bucket, BUCKET_METHODS);
      }
    }
    if (Array.isArray(context.metricsDatasets)) {
      const budget = { written: 0 };
      for (const entry of context.metricsDatasets) {
        if (!entry || typeof entry.name !== "string" || !entry.name || !entry.dataset)
          continue;
        const transport = entry.dataset;
        merged[entry.name] = metricsDatasetBinding(async (points) => unwrapGrantedReply(await transport.settle("writeDataPoints", [points])), budget, waitUntil);
      }
    }
    const sockets = socketsTransportOf(context);
    if (sockets)
      merged[sockets.name] = socketsBinding(sockets.sockets);
    if (context.origin)
      merged.ORIGIN = originBinding(context.origin, sockets?.sockets);
    if (context.webhooks)
      merged.WEBHOOKS = webhooksBinding(context.webhooks);
    if (context.network && typeof context.network === "object") {
      merged.NETWORK = Object.freeze(normalizeNetworkGrant(context.network));
    }
  }
  delete merged.HOST_ENV;
  delete merged.HOST_FILES;
  const hostEnv = hostValues(context?.hostEnv);
  if (hostEnv)
    merged.HOST_ENV = hostEnv;
  const hostFiles = hostValues(context?.hostFiles);
  if (hostFiles)
    merged.HOST_FILES = hostFiles;
  return Object.freeze(merged);
}
function hostValues(values) {
  if (!values || typeof values !== "object")
    return void 0;
  const out = {};
  for (const [key, value] of Object.entries(values)) {
    if (typeof value === "string")
      out[key] = value;
  }
  return Object.freeze(out);
}
function normalizeNetworkGrant(grant) {
  return {
    outbound: grant.outbound === true,
    domains: Array.isArray(grant.domains) ? grant.domains : [],
    tcp: Array.isArray(grant.tcp) ? grant.tcp : [],
    settings: Array.isArray(grant.settings) ? grant.settings : []
  };
}
function transportDatabase(entry) {
  const transport = entry;
  const execute = typeof transport.executeBytes === "function" ? async (request) => decodeExecuteResultReply(await transport.executeBytes(encodeExecuteRequest(request))) : (request) => transport.execute(request);
  const readLimits = typeof transport.limitsBytes === "function" ? async () => decodeDbCapabilitiesReply(await transport.limitsBytes()) : typeof transport.limits === "function" ? () => transport.limits() : void 0;
  const streamed = typeof transport.openStreamedBytes === "function" ? (request) => transport.openStreamedBytes(encodeExecuteRequest(request)) : typeof transport.executeStreamed === "function" ? (request) => transport.executeStreamed(request) : void 0;
  return createDatabaseBinding({
    execute,
    ...readLimits ? { limits: readLimits } : {},
    ...streamed ? { executeStreamed: streamed } : {}
  });
}
function socketsTransportOf(context) {
  const list = context && Array.isArray(context.sockets) ? context.sockets : [];
  return list.find((entry) => entry && typeof entry.name === "string" && entry.name !== "" && entry.sockets);
}
function applyInvocationEnv(instance, context) {
  const target = instance;
  const ctx = target.ctx;
  const waitUntil = ctx && typeof ctx.waitUntil === "function" ? (promise) => ctx.waitUntil?.(promise) : void 0;
  const merged = invocationEnv(target.env, context, waitUntil);
  try {
    target.env = merged;
  } catch {
    Object.defineProperty(instance, "env", { value: merged, configurable: true });
  }
}
function invocationOf(context) {
  const inv = context && typeof context === "object" ? context.invocation ?? {} : {};
  return Object.freeze({
    id: String(inv.id ?? ""),
    accountId: String(inv.accountId ?? ""),
    deadlineUnixMs: Number(inv.deadlineUnixMs ?? 0) || 0,
    correlationId: String(inv.correlationId ?? ""),
    causationId: String(inv.causationId ?? ""),
    purpose: inv.purpose === "provision" ? "provision" : "serve"
  });
}
function unixMs(value) {
  if (value instanceof Date)
    return value.getTime();
  const n = Number(value ?? 0);
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}
function checkpointText(checkpoint) {
  if (checkpoint === void 0 || checkpoint === null)
    return "";
  const text2 = typeof checkpoint === "string" ? checkpoint : JSON.stringify(checkpoint);
  if (utf8Bytes2(text2) > MAX_CHECKPOINT_BYTES) {
    throw PluginError.fromWire("payload_too_large", `checkpoint is ${utf8Bytes2(text2)} bytes; exceeds maxCheckpointBytes (${MAX_CHECKPOINT_BYTES})`);
  }
  return text2;
}
var EventMessage = class {
  #result = null;
  /** Outbox event id. */
  id;
  /** Event type (`book_acquired`, …). */
  type;
  /** Schema version of {@link EventMessage.body}. */
  schemaVersion;
  /** When the producer observed the fact. */
  timestamp;
  /** Delivery counter, starting at 1. */
  attempts;
  /** Account scope; empty for host-wide events. */
  accountId;
  /** Producer plugin id; empty when unknown. */
  source;
  /** Trace correlation id. */
  correlationId;
  /** Id of the command or event that caused this one. */
  causationId;
  /** Consumer-side idempotency key; stable across redeliveries. */
  deduplicationKey;
  /** Encoded payload bytes. */
  body;
  /** Resume ordinal; distinct from `attempts`. */
  invocationSequence;
  /** True when this delivery resumes a prior `suspend()`. */
  resumePending;
  /** Checkpoint from the prior `suspend()`, or `null`. */
  checkpoint;
  /** Raw wire envelope. */
  raw;
  constructor(event) {
    const e = event && typeof event === "object" ? event : {};
    this.id = String(e.eventId ?? "");
    this.type = String(e.eventType ?? "");
    this.schemaVersion = Number(e.schemaVersion ?? 0) || 0;
    this.timestamp = new Date(Number(e.occurredAtUnixMs ?? 0) || 0);
    this.attempts = Number(e.deliveryAttempt ?? 1) || 1;
    this.accountId = String(e.accountId ?? "");
    this.source = String(e.source ?? "");
    this.correlationId = String(e.correlationId ?? "");
    this.causationId = String(e.causationId ?? "");
    this.deduplicationKey = String(e.deduplicationKey ?? "");
    const payload = e.payload;
    this.body = payload instanceof Uint8Array ? payload : payload instanceof ArrayBuffer ? new Uint8Array(payload) : new Uint8Array();
    this.invocationSequence = Number(e.invocationSequence ?? 0) || 0;
    this.resumePending = Boolean(e.resumePending);
    const checkpointJson = String(e.checkpointJson ?? "");
    this.checkpoint = checkpointJson ? Object.freeze({
      json: checkpointJson,
      schemaVersion: Number(e.checkpointSchemaVersion ?? 0) || 0
    }) : null;
    this.raw = e;
  }
  /**
   * Decode {@link EventMessage.body} as JSON.
   *
   * @returns Parsed payload (`{}` for an empty body).
   */
  json() {
    if (this.body.byteLength === 0)
      return {};
    return JSON.parse(new TextDecoder().decode(this.body));
  }
  /**
   * Recorded outcome.
   *
   * @returns The outcome, or `null` while undecided.
   */
  get result() {
    return this.#result;
  }
  #record(result) {
    if (this.#result === null)
      this.#result = Object.freeze(result);
  }
  /** Mark handled; the host marks the event delivered. */
  ack() {
    this.#record({ kind: "ack" });
  }
  /**
   * Redeliver later: at `retryAt`, after `delaySeconds`, or — when both are
   * omitted — whenever the host's backoff chooses.
   *
   * @param options - Redelivery timing and reason.
   */
  retry(options) {
    const explicit = unixMs(options?.retryAt);
    const delay = Number(options?.delaySeconds ?? 0) || 0;
    this.#record({
      kind: "retry",
      retryAtUnixMs: explicit || (delay > 0 ? Date.now() + Math.floor(delay * 1e3) : 0),
      reason: String(options?.reason ?? "")
    });
  }
  /**
   * Stop delivering; the host records `reason`.
   *
   * @param reason - Short operator-facing reason.
   */
  reject(reason) {
    this.#record({ kind: "reject", reason: String(reason ?? "") });
  }
  /**
   * Park for operator review.
   *
   * @param reason - Short operator-facing reason.
   */
  deadLetter(reason) {
    this.#record({ kind: "deadLetter", reason: String(reason ?? "") });
  }
  /**
   * Release with a bounded checkpoint; the host redelivers at `wakeAt` or
   * when a `wakeOnEventType` event arrives.
   *
   * @param options - Checkpoint and wake conditions.
   */
  suspend(options) {
    const opts = options ?? {};
    this.#record({
      kind: "suspended",
      checkpointJson: checkpointText(opts.checkpoint),
      checkpointSchemaVersion: Number(opts.checkpointSchemaVersion ?? 1) || 1,
      wakeAtUnixMs: unixMs(opts.wakeAt),
      wakeOnEventType: String(opts.wakeOnEventType ?? ""),
      wakeOnFilterJson: opts.wakeOnFilter === void 0 || opts.wakeOnFilter === null ? "" : typeof opts.wakeOnFilter === "string" ? opts.wakeOnFilter : JSON.stringify(opts.wakeOnFilter)
    });
  }
};
var EventBatch = class {
  /** Messages in delivery order. */
  messages;
  /** Invocation identity of this delivery. */
  invocation;
  constructor(events, invocation) {
    this.messages = Object.freeze((Array.isArray(events) ? events : []).map((event) => new EventMessage(event)));
    this.invocation = invocation ?? invocationOf(void 0);
  }
  /**
   * Event type shared by the batch.
   *
   * @returns The shared type, or `""` when mixed or empty.
   */
  get type() {
    const first = this.messages[0]?.type ?? "";
    return this.messages.every((m) => m.type === first) ? first : "";
  }
  /** Ack every message. */
  ackAll() {
    for (const m of this.messages)
      m.ack();
  }
  /**
   * Retry every message.
   *
   * @param options - Redelivery timing and reason.
   */
  retryAll(options) {
    for (const m of this.messages)
      m.retry(options);
  }
};
function eventBatchResults(batch, failed) {
  return batch.messages.map((m) => {
    if (m.result)
      return m.result;
    if (failed !== void 0) {
      return { kind: "retry", retryAtUnixMs: 0, reason: errorMessage(failed) };
    }
    return { kind: "ack" };
  });
}
var QueueMessage = class {
  #result = null;
  /** Outbox row id; stable across redeliveries. */
  id;
  /** When the producer sent the message. */
  timestamp;
  /** Encoded body bytes. */
  body;
  /** Body encoding: `json`, `text`, or `bytes`. */
  contentType;
  /** Delivery counter, starting at 1. */
  attempts;
  /** Producer plugin id; empty when the host sent it. */
  source;
  /** Raw wire envelope. */
  raw;
  constructor(message) {
    const m = message && typeof message === "object" ? message : {};
    this.id = String(m.id ?? "");
    this.timestamp = new Date(Number(m.timestampUnixMs ?? 0) || 0);
    const body = m.body;
    this.body = body instanceof Uint8Array ? body : body instanceof ArrayBuffer ? new Uint8Array(body) : new Uint8Array();
    this.contentType = String(m.contentType ?? "") || "json";
    this.attempts = Number(m.attempts ?? 1) || 1;
    this.source = String(m.source ?? "");
    this.raw = m;
  }
  /**
   * Decode {@link QueueMessage.body} as JSON.
   *
   * @returns Parsed body (`null` for an empty body).
   */
  json() {
    if (this.body.byteLength === 0)
      return null;
    return JSON.parse(new TextDecoder().decode(this.body));
  }
  /**
   * Decode {@link QueueMessage.body} as UTF-8 text.
   *
   * @returns The body text.
   */
  text() {
    return new TextDecoder().decode(this.body);
  }
  /**
   * Recorded outcome.
   *
   * @returns The outcome, or `null` while undecided.
   */
  get result() {
    return this.#result;
  }
  #record(result) {
    if (this.#result === null)
      this.#result = Object.freeze(result);
  }
  /** Mark handled; the host marks the message delivered. */
  ack() {
    this.#record({ kind: "ack" });
  }
  /**
   * Redeliver later: after `delaySeconds`, or — when omitted — after the
   * consumer's `retry_delay`.
   *
   * @param options - Redelivery timing and reason.
   */
  retry(options) {
    this.#record({
      kind: "retry",
      delaySeconds: Math.max(0, Math.floor(Number(options?.delaySeconds ?? 0) || 0)),
      reason: String(options?.reason ?? "")
    });
  }
};
var QueueBatch = class {
  /** Queue the messages were sent to. */
  queue;
  /** Messages in delivery order. */
  messages;
  /** Invocation identity of this delivery. */
  invocation;
  constructor(queue, messages, invocation) {
    this.queue = String(queue ?? "");
    this.messages = Object.freeze((Array.isArray(messages) ? messages : []).map((message) => new QueueMessage(message)));
    this.invocation = invocation ?? invocationOf(void 0);
  }
  /** Ack every message. */
  ackAll() {
    for (const m of this.messages)
      m.ack();
  }
  /**
   * Retry every message.
   *
   * @param options - Redelivery timing and reason.
   */
  retryAll(options) {
    for (const m of this.messages)
      m.retry(options);
  }
};
function queueBatchResults(batch, failed) {
  return batch.messages.map((m) => {
    if (m.result)
      return m.result;
    if (failed !== void 0) {
      return { kind: "retry", delaySeconds: 0, reason: errorMessage(failed) };
    }
    return { kind: "ack" };
  });
}
var JobController = class {
  #result = null;
  #progress;
  #abort;
  /** Full durable envelope as delivered. */
  invocation;
  /** Unique id of this invocation attempt. */
  id;
  /** Command type the handler dispatches on. */
  type;
  /** Command payload JSON text. */
  payloadJson;
  /** Schema version of {@link JobController.payloadJson}. */
  payloadSchemaVersion;
  /** Caller idempotency key. */
  idempotencyKey;
  /** Failure retry counter, starting at 1. */
  attempt;
  /** Deadline hint (Unix ms); the host fence is authoritative. */
  deadlineUnixMs;
  /** Trace correlation id. */
  correlationId;
  /** Id of the event or command that caused this job. */
  causationId;
  /** Resume ordinal. */
  invocationSequence;
  /** Step id within a multi-step command; empty when single-step. */
  stepId;
  /** Checkpoint from the prior `suspend()`, or `null`. */
  checkpoint;
  /** Granted byte source, when the job has input. */
  input;
  /** Granted object store, when the job has output. */
  output;
  /** Aborts when the host cancels the invocation. */
  signal;
  constructor(invocation, granted) {
    const inv = invocation && typeof invocation === "object" ? invocation : {};
    this.invocation = Object.freeze({ ...inv });
    this.id = String(inv.invocationId ?? "");
    this.type = String(inv.commandType ?? "");
    this.payloadJson = String(inv.payloadJson ?? "");
    this.payloadSchemaVersion = Number(inv.payloadSchemaVersion ?? 0) || 0;
    this.idempotencyKey = String(inv.idempotencyKey ?? "");
    this.attempt = Number(inv.attempt ?? 1) || 1;
    this.deadlineUnixMs = Number(inv.deadlineUnixMs ?? 0) || 0;
    this.correlationId = String(inv.correlationId ?? "");
    this.causationId = String(inv.causationId ?? "");
    this.invocationSequence = Number(inv.invocationSequence ?? 0) || 0;
    this.stepId = String(inv.stepId ?? "");
    const checkpointJson = String(inv.checkpointJson ?? "");
    this.checkpoint = checkpointJson ? Object.freeze({
      json: checkpointJson,
      schemaVersion: Number(inv.checkpointSchemaVersion ?? 0) || 0
    }) : null;
    this.input = granted?.input ?? null;
    this.output = granted?.output ?? null;
    this.#progress = granted?.progress ?? null;
    this.#abort = new AbortController();
    this.signal = this.#abort.signal;
    const cancel = granted?.cancel;
    if (cancel && typeof cancel.wait === "function") {
      Promise.resolve().then(() => cancel.wait()).then(() => this.#abort.abort(PluginError.fromWire("cancelled", "job cancelled by host")), () => {
      });
    }
  }
  /**
   * Decode {@link JobController.payloadJson}.
   *
   * @returns Parsed payload (`{}` when empty).
   */
  json() {
    return this.payloadJson ? JSON.parse(this.payloadJson) : {};
  }
  /**
   * Report `percent` in `0..=100` with an operator-facing `message`.
   *
   * @param percent - Completion percent.
   * @param message - Operator-facing status.
   * @returns Resolves when the host records progress.
   */
  async progress(percent, message) {
    if (!this.#progress)
      return;
    await this.#progress.report(Number(percent) || 0, String(message ?? ""));
  }
  /**
   * Recorded terminal outcome.
   *
   * @returns The outcome, or `null` while the job is still running.
   */
  get result() {
    return this.#result;
  }
  #record(result) {
    if (this.#result === null)
      this.#result = Object.freeze(result);
  }
  /**
   * Release with a bounded checkpoint; the host resumes at `wakeAt`.
   *
   * @param options - Checkpoint and wake time.
   */
  suspend(options) {
    const opts = options ?? {};
    this.#record({
      kind: "suspended",
      checkpoint: {
        schemaVersion: Number(opts.checkpointSchemaVersion ?? 1) || 1,
        json: checkpointText(opts.checkpoint)
      },
      wakeAtUnixMs: unixMs(opts.wakeAt)
    });
  }
  /**
   * Give up this attempt and let the host retry at `retryAt` (or its default).
   *
   * @param options - Retry time and reason.
   */
  retryLater(options) {
    const opts = options ?? {};
    this.#record({
      kind: "retryable",
      message: String(opts.reason ?? ""),
      retryAfterUnixMs: unixMs(opts.retryAt)
    });
  }
  /** Host-side cancellation observed (adapter-internal). */
  cancel() {
    this.#abort.abort(PluginError.fromWire("cancelled", "job cancelled by host"));
  }
};
function jobOutcomeFor(job, returned, failed) {
  if (job.result)
    return job.result;
  if (failed !== void 0) {
    const code = failed && typeof failed === "object" ? failed.wireCode ?? failed.code : void 0;
    if (job.signal.aborted || code === "cancelled") {
      return { kind: "cancelled", message: errorMessage(failed) };
    }
    if (code === "unavailable" || code === "deadline_exceeded") {
      return { kind: "retryable", message: errorMessage(failed), retryAfterUnixMs: 0 };
    }
    return { kind: "rejected", message: errorMessage(failed) };
  }
  const extra = returned && typeof returned === "object" ? returned : {};
  return {
    kind: "completed",
    message: String(extra.message ?? ""),
    bytesCopied: Number(extra.bytesCopied ?? 0) || 0
  };
}
var BookclerkEntrypoint = class extends WorkerEntrypoint {
  /**
   * Rejects HTTP fetch — workerd guests are Workers-RPC only.
   *
   * @param _request - Incoming HTTP request when the entrypoint is fetch-facing.
   * @returns Always a 404 empty response.
   */
  async fetch(_request) {
    return new Response(null, { status: 404 });
  }
  /**
   * Adapter entry for every dispatch method below: runs `method` and settles
   * its outcome, so a typed failure keeps its code and `details` across the
   * Workers RPC hop whatever the plugin's compatibility date.
   *
   * @param method - A `bookclerk*` dispatch method of this class (`bookclerkEvent`, `bookclerkJob`, ...).
   * @param args - That method's arguments.
   * @returns `{ ok }` with the method's value, or `{ err }`; never throws.
   * @internal
   */
  async bookclerkSettle(method, args) {
    return await settleAuthorCall(this, AUTHOR_DISPATCH_METHODS, method, args);
  }
  /**
   * Adapter dispatch for `describe()`.
   *
   * @returns Author refinement or `null` when not implemented.
   * @internal
   */
  async bookclerkDescribe() {
    if (typeof this.describe !== "function")
      return null;
    return await this.describe();
  }
  /**
   * Adapter dispatch for the `event(batch)` trigger.
   *
   * @param context - Granted bindings for this invocation.
   * @param wireBatch - Wire `EventBatch`.
   * @returns One outcome per event, in order.
   * @internal
   */
  async bookclerkEvent(context, wireBatch) {
    if (typeof this.event !== "function") {
      throw unsupported("event");
    }
    applyInvocationEnv(this, context);
    const events = Array.isArray(wireBatch?.events) ? wireBatch.events : [];
    const batch = new EventBatch(events, invocationOf(context));
    try {
      await this.event(batch);
      return eventBatchResults(batch, void 0);
    } catch (err) {
      return eventBatchResults(batch, err ?? new Error("event handler failed"));
    }
  }
  /**
   * Adapter dispatch for the `queue(batch)` trigger.
   *
   * @param context - Granted bindings for this invocation.
   * @param wireBatch - Wire `QueueBatch`.
   * @returns One outcome per message, in order.
   * @internal
   */
  async bookclerkQueue(context, wireBatch) {
    if (typeof this.queue !== "function") {
      throw unsupported("queue");
    }
    applyInvocationEnv(this, context);
    const messages = Array.isArray(wireBatch?.messages) ? wireBatch.messages : [];
    const batch = new QueueBatch(wireBatch?.queue, messages, invocationOf(context));
    try {
      await this.queue(batch);
      return queueBatchResults(batch, void 0);
    } catch (err) {
      return queueBatchResults(batch, err ?? new Error("queue handler failed"));
    }
  }
  /**
   * Adapter dispatch for the `scheduled(controller)` trigger.
   *
   * @param context - Granted bindings for this invocation.
   * @param wire - Wire `ScheduledController`.
   * @param cancel - Host cancellation watch for this fire, when the host sent one.
   * @returns Resolves when the author's handler completes.
   * @internal
   */
  async bookclerkScheduled(context, wire, cancel) {
    if (typeof this.scheduled !== "function") {
      throw unsupported("scheduled");
    }
    applyInvocationEnv(this, context);
    await this.scheduled(scheduledControllerOf(wire, cancel));
  }
  /**
   * Adapter dispatch for `SocketHandler.message`.
   *
   * @param context - Granted bindings for this invocation.
   * @param wire - Wire `SocketMessage`.
   * @returns What the handler asks of the host (`pollEvents`).
   * @internal
   */
  async bookclerkSocketMessage(context, wire) {
    if (typeof this.webSocketMessage !== "function") {
      throw unsupported("webSocketMessage");
    }
    applyInvocationEnv(this, context);
    const ws = hostWebSocketOf(socketsTransportOf(context)?.sockets, {
      socket: wire?.socket,
      attachment: wire?.attachment
    });
    const asked = await this.webSocketMessage(ws, socketMessageData(wire?.frame));
    return { pollEvents: asked?.pollEvents === true };
  }
  /**
   * Adapter dispatch for `SocketHandler.closed`. Without a
   * `webSocketClose` handler the close is acknowledged and ignored.
   *
   * @param context - Granted bindings for this invocation.
   * @param wire - Wire `SocketClosed`.
   * @returns Resolves when the author's handler completes.
   * @internal
   */
  async bookclerkSocketClosed(context, wire) {
    if (typeof this.webSocketClose !== "function")
      return;
    applyInvocationEnv(this, context);
    const ws = hostWebSocketOf(socketsTransportOf(context)?.sockets, {
      socket: wire?.socket,
      attachment: wire?.attachment
    });
    await this.webSocketClose(ws, Number(wire?.code ?? 0) || 0, String(wire?.reason ?? ""), wire?.clean === true);
  }
  /**
   * Adapter dispatch for `WebhookHandler.delivered`. Without a
   * `webhookDelivered` handler the call is acknowledged and ignored.
   *
   * @param context - Granted bindings for this invocation.
   * @param wire - Wire `WebhookDelivered`.
   * @returns Resolves when the author's handler completes.
   * @internal
   */
  async bookclerkWebhookDelivered(context, wire) {
    if (typeof this.webhookDelivered !== "function")
      return;
    applyInvocationEnv(this, context);
    await this.webhookDelivered(Object.freeze({
      name: String(wire?.name ?? ""),
      waiting: Number(wire?.waiting ?? 0) || 0
    }));
  }
  /**
   * Adapter dispatch for `WebhookHandler.respond`.
   *
   * @param context - Granted bindings for this invocation.
   * @param wire - Wire `WebhookRequest`.
   * @returns Wire `WebhookResponse`.
   * @throws PluginError `unsupported` without a `webhookRequest` handler.
   * @internal
   */
  async bookclerkWebhookRequest(context, wire) {
    if (typeof this.webhookRequest !== "function")
      throw unsupported("webhookRequest");
    applyInvocationEnv(this, context);
    return await webhookResponseOf(await this.webhookRequest(incomingWebhookRequest(wire)));
  }
  /**
   * Adapter dispatch for the `job(controller)` trigger.
   *
   * @param context - Granted bindings for this invocation.
   * @param invocation - Durable command envelope.
   * @param granted - Granted input / output / progress / cancel stubs.
   * @returns Wire job outcome.
   * @internal
   */
  async bookclerkJob(context, invocation, granted) {
    if (typeof this.job !== "function") {
      throw unsupported("job");
    }
    applyInvocationEnv(this, context);
    const job = new JobController(invocation, granted);
    try {
      const returned = await this.job(job);
      return jobOutcomeFor(job, returned, void 0);
    } catch (err) {
      return jobOutcomeFor(job, void 0, err ?? new Error("job handler failed"));
    }
  }
  /**
   * Adapter dispatch for `databaseMigrations(binding)`.
   *
   * @param binding - Binding name from `[[databases]]`.
   * @returns Bounded registration (`[]` when not implemented).
   * @internal
   */
  async bookclerkDatabaseMigrations(binding) {
    if (typeof this.databaseMigrations !== "function")
      return [];
    const migrations = await this.databaseMigrations(String(binding ?? ""));
    return requirePluginMigrationRegistration(Array.isArray(migrations) ? migrations : []);
  }
  /**
   * Adapter dispatch for `shutdown()`.
   *
   * @returns Resolves when the author hook has run.
   * @internal
   */
  async bookclerkShutdown() {
    if (typeof this.shutdown === "function")
      await this.shutdown();
  }
};
var NamedEntrypoint = class extends WorkerEntrypoint {
  /** Methods the adapter may dispatch on this entrypoint. */
  static bookclerkMethods = [];
  /** Invocation identity of the current call (set by `bookclerkInvoke`). */
  invocation = invocationOf(void 0);
  /**
   * Rejects HTTP fetch — workerd guests are Workers-RPC only.
   *
   * @param _request - Incoming HTTP request when the entrypoint is fetch-facing.
   * @returns Always a 404 empty response.
   */
  async fetch(_request) {
    return new Response(null, { status: 404 });
  }
  /**
   * Adapter entry for {@link NamedEntrypoint.bookclerkInvoke}: runs it and
   * settles its outcome, so a typed failure keeps its code and `details`
   * across the Workers RPC hop whatever the plugin's compatibility date.
   *
   * @param method - `bookclerkInvoke`.
   * @param args - Its arguments (granted context, method name, arguments).
   * @returns `{ ok }` with the method's value, or `{ err }`; never throws.
   * @internal
   */
  async bookclerkSettle(method, args) {
    return await settleAuthorCall(this, NAMED_DISPATCH_METHODS, method, args);
  }
  /**
   * Adapter dispatch: install granted bindings, then call `method`.
   *
   * @param context - Granted bindings for this invocation.
   * @param method - Method name from the static allowlist.
   * @param args - Method arguments.
   * @returns Method result.
   * @internal
   */
  async bookclerkInvoke(context, method, ...args) {
    const allowed = this.constructor.bookclerkMethods ?? [];
    const target = this[method];
    if (!allowed.includes(method) || typeof target !== "function") {
      throw unsupported(method);
    }
    applyInvocationEnv(this, context);
    this.invocation = invocationOf(context);
    return await target.apply(this, args);
  }
};
var PURCHASE_HINTS_BUDGET_MS = 4e3;
var PURCHASE_HINTS_CONCURRENCY = 4;
var STOREFRONT_METHODS = Object.freeze([
  "login",
  "scan",
  "fetchTitle",
  "listAccounts",
  "loginStart",
  "loginComplete",
  "loginRequest",
  "searchCatalog",
  "expandCandidates",
  "purchaseHint",
  "purchaseHints",
  "listDeals",
  "catalogDetail",
  "revokeAccount",
  "qualityOffers",
  "refreshCredentials",
  "listSeries",
  "listContributor",
  "listReviews",
  "listFeeds",
  "readFeed",
  "readPersonalState",
  "writePersonalState",
  "listWantedTitles",
  "diagnose",
  "health"
]);
var STREAM_BODY_VERBS = /* @__PURE__ */ new Set([
  "openFetchStream",
  "releaseFetchStreams",
  "fetchStreamFailure"
]);
function streamBodyVerb(method, args) {
  if (method === "openFetchStream") {
    return settleOpenFetchStream(String(args[0] ?? ""));
  }
  if (method === "releaseFetchStreams") {
    const ids = Array.isArray(args[0]) ? args[0].map(String) : [];
    releaseFetchStreams(ids);
    return null;
  }
  return takeFetchStreamFailure(String(args[0] ?? ""));
}
var StorefrontEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = STOREFRONT_METHODS;
  /**
   * Adapter dispatch with the streamed fetch hand-off: a `fetchTitle` reply's
   * bodies stay in this isolate behind markers, and `openFetchStream` opens
   * one when the host reads that file; `releaseFetchStreams` drops the ones
   * the host let go of unopened; `fetchStreamFailure` answers what a body
   * failed with after sending bytes.
   *
   * @param context - Granted bindings for this invocation.
   * @param method - Method name from the static allowlist, `openFetchStream`,
   *   `releaseFetchStreams` or `fetchStreamFailure`.
   * @param args - Method arguments.
   * @returns Method result.
   * @internal
   */
  async bookclerkInvoke(context, method, ...args) {
    if (STREAM_BODY_VERBS.has(method))
      return streamBodyVerb(method, args);
    const result = await super.bookclerkInvoke(context, method, ...args);
    return method === "fetchTitle" ? prepareFetchReply(result) : result;
  }
  /**
   * Password or one-shot OAuth login. The host seals
   * `LoginResult.credentials` into `encrypted_secrets`.
   *
   * @param _params - Login parameters.
   * @returns Account identity plus opaque credentials.
   */
  login(_params) {
    return Promise.reject(unsupported("login"));
  }
  /**
   * One page of one account's library scan.
   *
   * The host calls this repeatedly, passing back `nextCursor` as
   * `params.cursor` until a page returns an empty `nextCursor`, which ends
   * the pass. An empty `params.syncToken` asks for a full pass; a non-empty
   * one asks only for changes since that token (list gone titles in
   * `removed`). Set `complete` only on the last page of a full pass that
   * listed the whole library. Only the last page's `syncToken` is stored. Reject a stale cursor or token with `invalid_cursor` and the
   * host restarts as a full pass.
   *
   * @param _params - The account, its credential, the cursor and the sync token.
   * @returns At most `MAX_SCAN_PAGE_BOOKS` books plus the paging fields.
   */
  scan(_params) {
    return Promise.reject(unsupported("scan"));
  }
  /**
   * Fetches one title and returns its plain (DRM-free) files with streamed
   * bodies, the way a Worker returns a `Response`. The host drains each body
   * into its own cache, one file at a time, in list order; a body given as a
   * function is called only when the host reads that file. On a retry,
   * `params.resume` says how much of each file the host already holds (see
   * `resumableBody`).
   *
   * @param _params - Title identifiers, credentials, fetch options, resume offsets.
   * @returns The files plus chapters and other metadata.
   */
  fetchTitle(_params) {
    return Promise.reject(unsupported("fetchTitle"));
  }
  /**
   * Accounts the guest knows about.
   *
   * @returns Account list.
   */
  listAccounts() {
    return Promise.reject(unsupported("listAccounts"));
  }
  /**
   * Begins an interactive OAuth login.
   *
   * @param _params - Login parameters.
   * @returns Continuation for {@link StorefrontEntrypoint.loginComplete}.
   */
  loginStart(_params) {
    return Promise.reject(unsupported("loginStart"));
  }
  /**
   * Finishes a login started by {@link StorefrontEntrypoint.loginStart}.
   *
   * @param _params - Continuation plus user input.
   * @returns Account identity plus opaque credentials.
   */
  loginComplete(_params) {
    return Promise.reject(unsupported("loginComplete"));
  }
  /**
   * Answers one browser request of a sign-in started by
   * {@link StorefrontEntrypoint.loginStart}, like a Workers `fetch` handler.
   * The host serves `params.signIn.path` (from `loginStart`'s
   * {@link LoginParams}) on the library's own origin and hands every request
   * under it here; answer with the page, a redirect under that path or to
   * the provider's `https://` page, or the "you can close this tab" page
   * with `finished` set, which the host replaces with its own.
   *
   * @param _params - Session id plus the browser request.
   * @returns The answer the host serves (it keeps only `content-type` and
   *   `location` and adds its own sandbox headers).
   */
  loginRequest(_params) {
    return Promise.reject(unsupported("loginRequest"));
  }
  /**
   * Free-text storefront catalog search.
   *
   * @param _params - Query parameters.
   * @returns Catalog hits.
   */
  searchCatalog(_params) {
    return Promise.reject(unsupported("searchCatalog"));
  }
  /**
   * Related-title expansion from a seed title.
   *
   * A store that declares `catalog.relatedListing` answers a seed naming
   * only one of its own product ids (no title, people or series) with that
   * product's related list and nothing else; the host's catalog fill sends
   * such seeds for the books the library holds or wishes for.
   *
   * @param _params - Seed title plus limits.
   * @returns Candidate hits.
   */
  expandCandidates(_params) {
    return Promise.reject(unsupported("expandCandidates"));
  }
  /**
   * Purchase link / price hint; `null` when the title is unknown.
   *
   * `params.lookup` says how the host names the title: `"isbn"` or
   * `"asin"` (sent only when `describe().catalog` declares `priceByIsbn` /
   * `priceByAsin`) want that exact edition or `null`, never a title match;
   * `"product"` names the store's own product; `"title"` asks for a search
   * by title and authors, answered best with a {@link PurchaseHintAnswer}
   * listing every priced result; `"unspecified"` (older hosts) leaves the
   * choice to the store.
   *
   * @param _params - Title identifiers and how to look the title up.
   * @returns Hint, an answer with title-search records, or `null`.
   */
  purchaseHint(_params) {
    return Promise.reject(unsupported("purchaseHint"));
  }
  /**
   * Purchase links / price hints for several titles in one call, one
   * answer per query in order. The default asks {@link purchaseHint} for
   * each query, {@link PURCHASE_HINTS_CONCURRENCY} at a time, those with a
   * product id first, and stops starting lookups after
   * {@link PURCHASE_HINTS_BUDGET_MS}, answering the rest as `incomplete`; a
   * store whose catalog prices many products per request overrides this to
   * make one request, and marks what it did not finish the same way (`null`
   * says the store does not sell the title). Reject with a
   * `rate_limited` {@link PluginError} (its `details.retryAfterMs` says how
   * long) when the store asks to slow down, so the host leaves it alone.
   *
   * @param params - The titles to price, in order.
   * @returns One hint, answer with records, or `null` per query.
   */
  async purchaseHints(params) {
    const started = Date.now();
    const out = params.queries.map(() => ({
      hint: null,
      records: [],
      incomplete: true
    }));
    const order = params.queries.map((query, i) => ({ i, direct: Boolean(query.productId?.trim()) })).sort((a, b) => Number(b.direct) - Number(a.direct)).map((entry) => entry.i);
    let next = 0;
    let failed = false;
    const lane = async () => {
      while (next < order.length && !failed) {
        if (Date.now() - started >= PURCHASE_HINTS_BUDGET_MS)
          return;
        const i = order[next++];
        try {
          out[i] = await this.purchaseHint(params.queries[i]);
        } catch (err) {
          failed = true;
          throw err;
        }
      }
    };
    const lanes = Math.min(PURCHASE_HINTS_CONCURRENCY, order.length);
    await Promise.all(Array.from({ length: lanes }, lane));
    return out;
  }
  /**
   * Current storefront deals.
   *
   * @param _params - Optional filters.
   * @returns Deal hits.
   */
  listDeals(_params) {
    return Promise.reject(unsupported("listDeals"));
  }
  /**
   * Full catalog record for one product; `null` when unknown.
   *
   * @param _params - Product identifiers.
   * @returns Catalog hit or `null`.
   */
  catalogDetail(_params) {
    return Promise.reject(unsupported("catalogDetail"));
  }
  /**
   * Undo store-side state for one account before the host deletes its
   * credentials, such as deregistering the device registered at login.
   * Best effort: the host revokes the account whatever this returns. The
   * default does nothing.
   *
   * @param _params - Account id and its stored credentials.
   * @returns Resolves when the store sign-out finished.
   */
  revokeAccount(_params) {
    return Promise.resolve();
  }
  /**
   * The audio quality one account would download for each title today, one
   * answer per title id in order (`found: false` when the store cannot
   * say). It must not license or download anything. The host asks only a
   * store that declares `catalog.qualityOffers` in `describe()`; the
   * default rejects as unsupported.
   *
   * @param _params - Account, its credentials, settings and title ids.
   * @returns One answer per title, plus any refreshed credentials.
   */
  qualityOffers(_params) {
    return Promise.reject(unsupported("qualityOffers"));
  }
  /**
   * One page of the books of a series, by the store's own series id (the
   * `storeSeriesId` its series entries carry), with the store's text for
   * the series. The host asks only a store that declares
   * `catalog.seriesListing` in `describe()`; the default rejects as
   * unsupported.
   *
   * @param _params - Store series id, name hint, region, page and page size.
   * @returns The page's books in series order, the series' profile and the next page.
   */
  listSeries(_params) {
    return Promise.reject(unsupported("listSeries"));
  }
  /**
   * One page of the books of a contributor, by the store's own id for them
   * (the `storeContributorId` its credits carry), with the store's
   * biography and photo. The host asks only a store that declares
   * `catalog.contributorListing` in `describe()`; the default rejects as
   * unsupported.
   *
   * @param _params - Store contributor id, name and role hints, region, page and page size.
   * @returns The page's books, the person's profile and the next page.
   */
  listContributor(_params) {
    return Promise.reject(unsupported("listContributor"));
  }
  /**
   * One page of what the store's customers wrote about a book, by the
   * store's own product id (or by ASIN, when `asin` is set). No account is
   * involved. The host asks only a store that declares
   * `catalog.customerReviews` in `describe()`; the default rejects as
   * unsupported.
   *
   * @param _params - Product id, region, page, page size and order.
   * @returns The page's reviews and the next page.
   */
  listReviews(_params) {
    return Promise.reject(unsupported("listReviews"));
  }
  /**
   * The feeds this install offers, given its settings: ranked lists of books
   * (bestsellers, deals, editors' picks) the host shows as Discover shelves.
   * The host asks only a store that declares `catalog.feeds` in `describe()`;
   * the default rejects as unsupported.
   *
   * @returns The feeds, in the order the store suggests showing them.
   */
  listFeeds() {
    return Promise.reject(unsupported("listFeeds"));
  }
  /**
   * One page of one feed `listFeeds` named, in list order. The host
   * resolves an audio entry by its identifiers first and, when none
   * matches, by a unique title and credited-author match; a print or
   * ebook entry would be matched to other formats by identifiers only (not
   * done yet, so such entries make no shelf today). The host asks only a
   * store that declares `catalog.feeds` in `describe()`; the default
   * rejects as unsupported.
   *
   * @param _params - Feed id, region, cursor and page size.
   * @returns The list date, the page's entries and the next cursor.
   */
  readFeed(_params) {
    return Promise.reject(unsupported("readFeed"));
  }
  /**
   * The account holder's own state on the store for the asked titles:
   * listening position with the runtime it applies to, finished flag,
   * ratings on the store's `catalog.ratingScale` (the three whole-star
   * ratings, or `ratingSteps`; 0 unrated), review, reading status and
   * start and finish days, each with the time it last changed. Answer only
   * the fields in `params.fields` that `describe()` declares in
   * `catalog.personalReads`, and only product ids from `params.productIds`
   * (all titles changed since `syncToken` when it is empty). A store whose
   * `catalog.personalMatch` is `"identifiers"` finds each of `params.titles`
   * by its identifiers or `storeRef` and answers with the title's
   * `productId` and its own `storeRef`. An entry without a position says
   * the store has none and may get Bookclerk's, so leave a title that could
   * not be looked up out. The host merges the answer with
   * Bookclerk's state; the default rejects as unsupported.
   *
   * @param _params - Account, credentials, product ids, sync token, cursor and fields.
   * @returns The entries, the next cursor and a new sync token.
   */
  readPersonalState(_params) {
    return Promise.reject(unsupported("readPersonalState"));
  }
  /**
   * Saves the account holder's own state on the store: for each change,
   * only the fields its `fields` names (a subset of what `describe()`
   * declares in `catalog.personalWrites`). Answer one outcome per product
   * id: `applied`, `refused` (the store does not allow it, such as clearing
   * a rating; the host keeps the patron's value and does not send it again
   * until it changes) or `failed` (retried later). When the store asks to
   * slow down or refuses the sign-in part-way, answer the outcomes so far
   * with `stopCode` (`rate_limited` or `unauthorized`) and the store's wait
   * in `stopRetryAfterMs`: the host waits and sends the rest again. With no
   * outcome yet, reject with that error instead. The host posts a review
   * only when the patron asked for it. The default rejects as unsupported.
   *
   * @param _params - Account, credentials and the changes.
   * @returns One outcome per change tried, and why the store stopped when it
   *   did part-way.
   */
  writePersonalState(_params) {
    return Promise.reject(unsupported("writePersonalState"));
  }
  /**
   * One page of the titles the account holder wants to read, for a store
   * whose `describe()` declares `catalog.wantedTitles`. The host keeps
   * the list and that patron's wishlist the same. All pages
   * together are the whole list: a title missing from every page reads as
   * no longer wanted, so throw rather than leave out titles that could not
   * be read. The default rejects as unsupported.
   *
   * @param _params - Account, credentials and the page's cursor.
   * @returns The page's titles with their identifiers, and the next cursor.
   */
  listWantedTitles(_params) {
    return Promise.reject(unsupported("listWantedTitles"));
  }
  /**
   * Refresh one account's sign-in now when its access token expires within
   * `refreshWithinMs`, and say until when it is good. The install that keeps
   * a single-keeper account calls this ahead of expiry so the libraries it
   * shares the account with get the new sign-in before the old one lapses.
   * It must not license or download anything. The default rejects as
   * unsupported.
   *
   * @param _params - Account, its credentials, settings and the refresh window.
   * @returns The refreshed credentials (empty when nothing changed) and their expiry.
   */
  refreshCredentials(_params) {
    return Promise.reject(unsupported("refreshCredentials"));
  }
  /**
   * Operator-facing diagnostic lines.
   *
   * @returns Probe lines.
   */
  diagnose() {
    return Promise.resolve([]);
  }
  /**
   * Reports whether the storefront session is usable.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
};
var STORAGE_METHODS = Object.freeze([
  "head",
  "list",
  "get",
  "put",
  "copy",
  "delete",
  "commit",
  "abortStage",
  "move",
  "moveMany",
  "deleteIfMatch",
  "deleteMany",
  "headMany",
  "changes",
  "translateKeys"
]);
var StorageEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = STORAGE_METHODS;
  /**
   * Metadata without a body; `null` when the key is missing.
   *
   * @param _key - Object key.
   * @returns Metadata or `null` when the key is missing.
   */
  head(_key) {
    return Promise.reject(unsupported("head"));
  }
  /**
   * One page of keys under `options.prefix`.
   *
   * @param _options - Prefix, cursor, and limit.
   * @returns One page of object keys.
   */
  list(_options) {
    return Promise.reject(unsupported("list"));
  }
  /**
   * Streamed read. The body is a transferred stream, not a scalar.
   *
   * @param _key - Object key.
   * @param _options - Optional byte range.
   * @returns Metadata plus a transferred body stream.
   */
  get(_key, _options) {
    return Promise.reject(unsupported("get"));
  }
  /**
   * Streamed write. `body` ownership is transferred to the destination.
   *
   * @param _key - Object key.
   * @param _body - Byte stream.
   * @param _options - Optional content type / length.
   * @returns Bytes written and optional etag / sha256.
   */
  put(_key, _body, _options) {
    return Promise.reject(unsupported("put"));
  }
  /**
   * Server-side copy when the backend supports it.
   *
   * @param _from - Source key.
   * @param _to - Destination key.
   * @returns Bytes copied.
   */
  copy(_from, _to) {
    return Promise.reject(unsupported("copy"));
  }
  /**
   * Delete a key (no-op if missing).
   *
   * @param _key - Object key.
   * @returns Resolves when the delete is complete.
   */
  delete(_key) {
    return Promise.reject(unsupported("delete"));
  }
  /**
   * Finalize a destination-side staged object.
   *
   * @param _key - Object key.
   * @param _commitToken - Idempotency / commit token.
   * @returns Published object metadata.
   */
  commit(_key, _commitToken) {
    return Promise.reject(unsupported("commit"));
  }
  /**
   * Abort a destination-side staged object.
   *
   * @param _key - Object key.
   * @param _commitToken - Staging token to discard.
   * @returns Rejects with typed `unsupported` unless overridden.
   */
  abortStage(_key, _commitToken) {
    return Promise.reject(unsupported("abortStage"));
  }
  /**
   * Move one object (declare `storage.move`). Repeating a finished move
   * resolves with `alreadyMoved`.
   *
   * @param _from - Source key.
   * @param _to - Target key.
   * @param _options - Overwrite and source preconditions.
   * @returns How the move was done.
   */
  move(_from, _to, _options) {
    return Promise.reject(unsupported("move"));
  }
  /**
   * Move a set of objects or a whole prefix, one page per call (declare
   * `storage.moveMany`). Safe to repeat.
   *
   * @param _request - Pairs or prefix, cursor, and options.
   * @returns Per-key outcomes and the continuation.
   */
  moveMany(_request) {
    return Promise.reject(unsupported("moveMany"));
  }
  /**
   * Delete only the listed version of a key, enforced by the provider.
   *
   * @param _key - Source key.
   * @param _etag - Nonempty identity from the listing or probe.
   * @returns Resolves after the identified object is gone.
   */
  deleteIfMatch(_key, _etag) {
    return Promise.reject(unsupported("deleteIfMatch"));
  }
  /**
   * Remove up to `MAX_BATCH_KEYS` objects (declare `storage.deleteMany`).
   *
   * @param _keys - Object keys.
   * @returns One outcome per key, in order; a missing key succeeds.
   */
  deleteMany(_keys) {
    return Promise.reject(unsupported("deleteMany"));
  }
  /**
   * Probe up to `MAX_BATCH_KEYS` objects (declare `storage.headMany`).
   *
   * @param _keys - Object keys.
   * @returns One entry per key, in order; `null` when missing.
   */
  headMany(_keys) {
    return Promise.reject(unsupported("headMany"));
  }
  /**
   * Keys changed since a cursor (declare `storage.changes`).
   *
   * @param _request - Cursor and page size.
   * @returns One page of changes.
   */
  changes(_request) {
    return Promise.reject(unsupported("changes"));
  }
  /**
   * Translate up to `MAX_BATCH_KEYS` host keys into the keys this
   * destination stores them under (declare `storage.translateKeys`). A host
   * key is `/`-joined segments, none empty, `.`, `..` or holding `\` or a
   * control character; return a relative key with the same properties. The
   * same host key must always translate to the same key. Without the
   * feature the host stores each host key as written.
   *
   * @param _keys - Host keys.
   * @returns One translated key per host key, in order.
   */
  translateKeys(_keys) {
    return Promise.reject(unsupported("translateKeys"));
  }
};
var REMOTE_LIBRARY_METHODS = Object.freeze([
  "health",
  "diagnose",
  "start",
  "stop",
  "scanLibrary",
  "syncListening",
  "pollEvents",
  "ackEvents",
  "listeningSessions"
]);
var RemoteLibraryEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = REMOTE_LIBRARY_METHODS;
  /**
   * Reports whether the remote library session is usable.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * Operator-facing diagnostic lines.
   *
   * @returns Probe lines.
   */
  diagnose() {
    return Promise.resolve([]);
  }
  /**
   * Starts long-running work for this invocation.
   *
   * @returns Resolves when running.
   */
  start() {
    return Promise.resolve();
  }
  /**
   * Stops long-running work for this invocation.
   *
   * @returns Resolves when stopped.
   */
  stop() {
    return Promise.resolve();
  }
  /**
   * Re-syncs the remote library.
   *
   * @param _params - Scan scope.
   * @returns Resolves when the scan has been accepted.
   */
  scanLibrary(_params) {
    return Promise.reject(unsupported("scanLibrary"));
  }
  /**
   * Push / pull listening progress; the host upserts the rows.
   *
   * @returns Progress rows.
   */
  syncListening() {
    return Promise.reject(unsupported("syncListening"));
  }
  /**
   * External users observed and not yet acknowledged. When
   * `params.ackFollows` is true the host calls {@link ackEvents} with every
   * user it passes on: keep returning a user until then, so a lost reply
   * does not lose it. When it is false (a host that predates `ackEvents`),
   * a returned user counts as delivered.
   *
   * @param _params - Whether the host acknowledges what it receives.
   * @returns Users the host has not acknowledged.
   */
  pollEvents(_params) {
    return Promise.reject(unsupported("pollEvents"));
  }
  /**
   * Acknowledges users a {@link pollEvents} reply handed over: stop
   * returning them. The default does nothing, which suits a plugin that
   * treats every returned user as delivered.
   *
   * @param _params - The acknowledged `externalUserId`s.
   * @returns Resolves once recorded.
   */
  ackEvents(_params) {
    return Promise.resolve();
  }
  /**
   * One page of the listening sessions the remote library recorded: what is
   * new or changed since `params.cursor`, which the host stores and sends
   * back. A session sent again under its id replaces the stored one. Leave
   * this out when the remote library keeps no sessions.
   *
   * @param _params - The cursor of the last page the host stored; empty to
   *   begin.
   * @returns The sessions, the cursor after them, and whether to ask again
   *   now.
   */
  listeningSessions(_params) {
    return Promise.reject(unsupported("listeningSessions"));
  }
};
var ADAPTER_SESSIONS = /* @__PURE__ */ new Map();
var ADAPTER_SESSION_METHODS = /* @__PURE__ */ new Set([
  "capabilities",
  "execute",
  "close",
  "bootstrap",
  "exportIdentity",
  "importIdentity",
  "listUserRelations",
  "prepareUnitRestore",
  "dropUserRelations",
  "assertRestoreConstraints",
  "executeStreamed",
  "openReadView",
  "openStagedUnit",
  "executeOnHandle",
  "exportHandleIdentity",
  "importHandleIdentity",
  "assertHandleConstraints",
  "commitStagedUnit",
  "closeHandle",
  "subscribe",
  "awaitNotifications",
  "unsubscribe",
  "openSnapshot",
  "beginTransaction",
  "commitTransaction",
  "rollbackTransaction"
]);
function freshSessionId() {
  const c = globalThis.crypto;
  if (c && typeof c.randomUUID === "function")
    return c.randomUUID();
  const bytes = new Uint8Array(16);
  if (c && typeof c.getRandomValues === "function")
    c.getRandomValues(bytes);
  else
    for (let i = 0; i < bytes.length; i++)
      bytes[i] = Math.floor(Math.random() * 256);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
var DatabaseAdapterEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["openSession", "dropUnit"]);
  /**
   * Opens a session. Sessions cannot survive suspension.
   *
   * @returns Adapter session capability.
   */
  openSession() {
    return Promise.reject(unsupported("openSession"));
  }
  /**
   * Physically drops one provisioned binding unit.
   *
   * @param _unitRef - Adapter-native unit identity.
   * @returns Resolves when the unit is dropped.
   */
  dropUnit(_unitRef) {
    return Promise.reject(unsupported("dropUnit"));
  }
  /**
   * Adapter dispatch: `openSession` → session id; `dropUnit`; `session` → call
   * on a retained session (`args` = `[id, method, ...params]`). A streamed
   * answer past one scalar, or made on the host's read, stays in this isolate
   * behind a marker, and `openFetchStream`, `releaseFetchStreams` and
   * `fetchStreamFailure` serve it as they serve a storefront's files.
   *
   * @param context - Granted bindings for this invocation.
   * @param method - `openSession`, `dropUnit`, `session`, or a stream body verb.
   * @param args - Method arguments.
   * @returns Session id for `openSession`, else the session method result.
   * @internal
   */
  async bookclerkInvoke(context, method, ...args) {
    if (method === "openSession") {
      const session2 = await super.bookclerkInvoke(context, "openSession");
      if (!session2 || typeof session2 !== "object") {
        throw PluginError.fromWire("internal", "openSession returned no session");
      }
      const id = freshSessionId();
      ADAPTER_SESSIONS.set(id, session2);
      return id;
    }
    if (method === "dropUnit") {
      applyInvocationEnv(this, context);
      this.invocation = invocationOf(context);
      await this.dropUnit(String(args[0] ?? ""));
      return void 0;
    }
    if (method === "session") {
      const [id, sessionMethod, ...params] = args;
      const session2 = typeof id === "string" ? ADAPTER_SESSIONS.get(id) : void 0;
      if (!session2) {
        throw PluginError.fromWire("invalid_params", `unknown adapter session ${String(id)}`);
      }
      const name = String(sessionMethod ?? "");
      const target = session2[name];
      if (!ADAPTER_SESSION_METHODS.has(name) || typeof target !== "function") {
        throw unsupported(name);
      }
      applyInvocationEnv(this, context);
      this.invocation = invocationOf(context);
      try {
        const result = await target.apply(session2, params);
        return name === "executeStreamed" ? prepareStreamedFrames(result) : result;
      } catch (err) {
        throw name === "commitTransaction" ? untypedCommitFailure(err) : err;
      } finally {
        if (name === "close")
          ADAPTER_SESSIONS.delete(id);
      }
    }
    if (STREAM_BODY_VERBS.has(method))
      return streamBodyVerb(method, args);
    return super.bookclerkInvoke(context, method, ...args);
  }
};
var CliEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["describe", "invoke"]);
  /**
   * Guest CLI schema.
   *
   * @returns Declared commands (`{ commands: [] }` when the guest has no CLI).
   */
  describe() {
    return Promise.resolve({ commands: [] });
  }
  /**
   * Invokes a guest CLI command.
   *
   * @param _params - Command name plus named argument values.
   * @returns Exit code, captured output, optional structured payload.
   */
  invoke(_params) {
    return Promise.reject(unsupported("invoke"));
  }
};
var OidcEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["clients", "authenticateUser"]);
  /**
   * Plugin-provided OIDC authorization-server client templates. The host
   * materializes `oidc_clients` rows; plugins never mint tokens.
   *
   * @returns Templates (`[]` when unused).
   */
  clients() {
    return Promise.resolve([]);
  }
  /**
   * Verifies remote credentials on behalf of the host.
   *
   * @param _params - Username / password pair.
   * @returns External user identity.
   */
  authenticateUser(_params) {
    return Promise.reject(unsupported("authenticateUser"));
  }
};
var MetadataEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze([
    "health",
    "lookup",
    "search",
    "chapters",
    "editions",
    "passages",
    "person"
  ]);
  /**
   * Reports whether the provider can answer.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * Records for the editions the identifiers name.
   *
   * @param _params - Identifiers, marketplace and result cap.
   * @returns Records in relevance order (`[]` when nothing matched).
   */
  lookup(_params) {
    return Promise.reject(unsupported("lookup"));
  }
  /**
   * Records matching a title and, optionally, an author.
   *
   * @param _params - Title, author, language, marketplace and result cap.
   * @returns Records in relevance order (`[]` when nothing matched).
   */
  search(_params) {
    return Promise.reject(unsupported("search"));
  }
  /**
   * Chapter layout of one edition.
   *
   * @param _params - Identifiers of the edition.
   * @returns The layout, or `{ found: false }` when the provider has none.
   */
  chapters(_params) {
    return Promise.reject(unsupported("chapters"));
  }
  /**
   * For each identifier, the work it belongs to and that work's other
   * editions. The host uses it to place a print or ebook ISBN from a
   * bestseller list under a work and find the work's audio editions. Answer
   * a group only for identifiers you could place, echoing the identifier as
   * sent; list only editions in `params.mediaKinds` (any when empty).
   *
   * @param _params - Up to `MAX_METADATA_EDITION_IDS` identifiers and the wanted carriers.
   * @returns One group per placed identifier (`{ groups: [] }` when none).
   */
  editions(_params) {
    return Promise.reject(unsupported("editions"));
  }
  /**
   * Free-licensed text about the work the identifiers name, such as an
   * encyclopedia article's plot summary. Find the work by its identifiers,
   * never by its title. Answer only in `params.languages` (any when empty),
   * as plain text, with the page's `https://` address, its revision id and
   * the text's SPDX licence. The host embeds the text into the work's
   * narrative vector and keeps the text with its address, revision and licence.
   *
   * @param _params - One work's identifiers (up to `MAX_PASSAGE_IDS`) and the wanted languages.
   * @returns Up to `MAX_PASSAGES` passages, best first (`{ passages: [] }` when none).
   */
  passages(_params) {
    return Promise.reject(unsupported("passages"));
  }
  /**
   * Biographies and pictures of one author or narrator. Find the person by
   * their own ids (`ids`, from the issuers you know) or by following
   * `workIdentifiers` to the author or narrator with this name; a name alone
   * answers only where one person is left it can be. Answer biographies only
   * in `params.languages` (any when empty), as plain text, and give each
   * entry the source name and licence its credit line needs.
   *
   * @param _params - The person's name, roles, ids and works, and the wanted languages.
   * @returns Up to `MAX_PERSON_ENTRIES` biographies and pictures each, best
   *   first (`{ biographies: [], pictures: [] }` when the person is not known).
   */
  person(_params) {
    return Promise.reject(unsupported("person"));
  }
};
var MediaDownloadEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["health", "downloadMedia"]);
  /**
   * Reports whether the fetcher can answer.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * Fetches each URL and streams its body into `sink` under its index.
   *
   * @param _params - URLs (absolute `https://`) and the per-body byte cap.
   * @param _sink - Host destination; accepts `put` for keys `0..urls.length`.
   * @returns One entry per URL, in request order.
   */
  downloadMedia(_params, _sink) {
    return Promise.reject(unsupported("downloadMedia"));
  }
};
var MetadataFilesEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["health", "parse", "render"]);
  /**
   * Reports whether the dialects can answer.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * What one file says about its edition. List every field the file states
   * in `present`, including ones it states as empty; leave out fields it
   * does not mention. Throw `invalid_params` for a file the dialect cannot
   * read.
   *
   * @param _params - Dialect id, file name and the whole file.
   * @returns The parsed record.
   */
  parse(_params) {
    return Promise.reject(unsupported("parse"));
  }
  /**
   * The new file: `params.existing` with each field in `params.fields` set to
   * the record's value (removed when the value is empty), everything else
   * kept as it was. `existing` is empty when the host creates the file.
   *
   * @param _params - Dialect id, values, fields to set and the current file.
   * @returns The new file's bytes; a string is written as UTF-8.
   */
  render(_params) {
    return Promise.reject(unsupported("render"));
  }
};
var AiEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["health", "models", "run"]);
  /**
   * Reports whether the models can be loaded with the current settings.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * Lists the models served now. Must be cheap: do not load a model here.
   * Change a model's `revision` whenever its weights, tokenizer or loaded
   * language packs change, because outputs are comparable only within one
   * revision.
   *
   * @returns The served models, each `modelId` once.
   */
  models() {
    return Promise.resolve({ models: [] });
  }
  /**
   * Runs one model on one input. Throw `not_found` for a model this plugin
   * does not serve and `invalid_params` for an input of another task. For
   * text embeddings return one vector per text, in input order
   * ({@link packEmbeddingVectors}), with the model's listed `dimensions` and
   * `revision`. For speech to text read the samples with
   * {@link unpackSpeechSamples} and return the text as one line with the
   * model's listed `revision`, and the words with their times only when the
   * model lists `wordTimes`; audio without speech is an empty text.
   *
   * @param _params - The plugin's own model id and the input. The input of
   *   the model's task is set; the others are empty.
   * @returns The output of the model's task.
   */
  run(_params) {
    return Promise.reject(unsupported("run"));
  }
};
var ProvisioningEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["provision", "deprovision"]);
  /**
   * Creates (or updates) what the instance needs.
   *
   * @param request - The operator's grant and choices (`inputsJson`, a JSON
   *   object keyed by `[provisioning] inputs`).
   * @returns Settings to store (`settingsJson`), credentials to seal and
   *   summary lines for the setup screen; see {@link provisioned}.
   */
  provision(request) {
    void request;
    return Promise.reject(unsupported("provision"));
  }
  /**
   * Removes what `provision` created. Removing what is already gone is not
   * an error.
   *
   * @param request - The operator's grant, or kind `none` to use the stored
   *   secrets.
   * @returns Resolves once the resources are gone.
   */
  deprovision(request) {
    void request;
    return Promise.reject(unsupported("deprovision"));
  }
};
function provisioned(answer) {
  return {
    settingsJson: JSON.stringify(answer.settings ?? {}),
    secrets: Object.entries(answer.secrets ?? {}).map(([key, value]) => ({ key, value })),
    summary: answer.summary ?? []
  };
}
var NotifierEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze([
    "health",
    "send",
    "validateDestination",
    "checkDeliverability"
  ]);
  /**
   * Reports whether the service can be reached with the current settings.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * Delivers one message to one destination. Throw `rate_limited` (with
   * `details.retryAfterMs` when the service says when) or `unavailable` for
   * a failure worth retrying; any other error fails this destination. Never
   * log `params.message` when `sensitive` is set, nor `addressJson`.
   *
   * @param _params - The rendered message and its destination.
   * @returns The service's message id, when it gives one, and how far the
   *   message got: `accepted` (the default) when the service took it,
   *   `delivered` only when the recipient's own service is known to have it,
   *   `ambiguous` when it may have gone out but the answer was lost.
   */
  send(_params) {
    return Promise.reject(unsupported("send"));
  }
  /**
   * Checks and normalises a personal address a patron entered. Throw
   * `invalid_params` for an address the service would refuse. The default
   * accepts the address as given.
   *
   * @param params - The address document as entered.
   * @returns The address to save and an optional label that is never a secret.
   */
  validateDestination(params) {
    return Promise.resolve({ addressJson: params.addressJson });
  }
  /**
   * Runs the operator's deliverability check: sends `params.message` the
   * way real messages go, asks checker services how it scores and merges
   * their findings into advice, most urgent first. Only plugins that declare
   * `[notifier] deliverability_check = true` implement it; the default
   * throws `unsupported`.
   *
   * @param _params - The host's rendered `test` notification.
   * @returns One entry per checker and the merged advice.
   */
  checkDeliverability(_params) {
    return Promise.reject(unsupported("checkDeliverability"));
  }
};
var ObservabilityDestinationEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze([
    "health",
    "logs",
    "traces",
    "metrics",
    "query",
    "hotRows",
    "dataPoints",
    "tail"
  ]);
  /**
   * Reports whether the platform can be reached with the current settings.
   *
   * @returns Health flag plus detail.
   */
  health() {
    return Promise.resolve({ ok: true, detail: "" });
  }
  /**
   * Sends one batch of log records.
   *
   * @param _batch - One OTLP `ExportLogsServiceRequest` and its attempt.
   * @returns What became of the batch.
   */
  logs(_batch) {
    return Promise.reject(unsupported("logs"));
  }
  /**
   * Sends one batch of spans.
   *
   * @param _batch - One OTLP `ExportTraceServiceRequest` and its attempt.
   * @returns What became of the batch.
   */
  traces(_batch) {
    return Promise.reject(unsupported("traces"));
  }
  /**
   * Sends one batch of metric data points.
   *
   * @param _batch - One OTLP `ExportMetricsServiceRequest` and its attempt.
   * @returns What became of the batch.
   */
  metrics(_batch) {
    return Promise.reject(unsupported("metrics"));
  }
  /**
   * Answers a read-only SQL query over what a local store keeps
   * (`[observability] store = true`). Other destinations keep this default,
   * which answers `unsupported`.
   *
   * @param _request - The SQL, the time range it reads (nanoseconds, as
   *   `bigint`) and the row cap, with what other nodes' stores handed over.
   * @returns The column names, the rows as a JSON array of arrays, whether
   *   rows were left out, and which of `pagedOutKeys` were not read.
   */
  query(_request) {
    return Promise.reject(unsupported("query"));
  }
  /**
   * Hands over the rows a local store holds in memory, for a query another
   * node's store runs (`{ kind: "rows", value }`), or writes them to the
   * store's files and answers `{ kind: "pagedOutFiles", value: { keys } }`
   * (or `{ kind: "pagedOut" }`, which names no file) when they do not fit
   * `request.maxBytes`. Other destinations keep this default, which
   * answers `unsupported`.
   *
   * @param _request - The tables, the time range and the byte cap.
   * @returns The rows as one Parquet file per table, or the files they
   *   were written to.
   */
  hotRows(_request) {
    return Promise.reject(unsupported("hotRows"));
  }
  /**
   * Keeps one batch of plugins' custom data points as written, for a local
   * store: the body is an OTLP `ExportLogsServiceRequest` in which every
   * log record is one point, an event named `OBSERVABILITY_DATA_POINT_EVENT`
   * with the dataset, `index1`, `blob1` onwards, `double1` onwards and
   * `_sample_interval` as attributes. Other destinations keep this default,
   * which answers `unsupported`.
   *
   * @param _batch - The points and their attempt.
   * @returns What became of the batch.
   */
  dataPoints(_batch) {
    return Promise.reject(unsupported("dataPoints"));
  }
  /**
   * Receives one batch of tail items, for a tail consumer (a destination
   * the library's `tail_consumers` names): the body is a JSON array in
   * which each item is one finished request, job, event delivery, pass or
   * plugin call with its logs and exceptions; read it with
   * `parseTailItems`. Other destinations keep this default, which answers
   * `unsupported`.
   *
   * @param _batch - The items and their attempt.
   * @returns What became of the batch.
   */
  tail(_batch) {
    return Promise.reject(unsupported("tail"));
  }
};
var observabilityOutcome = Object.freeze({
  /**
   * The platform took every record.
   *
   * @returns The `ok` outcome.
   */
  ok() {
    return { kind: "ok" };
  },
  /**
   * The platform took the batch but refused some records for good (OTLP
   * partial success); never retried.
   *
   * @param rejectedRecords - Records the platform refused.
   * @param message - The platform's reason.
   * @returns The `partial` outcome.
   */
  partial(rejectedRecords, message) {
    return { kind: "partial", value: { rejectedRecords, message } };
  },
  /**
   * The batch was not taken and may succeed later (OTLP 408, 429, 502, 503,
   * 504 or a network failure).
   *
   * @param retryAfterMs - The platform's `Retry-After`, in milliseconds; omit
   *   to let the host back off.
   * @param message - Why.
   * @returns The `retry` outcome.
   */
  retry(retryAfterMs, message) {
    return { kind: "retry", value: { retryAfterMs, message } };
  },
  /**
   * The batch was refused for good.
   *
   * @param message - Why.
   * @returns The `failed` outcome.
   */
  failed(message) {
    return { kind: "failed", value: message };
  }
});
var IngressEntrypoint = class extends NamedEntrypoint {
  static bookclerkMethods = Object.freeze(["start", "health", "stop"]);
  /**
   * Brings the public address up and returns it once it serves.
   *
   * @returns The public origin: `https://` and a host name, no port, path
   *   or trailing slash.
   */
  start() {
    return Promise.reject(unsupported("start"));
  }
  /**
   * Reports whether the address is serving.
   *
   * @returns `serving`, plus a detail for the operator when it is not.
   */
  health() {
    return Promise.resolve({ serving: true });
  }
  /**
   * Takes the public address down. The host stops sending requests after
   * this returns.
   *
   * @returns Resolves once the address no longer serves.
   */
  stop() {
    return Promise.resolve();
  }
};
var ENTRYPOINT_BINDINGS = Object.freeze({
  storefront: "PLUGIN_STOREFRONT",
  storage: "PLUGIN_STORAGE",
  databaseAdapter: "PLUGIN_DATABASE_ADAPTER",
  remoteLibrary: "PLUGIN_REMOTE_LIBRARY",
  cli: "PLUGIN_CLI",
  oidc: "PLUGIN_OIDC",
  metadata: "PLUGIN_METADATA",
  mediaDownload: "PLUGIN_MEDIA_DOWNLOAD",
  metadataFiles: "PLUGIN_METADATA_FILES",
  notifier: "PLUGIN_NOTIFIER",
  ingress: "PLUGIN_INGRESS",
  ai: "PLUGIN_AI",
  provisioning: "PLUGIN_PROVISIONING",
  observabilityDestination: "PLUGIN_OBSERVABILITY_DESTINATION"
});
var ENTRYPOINT_CLASSES = Object.freeze({
  storefront: "Storefront",
  storage: "Storage",
  databaseAdapter: "DatabaseAdapter",
  remoteLibrary: "RemoteLibrary",
  cli: "Cli",
  oidc: "Oidc",
  metadata: "Metadata",
  mediaDownload: "MediaDownload",
  metadataFiles: "MetadataFiles",
  notifier: "Notifier",
  ingress: "Ingress",
  ai: "Ai",
  provisioning: "Provisioning",
  observabilityDestination: "ObservabilityDestination"
});
var AUTHOR_DISPATCH_METHODS = Object.freeze([
  "bookclerkDescribe",
  "bookclerkEvent",
  "bookclerkQueue",
  "bookclerkScheduled",
  "bookclerkSocketMessage",
  "bookclerkSocketClosed",
  "bookclerkWebhookDelivered",
  "bookclerkWebhookRequest",
  "bookclerkJob",
  "bookclerkDatabaseMigrations",
  "bookclerkShutdown"
]);
var NAMED_DISPATCH_METHODS = Object.freeze([
  "bookclerkInvoke"
]);
function settledStub(stub, methods) {
  const wrapped = {};
  for (const method of methods) {
    wrapped[method] = async (...args) => unwrapGrantedReply(await stub.bookclerkSettle(method, args));
  }
  return Object.freeze(wrapped);
}
function settledAuthor(stub) {
  return settledStub(stub, AUTHOR_DISPATCH_METHODS);
}
function settledNamed(stub) {
  return settledStub(stub, NAMED_DISPATCH_METHODS);
}
function exactLengthBody(body, expected) {
  if (body == null || expected == null || !Number.isFinite(expected)) {
    return body;
  }
  const reader = body.getReader();
  let n = 0;
  return new ReadableStream({
    async pull(controller) {
      const { done, value } = await reader.read();
      if (done) {
        if (n !== expected) {
          controller.error(PluginError.fromWire("invalid_params", `content-length ${expected} got ${n}`));
          return;
        }
        controller.close();
        return;
      }
      n += value.byteLength;
      if (n > expected) {
        controller.error(PluginError.fromWire("payload_too_large", `body exceeded Content-Length ${expected}`));
        return;
      }
      controller.enqueue(value);
    },
    cancel(reason) {
      return reader.cancel(reason);
    }
  });
}
function streamedRead(resp, key) {
  return {
    meta: {
      key: resp.headers.get("x-bookclerk-key") || key,
      size: Number(resp.headers.get("x-bookclerk-size") || "0"),
      contentType: resp.headers.get("x-bookclerk-content-type") || void 0,
      etag: resp.headers.get("x-bookclerk-etag") || void 0
    },
    body: resp.body
  };
}
var GrantedSource = class extends Source {
  #granted;
  #auth;
  #signal;
  constructor(granted, auth, signal) {
    super();
    this.#granted = granted;
    this.#auth = auth;
    this.#signal = signal;
  }
  async open(key) {
    const resp = await this.#granted.fetch(`http://granted/open?key=${encodeURIComponent(key)}`, {
      headers: this.#auth,
      signal: this.#signal
    });
    if (!resp.ok) {
      throw PluginError.fromWire("internal", await resp.text());
    }
    return streamedRead(resp, key);
  }
};
var GrantedDestination = class extends Destination {
  #granted;
  #auth;
  #signal;
  constructor(granted, auth, signal) {
    super();
    this.#granted = granted;
    this.#auth = auth;
    this.#signal = signal;
  }
  async put(key, body, options) {
    if (options?.ifMatch || options?.ifNoneMatch) {
      throw PluginError.fromWire("unsupported", "conditional writes are not supported on granted destinations");
    }
    const headers = { ...this.#auth };
    if (options?.contentType)
      headers["content-type"] = options.contentType;
    if (options?.contentLength != null) {
      headers["content-length"] = String(options.contentLength);
    }
    const resp = await this.#granted.fetch(`http://granted/put?key=${encodeURIComponent(key)}`, {
      method: "PUT",
      headers,
      body,
      signal: this.#signal
    });
    if (!resp.ok) {
      throw PluginError.fromWire("internal", await resp.text());
    }
    return await resp.json();
  }
};
var GrantedProgress = class extends ProgressSink {
  #granted;
  #auth;
  #signal;
  constructor(granted, auth, signal) {
    super();
    this.#granted = granted;
    this.#auth = auth;
    this.#signal = signal;
  }
  async report(percent, message) {
    await this.#granted.fetch(`http://granted/progress`, {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify({ percent, message: message || "" }),
      signal: this.#signal
    });
  }
};
function publishPayloadBytes(payload) {
  if (payload === void 0 || payload === null)
    return new Uint8Array(0);
  if (payload instanceof Uint8Array)
    return payload;
  if (payload instanceof ArrayBuffer)
    return new Uint8Array(payload);
  if (typeof payload === "string")
    return new TextEncoder().encode(payload);
  return new TextEncoder().encode(JSON.stringify(payload));
}
function packEmbeddingVectors(vectors) {
  const width = vectors.length > 0 ? vectors[0].length : 0;
  const out = new Uint8Array(vectors.length * width * 4);
  const view = new DataView(out.buffer);
  vectors.forEach((vector, row) => {
    if (vector.length !== width) {
      throw PluginError.fromWire("internal", "embedding vectors differ in length");
    }
    for (let i = 0; i < width; i++) {
      view.setFloat32((row * width + i) * 4, vector[i], true);
    }
  });
  return out;
}
function packSpeechSamples(samples) {
  const out = new Uint8Array(samples.length * 2);
  const view = new DataView(out.buffer);
  for (let i = 0; i < samples.length; i++)
    view.setInt16(i * 2, samples[i], true);
  return out;
}
function unpackSpeechSamples(bytes) {
  if (bytes.length % 2 !== 0) {
    throw PluginError.fromWire("invalid_params", "audio bytes are not whole samples");
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out = new Int16Array(bytes.length / 2);
  for (let i = 0; i < out.length; i++)
    out[i] = view.getInt16(i * 2, true);
  return out;
}
function unpackEmbeddingVectors(bytes, dimensions) {
  const width = dimensions * 4;
  if (!Number.isInteger(dimensions) || dimensions < 1 || bytes.length % width !== 0) {
    throw PluginError.fromWire("internal", "embedding bytes are not whole vectors");
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out = [];
  for (let at = 0; at < bytes.length; at += width) {
    const vector = new Array(dimensions);
    for (let i = 0; i < dimensions; i++)
      vector[i] = view.getFloat32(at + i * 4, true);
    out.push(vector);
  }
  return out;
}
function grantedError(error) {
  return PluginError.fromWire(error.code || "internal", error.message || "", typeof error.details === "string" ? error.details : "");
}
var SettledTarget = class extends RpcTarget {
  /** Binding the methods run on. */
  #inner;
  /** Method names `settle` may run. */
  #methods;
  /**
   * @param inner - Granted binding implementation.
   * @param methods - Method names the author may call.
   */
  constructor(inner, methods) {
    super();
    this.#inner = inner;
    this.#methods = new Set(methods);
  }
  /**
   * Run one binding method.
   *
   * @param method - Allow-listed method name.
   * @param args - Its arguments.
   * @returns `{ ok }` with the value, or `{ err }`; never throws.
   */
  async settle(method, args) {
    if (typeof method !== "string" || !this.#methods.has(method)) {
      return {
        err: { code: "unsupported", message: `binding has no method \`${String(method)}\`` }
      };
    }
    try {
      const fn = this.#inner[method];
      const value = await fn.apply(this.#inner, Array.isArray(args) ? args : []);
      return { ok: value };
    } catch (err) {
      if (err instanceof PluginError) {
        const details = err.detailsText;
        return {
          err: { code: err.wireCode, message: err.message, ...details ? { details } : {} }
        };
      }
      return { err: { code: "internal", message: errorMessage(err) } };
    }
  }
};
var GrantedAi = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the ai grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  async run(model, input) {
    if (typeof model !== "string" || !model) {
      throw PluginError.fromWire("invalid_params", "run requires a model name");
    }
    if (input && "audio" in input)
      return this.#transcribe(model, input);
    return this.#embed(model, input);
  }
  /**
   * Posts one run to the host and reads its answer.
   *
   * @param wire - The run in its JSON wire form.
   * @returns The answer's JSON.
   * @throws {PluginError} The host's refusal, or `internal` for an answer
   *   that is not one.
   */
  async #post(wire) {
    const resp = await this.#granted.fetch("http://granted/ai/run", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(wire)
    });
    const value = await resp.json().catch(() => ({}));
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `ai run HTTP ${resp.status}`);
    }
    return value ?? {};
  }
  /**
   * Runs a speech-to-text model.
   *
   * @param model - Model name or task alias.
   * @param input - The audio, with its language and hints.
   * @returns The text and its words.
   */
  async #transcribe(model, input) {
    const audio = input.audio;
    if (!(audio instanceof Int16Array) && !(audio instanceof Uint8Array)) {
      throw PluginError.fromWire("invalid_params", "run requires input.audio as an Int16Array or a Uint8Array");
    }
    const hints = input.hints ?? [];
    if (!Array.isArray(hints) || hints.some((h) => typeof h !== "string")) {
      throw PluginError.fromWire("invalid_params", "run requires input.hints as strings");
    }
    const bytes = audio instanceof Int16Array ? packSpeechSamples(audio) : audio;
    const speechToText = {
      audio: bytesToBase64(bytes),
      hints
    };
    if (input.language)
      speechToText.language = input.language;
    const value = await this.#post({ model, input: { speechToText } });
    const out = value.output?.speechToText ?? {};
    const words = Array.isArray(out.words) ? out.words : [];
    const heard = {
      text: String(out.text ?? ""),
      words: words.map((word) => ({
        text: String(word?.text ?? ""),
        startMs: Number(word?.startMs ?? 0),
        endMs: Number(word?.endMs ?? 0)
      })),
      model: String(value.model ?? model),
      revision: String(out.revision ?? "")
    };
    if (typeof out.language === "string" && out.language)
      heard.language = out.language;
    if (typeof out.confidence === "number" && out.confidence > 0) {
      heard.confidence = out.confidence;
    }
    return heard;
  }
  /**
   * Runs a text-embedding model.
   *
   * @param model - Model name or task alias.
   * @param input - The texts and their role.
   * @returns One vector per text.
   */
  async #embed(model, input) {
    const text2 = input?.text;
    const list = typeof text2 === "string" ? [text2] : text2;
    if (!Array.isArray(list) || list.some((t) => typeof t !== "string")) {
      throw PluginError.fromWire("invalid_params", "run requires input.text as a string or strings");
    }
    const role = input.role ?? "document";
    const wire = {
      model,
      input: { textEmbeddings: { texts: list.map((t) => ({ text: t, role })) } }
    };
    const value = await this.#post(wire);
    const out = value.output?.textEmbeddings ?? {};
    const dimensions = Number(out.dimensions ?? 0);
    const bytes = typeof out.vectors === "string" ? base64ToBytes(out.vectors) : new Uint8Array();
    const data = unpackEmbeddingVectors(bytes, dimensions);
    return {
      shape: [data.length, dimensions],
      data,
      model: String(value.model ?? model),
      revision: String(out.revision ?? ""),
      fallbacks: Array.isArray(out.fallbacks) ? out.fallbacks.map(Number) : []
    };
  }
};
function notifyFields(fields) {
  if (fields === void 0)
    return [];
  if (Array.isArray(fields)) {
    return fields.map((f) => ({ name: String(f?.name ?? ""), value: String(f?.value ?? "") }));
  }
  if (fields === null || typeof fields !== "object") {
    throw PluginError.fromWire("invalid_params", "fields must be a list or an object");
  }
  return Object.entries(fields).map(([name, value]) => ({ name, value: String(value) }));
}
var GrantedMetricsDataset = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the dataset grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Sends points the author already checked; the host checks them again.
   *
   * @param points - Wire points.
   * @returns How many points the host accepted.
   */
  async writeDataPoints(points) {
    let accepted = 0;
    for (const body of metricsWriteBodies(Array.isArray(points) ? points : [])) {
      const resp = await this.#granted.fetch("http://granted/metrics/write", {
        method: "POST",
        headers: { ...this.#auth, "content-type": "application/json" },
        body
      });
      const value = await resp.json().catch(() => ({}));
      if (!resp.ok || value.error) {
        throw value.error ? grantedError(value.error) : PluginError.fromWire("internal", `metrics write HTTP ${resp.status}`);
      }
      accepted += Number(value.accepted ?? 0) || 0;
    }
    return { accepted };
  }
};
var GrantedNotify = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the notify grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Raise one declared notification type.
   *
   * @param raise - Type, fields, optional patron, link path and alert.
   * @returns The host's notification id.
   */
  async raise(raise) {
    if (!raise || typeof raise.notificationType !== "string" || !raise.notificationType) {
      throw PluginError.fromWire("invalid_params", "raise requires notificationType");
    }
    const wire = {
      notificationType: raise.notificationType,
      fields: notifyFields(raise.fields),
      patronId: raise.patronId || void 0,
      linkPath: raise.linkPath || void 0,
      groupKey: raise.groupKey || void 0,
      alertAction: raise.alertAction ?? "none",
      alertKey: raise.alertKey || void 0
    };
    const resp = await this.#granted.fetch("http://granted/notify/raise", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(wire)
    });
    const value = await resp.json().catch(() => ({}));
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `notify raise HTTP ${resp.status}`);
    }
    return { notificationId: String(value.notificationId ?? "") };
  }
  /**
   * Report what became of messages this instance sent.
   *
   * @param reports - 1 to `MAX_NOTIFY_REPORTS` reports.
   * @returns Counts of recorded and ignored reports, and the unmatched ids.
   */
  async report(reports) {
    if (!Array.isArray(reports) || reports.length === 0) {
      throw PluginError.fromWire("invalid_params", "report requires at least one report");
    }
    const wire = {
      reports: reports.map((report) => ({
        eventId: report.eventId,
        kind: report.kind,
        message: report.message,
        recipient: report.recipient || void 0,
        code: report.code || void 0,
        occurredAtMs: report.occurredAtMs ?? 0
      }))
    };
    const resp = await this.#granted.fetch("http://granted/notify/report", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(wire)
    });
    const value = await resp.json().catch(() => ({}));
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `notify report HTTP ${resp.status}`);
    }
    return {
      recorded: Number(value.recorded ?? 0),
      ignored: Number(value.ignored ?? 0),
      unmatched: Array.isArray(value.unmatched) ? value.unmatched.map(String) : []
    };
  }
};
var GrantedEvents = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the events grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Publish one domain event through the host outbox.
   *
   * @param event - Event type, schema version, payload, dedup key.
   * @returns Outbox row identity.
   */
  async publish(event) {
    if (!event || typeof event.eventType !== "string" || !event.eventType) {
      throw PluginError.fromWire("invalid_params", "publish requires eventType");
    }
    const payload = publishPayloadBytes(event.payload);
    if (payload.byteLength > MAX_EVENT_PAYLOAD_BYTES) {
      throw PluginError.fromWire("payload_too_large", `event payload of ${payload.byteLength} bytes exceeds ${MAX_EVENT_PAYLOAD_BYTES}`);
    }
    const wire = toBridgeJson({
      eventType: event.eventType,
      schemaVersion: Number(event.schemaVersion ?? 1) || 1,
      deduplicationKey: String(event.deduplicationKey ?? ""),
      payload,
      occurredAtUnixMs: Number(event.occurredAtUnixMs ?? 0) || 0,
      correlationId: String(event.correlationId ?? ""),
      causationId: String(event.causationId ?? "")
    });
    const resp = await this.#granted.fetch("http://granted/events/publish", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(wire)
    });
    const value = await resp.json().catch(() => ({}));
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `events publish HTTP ${resp.status}`);
    }
    return { eventId: String(value.eventId ?? ""), duplicate: Boolean(value.duplicate) };
  }
  /**
   * Read one page of past events the granted subscriptions match.
   *
   * @param options - Start position, types, and page size.
   * @returns One page of events and the cursor after it.
   */
  async read(options = {}) {
    const since = options.since instanceof Date ? options.since.getTime() : options.since ?? options.sinceUnixMs;
    if (since !== void 0 && (!Number.isSafeInteger(since) || since < 0)) {
      throw PluginError.fromWire("invalid_params", "since must be a non-negative instant");
    }
    const limit = options.limit ?? 0;
    if (!Number.isSafeInteger(limit) || limit < 0) {
      throw PluginError.fromWire("invalid_params", "limit must be a non-negative integer");
    }
    const resp = await this.#granted.fetch("http://granted/events/read", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify({
        after: String(options.after ?? ""),
        sinceUnixMs: since ?? 0,
        types: (options.types ?? []).map(String),
        limit
      })
    });
    const value = await resp.json().catch((error) => {
      if (resp.ok) {
        throw PluginError.fromWire("internal", `events read reply is not JSON: ${String(error)}`);
      }
      return {};
    });
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `events read HTTP ${resp.status}`);
    }
    const events = Array.isArray(value.events) ? value.events : [];
    return {
      events: events.map((event) => fromBridgeJson(event)),
      cursor: String(value.cursor ?? ""),
      more: Boolean(value.more),
      expiredEventIds: Array.isArray(value.expiredEventIds) ? value.expiredEventIds.map(String) : [],
      truncated: Boolean(value.truncated)
    };
  }
};
function queueBodyBytes(body, contentType) {
  const kind = contentType || "json";
  if (kind === "bytes") {
    if (body instanceof Uint8Array)
      return { body, contentType: kind };
    if (body instanceof ArrayBuffer)
      return { body: new Uint8Array(body), contentType: kind };
    throw PluginError.fromWire("invalid_params", "bytes queue message requires a Uint8Array body");
  }
  if (kind === "text") {
    if (typeof body !== "string") {
      throw PluginError.fromWire("invalid_params", "text queue message requires a string body");
    }
    return { body: new TextEncoder().encode(body), contentType: kind };
  }
  if (kind !== "json") {
    throw PluginError.fromWire("invalid_params", `unknown queue content type \`${kind}\``);
  }
  return { body: new TextEncoder().encode(JSON.stringify(body ?? null)), contentType: kind };
}
var GrantedQueue = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the queue grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Send one message.
   *
   * @param body - JSON value, string, or bytes per `options.contentType`.
   * @param options - Encoding and delay.
   * @returns The outbox id the host assigned.
   */
  async send(body, options) {
    return this.sendBatch([{ body, ...options ?? {} }]);
  }
  /**
   * Send up to `maxListPage` messages in order.
   *
   * @param messages - Bodies with per-message options.
   * @param options - Default delay for entries that carry none.
   * @returns The outbox ids in send order.
   */
  async sendBatch(messages, options) {
    if (!Array.isArray(messages) || messages.length === 0) {
      throw PluginError.fromWire("invalid_params", "sendBatch requires at least one message");
    }
    if (messages.length > MAX_LIST_PAGE) {
      throw PluginError.fromWire("payload_too_large", `queue batch of ${messages.length} exceeds ${MAX_LIST_PAGE}`);
    }
    const wireMessages = messages.map((entry) => {
      const encoded = queueBodyBytes(entry?.body, entry?.contentType);
      if (encoded.body.byteLength > MAX_EVENT_PAYLOAD_BYTES) {
        throw PluginError.fromWire("payload_too_large", `queue message body of ${encoded.body.byteLength} bytes exceeds ${MAX_EVENT_PAYLOAD_BYTES}`);
      }
      return {
        body: encoded.body,
        contentType: encoded.contentType,
        delaySeconds: Math.max(0, Math.floor(Number(entry?.delaySeconds ?? 0) || 0))
      };
    });
    const wire = toBridgeJson({
      messages: wireMessages,
      delaySeconds: Math.max(0, Math.floor(Number(options?.delaySeconds ?? 0) || 0))
    });
    const resp = await this.#granted.fetch("http://granted/queues/send", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(wire)
    });
    const value = await resp.json().catch(() => ({}));
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `queue send HTTP ${resp.status}`);
    }
    return {
      messageIds: Array.isArray(value.messageIds) ? value.messageIds.map((id) => String(id)) : []
    };
  }
};
function checkKvKey(key) {
  if (typeof key !== "string" || key.length === 0) {
    throw PluginError.fromWire("invalid_params", "kv key must be a non-empty string");
  }
  const bytes = new TextEncoder().encode(key).byteLength;
  if (bytes > MAX_KV_KEY_BYTES) {
    throw PluginError.fromWire("payload_too_large", `kv key of ${bytes} bytes exceeds ${MAX_KV_KEY_BYTES}`);
  }
  return key;
}
function parseKvMetadata(text2) {
  if (typeof text2 !== "string" || text2 === "")
    return null;
  try {
    return JSON.parse(text2);
  } catch {
    return null;
  }
}
function decodeKvValue(bytes, type) {
  if (type === "arrayBuffer") {
    return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  }
  const text2 = new TextDecoder().decode(bytes);
  if (type === "json")
    return JSON.parse(text2);
  return text2;
}
var GrantedKv = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the kv grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  async #call(op, body) {
    const resp = await this.#granted.fetch(`http://granted/kv/${op}`, {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(toBridgeJson(body))
    });
    const value = await resp.json().catch(() => ({}));
    if (value && value.error) {
      throw grantedError(value.error);
    }
    if (!resp.ok) {
      throw PluginError.fromWire("internal", `kv ${op} HTTP ${resp.status}`);
    }
    return value ?? {};
  }
  async get(key, type = "text") {
    const found = await this.#read(key, type);
    return found.value;
  }
  async getWithMetadata(key, type = "text") {
    return this.#read(key, type);
  }
  async #read(key, type) {
    const reply = await this.#call("get", { key: checkKvKey(key) });
    if (!reply.found)
      return { value: null, metadata: null };
    const bytes = typeof reply.value === "string" ? base64ToBytes(reply.value) : new Uint8Array();
    return { value: decodeKvValue(bytes, type), metadata: parseKvMetadata(reply.metadata) };
  }
  async put(key, value, options) {
    let bytes;
    if (typeof value === "string") {
      bytes = new TextEncoder().encode(value);
    } else if (value instanceof ArrayBuffer) {
      bytes = new Uint8Array(value);
    } else if (ArrayBuffer.isView(value)) {
      bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    } else {
      throw PluginError.fromWire("invalid_params", "kv value must be a string, ArrayBuffer, or view");
    }
    if (bytes.byteLength > MAX_KV_VALUE_BYTES) {
      throw PluginError.fromWire("payload_too_large", `kv value of ${bytes.byteLength} bytes exceeds ${MAX_KV_VALUE_BYTES}`);
    }
    const metadata = options?.metadata === void 0 ? "" : JSON.stringify(options.metadata);
    const metadataBytes = new TextEncoder().encode(metadata).byteLength;
    if (metadataBytes > MAX_KV_METADATA_BYTES) {
      throw PluginError.fromWire("payload_too_large", `kv metadata of ${metadataBytes} bytes exceeds ${MAX_KV_METADATA_BYTES}`);
    }
    const expiration = Math.max(0, Math.floor(Number(options?.expiration ?? 0) || 0));
    const ttl = Math.max(0, Math.floor(Number(options?.expirationTtl ?? 0) || 0));
    await this.#call("put", {
      key: checkKvKey(key),
      value: bytes,
      options: { expirationUnixMs: expiration * 1e3, expirationTtlSeconds: ttl, metadata }
    });
  }
  async delete(key) {
    await this.#call("delete", { key: checkKvKey(key) });
  }
  async list(options) {
    const limit = Math.max(0, Math.floor(Number(options?.limit ?? 0) || 0));
    if (limit > MAX_LIST_PAGE) {
      throw PluginError.fromWire("invalid_params", `kv list limit of ${limit} exceeds ${MAX_LIST_PAGE}`);
    }
    const reply = await this.#call("list", {
      options: { prefix: options?.prefix ?? "", cursor: options?.cursor ?? "", limit }
    });
    const keys = Array.isArray(reply.keys) ? reply.keys : [];
    const cursor = typeof reply.cursor === "string" && reply.cursor ? reply.cursor : void 0;
    return {
      keys: keys.map((entry) => {
        const ms = Number(entry.expirationUnixMs ?? 0) || 0;
        const metadata = parseKvMetadata(entry.metadata);
        return {
          name: String(entry.key ?? ""),
          ...ms > 0 ? { expiration: Math.floor(ms / 1e3) } : {},
          ...metadata !== null ? { metadata } : {}
        };
      }),
      list_complete: Boolean(reply.listComplete),
      ...cursor ? { cursor } : {}
    };
  }
};
var GrantedBucket = class {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the bucket grant.
   */
  constructor(granted, auth) {
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Turns a failed reply into its typed error.
   *
   * @param resp - The non-2xx reply.
   * @param op - Operation, for the fallback message.
   * @returns The error to throw.
   */
  async #failure(resp, op) {
    const text2 = await resp.text().catch(() => "");
    try {
      const value = JSON.parse(text2);
      if (value && value.error)
        return grantedError(value.error);
    } catch {
    }
    return PluginError.fromWire("internal", `bucket ${op} HTTP ${resp.status}${text2 ? `: ${text2}` : ""}`);
  }
  async #call(op, body) {
    const resp = await this.#granted.fetch(`http://granted/bucket/${op}`, {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/json" },
      body: JSON.stringify(body)
    });
    if (!resp.ok)
      throw await this.#failure(resp, op);
    return await resp.json() ?? {};
  }
  async head(key) {
    const reply = await this.#call("head", { key });
    return reply.object ?? null;
  }
  async list(options = {}) {
    const limit = Math.max(0, Math.floor(Number(options.limit ?? 0) || 0));
    const reply = await this.#call("list", {
      prefix: options.prefix ?? "",
      ...options.cursor ? { cursor: options.cursor } : {},
      limit
    });
    return {
      objects: Array.isArray(reply.objects) ? reply.objects : [],
      ...reply.nextCursor ? { nextCursor: reply.nextCursor } : {}
    };
  }
  async get(key, options) {
    const params = new URLSearchParams({ key });
    if (options?.range) {
      params.set("offset", String(Math.max(0, Math.floor(options.range.offset || 0))));
      if (options.range.length != null) {
        params.set("length", String(Math.max(0, Math.floor(options.range.length))));
      }
    }
    const resp = await this.#granted.fetch(`http://granted/bucket/get?${params}`, {
      headers: this.#auth
    });
    if (!resp.ok)
      throw await this.#failure(resp, "get");
    return streamedRead(resp, key);
  }
  async put(key, body, options) {
    const extra = options ?? {};
    for (const field of ["ifMatch", "ifNoneMatch", "stageOnly", "commitToken", "sha256"]) {
      const value = extra[field];
      if (value != null && value !== false) {
        throw PluginError.fromWire("unsupported", `a bucket write does not take \`${field}\``);
      }
    }
    const headers = { ...this.#auth };
    if (options?.contentType)
      headers["content-type"] = options.contentType;
    if (options?.contentLength != null) {
      headers["content-length"] = String(options.contentLength);
    }
    const resp = await this.#granted.fetch(`http://granted/bucket/put?${new URLSearchParams({ key })}`, { method: "PUT", headers, body });
    if (!resp.ok)
      throw await this.#failure(resp, "put");
    return await resp.json();
  }
  async delete(key) {
    await this.#call("delete", { key });
  }
};
var GrantedSockets = class extends RpcTarget {
  /** Granted reverse channel that serves `POST /sockets/<op>`. */
  #granted;
  /** `Authorization` header carrying the sockets-only grant token. */
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the sockets grant.
   */
  constructor(granted, auth) {
    super();
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Makes one `POST /sockets/<op>` call on the granted channel.
   *
   * @param op - Operation, the path segment after `/sockets/`.
   * @param body - That operation's JSON fields, bytes already base64.
   * @returns `{ ok }` with the route's reply body, or `{ err }` with the
   *   host's code (`unavailable` when the channel cannot be reached,
   *   `internal` for a reply that is not JSON); never throws.
   */
  async call(op, body) {
    let resp;
    try {
      resp = await this.#granted.fetch(`http://granted/sockets/${op}`, {
        method: "POST",
        headers: { ...this.#auth, "content-type": "application/json" },
        body: JSON.stringify(body)
      });
    } catch (err) {
      return { err: { code: "unavailable", message: `sockets ${op}: ${errorMessage(err)}` } };
    }
    const value = await resp.json().catch(() => null);
    if (value && value.error) {
      return {
        err: { code: value.error.code || "internal", message: value.error.message || "" }
      };
    }
    if (!resp.ok || !value || typeof value !== "object") {
      return { err: { code: "internal", message: `sockets ${op} HTTP ${resp.status}` } };
    }
    return { ok: value };
  }
};
var GrantedOrigin = class extends RpcTarget {
  /** Granted reverse channel that serves `POST /origin/fetch`. */
  #granted;
  /** `Authorization` header carrying the origin-only grant token. */
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the origin grant.
   */
  constructor(granted, auth) {
    super();
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Hands one request to the library.
   *
   * @param head - Method, target, header fields and client address.
   * @param body - Request body, or `null`.
   * @returns The library's response, or a typed failure; never throws.
   */
  fetch(head, body) {
    return grantedOriginFetch(this.#granted, this.#auth, head, body);
  }
  /**
   * Hands one WebSocket upgrade to the library.
   *
   * @param head - The upgrade's head.
   * @param attachment - The socket's initial attachment, base64.
   * @returns The route's answer, or a typed failure; never throws.
   */
  connect(head, attachment) {
    return grantedOriginConnect(this.#granted, this.#auth, head, attachment);
  }
};
var GrantedWebhooks = class extends RpcTarget {
  /** Granted reverse channel that serves `POST /webhooks/<op>`. */
  #granted;
  /** `Authorization` header carrying the webhooks-only grant token. */
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the webhooks grant.
   */
  constructor(granted, auth) {
    super();
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Makes one `POST /webhooks/<op>` call on the granted channel.
   *
   * @param op - Operation, the path segment after `/webhooks/`.
   * @param body - That operation's JSON fields, bytes already base64.
   * @returns `{ ok }` with the route's reply body, or `{ err }` with the
   *   host's code (`unavailable` when the channel cannot be reached,
   *   `internal` for a reply that is not JSON); never throws.
   */
  async call(op, body) {
    let resp;
    try {
      resp = await this.#granted.fetch(`http://granted/webhooks/${op}`, {
        method: "POST",
        headers: { ...this.#auth, "content-type": "application/json" },
        body: JSON.stringify(body)
      });
    } catch (err) {
      return { err: { code: "unavailable", message: `webhooks ${op}: ${errorMessage(err)}` } };
    }
    const value = await resp.json().catch(() => null);
    if (value && value.error) {
      return {
        err: { code: value.error.code || "internal", message: value.error.message || "" }
      };
    }
    if (!resp.ok || !value || typeof value !== "object") {
      return { err: { code: "internal", message: `webhooks ${op} HTTP ${resp.status}` } };
    }
    return { ok: value };
  }
};
var GrantedDatabase = class extends RpcTarget {
  #granted;
  #auth;
  /**
   * @param granted - Granted reverse channel.
   * @param auth - Bearer header for the database grant.
   */
  constructor(granted, auth) {
    super();
    this.#granted = granted;
    this.#auth = auth;
  }
  /**
   * Run one typed atomic batch through the host broker.
   *
   * @param request - Structured `ExecuteRequest`.
   * @returns Structured `ExecuteReply`.
   */
  async execute(request) {
    return decodeExecuteResultReply(await this.executeBytes(encodeExecuteRequest(request)));
  }
  /**
   * Same batch as Cap'n Proto bytes (Python authors encode locally).
   *
   * @param bytes - Unpacked `ExecuteRequest` message.
   * @returns Unpacked `ExecuteResultReply` message.
   */
  async executeBytes(bytes) {
    try {
      const resp = await this.#granted.fetch("http://granted/db/execute", {
        method: "POST",
        headers: { ...this.#auth, "content-type": "application/octet-stream" },
        body: bytes
      });
      return await grantedDatabaseBody(resp);
    } catch (err) {
      return encodeExecuteResultReply({ err: wirePluginError(err) });
    }
  }
  /**
   * Run one typed atomic batch answered as stream frames
   * (`POST /db/execute-streamed`). A non-2xx status is the channel's error;
   * an adapter or authorization failure travels inside the frames.
   *
   * @param request - Structured `ExecuteRequest`.
   * @returns The response body: the frame sequence.
   */
  async executeStreamed(request) {
    const resp = await this.#granted.fetch("http://granted/db/execute-streamed", {
      method: "POST",
      headers: { ...this.#auth, "content-type": "application/octet-stream" },
      body: encodeExecuteRequest(request)
    });
    if (!resp.ok) {
      await grantedDatabaseBody(resp, "executeStreamed");
    }
    return resp.body ?? new Uint8Array(0);
  }
  /**
   * Same frames, whole, from Cap'n request bytes (Python authors decode
   * locally).
   *
   * @param bytes - Unpacked `ExecuteRequest` message.
   * @returns Every `ExecuteStreamFrame`, concatenated; a channel failure is
   *   one `err` frame.
   */
  async executeStreamedBytes(bytes) {
    try {
      const resp = await this.#granted.fetch("http://granted/db/execute-streamed", {
        method: "POST",
        headers: { ...this.#auth, "content-type": "application/octet-stream" },
        body: bytes
      });
      return await grantedDatabaseBody(resp, "executeStreamed");
    } catch (err) {
      return errFrame(err);
    }
  }
  /**
   * Same frames, as the channel delivers them (a `ReadableStream` when it
   * streams), from Cap'n request bytes, so a Python `iterate()` decodes
   * frames as they arrive.
   *
   * @param bytes - Unpacked `ExecuteRequest` message.
   * @returns The response body: the frame sequence; a channel failure is
   *   one `err` frame.
   */
  async openStreamedBytes(bytes) {
    try {
      const resp = await this.#granted.fetch("http://granted/db/execute-streamed", {
        method: "POST",
        headers: { ...this.#auth, "content-type": "application/octet-stream" },
        body: bytes
      });
      if (!resp.ok) {
        await grantedDatabaseBody(resp, "executeStreamed");
      }
      return resp.body ?? new Uint8Array(0);
    } catch (err) {
      return errFrame(err);
    }
  }
  /**
   * Negotiated limits of the granted session (`GET /db/limits`).
   *
   * @returns The adapter's `DbCapabilities` for this binding.
   */
  async limits() {
    return decodeDbCapabilitiesReply(await this.limitsBytes());
  }
  /**
   * Same answer as Cap'n Proto bytes (Python authors decode locally).
   *
   * @returns Unpacked `DbCapabilitiesReply` message; a channel failure is
   *   its `err` arm.
   */
  async limitsBytes() {
    try {
      const resp = await this.#granted.fetch("http://granted/db/limits", {
        method: "GET",
        headers: { ...this.#auth }
      });
      return await grantedDatabaseBody(resp, "limits");
    } catch (err) {
      return encodeDbCapabilitiesReply({ err: wirePluginError(err) });
    }
  }
};
function wirePluginError(err) {
  if (err instanceof PluginError) {
    return { code: err.wireCode, message: err.message, details: err.detailsText };
  }
  const message = err instanceof Error ? err.message : String(err);
  return { code: "unavailable", message: `database grant: ${message}`, details: "" };
}
function errFrame(err) {
  return encodeMessage(ExecuteStreamFrameCodec, { kind: "err", value: wirePluginError(err) });
}
async function grantedDatabaseBody(resp, method = "execute") {
  if (!resp.ok) {
    const text2 = await resp.text().catch(() => "");
    const message = `database grant: ${resp.status} ${text2}`.trim();
    if (resp.status === 413) {
      const limit = parseLimitExceeded(text2);
      throw limit === void 0 ? PluginError.fromWire("limit_exceeded", message) : new PluginError("limit_exceeded", message, { ...limit });
    }
    if (resp.status === 404 || resp.status === 405) {
      throw PluginError.fromWire("unsupported", `GuestDatabase.${method} is not served by this host (${message})`);
    }
    throw PluginError.fromWire(resp.status === 401 ? "unauthorized" : "unavailable", message);
  }
  return new Uint8Array(await resp.arrayBuffer());
}
var CancelWatch = class extends RpcTarget {
  #promise;
  constructor(granted, auth, stop) {
    super();
    this.#promise = new Promise((resolve) => {
      const poll = async () => {
        while (!stop.aborted) {
          const resp = await granted.fetch("http://granted/cancel", {
            headers: auth,
            signal: stop
          });
          if (resp.status === 200) {
            resolve();
            return;
          }
          if (resp.status !== 204)
            return;
        }
      };
      poll().catch(() => {
      });
    });
  }
  wait() {
    return this.#promise;
  }
};
function bytesToBase64(bytes) {
  let bin = "";
  for (let i = 0; i < bytes.length; i++)
    bin += String.fromCharCode(bytes[i]);
  return btoa(bin);
}
function base64ToBytes(text2) {
  const bin = atob(text2);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++)
    out[i] = bin.charCodeAt(i);
  return out;
}
var BRIDGE_BYTES_FIELDS = /* @__PURE__ */ new Set(["payload", "sha256", "credentials"]);
function fromBridgeJson(value) {
  if (Array.isArray(value))
    return value.map(fromBridgeJson);
  if (value === null || typeof value !== "object")
    return value;
  const out = {};
  for (const [key, inner] of Object.entries(value)) {
    if (BRIDGE_BYTES_FIELDS.has(key) && typeof inner === "string") {
      out[key] = base64ToBytes(inner);
    } else if (BRIDGE_BYTES_FIELDS.has(key) && Array.isArray(inner) && inner.every((n) => typeof n === "number")) {
      out[key] = Uint8Array.from(inner);
    } else {
      out[key] = fromBridgeJson(inner);
    }
  }
  return out;
}
function toBridgeJson(value) {
  if (value instanceof Uint8Array)
    return bytesToBase64(value);
  if (value instanceof ArrayBuffer)
    return bytesToBase64(new Uint8Array(value));
  if (Array.isArray(value))
    return value.map(toBridgeJson);
  if (value === null || typeof value !== "object")
    return value;
  const out = {};
  for (const [key, inner] of Object.entries(value)) {
    if (inner === void 0)
      continue;
    out[key] = toBridgeJson(inner);
  }
  return out;
}
function parseHeaderJson(text2, name) {
  if (text2 === null || text2 === void 0 || text2 === "")
    return void 0;
  try {
    return JSON.parse(String(text2));
  } catch (err) {
    throw new InvokeError(400, "invalid_params", `${name} header is not JSON: ${errorMessage(err)}`);
  }
}
function parseJsonBinding(value) {
  if (value == null)
    return null;
  if (typeof value === "string") {
    try {
      return JSON.parse(value);
    } catch {
      return null;
    }
  }
  return typeof value === "object" ? value : null;
}
function wrapPluginFromBinding() {
  return createInvocationAdapter();
}
function wrapPluginFromNative() {
  return createInvocationAdapter();
}
var TRIGGER_FAMILIES = Object.freeze({
  eventConsumer: "eventConsumer",
  queueConsumer: "queueConsumer",
  scheduledHandler: "scheduledHandler",
  jobRunner: "jobRunner",
  socketHandler: "socketHandler",
  webhookHandler: "webhookHandler"
});
function scheduledControllerOf(wire, cancel) {
  const w = wire && typeof wire === "object" ? wire : {};
  const abort = new AbortController();
  if (cancel && typeof cancel.wait === "function") {
    Promise.resolve().then(() => cancel.wait()).then(() => abort.abort(PluginError.fromWire("cancelled", "cron fire cancelled by host")), () => {
    });
  }
  return Object.freeze({
    cron: String(w.cron ?? ""),
    scheduledTime: Number(w.scheduledTime ?? 0) || 0,
    fireId: String(w.fireId ?? ""),
    attempt: Number(w.attempt ?? 0) || 0,
    deadlineUnixMs: Number(w.deadlineUnixMs ?? 0) || 0,
    signal: abort.signal
  });
}
function allowedEntrypointFamilies(capabilities, requested) {
  if (!capabilities || typeof capabilities !== "object")
    return [];
  const entrypoints = Array.isArray(capabilities.entrypoints) ? capabilities.entrypoints : [];
  const consumes = Array.isArray(capabilities.consumes) ? capabilities.consumes : [];
  const queueConsumers = Array.isArray(capabilities.queueConsumers) ? capabilities.queueConsumers : [];
  const jobs = Array.isArray(capabilities.jobs) ? capabilities.jobs : [];
  const crons = Array.isArray(capabilities.crons) ? capabilities.crons : [];
  const exportsStorage = entrypoints.includes("storage");
  const out = [];
  for (const name of requested) {
    if (typeof name !== "string" || out.includes(name))
      continue;
    if (name === TRIGGER_FAMILIES.eventConsumer) {
      if (consumes.length > 0)
        out.push(name);
    } else if (name === TRIGGER_FAMILIES.queueConsumer) {
      if (queueConsumers.length > 0)
        out.push(name);
    } else if (name === TRIGGER_FAMILIES.scheduledHandler) {
      if (crons.length > 0)
        out.push(name);
    } else if (name === TRIGGER_FAMILIES.jobRunner) {
      if (jobs.length > 0 || exportsStorage)
        out.push(name);
    } else if (name === TRIGGER_FAMILIES.socketHandler) {
      if (capabilities.sockets === true)
        out.push(name);
    } else if (name === TRIGGER_FAMILIES.webhookHandler) {
      if (capabilities.webhooks === true)
        out.push(name);
    } else if (name in ENTRYPOINT_BINDINGS && entrypoints.includes(name)) {
      out.push(name);
    }
  }
  return out;
}
function mergeDescribe(base, guest) {
  const guestCli = guest.cli;
  const cli = guestCli && Array.isArray(guestCli.commands) && guestCli.commands.length > 0 ? guestCli : base.cli ?? guestCli;
  const guestOptions = guest.configOptions;
  const configOptions = Array.isArray(guestOptions) && guestOptions.length > 0 ? guestOptions : base.configOptions ?? guestOptions;
  return {
    ...base,
    ...guest,
    apiVersion: base.apiVersion ?? guest.apiVersion ?? 3,
    id: base.id ?? guest.id,
    capabilities: base.capabilities ?? guest.capabilities,
    // `[media]` is the authority for the declared media, like capabilities.
    media: base.media ?? guest.media,
    ...cli === void 0 ? {} : { cli },
    ...configOptions === void 0 ? {} : { configOptions }
  };
}
var InvocationAdapter = class extends WorkerEntrypoint {
  #manifest() {
    return parseJsonBinding(this.env.PLUGIN_DESCRIBE) ?? {};
  }
  #author() {
    if (this.env.PLUGIN)
      return settledAuthor(this.env.PLUGIN);
    throw PluginError.fromWire("unavailable", "PLUGIN binding missing");
  }
  #named(name) {
    const binding = ENTRYPOINT_BINDINGS[name];
    const stub = binding ? this.env[binding] : void 0;
    if (!stub) {
      throw PluginError.fromWire("unsupported", `${name} entrypoint not exported`);
    }
    return settledNamed(stub);
  }
  /**
   * Turn the bridge context into the author-facing one: the host's events,
   * database, and queue grant tokens become `EVENTS` / `env.<BINDING>`
   * stubs and never reach the author.
   *
   * @param ctx - Bridge context from the launcher.
   * @returns Author-facing granted context.
   */
  #bindContext(ctx) {
    const source = ctx && typeof ctx === "object" ? ctx : {};
    const { eventsToken, notifyToken, aiToken, bindingsToken, databases, queues, kv, buckets, metricsDatasets, sockets, originToken, webhooksToken, ...rest } = source;
    const bound = rest;
    const granted = this.env.GRANTED;
    if (typeof eventsToken === "string" && eventsToken && granted) {
      bound.events = new SettledTarget(new GrantedEvents(granted, { Authorization: `Bearer ${eventsToken}` }), EVENTS_METHODS);
    }
    if (typeof notifyToken === "string" && notifyToken && granted) {
      bound.notify = new SettledTarget(new GrantedNotify(granted, { Authorization: `Bearer ${notifyToken}` }), NOTIFY_METHODS);
    }
    if (typeof aiToken === "string" && aiToken && granted) {
      bound.ai = new SettledTarget(new GrantedAi(granted, { Authorization: `Bearer ${aiToken}` }), AI_METHODS);
    }
    if (typeof bindingsToken === "string" && bindingsToken && granted) {
      const headers = {
        Authorization: `Bearer ${bindingsToken}`,
        "content-type": "application/json"
      };
      const post = async (path, body) => {
        const resp = await granted.fetch(`http://granted${path}`, {
          method: "POST",
          headers,
          body: JSON.stringify(body ?? {})
        });
        const value = await resp.json().catch(() => void 0);
        if (value?.error)
          throw grantedError(value.error);
        if (!resp.ok || value === void 0) {
          throw PluginError.fromWire("internal", `${path} HTTP ${resp.status}`);
        }
        return value;
      };
      bound.bindings = new SettledTarget({ ...activityTransport(post), ...libraryTransport(post) }, [...ACTIVITY_METHODS, ...LIBRARY_METHODS]);
    }
    if (databases && typeof databases === "object" && !Array.isArray(databases) && granted) {
      const named2 = [];
      for (const [name, token] of Object.entries(databases)) {
        if (!name || typeof token !== "string" || !token)
          continue;
        named2.push({
          name,
          transport: new GrantedDatabase(granted, { Authorization: `Bearer ${token}` })
        });
      }
      if (named2.length > 0)
        bound.databases = named2;
    }
    if (queues && typeof queues === "object" && !Array.isArray(queues) && granted) {
      const named2 = [];
      for (const [name, token] of Object.entries(queues)) {
        if (!name || typeof token !== "string" || !token)
          continue;
        named2.push({
          name,
          queue: new SettledTarget(new GrantedQueue(granted, { Authorization: `Bearer ${token}` }), QUEUE_METHODS)
        });
      }
      if (named2.length > 0)
        bound.queues = named2;
    }
    if (kv && typeof kv === "object" && !Array.isArray(kv) && granted) {
      const named2 = [];
      for (const [name, token] of Object.entries(kv)) {
        if (!name || typeof token !== "string" || !token)
          continue;
        named2.push({
          name,
          kv: new SettledTarget(new GrantedKv(granted, { Authorization: `Bearer ${token}` }), KV_METHODS)
        });
      }
      if (named2.length > 0)
        bound.kv = named2;
    }
    if (buckets && typeof buckets === "object" && !Array.isArray(buckets) && granted) {
      const named2 = [];
      for (const [name, token] of Object.entries(buckets)) {
        if (!name || typeof token !== "string" || !token)
          continue;
        named2.push({
          name,
          bucket: new SettledTarget(new GrantedBucket(granted, { Authorization: `Bearer ${token}` }), BUCKET_METHODS)
        });
      }
      if (named2.length > 0)
        bound.buckets = named2;
    }
    if (metricsDatasets && typeof metricsDatasets === "object" && !Array.isArray(metricsDatasets) && granted) {
      const named2 = [];
      for (const [name, token] of Object.entries(metricsDatasets)) {
        if (!name || typeof token !== "string" || !token)
          continue;
        named2.push({
          name,
          dataset: new SettledTarget(new GrantedMetricsDataset(granted, { Authorization: `Bearer ${token}` }), METRICS_DATASET_METHODS)
        });
      }
      if (named2.length > 0)
        bound.metricsDatasets = named2;
    }
    if (sockets && typeof sockets === "object" && !Array.isArray(sockets) && granted) {
      const named2 = [];
      for (const [name, token] of Object.entries(sockets)) {
        if (!name || typeof token !== "string" || !token)
          continue;
        named2.push({
          name,
          sockets: new GrantedSockets(granted, { Authorization: `Bearer ${token}` })
        });
      }
      if (named2.length > 0)
        bound.sockets = named2.slice(0, 1);
    }
    if (typeof originToken === "string" && originToken && granted) {
      bound.origin = new GrantedOrigin(granted, { Authorization: `Bearer ${originToken}` });
    }
    if (typeof webhooksToken === "string" && webhooksToken && granted) {
      bound.webhooks = new GrantedWebhooks(granted, {
        Authorization: `Bearer ${webhooksToken}`
      });
    }
    return bound;
  }
  async fetch(_request) {
    return new Response(null, { status: 404 });
  }
  /**
   * `PluginDescribe`: the manifest projection the launcher binds as
   * `PLUGIN_DESCRIBE`, refined by the guest's describe. Author mode calls
   * the author's optional `describe()`; native-behind-workerd passes the
   * native guest's typed describe as `native`. Identity and capabilities
   * always come from the manifest.
   *
   * @param native - Native guest describe (native-behind-workerd only).
   * @returns Wire describe.
   */
  async describe(native) {
    const base = this.#manifest();
    if (native !== void 0) {
      if (native === null || typeof native !== "object") {
        throw PluginError.fromWire("invalid_params", "native describe must be an object");
      }
      return mergeDescribe(base, native);
    }
    const author = await this.#author().bookclerkDescribe() ?? {};
    return mergeDescribe(base, author);
  }
  /**
   * `/open` policy for native-behind-workerd: validates the invocation
   * envelope and returns the requested entrypoint / trigger families the
   * manifest (`PLUGIN_DESCRIBE`) lets this plugin export. The launcher
   * nulls every family that is not returned.
   *
   * @param ctx - Open context (`invocation`, `config`, `secrets`).
   * @param requested - Family names the launcher wants to export.
   * @returns Authorized subset of `requested`.
   */
  async openInvocation(ctx, requested = []) {
    const invocation = ctx && typeof ctx === "object" ? ctx.invocation : void 0;
    if (!invocation || typeof invocation.id !== "string" || !invocation.id) {
      throw PluginError.fromWire("invalid_params", "open requires a non-empty invocation id");
    }
    const list = Array.isArray(requested) ? requested : [];
    return allowedEntrypointFamilies(this.#manifest().capabilities, list);
  }
  /**
   * Call `method` on the named entrypoint `name` with the granted context.
   *
   * @param name - Entrypoint wire name.
   * @param ctx - Granted context.
   * @param method - Method name.
   * @param args - Method arguments.
   * @returns Method result.
   */
  async invokeEntrypoint(name, ctx, method, args = []) {
    const list = Array.isArray(args) ? args : [];
    return this.#named(name).bookclerkInvoke(this.#bindContext(ctx), method, ...list);
  }
  /**
   * Stream routes (`GET /destination/get`, `PUT /destination/put`) →
   * `storage` entrypoint. Every other `Destination` method travels on
   * `POST /invoke` ({@link InvocationAdapter.invoke}).
   *
   * @param op - `get` or `put`.
   * @param ctx - Granted context.
   * @param args - Route arguments.
   * @param body - Stream body for `put`.
   * @returns Method result.
   */
  async invokeDestination(op, ctx, args = {}, body) {
    switch (op) {
      case "get":
        return this.invokeEntrypoint("storage", ctx, "get", [String(args.key ?? ""), args.options]);
      case "put": {
        if (!body) {
          throw PluginError.fromWire("invalid_params", "put missing body stream");
        }
        const options = args.options;
        const bounded = exactLengthBody(body, options?.contentLength);
        return this.invokeEntrypoint("storage", ctx, "put", [
          String(args.key ?? ""),
          bounded,
          options
        ]);
      }
      default:
        throw PluginError.fromWire("unsupported", `destination.${op} is not a stream route`);
    }
  }
  /**
   * `GET /fetch/stream` route: opens one file body a `fetchTitle` reply
   * handed back. Each id opens once.
   *
   * @param id - The `fetchStream` capability id from the reply.
   * @returns The body stream, or the failure as data: a thrown error
   *   loses its code and details on the RPC hop to the bridge.
   */
  async openFetchStream(id) {
    return settleOpenFetchStream(String(id ?? ""));
  }
  /**
   * `DELETE /fetch/stream` route: the host let go of one file body
   * without opening it, so it is dropped here and in the storefront.
   *
   * @param id - The `fetchStream` capability id from the reply.
   */
  async releaseFetchStream(id) {
    await releaseFetchStream(String(id ?? ""));
  }
  /**
   * `GET /fetch/stream/failure` route: what one opened file body failed
   * with after sending bytes, which the bridge cannot put in a reply it
   * already answered `200`.
   *
   * @param id - The `fetchStream` capability id from the reply.
   * @returns The failure as data, or `null` when none is recorded.
   */
  async fetchStreamFailure(id) {
    return takeFetchStreamFailure(String(id ?? ""));
  }
  /**
   * `/source/open` route → `storage.get`.
   *
   * @param ctx - Granted context.
   * @param key - Object key.
   * @returns Opened byte source result.
   */
  async invokeSourceOpen(ctx, key) {
    return this.invokeEntrypoint("storage", ctx, "get", [String(key ?? "")]);
  }
  /**
   * Resolve one request capability descriptor (`X-Bookclerk-Caps` entry)
   * into the granted-channel stub handed to the author.
   *
   * @param descriptor - Capability descriptor.
   * @param stop - Aborts when the call returns.
   * @returns Granted stub, or `undefined` for an unknown kind.
   */
  #importCap(descriptor, stop) {
    const granted = this.env.GRANTED;
    if (!granted) {
      throw new InvokeError(500, "unavailable", "GRANTED reverse channel missing");
    }
    const auth = { Authorization: `Bearer ${String(descriptor.token ?? "")}` };
    switch (descriptor.kind) {
      case "source":
        return new GrantedSource(granted, auth, stop);
      case "destination":
        return new GrantedDestination(granted, auth, stop);
      case "progress":
        return new GrantedProgress(granted, auth, stop);
      case "cancellation":
        return new CancelWatch(granted, auth, stop);
      default:
        return void 0;
    }
  }
  /**
   * `POST /invoke`: one ABI method call as Cap'n Proto bytes. The bridge
   * passes the request headers through verbatim; the reply carries the
   * `$Results` bytes plus the descriptors of capabilities it exported.
   * Transport failures (unknown method, malformed message, missing
   * binding) come back as an {@link InvokeFailure} with the HTTP status the
   * bridge should answer with — never as a thrown error, because Workers
   * RPC drops own properties of thrown errors.
   *
   * @param iface - `X-Bookclerk-Interface` (Cap'n interface name).
   * @param method - `X-Bookclerk-Method`.
   * @param contextJson - `X-Bookclerk-Context` bridge JSON, or `null`.
   * @param capsJson - `X-Bookclerk-Caps` JSON descriptor array, or `null`.
   * @param target - `X-Bookclerk-Target` isolate object id, or `null`.
   * @param body - `$Params` message bytes.
   * @returns Reply bytes plus capability descriptors, or a transport failure.
   */
  async invoke(iface, method, contextJson, capsJson, target, body) {
    const host = {
      author: () => this.env.PLUGIN ? settledAuthor(this.env.PLUGIN) : void 0,
      named: (name) => {
        const binding = ENTRYPOINT_BINDINGS[name];
        const stub = this.env[binding];
        return stub ? settledNamed(stub) : void 0;
      },
      bindContext: (ctx) => this.#bindContext(ctx),
      importCap: (descriptor, stop) => this.#importCap(descriptor, stop)
    };
    try {
      const context = parseHeaderJson(contextJson, "context");
      if (context !== void 0 && (context === null || typeof context !== "object" || Array.isArray(context))) {
        throw new InvokeError(400, "invalid_params", "context header must be a JSON object");
      }
      const caps = parseHeaderJson(capsJson, "caps") ?? [];
      if (!Array.isArray(caps)) {
        throw new InvokeError(400, "invalid_params", "caps header must be a JSON array");
      }
      const ctx = context === void 0 ? void 0 : fromBridgeJson(context);
      return await dispatchInvoke(String(iface ?? ""), String(method ?? ""), ctx, caps, typeof target === "string" && target ? target : null, body instanceof Uint8Array ? body : new Uint8Array(body ?? []), host);
    } catch (err) {
      if (err instanceof InvokeError) {
        return { status: err.status, error: { code: err.wireCode, message: err.message } };
      }
      return { status: 500, error: { code: "internal", message: errorMessage(err) } };
    }
  }
  /**
   * `/shutdown` route → default entrypoint `shutdown`. Without an author
   * `PLUGIN` binding (native-behind-workerd) there is nothing to run here:
   * the launcher shuts the native guest down over Cap'n Proto.
   *
   * @returns Resolves when the author hook has run.
   */
  async shutdown() {
    if (!this.env.PLUGIN)
      return;
    await this.#author().bookclerkShutdown();
  }
};
function createInvocationAdapter() {
  return class extends InvocationAdapter {
  };
}

// dist/scan-page.js
var CURSOR_PREFIX = "sp1.";
var UTF83 = new TextEncoder();
function writeCursor(position) {
  const cursor = `${CURSOR_PREFIX}${position.offset}.${position.storeCursor}`;
  if (UTF83.encode(cursor).length > MAX_SCAN_CURSOR_BYTES) {
    throw new PluginError("internal", `store cursor too long: a scan cursor is at most ${MAX_SCAN_CURSOR_BYTES} bytes`);
  }
  return cursor;
}
function readCursor(cursor) {
  if (cursor === "")
    return { storeCursor: "", offset: 0 };
  const stale = () => new PluginError("invalid_cursor", "scan cursor was not written by scanPage");
  if (!cursor.startsWith(CURSOR_PREFIX))
    throw stale();
  const rest = cursor.slice(CURSOR_PREFIX.length);
  const dot = rest.indexOf(".");
  const digits = dot < 0 ? "" : rest.slice(0, dot);
  if (!/^(0|[1-9][0-9]{0,15})$/.test(digits))
    throw stale();
  const offset = Number(digits);
  if (!Number.isSafeInteger(offset) || offset % MAX_SCAN_PAGE_BOOKS !== 0)
    throw stale();
  return { storeCursor: rest.slice(dot + 1), offset };
}
async function scanPage(params, fetchStorePage) {
  const { storeCursor, offset } = readCursor(params.cursor);
  const page = await fetchStorePage(storeCursor, params);
  const removed = page.removed ?? [];
  if (offset > 0 && offset >= page.books.length && offset >= removed.length) {
    throw new PluginError("invalid_cursor", "the store page shrank during the pass");
  }
  const end = offset + MAX_SCAN_PAGE_BOOKS;
  const reply = {
    books: page.books.slice(offset, end),
    removed: removed.slice(offset, end),
    nextCursor: "",
    syncToken: "",
    complete: false,
    storePages: page.storePages ?? 1
  };
  if (page.books.length > end || removed.length > end) {
    reply.nextCursor = writeCursor({ storeCursor, offset: end });
  } else if (page.next) {
    reply.nextCursor = writeCursor({ storeCursor: page.next, offset: 0 });
  } else {
    reply.syncToken = page.syncToken ?? "";
    reply.complete = page.complete ?? false;
  }
  return reply;
}

// dist/otlp.js
var UTF84 = new TextDecoder("utf-8", { ignoreBOM: true });
var RETRYABLE_STATUSES = /* @__PURE__ */ new Set([408, 429, 502, 503, 504]);
var MAX_REJECTED_RECORDS = Number.MAX_SAFE_INTEGER;
var OTLP_PROTOBUF_CONTENT_TYPE = "application/x-protobuf";
var OTLP_JSON_CONTENT_TYPE = "application/json";
function otlpOutcome(status, retryAfter, contentType, body, nowMs = Date.now()) {
  if (status >= 200 && status < 300) {
    const partial = parsePartialSuccess(contentType, body);
    if (partial !== null && partial.rejected > 0) {
      return {
        kind: "partial",
        value: { rejectedRecords: partial.rejected, message: clip(partial.message) || void 0 }
      };
    }
    return { kind: "ok" };
  }
  const reason = clip(`HTTP ${status}${statusMessage(contentType, body)}`);
  if (RETRYABLE_STATUSES.has(status)) {
    return {
      kind: "retry",
      value: { retryAfterMs: parseRetryAfter(retryAfter, nowMs), message: reason }
    };
  }
  return { kind: "failed", value: reason };
}
async function outcomeFromOtlpResponse(res) {
  const body = new Uint8Array(await res.arrayBuffer());
  return otlpOutcome(res.status, res.headers.get("retry-after"), res.headers.get("content-type"), body);
}
function outcomeFromNetworkError(error) {
  const message = error instanceof Error ? error.message : String(error);
  return { kind: "retry", value: { message: clip(`network: ${message}`) } };
}
async function gzip(body) {
  const stream = new CompressionStream("gzip");
  const writer = stream.writable.getWriter();
  const written = writer.write(new Uint8Array(body)).then(() => writer.close());
  const compressed = new Uint8Array(await new Response(stream.readable).arrayBuffer());
  await written;
  return compressed;
}
function parseRetryAfter(value, nowMs) {
  if (value === null)
    return void 0;
  const text2 = value.trim();
  if (text2 === "")
    return void 0;
  let waitMs;
  if (/^\d+$/.test(text2)) {
    waitMs = Number(text2) * 1e3;
  } else {
    const at = Date.parse(text2);
    if (Number.isNaN(at))
      return void 0;
    waitMs = at - nowMs;
  }
  if (!Number.isFinite(waitMs))
    return MAX_OBSERVABILITY_RETRY_AFTER_MS;
  return Math.min(Math.max(0, Math.round(waitMs)), MAX_OBSERVABILITY_RETRY_AFTER_MS);
}
function parsePartialSuccess(contentType, body) {
  if (body.length === 0)
    return null;
  return isJson(contentType) ? jsonPartialSuccess(body) : protobufPartialSuccess(body);
}
function isJson(contentType) {
  return (contentType ?? "").split(";")[0]?.trim().toLowerCase() === OTLP_JSON_CONTENT_TYPE;
}
function jsonPartialSuccess(body) {
  let parsed;
  try {
    parsed = JSON.parse(UTF84.decode(body));
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null)
    return null;
  const partial = parsed["partialSuccess"];
  if (typeof partial !== "object" || partial === null)
    return null;
  const fields = partial;
  let rejected = 0;
  for (const key of ["rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"]) {
    const count = jsonCount(fields[key]);
    if (count > 0)
      rejected = count;
  }
  const message = typeof fields["errorMessage"] === "string" ? fields["errorMessage"] : "";
  return { rejected, message };
}
function jsonCount(value) {
  let count = 0;
  if (typeof value === "string" && /^[0-9]+$/.test(value))
    count = Number(value);
  else if (typeof value === "number" && Number.isInteger(value) && value > 0)
    count = value;
  return Math.min(count, MAX_REJECTED_RECORDS);
}
function protobufPartialSuccess(body) {
  const outer = protobufFields(body);
  if (outer === null)
    return null;
  const inner = outer.find((f) => f.number === 1 && f.bytes !== void 0)?.bytes;
  if (inner === void 0)
    return null;
  const fields = protobufFields(inner);
  if (fields === null)
    return null;
  let rejected = 0;
  let message = "";
  for (const field of fields) {
    if (field.number === 1 && field.varint !== void 0) {
      rejected = field.varint > BigInt(Number.MAX_SAFE_INTEGER) ? Number.MAX_SAFE_INTEGER : Number(field.varint);
    } else if (field.number === 2 && field.bytes !== void 0) {
      message = UTF84.decode(field.bytes);
    }
  }
  return { rejected, message };
}
function protobufFields(data) {
  const fields = [];
  let at = 0;
  while (at < data.length) {
    const key = readVarint(data, at);
    if (key === null)
      return null;
    at = key.next;
    const number = Number(key.value >> 3n);
    const wire = Number(key.value & 7n);
    if (number === 0)
      return null;
    if (wire === 0) {
      const value = readVarint(data, at);
      if (value === null)
        return null;
      fields.push({ number, varint: value.value });
      at = value.next;
    } else if (wire === 2) {
      const length = readVarint(data, at);
      if (length === null || length.value > BigInt(data.length - length.next))
        return null;
      const end = length.next + Number(length.value);
      fields.push({ number, bytes: data.subarray(length.next, end) });
      at = end;
    } else if (wire === 1 || wire === 5) {
      at += wire === 1 ? 8 : 4;
      if (at > data.length)
        return null;
    } else {
      return null;
    }
  }
  return fields;
}
function readVarint(data, at) {
  let value = 0n;
  for (let i = 0; i < 10; i++) {
    const byte = data[at + i];
    if (byte === void 0)
      return null;
    value |= BigInt(byte & 127) << BigInt(7 * i);
    if ((byte & 128) === 0)
      return { value: BigInt.asUintN(64, value), next: at + i + 1 };
  }
  return null;
}
function statusMessage(contentType, body) {
  if (body.length === 0)
    return "";
  if (isJson(contentType)) {
    try {
      const parsed = JSON.parse(UTF84.decode(body));
      if (typeof parsed === "object" && parsed !== null) {
        const message = parsed["message"];
        if (typeof message === "string" && message !== "")
          return `: ${message}`;
      }
    } catch {
    }
    return "";
  }
  if ((contentType ?? "").toLowerCase().startsWith(OTLP_PROTOBUF_CONTENT_TYPE)) {
    const message = protobufFields(body)?.find((f) => f.number === 2 && f.bytes !== void 0)?.bytes;
    const text2 = message === void 0 ? "" : UTF84.decode(message);
    return text2 === "" ? "" : `: ${text2}`;
  }
  if ((contentType ?? "").toLowerCase().startsWith("text/")) {
    const text2 = UTF84.decode(body.subarray(0, MAX_OBSERVABILITY_MESSAGE_BYTES)).trim();
    return text2 === "" ? "" : `: ${text2}`;
  }
  return "";
}
function clip(message) {
  const bytes = new TextEncoder().encode(message);
  if (bytes.length <= MAX_OBSERVABILITY_MESSAGE_BYTES)
    return message;
  let end = MAX_OBSERVABILITY_MESSAGE_BYTES;
  while (end > 0 && ((bytes[end] ?? 0) & 192) === 128)
    end--;
  return UTF84.decode(bytes.subarray(0, end));
}

// dist/records.js
var UTF85 = new TextDecoder("utf-8", { ignoreBOM: true });
var MAX_U64 = (1n << 64n) - 1n;
var ENCODER = new TextEncoder();
function parseRecords(body) {
  if (body.length > MAX_OBSERVABILITY_BATCH_BYTES) {
    throw new Error("records: the body is larger than a batch may be");
  }
  let parsed;
  try {
    parsed = JSON.parse(UTF85.decode(body));
  } catch {
    throw new Error("records: the body is not JSON");
  }
  if (!isObject(parsed))
    throw new Error("records: the body is not an object");
  const resource = parsed["resource"];
  const records = parsed["records"];
  if (!isObject(resource))
    throw new Error("records: `resource` is not an object");
  if (!Array.isArray(records))
    throw new Error("records: `records` is not an array");
  return {
    resource,
    records: records.map((record, index) => parseRecord(record, index))
  };
}
function parseRecord(value, index) {
  const bad = (field) => new Error(`records: record ${index} has a bad \`${field}\``);
  if (!isObject(value))
    throw bad("record");
  for (const field of ["timeUnixNano", "observedTimeUnixNano"]) {
    const time = value[field];
    if (typeof time !== "string" || !/^[0-9]{1,20}$/.test(time) || BigInt(time) > MAX_U64) {
      throw bad(field);
    }
  }
  if (typeof value["severityNumber"] !== "number" || !Number.isInteger(value["severityNumber"])) {
    throw bad("severityNumber");
  }
  if (typeof value["severityText"] !== "string")
    throw bad("severityText");
  if (!isObject(value["attributes"]))
    throw bad("attributes");
  if (typeof value["scope"] !== "string")
    throw bad("scope");
  for (const field of ["traceId", "spanId", "eventName"]) {
    if (value[field] !== void 0 && typeof value[field] !== "string")
      throw bad(field);
  }
  if (!("body" in value))
    throw bad("body");
  return value;
}
function isObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function valueText(value) {
  if (value === null)
    return null;
  if (typeof value === "string")
    return value;
  if (typeof value === "boolean" || typeof value === "number")
    return String(value);
  return JSON.stringify(value);
}
function bodyText(record) {
  return valueText(record.body) ?? "";
}
function syslogSeverity(severityNumber) {
  if (severityNumber >= 21)
    return 2;
  if (severityNumber >= 17)
    return 3;
  if (severityNumber >= 13)
    return 4;
  if (severityNumber >= 9 || severityNumber <= 0)
    return 6;
  return 7;
}
function levelName(record) {
  if (record.severityText !== "")
    return record.severityText.toLowerCase();
  const n = record.severityNumber;
  if (n >= 21)
    return "fatal";
  if (n >= 17)
    return "error";
  if (n >= 13)
    return "warn";
  if (n >= 9)
    return "info";
  if (n >= 5)
    return "debug";
  if (n >= 1)
    return "trace";
  return "unknown";
}
function recordTime(record) {
  const time = BigInt(record.timeUnixNano);
  return time === 0n ? BigInt(record.observedTimeUnixNano) : time;
}
function epochSeconds(nanos) {
  return Number(nanos / 1000000n) / 1e3;
}
function resourceText(resource, key) {
  const value = resource[key];
  if (value === void 0)
    return void 0;
  const text2 = valueText(value);
  return text2 === null || text2 === "" ? void 0 : text2;
}
function lokiLabelName(name) {
  let out = name.replace(/[^A-Za-z0-9_]/gu, "_");
  if (out === "" || /^[0-9]/.test(out))
    out = `_${out}`;
  return out;
}
function lokiPush(doc, options = {}) {
  const extra = options.labels ?? [];
  const withMetadata = options.structuredMetadata ?? true;
  const streams = /* @__PURE__ */ new Map();
  const service = resourceText(doc.resource, "service.name");
  for (const record of doc.records) {
    const labels = {};
    if (service !== void 0)
      labels["service_name"] = service;
    labels["level"] = levelName(record);
    const promoted = /* @__PURE__ */ new Set();
    for (const name of extra) {
      const value = record.attributes[name] ?? doc.resource[name];
      const text2 = value === void 0 ? null : valueText(value);
      if (text2 === null || text2 === "")
        continue;
      labels[lokiLabelName(name)] = text2;
      promoted.add(name);
    }
    const key = JSON.stringify(Object.entries(labels).sort(([a], [b]) => a < b ? -1 : 1));
    let stream = streams.get(key);
    if (stream === void 0) {
      stream = { stream: labels, values: [] };
      streams.set(key, stream);
    }
    const time = recordTime(record).toString();
    const line = bodyText(record);
    if (!withMetadata) {
      stream.values.push([time, line]);
      continue;
    }
    const metadata = {};
    for (const [name, value] of Object.entries(record.attributes)) {
      if (promoted.has(name))
        continue;
      const text2 = valueText(value);
      if (text2 !== null)
        metadata[lokiLabelName(name)] = text2;
    }
    if (record.traceId !== void 0)
      metadata["trace_id"] = record.traceId;
    if (record.spanId !== void 0)
      metadata["span_id"] = record.spanId;
    metadata["scope_name"] = record.scope;
    stream.values.push([time, line, metadata]);
  }
  return { streams: [...streams.values()] };
}
function hecEvents(doc, options = {}) {
  const host = options.host ?? resourceText(doc.resource, "host.name") ?? resourceText(doc.resource, "service.instance.id");
  const source = options.source ?? resourceText(doc.resource, "service.name");
  const sourcetype = options.sourcetype ?? "bookclerk:log";
  return doc.records.map((record) => {
    const fields = {};
    for (const [name, value] of Object.entries(record.attributes)) {
      const text2 = valueText(value);
      if (text2 !== null)
        fields[name] = text2;
    }
    fields["severity"] = levelName(record);
    if (record.traceId !== void 0)
      fields["trace_id"] = record.traceId;
    if (record.spanId !== void 0)
      fields["span_id"] = record.spanId;
    fields["scope"] = record.scope;
    const event = {
      time: epochSeconds(recordTime(record)),
      sourcetype,
      event: bodyText(record),
      fields
    };
    if (host !== void 0)
      event.host = host;
    if (source !== void 0)
      event.source = source;
    if (options.index !== void 0)
      event.index = options.index;
    return event;
  });
}
function hecBody(events) {
  return events.map((event) => JSON.stringify(event)).join("\n");
}
var SYSLOG_DEFAULT_MAX_BYTES = 8192;
var SYSLOG_MIN_MAX_BYTES = 480;
var SYSLOG_DEFAULT_SD_ID = "bookclerk@32473";
function headerField(text2, max) {
  const kept = (text2 ?? "").replace(/[^\x21-\x7e]/gu, "").slice(0, max);
  return kept === "" ? "-" : kept;
}
function syslogSdName(name) {
  const out = name.replace(/[^\x21-\x7e]|[= \]"]/gu, "_").slice(0, 32);
  return out === "" ? "_" : out;
}
function sdValue(value) {
  return value.replace(/["\\\]]/g, (c) => `\\${c}`);
}
function syslogTimestamp(nanos) {
  const millis = nanos / 1000000n;
  const micros = nanos / 1000n % 1000000n;
  const iso = new Date(Number(millis)).toISOString();
  return `${iso.slice(0, 19)}.${micros.toString().padStart(6, "0")}Z`;
}
function syslogLine(record, resource, options = {}) {
  const facility = options.facility ?? 1;
  if (!Number.isInteger(facility) || facility < 0 || facility > 23) {
    throw new RangeError("syslog: facility must be 0 to 23");
  }
  const maxBytes = options.maxBytes ?? SYSLOG_DEFAULT_MAX_BYTES;
  if (!Number.isInteger(maxBytes) || maxBytes < SYSLOG_MIN_MAX_BYTES) {
    throw new RangeError(`syslog: maxBytes must be at least ${SYSLOG_MIN_MAX_BYTES}`);
  }
  const pri = facility * 8 + syslogSeverity(record.severityNumber);
  const time = recordTime(record);
  const hostname = headerField(options.hostname ?? resourceText(resource, "host.name") ?? resourceText(resource, "service.instance.id"), 255);
  const appName = headerField(options.appName ?? resourceText(resource, "service.name"), 48);
  const msgid = headerField(options.msgid, 32);
  const header = `<${pri}>1 ${time === 0n ? "-" : syslogTimestamp(time)} ${hostname} ${appName} - ${msgid}`;
  const params = [];
  if (record.traceId !== void 0)
    params.push(`trace_id="${sdValue(record.traceId)}"`);
  if (record.spanId !== void 0)
    params.push(`span_id="${sdValue(record.spanId)}"`);
  params.push(`scope="${sdValue(record.scope)}"`);
  for (const [name, value] of Object.entries(record.attributes)) {
    const text2 = valueText(value);
    if (text2 !== null)
      params.push(`${syslogSdName(name)}="${sdValue(text2)}"`);
  }
  let sd = `[${syslogSdName(options.structuredDataId ?? SYSLOG_DEFAULT_SD_ID)} ${params.join(" ")}]`;
  if (byteLength(`${header} ${sd} `) > maxBytes)
    sd = "-";
  const head = `${header} ${sd} `;
  const message = `${options.bom === true ? "\uFEFF" : ""}${bodyText(record)}`;
  return head + cutUtf8(message, maxBytes - byteLength(head));
}
function syslogFrame(line) {
  const message = ENCODER.encode(line);
  const prefix = ENCODER.encode(`${message.length} `);
  const out = new Uint8Array(prefix.length + message.length);
  out.set(prefix);
  out.set(message, prefix.length);
  return out;
}
function gelfFieldName(name) {
  let out = name.replace(/[^A-Za-z0-9_.-]/gu, "_");
  if (out === "id")
    out = "id_";
  return `_${out}`;
}
function gelfMessage(record, resource, options = {}) {
  const body = bodyText(record);
  const newline = body.indexOf("\n");
  const line = newline === -1 ? body : body.slice(0, newline);
  const first = line.endsWith("\r") ? line.slice(0, -1) : line;
  const message = {
    version: "1.1",
    host: options.host ?? resourceText(resource, "host.name") ?? resourceText(resource, "service.instance.id") ?? resourceText(resource, "service.name") ?? "bookclerk",
    short_message: first === "" ? "-" : first,
    timestamp: epochSeconds(recordTime(record)),
    level: syslogSeverity(record.severityNumber)
  };
  if (newline !== -1)
    message.full_message = body;
  for (const [name, value] of Object.entries(record.attributes)) {
    if (value === null)
      continue;
    message[gelfFieldName(name)] = typeof value === "number" && Number.isFinite(value) ? value : valueText(value) ?? "";
  }
  message["_severity"] = levelName(record);
  if (record.traceId !== void 0)
    message["_trace_id"] = record.traceId;
  if (record.spanId !== void 0)
    message["_span_id"] = record.spanId;
  message["_scope"] = record.scope;
  return message;
}
function byteLength(text2) {
  return ENCODER.encode(text2).length;
}
function cutUtf8(text2, max) {
  const bytes = ENCODER.encode(text2);
  if (bytes.length <= max)
    return text2;
  if (max <= 0)
    return "";
  let end = max;
  while (end > 0 && ((bytes[end] ?? 0) & 192) === 128)
    end--;
  return UTF85.decode(bytes.subarray(0, end));
}

// dist/tail.js
var TAIL_HOST_SCRIPT_NAME = "bookclerkd";
var MAX_TAIL_ITEM_LOGS = 1e3;
var KINDS2 = /* @__PURE__ */ new Set(["request", "job", "event", "scheduled", "pluginCall"]);
var OUTCOMES = /* @__PURE__ */ new Set(["ok", "exception", "exceededDeadline", "canceled"]);
var EVENT_TEXT = [
  "method",
  "route",
  "jobKind",
  "eventType",
  "service",
  "plugin",
  "rpcMethod"
];
var UTF86 = new TextDecoder("utf-8", { ignoreBOM: true });
function isObject2(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function isCount2(value) {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}
function parseTailItems(body) {
  if (body.length > MAX_OBSERVABILITY_BATCH_BYTES) {
    throw new Error("tail: the body is larger than a batch may be");
  }
  let parsed;
  try {
    parsed = JSON.parse(UTF86.decode(body));
  } catch {
    throw new Error("tail: the body is not JSON");
  }
  if (!Array.isArray(parsed))
    throw new Error("tail: the body is not an array");
  return parsed.map((item, index) => parseItem(item, index));
}
function parseItem(value, index) {
  const bad = (field) => new Error(`tail: item ${index} has a bad \`${field}\``);
  if (!isObject2(value))
    throw bad("item");
  const text2 = (field) => {
    const got = value[field];
    if (typeof got !== "string")
      throw bad(field);
    return got;
  };
  const count = (field) => {
    const got = value[field];
    if (!isCount2(got))
      throw bad(field);
    return got;
  };
  const event = value["event"];
  if (!isObject2(event) || typeof event["kind"] !== "string" || !KINDS2.has(event["kind"])) {
    throw bad("event");
  }
  const parsedEvent = { kind: event["kind"] };
  for (const field of EVENT_TEXT) {
    const got = event[field];
    if (got === void 0 || got === null)
      continue;
    if (typeof got !== "string")
      throw bad(`event.${field}`);
    parsedEvent[field] = got;
  }
  const status = event["status"];
  if (status !== void 0 && status !== null) {
    if (!isCount2(status) || status > 65535)
      throw bad("event.status");
    parsedEvent.status = status;
  }
  const outcome = value["outcome"];
  if (typeof outcome !== "string" || !OUTCOMES.has(outcome))
    throw bad("outcome");
  const logs = value["logs"] === void 0 ? [] : value["logs"];
  if (!Array.isArray(logs))
    throw bad("logs");
  const exceptions = value["exceptions"] === void 0 ? [] : value["exceptions"];
  if (!Array.isArray(exceptions))
    throw bad("exceptions");
  const truncated = value["truncated"] === void 0 ? false : value["truncated"];
  if (typeof truncated !== "boolean")
    throw bad("truncated");
  return {
    scriptName: text2("scriptName"),
    event: parsedEvent,
    eventTimestamp: count("eventTimestamp"),
    wallTimeMs: count("wallTimeMs"),
    outcome,
    logs: logs.map((line) => {
      if (!isObject2(line) || !isCount2(line["timestamp"]) || typeof line["level"] !== "string" || typeof line["message"] !== "string") {
        throw bad("logs");
      }
      const fields = line["fields"] === void 0 ? {} : line["fields"];
      if (!isObject2(fields))
        throw bad("logs");
      return {
        timestamp: line["timestamp"],
        level: line["level"],
        message: line["message"],
        fields
      };
    }),
    exceptions: exceptions.map((error) => {
      if (!isObject2(error) || !isCount2(error["timestamp"]) || typeof error["name"] !== "string" || typeof error["message"] !== "string") {
        throw bad("exceptions");
      }
      return { timestamp: error["timestamp"], name: error["name"], message: error["message"] };
    }),
    traceId: text2("traceId"),
    spanId: text2("spanId"),
    truncated
  };
}

// dist/scan-delta.js
var SCAN_STATE_BINDING = "SCAN_STATE";
var SCAN_DELTA_RETENTION_SECONDS = 21 * 24 * 60 * 60;
var LAYOUT = "hd1";
var FINGERPRINT_DOMAIN = "bookclerk-scan-delta-fingerprint-v1\0";
var GENERATION_DOMAIN = "bookclerk-scan-delta-generation-v1\0";
var KEY_DOMAIN = "bookclerk-scan-delta-key-v1\0";
var UTF87 = new TextEncoder();
function scanDeltaMigrations() {
  return [
    {
      id: "scan-delta-v1",
      operations: [
        "CREATE TABLE IF NOT EXISTS scan_delta_titles (account TEXT NOT NULL, generation TEXT NOT NULL, page TEXT NOT NULL, product_id TEXT NOT NULL, fingerprint INTEGER NOT NULL, PRIMARY KEY (account, generation, product_id))",
        "CREATE INDEX IF NOT EXISTS scan_delta_titles_page ON scan_delta_titles (account, generation, page, product_id)",
        "CREATE TABLE IF NOT EXISTS scan_delta_passes (account TEXT NOT NULL, generation TEXT NOT NULL, finished INTEGER NOT NULL, touched_at INTEGER NOT NULL, PRIMARY KEY (account, generation))",
        "CREATE INDEX IF NOT EXISTS scan_delta_passes_touched ON scan_delta_passes (touched_at)"
      ].map((value) => ({ kind: "schema", value }))
    }
  ];
}
function scanDeltaMigrationsFor(binding) {
  return binding === SCAN_STATE_BINDING ? scanDeltaMigrations() : [];
}
var ScanDelta = class _ScanDelta {
  db;
  account;
  base;
  generation;
  /**
   * @param db - The `SCAN_STATE` binding, or `undefined` when not granted.
   * @param account - Hashed account column key (16 hex digits).
   * @param base - Generation of the pass this one compares against, if any.
   * @param generation - This pass's generation (32 hex digits).
   */
  constructor(db, account, base, generation) {
    this.db = db;
    this.account = account;
    this.base = base;
    this.generation = generation;
  }
  /**
   * Opens the pass `params` names: records it on its first page and checks
   * that its base pass finished.
   *
   * @param db - The `SCAN_STATE` binding, or `undefined` when not granted.
   * @param params - The host's scan request.
   * @returns The pass.
   * @throws `PluginError` `invalid_cursor` when the sync token is not one this
   * plugin can use (malformed, unfinished, expired, or issued while the
   * binding was granted and it no longer is).
   */
  static async open(db, params) {
    const base = params.syncToken === "" ? void 0 : parseScanDeltaToken(params.syncToken);
    const delta = new _ScanDelta(db, await scanDeltaKey(UTF87.encode(params.accountId)), base, await scanDeltaGeneration(params.accountId, params.syncToken));
    if (db === void 0) {
      if (base !== void 0)
        throw staleToken();
      return delta;
    }
    if (params.cursor === "")
      await delta.start(db);
    if (base !== void 0) {
      const row = await db.prepare("SELECT finished FROM scan_delta_passes WHERE account = ? AND generation = ?").bind(text(delta.account), text(base)).first();
      if (!isFinished(row))
        throw staleToken();
    }
    return delta;
  }
  /**
   * Records one store page's titles and filters them to what changed.
   *
   * @param storeCursor - The store's own cursor for this page (`""` for the first).
   * @param books - Every title the store listed on this page.
   * @param last - True on the account's last store page.
   * @returns The titles to send, and on the last page the removals and token.
   * @throws `PluginError` `invalid_cursor` when another pass of the account
   * started meanwhile and cleared this one.
   */
  async page(storeCursor, books, last) {
    const db = this.db;
    if (db === void 0)
      return { books, removed: [], syncToken: "", complete: last };
    const pageKey = await scanDeltaKey(UTF87.encode(storeCursor));
    const inserts = [];
    for (const book of books) {
      inserts.push(db.prepare("INSERT OR IGNORE INTO scan_delta_titles (account, generation, page, product_id, fingerprint) VALUES (?, ?, ?, ?, ?)").bind(text(this.account), text(this.generation), text(pageKey), text(book.productId), int(await scanBookFingerprint(book))).asRun());
    }
    for await (const batch of db.chunk(inserts))
      await db.batch(batch);
    let sent = books;
    if (this.base !== void 0) {
      const changed = new Set(await readIds(db, "SELECT p.product_id AS product_id FROM scan_delta_titles p LEFT JOIN scan_delta_titles b ON b.account = p.account AND b.generation = ? AND b.product_id = p.product_id AND b.fingerprint = p.fingerprint WHERE p.account = ? AND p.generation = ? AND p.page = ? AND b.product_id IS NULL AND p.product_id > ? ORDER BY p.product_id LIMIT ?", [text(this.base), text(this.account), text(this.generation), text(pageKey)]));
      sent = books.filter((book) => changed.has(book.productId));
    }
    const page = { books: sent, removed: [], syncToken: "", complete: false };
    if (last)
      await this.finish(db, page);
    return page;
  }
  /**
   * Drops the account's other passes and expired passes, then records this one.
   *
   * @param db - The scan-state binding.
   */
  async start(db) {
    const now = nowSeconds();
    const keep = text(this.base ?? "");
    const expired = int(now - BigInt(SCAN_DELTA_RETENTION_SECONDS));
    const statements = [
      db.prepare("DELETE FROM scan_delta_titles WHERE account = ? AND generation <> ?").bind(text(this.account), keep).asRun(),
      db.prepare("DELETE FROM scan_delta_passes WHERE account = ? AND generation <> ?").bind(text(this.account), keep).asRun(),
      db.prepare("DELETE FROM scan_delta_titles WHERE generation IN (SELECT generation FROM scan_delta_passes WHERE touched_at < ?)").bind(expired).asRun(),
      db.prepare("DELETE FROM scan_delta_passes WHERE touched_at < ?").bind(expired).asRun(),
      db.prepare("INSERT OR IGNORE INTO scan_delta_passes (account, generation, finished, touched_at) VALUES (?, ?, 0, ?)").bind(text(this.account), text(this.generation), int(now)).asRun()
    ];
    for await (const batch of db.chunk(statements))
      await db.batch(batch);
  }
  /**
   * Works out the removals, marks the pass finished and issues its token.
   *
   * @param db - The scan-state binding.
   * @param page - The last page's reply, completed in place.
   */
  async finish(db, page) {
    page.complete = this.base === void 0;
    const live = await db.prepare("SELECT finished FROM scan_delta_passes WHERE account = ? AND generation = ?").bind(text(this.account), text(this.generation)).first();
    if (live === null)
      throw clearedPass();
    if (this.base !== void 0) {
      page.removed = await readIds(db, "SELECT b.product_id AS product_id FROM scan_delta_titles b LEFT JOIN scan_delta_titles p ON p.account = b.account AND p.generation = ? AND p.product_id = b.product_id WHERE b.account = ? AND b.generation = ? AND p.product_id IS NULL AND b.product_id > ? ORDER BY b.product_id LIMIT ?", [text(this.generation), text(this.account), text(this.base)]);
    }
    const marked = await db.prepare("UPDATE scan_delta_passes SET finished = 1, touched_at = ? WHERE account = ? AND generation = ?").bind(int(nowSeconds()), text(this.account), text(this.generation)).run();
    if (marked.meta.changes === 0)
      throw clearedPass();
    page.syncToken = `${LAYOUT}.${this.generation}`;
  }
};
async function readKeyed(db, sql, binds, key) {
  const caps = await db.limits();
  const out = [];
  if (streamsResults(caps)) {
    const rows = db.prepare(sql).bind(...binds, text(""), int(BigInt("9223372036854775807"))).iterate();
    for await (const row of rows)
      out.push(row);
    return out;
  }
  const maxPage = Math.max(1, caps.maxResultRows);
  let pageSize = maxPage;
  let after = "";
  for (; ; ) {
    let rows;
    try {
      const read = await db.prepare(sql).bind(...binds, text(after), int(BigInt(pageSize))).all();
      rows = read.results ?? [];
    } catch (err) {
      if (err instanceof PluginError && err.limit?.limit === "maxResultBytes" && pageSize > 1) {
        pageSize = Math.floor(pageSize / 2);
        continue;
      }
      throw err;
    }
    for (const row of rows) {
      const cell = row[key];
      if (cell?.kind !== "text") {
        throw new PluginError("internal", `keyed read row has no text ${key}`);
      }
      after = cell.value;
      out.push(row);
    }
    if (rows.length < pageSize)
      return out;
    pageSize = Math.min(pageSize * 2, maxPage);
  }
}
async function readIds(db, sql, binds) {
  const rows = await readKeyed(db, sql, binds, "product_id");
  return rows.map((row) => {
    const cell = row["product_id"];
    return cell?.kind === "text" ? cell.value : "";
  });
}
function parseScanDeltaToken(token) {
  const match = /^hd1\.([0-9a-f]{32})$/.exec(token);
  if (match?.[1] === void 0)
    throw staleToken();
  return match[1];
}
async function scanDeltaGeneration(accountId, syncToken) {
  const digest = await sha256(concat(UTF87.encode(GENERATION_DOMAIN), UTF87.encode(accountId), new Uint8Array([0]), UTF87.encode(syncToken)));
  return hex(digest.subarray(0, 16));
}
async function scanDeltaKey(raw) {
  const digest = await sha256(concat(UTF87.encode(KEY_DOMAIN), raw));
  return hex(digest.subarray(0, 8));
}
async function scanBookFingerprint(book) {
  const digest = await sha256(concat(UTF87.encode(FINGERPRINT_DOMAIN), UTF87.encode(JSON.stringify(book, (_key, value) => typeof value === "bigint" ? value.toString() : value))));
  return new DataView(digest.buffer, digest.byteOffset, 8).getBigInt64(0, false);
}
async function sha256(bytes) {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(bytes)));
}
function concat(...parts) {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}
function hex(bytes) {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
function isFinished(row) {
  if (row === null || "kind" in row)
    return false;
  const cell = row["finished"];
  return cell?.kind === "int64" && cell.value === 1n;
}
function text(value) {
  return { kind: "text", value };
}
function int(value) {
  return { kind: "int64", value };
}
function nowSeconds() {
  return BigInt(Math.floor(Date.now() / 1e3));
}
function clearedPass() {
  return new PluginError("invalid_cursor", "another scan of this account replaced this one; start over");
}
function staleToken() {
  return new PluginError("invalid_cursor", "scan sync token is not one this plugin can use");
}

// dist/html-entities.js
var PACKED = '["AElig","Æ","AMP","&","Aacute","Á","Abreve","Ă","Acirc","Â","Acy","А","Afr","𝔄","Agrave","À","Alpha","Α","Amacr","Ā","And","⩓","Aogon","Ą","Aopf","𝔸","ApplyFunction","⁡","Aring","Å","Ascr","𝒜","Assign","≔","Atilde","Ã","Auml","Ä","Backslash","∖","Barv","⫧","Barwed","⌆","Bcy","Б","Because","∵","Bernoullis","ℬ","Beta","Β","Bfr","𝔅","Bopf","𝔹","Breve","˘","Bscr","ℬ","Bumpeq","≎","CHcy","Ч","COPY","©","Cacute","Ć","Cap","⋒","CapitalDifferentialD","ⅅ","Cayleys","ℭ","Ccaron","Č","Ccedil","Ç","Ccirc","Ĉ","Cconint","∰","Cdot","Ċ","Cedilla","¸","CenterDot","·","Cfr","ℭ","Chi","Χ","CircleDot","⊙","CircleMinus","⊖","CirclePlus","⊕","CircleTimes","⊗","ClockwiseContourIntegral","∲","CloseCurlyDoubleQuote","”","CloseCurlyQuote","’","Colon","∷","Colone","⩴","Congruent","≡","Conint","∯","ContourIntegral","∮","Copf","ℂ","Coproduct","∐","CounterClockwiseContourIntegral","∳","Cross","⨯","Cscr","𝒞","Cup","⋓","CupCap","≍","DD","ⅅ","DDotrahd","⤑","DJcy","Ђ","DScy","Ѕ","DZcy","Џ","Dagger","‡","Darr","↡","Dashv","⫤","Dcaron","Ď","Dcy","Д","Del","∇","Delta","Δ","Dfr","𝔇","DiacriticalAcute","´","DiacriticalDot","˙","DiacriticalDoubleAcute","˝","DiacriticalGrave","`","DiacriticalTilde","˜","Diamond","⋄","DifferentialD","ⅆ","Dopf","𝔻","Dot","¨","DotDot","⃜","DotEqual","≐","DoubleContourIntegral","∯","DoubleDot","¨","DoubleDownArrow","⇓","DoubleLeftArrow","⇐","DoubleLeftRightArrow","⇔","DoubleLeftTee","⫤","DoubleLongLeftArrow","⟸","DoubleLongLeftRightArrow","⟺","DoubleLongRightArrow","⟹","DoubleRightArrow","⇒","DoubleRightTee","⊨","DoubleUpArrow","⇑","DoubleUpDownArrow","⇕","DoubleVerticalBar","∥","DownArrow","↓","DownArrowBar","⤓","DownArrowUpArrow","⇵","DownBreve","̑","DownLeftRightVector","⥐","DownLeftTeeVector","⥞","DownLeftVector","↽","DownLeftVectorBar","⥖","DownRightTeeVector","⥟","DownRightVector","⇁","DownRightVectorBar","⥗","DownTee","⊤","DownTeeArrow","↧","Downarrow","⇓","Dscr","𝒟","Dstrok","Đ","ENG","Ŋ","ETH","Ð","Eacute","É","Ecaron","Ě","Ecirc","Ê","Ecy","Э","Edot","Ė","Efr","𝔈","Egrave","È","Element","∈","Emacr","Ē","EmptySmallSquare","◻","EmptyVerySmallSquare","▫","Eogon","Ę","Eopf","𝔼","Epsilon","Ε","Equal","⩵","EqualTilde","≂","Equilibrium","⇌","Escr","ℰ","Esim","⩳","Eta","Η","Euml","Ë","Exists","∃","ExponentialE","ⅇ","Fcy","Ф","Ffr","𝔉","FilledSmallSquare","◼","FilledVerySmallSquare","▪","Fopf","𝔽","ForAll","∀","Fouriertrf","ℱ","Fscr","ℱ","GJcy","Ѓ","GT",">","Gamma","Γ","Gammad","Ϝ","Gbreve","Ğ","Gcedil","Ģ","Gcirc","Ĝ","Gcy","Г","Gdot","Ġ","Gfr","𝔊","Gg","⋙","Gopf","𝔾","GreaterEqual","≥","GreaterEqualLess","⋛","GreaterFullEqual","≧","GreaterGreater","⪢","GreaterLess","≷","GreaterSlantEqual","⩾","GreaterTilde","≳","Gscr","𝒢","Gt","≫","HARDcy","Ъ","Hacek","ˇ","Hat","^","Hcirc","Ĥ","Hfr","ℌ","HilbertSpace","ℋ","Hopf","ℍ","HorizontalLine","─","Hscr","ℋ","Hstrok","Ħ","HumpDownHump","≎","HumpEqual","≏","IEcy","Е","IJlig","Ĳ","IOcy","Ё","Iacute","Í","Icirc","Î","Icy","И","Idot","İ","Ifr","ℑ","Igrave","Ì","Im","ℑ","Imacr","Ī","ImaginaryI","ⅈ","Implies","⇒","Int","∬","Integral","∫","Intersection","⋂","InvisibleComma","⁣","InvisibleTimes","⁢","Iogon","Į","Iopf","𝕀","Iota","Ι","Iscr","ℐ","Itilde","Ĩ","Iukcy","І","Iuml","Ï","Jcirc","Ĵ","Jcy","Й","Jfr","𝔍","Jopf","𝕁","Jscr","𝒥","Jsercy","Ј","Jukcy","Є","KHcy","Х","KJcy","Ќ","Kappa","Κ","Kcedil","Ķ","Kcy","К","Kfr","𝔎","Kopf","𝕂","Kscr","𝒦","LJcy","Љ","LT","<","Lacute","Ĺ","Lambda","Λ","Lang","⟪","Laplacetrf","ℒ","Larr","↞","Lcaron","Ľ","Lcedil","Ļ","Lcy","Л","LeftAngleBracket","⟨","LeftArrow","←","LeftArrowBar","⇤","LeftArrowRightArrow","⇆","LeftCeiling","⌈","LeftDoubleBracket","⟦","LeftDownTeeVector","⥡","LeftDownVector","⇃","LeftDownVectorBar","⥙","LeftFloor","⌊","LeftRightArrow","↔","LeftRightVector","⥎","LeftTee","⊣","LeftTeeArrow","↤","LeftTeeVector","⥚","LeftTriangle","⊲","LeftTriangleBar","⧏","LeftTriangleEqual","⊴","LeftUpDownVector","⥑","LeftUpTeeVector","⥠","LeftUpVector","↿","LeftUpVectorBar","⥘","LeftVector","↼","LeftVectorBar","⥒","Leftarrow","⇐","Leftrightarrow","⇔","LessEqualGreater","⋚","LessFullEqual","≦","LessGreater","≶","LessLess","⪡","LessSlantEqual","⩽","LessTilde","≲","Lfr","𝔏","Ll","⋘","Lleftarrow","⇚","Lmidot","Ŀ","LongLeftArrow","⟵","LongLeftRightArrow","⟷","LongRightArrow","⟶","Longleftarrow","⟸","Longleftrightarrow","⟺","Longrightarrow","⟹","Lopf","𝕃","LowerLeftArrow","↙","LowerRightArrow","↘","Lscr","ℒ","Lsh","↰","Lstrok","Ł","Lt","≪","Map","⤅","Mcy","М","MediumSpace"," ","Mellintrf","ℳ","Mfr","𝔐","MinusPlus","∓","Mopf","𝕄","Mscr","ℳ","Mu","Μ","NJcy","Њ","Nacute","Ń","Ncaron","Ň","Ncedil","Ņ","Ncy","Н","NegativeMediumSpace","​","NegativeThickSpace","​","NegativeThinSpace","​","NegativeVeryThinSpace","​","NestedGreaterGreater","≫","NestedLessLess","≪","NewLine","\\n","Nfr","𝔑","NoBreak","⁠","NonBreakingSpace"," ","Nopf","ℕ","Not","⫬","NotCongruent","≢","NotCupCap","≭","NotDoubleVerticalBar","∦","NotElement","∉","NotEqual","≠","NotEqualTilde","≂̸","NotExists","∄","NotGreater","≯","NotGreaterEqual","≱","NotGreaterFullEqual","≧̸","NotGreaterGreater","≫̸","NotGreaterLess","≹","NotGreaterSlantEqual","⩾̸","NotGreaterTilde","≵","NotHumpDownHump","≎̸","NotHumpEqual","≏̸","NotLeftTriangle","⋪","NotLeftTriangleBar","⧏̸","NotLeftTriangleEqual","⋬","NotLess","≮","NotLessEqual","≰","NotLessGreater","≸","NotLessLess","≪̸","NotLessSlantEqual","⩽̸","NotLessTilde","≴","NotNestedGreaterGreater","⪢̸","NotNestedLessLess","⪡̸","NotPrecedes","⊀","NotPrecedesEqual","⪯̸","NotPrecedesSlantEqual","⋠","NotReverseElement","∌","NotRightTriangle","⋫","NotRightTriangleBar","⧐̸","NotRightTriangleEqual","⋭","NotSquareSubset","⊏̸","NotSquareSubsetEqual","⋢","NotSquareSuperset","⊐̸","NotSquareSupersetEqual","⋣","NotSubset","⊂⃒","NotSubsetEqual","⊈","NotSucceeds","⊁","NotSucceedsEqual","⪰̸","NotSucceedsSlantEqual","⋡","NotSucceedsTilde","≿̸","NotSuperset","⊃⃒","NotSupersetEqual","⊉","NotTilde","≁","NotTildeEqual","≄","NotTildeFullEqual","≇","NotTildeTilde","≉","NotVerticalBar","∤","Nscr","𝒩","Ntilde","Ñ","Nu","Ν","OElig","Œ","Oacute","Ó","Ocirc","Ô","Ocy","О","Odblac","Ő","Ofr","𝔒","Ograve","Ò","Omacr","Ō","Omega","Ω","Omicron","Ο","Oopf","𝕆","OpenCurlyDoubleQuote","“","OpenCurlyQuote","‘","Or","⩔","Oscr","𝒪","Oslash","Ø","Otilde","Õ","Otimes","⨷","Ouml","Ö","OverBar","‾","OverBrace","⏞","OverBracket","⎴","OverParenthesis","⏜","PartialD","∂","Pcy","П","Pfr","𝔓","Phi","Φ","Pi","Π","PlusMinus","±","Poincareplane","ℌ","Popf","ℙ","Pr","⪻","Precedes","≺","PrecedesEqual","⪯","PrecedesSlantEqual","≼","PrecedesTilde","≾","Prime","″","Product","∏","Proportion","∷","Proportional","∝","Pscr","𝒫","Psi","Ψ","QUOT","\\"","Qfr","𝔔","Qopf","ℚ","Qscr","𝒬","RBarr","⤐","REG","®","Racute","Ŕ","Rang","⟫","Rarr","↠","Rarrtl","⤖","Rcaron","Ř","Rcedil","Ŗ","Rcy","Р","Re","ℜ","ReverseElement","∋","ReverseEquilibrium","⇋","ReverseUpEquilibrium","⥯","Rfr","ℜ","Rho","Ρ","RightAngleBracket","⟩","RightArrow","→","RightArrowBar","⇥","RightArrowLeftArrow","⇄","RightCeiling","⌉","RightDoubleBracket","⟧","RightDownTeeVector","⥝","RightDownVector","⇂","RightDownVectorBar","⥕","RightFloor","⌋","RightTee","⊢","RightTeeArrow","↦","RightTeeVector","⥛","RightTriangle","⊳","RightTriangleBar","⧐","RightTriangleEqual","⊵","RightUpDownVector","⥏","RightUpTeeVector","⥜","RightUpVector","↾","RightUpVectorBar","⥔","RightVector","⇀","RightVectorBar","⥓","Rightarrow","⇒","Ropf","ℝ","RoundImplies","⥰","Rrightarrow","⇛","Rscr","ℛ","Rsh","↱","RuleDelayed","⧴","SHCHcy","Щ","SHcy","Ш","SOFTcy","Ь","Sacute","Ś","Sc","⪼","Scaron","Š","Scedil","Ş","Scirc","Ŝ","Scy","С","Sfr","𝔖","ShortDownArrow","↓","ShortLeftArrow","←","ShortRightArrow","→","ShortUpArrow","↑","Sigma","Σ","SmallCircle","∘","Sopf","𝕊","Sqrt","√","Square","□","SquareIntersection","⊓","SquareSubset","⊏","SquareSubsetEqual","⊑","SquareSuperset","⊐","SquareSupersetEqual","⊒","SquareUnion","⊔","Sscr","𝒮","Star","⋆","Sub","⋐","Subset","⋐","SubsetEqual","⊆","Succeeds","≻","SucceedsEqual","⪰","SucceedsSlantEqual","≽","SucceedsTilde","≿","SuchThat","∋","Sum","∑","Sup","⋑","Superset","⊃","SupersetEqual","⊇","Supset","⋑","THORN","Þ","TRADE","™","TSHcy","Ћ","TScy","Ц","Tab","\\t","Tau","Τ","Tcaron","Ť","Tcedil","Ţ","Tcy","Т","Tfr","𝔗","Therefore","∴","Theta","Θ","ThickSpace","  ","ThinSpace"," ","Tilde","∼","TildeEqual","≃","TildeFullEqual","≅","TildeTilde","≈","Topf","𝕋","TripleDot","⃛","Tscr","𝒯","Tstrok","Ŧ","Uacute","Ú","Uarr","↟","Uarrocir","⥉","Ubrcy","Ў","Ubreve","Ŭ","Ucirc","Û","Ucy","У","Udblac","Ű","Ufr","𝔘","Ugrave","Ù","Umacr","Ū","UnderBar","_","UnderBrace","⏟","UnderBracket","⎵","UnderParenthesis","⏝","Union","⋃","UnionPlus","⊎","Uogon","Ų","Uopf","𝕌","UpArrow","↑","UpArrowBar","⤒","UpArrowDownArrow","⇅","UpDownArrow","↕","UpEquilibrium","⥮","UpTee","⊥","UpTeeArrow","↥","Uparrow","⇑","Updownarrow","⇕","UpperLeftArrow","↖","UpperRightArrow","↗","Upsi","ϒ","Upsilon","Υ","Uring","Ů","Uscr","𝒰","Utilde","Ũ","Uuml","Ü","VDash","⊫","Vbar","⫫","Vcy","В","Vdash","⊩","Vdashl","⫦","Vee","⋁","Verbar","‖","Vert","‖","VerticalBar","∣","VerticalLine","|","VerticalSeparator","❘","VerticalTilde","≀","VeryThinSpace"," ","Vfr","𝔙","Vopf","𝕍","Vscr","𝒱","Vvdash","⊪","Wcirc","Ŵ","Wedge","⋀","Wfr","𝔚","Wopf","𝕎","Wscr","𝒲","Xfr","𝔛","Xi","Ξ","Xopf","𝕏","Xscr","𝒳","YAcy","Я","YIcy","Ї","YUcy","Ю","Yacute","Ý","Ycirc","Ŷ","Ycy","Ы","Yfr","𝔜","Yopf","𝕐","Yscr","𝒴","Yuml","Ÿ","ZHcy","Ж","Zacute","Ź","Zcaron","Ž","Zcy","З","Zdot","Ż","ZeroWidthSpace","​","Zeta","Ζ","Zfr","ℨ","Zopf","ℤ","Zscr","𝒵","aacute","á","abreve","ă","ac","∾","acE","∾̳","acd","∿","acirc","â","acute","´","acy","а","aelig","æ","af","⁡","afr","𝔞","agrave","à","alefsym","ℵ","aleph","ℵ","alpha","α","amacr","ā","amalg","⨿","amp","&","and","∧","andand","⩕","andd","⩜","andslope","⩘","andv","⩚","ang","∠","ange","⦤","angle","∠","angmsd","∡","angmsdaa","⦨","angmsdab","⦩","angmsdac","⦪","angmsdad","⦫","angmsdae","⦬","angmsdaf","⦭","angmsdag","⦮","angmsdah","⦯","angrt","∟","angrtvb","⊾","angrtvbd","⦝","angsph","∢","angst","Å","angzarr","⍼","aogon","ą","aopf","𝕒","ap","≈","apE","⩰","apacir","⩯","ape","≊","apid","≋","apos","\'","approx","≈","approxeq","≊","aring","å","ascr","𝒶","ast","*","asymp","≈","asympeq","≍","atilde","ã","auml","ä","awconint","∳","awint","⨑","bNot","⫭","backcong","≌","backepsilon","϶","backprime","‵","backsim","∽","backsimeq","⋍","barvee","⊽","barwed","⌅","barwedge","⌅","bbrk","⎵","bbrktbrk","⎶","bcong","≌","bcy","б","bdquo","„","becaus","∵","because","∵","bemptyv","⦰","bepsi","϶","bernou","ℬ","beta","β","beth","ℶ","between","≬","bfr","𝔟","bigcap","⋂","bigcirc","◯","bigcup","⋃","bigodot","⨀","bigoplus","⨁","bigotimes","⨂","bigsqcup","⨆","bigstar","★","bigtriangledown","▽","bigtriangleup","△","biguplus","⨄","bigvee","⋁","bigwedge","⋀","bkarow","⤍","blacklozenge","⧫","blacksquare","▪","blacktriangle","▴","blacktriangledown","▾","blacktriangleleft","◂","blacktriangleright","▸","blank","␣","blk12","▒","blk14","░","blk34","▓","block","█","bne","=⃥","bnequiv","≡⃥","bnot","⌐","bopf","𝕓","bot","⊥","bottom","⊥","bowtie","⋈","boxDL","╗","boxDR","╔","boxDl","╖","boxDr","╓","boxH","═","boxHD","╦","boxHU","╩","boxHd","╤","boxHu","╧","boxUL","╝","boxUR","╚","boxUl","╜","boxUr","╙","boxV","║","boxVH","╬","boxVL","╣","boxVR","╠","boxVh","╫","boxVl","╢","boxVr","╟","boxbox","⧉","boxdL","╕","boxdR","╒","boxdl","┐","boxdr","┌","boxh","─","boxhD","╥","boxhU","╨","boxhd","┬","boxhu","┴","boxminus","⊟","boxplus","⊞","boxtimes","⊠","boxuL","╛","boxuR","╘","boxul","┘","boxur","└","boxv","│","boxvH","╪","boxvL","╡","boxvR","╞","boxvh","┼","boxvl","┤","boxvr","├","bprime","‵","breve","˘","brvbar","¦","bscr","𝒷","bsemi","⁏","bsim","∽","bsime","⋍","bsol","\\\\","bsolb","⧅","bsolhsub","⟈","bull","•","bullet","•","bump","≎","bumpE","⪮","bumpe","≏","bumpeq","≏","cacute","ć","cap","∩","capand","⩄","capbrcup","⩉","capcap","⩋","capcup","⩇","capdot","⩀","caps","∩︀","caret","⁁","caron","ˇ","ccaps","⩍","ccaron","č","ccedil","ç","ccirc","ĉ","ccups","⩌","ccupssm","⩐","cdot","ċ","cedil","¸","cemptyv","⦲","cent","¢","centerdot","·","cfr","𝔠","chcy","ч","check","✓","checkmark","✓","chi","χ","cir","○","cirE","⧃","circ","ˆ","circeq","≗","circlearrowleft","↺","circlearrowright","↻","circledR","®","circledS","Ⓢ","circledast","⊛","circledcirc","⊚","circleddash","⊝","cire","≗","cirfnint","⨐","cirmid","⫯","cirscir","⧂","clubs","♣","clubsuit","♣","colon",":","colone","≔","coloneq","≔","comma",",","commat","@","comp","∁","compfn","∘","complement","∁","complexes","ℂ","cong","≅","congdot","⩭","conint","∮","copf","𝕔","coprod","∐","copy","©","copysr","℗","crarr","↵","cross","✗","cscr","𝒸","csub","⫏","csube","⫑","csup","⫐","csupe","⫒","ctdot","⋯","cudarrl","⤸","cudarrr","⤵","cuepr","⋞","cuesc","⋟","cularr","↶","cularrp","⤽","cup","∪","cupbrcap","⩈","cupcap","⩆","cupcup","⩊","cupdot","⊍","cupor","⩅","cups","∪︀","curarr","↷","curarrm","⤼","curlyeqprec","⋞","curlyeqsucc","⋟","curlyvee","⋎","curlywedge","⋏","curren","¤","curvearrowleft","↶","curvearrowright","↷","cuvee","⋎","cuwed","⋏","cwconint","∲","cwint","∱","cylcty","⌭","dArr","⇓","dHar","⥥","dagger","†","daleth","ℸ","darr","↓","dash","‐","dashv","⊣","dbkarow","⤏","dblac","˝","dcaron","ď","dcy","д","dd","ⅆ","ddagger","‡","ddarr","⇊","ddotseq","⩷","deg","°","delta","δ","demptyv","⦱","dfisht","⥿","dfr","𝔡","dharl","⇃","dharr","⇂","diam","⋄","diamond","⋄","diamondsuit","♦","diams","♦","die","¨","digamma","ϝ","disin","⋲","div","÷","divide","÷","divideontimes","⋇","divonx","⋇","djcy","ђ","dlcorn","⌞","dlcrop","⌍","dollar","$","dopf","𝕕","dot","˙","doteq","≐","doteqdot","≑","dotminus","∸","dotplus","∔","dotsquare","⊡","doublebarwedge","⌆","downarrow","↓","downdownarrows","⇊","downharpoonleft","⇃","downharpoonright","⇂","drbkarow","⤐","drcorn","⌟","drcrop","⌌","dscr","𝒹","dscy","ѕ","dsol","⧶","dstrok","đ","dtdot","⋱","dtri","▿","dtrif","▾","duarr","⇵","duhar","⥯","dwangle","⦦","dzcy","џ","dzigrarr","⟿","eDDot","⩷","eDot","≑","eacute","é","easter","⩮","ecaron","ě","ecir","≖","ecirc","ê","ecolon","≕","ecy","э","edot","ė","ee","ⅇ","efDot","≒","efr","𝔢","eg","⪚","egrave","è","egs","⪖","egsdot","⪘","el","⪙","elinters","⏧","ell","ℓ","els","⪕","elsdot","⪗","emacr","ē","empty","∅","emptyset","∅","emptyv","∅","emsp"," ","emsp13"," ","emsp14"," ","eng","ŋ","ensp"," ","eogon","ę","eopf","𝕖","epar","⋕","eparsl","⧣","eplus","⩱","epsi","ε","epsilon","ε","epsiv","ϵ","eqcirc","≖","eqcolon","≕","eqsim","≂","eqslantgtr","⪖","eqslantless","⪕","equals","=","equest","≟","equiv","≡","equivDD","⩸","eqvparsl","⧥","erDot","≓","erarr","⥱","escr","ℯ","esdot","≐","esim","≂","eta","η","eth","ð","euml","ë","euro","€","excl","!","exist","∃","expectation","ℰ","exponentiale","ⅇ","fallingdotseq","≒","fcy","ф","female","♀","ffilig","ﬃ","fflig","ﬀ","ffllig","ﬄ","ffr","𝔣","filig","ﬁ","fjlig","fj","flat","♭","fllig","ﬂ","fltns","▱","fnof","ƒ","fopf","𝕗","forall","∀","fork","⋔","forkv","⫙","fpartint","⨍","frac12","½","frac13","⅓","frac14","¼","frac15","⅕","frac16","⅙","frac18","⅛","frac23","⅔","frac25","⅖","frac34","¾","frac35","⅗","frac38","⅜","frac45","⅘","frac56","⅚","frac58","⅝","frac78","⅞","frasl","⁄","frown","⌢","fscr","𝒻","gE","≧","gEl","⪌","gacute","ǵ","gamma","γ","gammad","ϝ","gap","⪆","gbreve","ğ","gcirc","ĝ","gcy","г","gdot","ġ","ge","≥","gel","⋛","geq","≥","geqq","≧","geqslant","⩾","ges","⩾","gescc","⪩","gesdot","⪀","gesdoto","⪂","gesdotol","⪄","gesl","⋛︀","gesles","⪔","gfr","𝔤","gg","≫","ggg","⋙","gimel","ℷ","gjcy","ѓ","gl","≷","glE","⪒","gla","⪥","glj","⪤","gnE","≩","gnap","⪊","gnapprox","⪊","gne","⪈","gneq","⪈","gneqq","≩","gnsim","⋧","gopf","𝕘","grave","`","gscr","ℊ","gsim","≳","gsime","⪎","gsiml","⪐","gt",">","gtcc","⪧","gtcir","⩺","gtdot","⋗","gtlPar","⦕","gtquest","⩼","gtrapprox","⪆","gtrarr","⥸","gtrdot","⋗","gtreqless","⋛","gtreqqless","⪌","gtrless","≷","gtrsim","≳","gvertneqq","≩︀","gvnE","≩︀","hArr","⇔","hairsp"," ","half","½","hamilt","ℋ","hardcy","ъ","harr","↔","harrcir","⥈","harrw","↭","hbar","ℏ","hcirc","ĥ","hearts","♥","heartsuit","♥","hellip","…","hercon","⊹","hfr","𝔥","hksearow","⤥","hkswarow","⤦","hoarr","⇿","homtht","∻","hookleftarrow","↩","hookrightarrow","↪","hopf","𝕙","horbar","―","hscr","𝒽","hslash","ℏ","hstrok","ħ","hybull","⁃","hyphen","‐","iacute","í","ic","⁣","icirc","î","icy","и","iecy","е","iexcl","¡","iff","⇔","ifr","𝔦","igrave","ì","ii","ⅈ","iiiint","⨌","iiint","∭","iinfin","⧜","iiota","℩","ijlig","ĳ","imacr","ī","image","ℑ","imagline","ℐ","imagpart","ℑ","imath","ı","imof","⊷","imped","Ƶ","in","∈","incare","℅","infin","∞","infintie","⧝","inodot","ı","int","∫","intcal","⊺","integers","ℤ","intercal","⊺","intlarhk","⨗","intprod","⨼","iocy","ё","iogon","į","iopf","𝕚","iota","ι","iprod","⨼","iquest","¿","iscr","𝒾","isin","∈","isinE","⋹","isindot","⋵","isins","⋴","isinsv","⋳","isinv","∈","it","⁢","itilde","ĩ","iukcy","і","iuml","ï","jcirc","ĵ","jcy","й","jfr","𝔧","jmath","ȷ","jopf","𝕛","jscr","𝒿","jsercy","ј","jukcy","є","kappa","κ","kappav","ϰ","kcedil","ķ","kcy","к","kfr","𝔨","kgreen","ĸ","khcy","х","kjcy","ќ","kopf","𝕜","kscr","𝓀","lAarr","⇚","lArr","⇐","lAtail","⤛","lBarr","⤎","lE","≦","lEg","⪋","lHar","⥢","lacute","ĺ","laemptyv","⦴","lagran","ℒ","lambda","λ","lang","⟨","langd","⦑","langle","⟨","lap","⪅","laquo","«","larr","←","larrb","⇤","larrbfs","⤟","larrfs","⤝","larrhk","↩","larrlp","↫","larrpl","⤹","larrsim","⥳","larrtl","↢","lat","⪫","latail","⤙","late","⪭","lates","⪭︀","lbarr","⤌","lbbrk","❲","lbrace","{","lbrack","[","lbrke","⦋","lbrksld","⦏","lbrkslu","⦍","lcaron","ľ","lcedil","ļ","lceil","⌈","lcub","{","lcy","л","ldca","⤶","ldquo","“","ldquor","„","ldrdhar","⥧","ldrushar","⥋","ldsh","↲","le","≤","leftarrow","←","leftarrowtail","↢","leftharpoondown","↽","leftharpoonup","↼","leftleftarrows","⇇","leftrightarrow","↔","leftrightarrows","⇆","leftrightharpoons","⇋","leftrightsquigarrow","↭","leftthreetimes","⋋","leg","⋚","leq","≤","leqq","≦","leqslant","⩽","les","⩽","lescc","⪨","lesdot","⩿","lesdoto","⪁","lesdotor","⪃","lesg","⋚︀","lesges","⪓","lessapprox","⪅","lessdot","⋖","lesseqgtr","⋚","lesseqqgtr","⪋","lessgtr","≶","lesssim","≲","lfisht","⥼","lfloor","⌊","lfr","𝔩","lg","≶","lgE","⪑","lhard","↽","lharu","↼","lharul","⥪","lhblk","▄","ljcy","љ","ll","≪","llarr","⇇","llcorner","⌞","llhard","⥫","lltri","◺","lmidot","ŀ","lmoust","⎰","lmoustache","⎰","lnE","≨","lnap","⪉","lnapprox","⪉","lne","⪇","lneq","⪇","lneqq","≨","lnsim","⋦","loang","⟬","loarr","⇽","lobrk","⟦","longleftarrow","⟵","longleftrightarrow","⟷","longmapsto","⟼","longrightarrow","⟶","looparrowleft","↫","looparrowright","↬","lopar","⦅","lopf","𝕝","loplus","⨭","lotimes","⨴","lowast","∗","lowbar","_","loz","◊","lozenge","◊","lozf","⧫","lpar","(","lparlt","⦓","lrarr","⇆","lrcorner","⌟","lrhar","⇋","lrhard","⥭","lrm","‎","lrtri","⊿","lsaquo","‹","lscr","𝓁","lsh","↰","lsim","≲","lsime","⪍","lsimg","⪏","lsqb","[","lsquo","‘","lsquor","‚","lstrok","ł","lt","<","ltcc","⪦","ltcir","⩹","ltdot","⋖","lthree","⋋","ltimes","⋉","ltlarr","⥶","ltquest","⩻","ltrPar","⦖","ltri","◃","ltrie","⊴","ltrif","◂","lurdshar","⥊","luruhar","⥦","lvertneqq","≨︀","lvnE","≨︀","mDDot","∺","macr","¯","male","♂","malt","✠","maltese","✠","map","↦","mapsto","↦","mapstodown","↧","mapstoleft","↤","mapstoup","↥","marker","▮","mcomma","⨩","mcy","м","mdash","—","measuredangle","∡","mfr","𝔪","mho","℧","micro","µ","mid","∣","midast","*","midcir","⫰","middot","·","minus","−","minusb","⊟","minusd","∸","minusdu","⨪","mlcp","⫛","mldr","…","mnplus","∓","models","⊧","mopf","𝕞","mp","∓","mscr","𝓂","mstpos","∾","mu","μ","multimap","⊸","mumap","⊸","nGg","⋙̸","nGt","≫⃒","nGtv","≫̸","nLeftarrow","⇍","nLeftrightarrow","⇎","nLl","⋘̸","nLt","≪⃒","nLtv","≪̸","nRightarrow","⇏","nVDash","⊯","nVdash","⊮","nabla","∇","nacute","ń","nang","∠⃒","nap","≉","napE","⩰̸","napid","≋̸","napos","ŉ","napprox","≉","natur","♮","natural","♮","naturals","ℕ","nbsp"," ","nbump","≎̸","nbumpe","≏̸","ncap","⩃","ncaron","ň","ncedil","ņ","ncong","≇","ncongdot","⩭̸","ncup","⩂","ncy","н","ndash","–","ne","≠","neArr","⇗","nearhk","⤤","nearr","↗","nearrow","↗","nedot","≐̸","nequiv","≢","nesear","⤨","nesim","≂̸","nexist","∄","nexists","∄","nfr","𝔫","ngE","≧̸","nge","≱","ngeq","≱","ngeqq","≧̸","ngeqslant","⩾̸","nges","⩾̸","ngsim","≵","ngt","≯","ngtr","≯","nhArr","⇎","nharr","↮","nhpar","⫲","ni","∋","nis","⋼","nisd","⋺","niv","∋","njcy","њ","nlArr","⇍","nlE","≦̸","nlarr","↚","nldr","‥","nle","≰","nleftarrow","↚","nleftrightarrow","↮","nleq","≰","nleqq","≦̸","nleqslant","⩽̸","nles","⩽̸","nless","≮","nlsim","≴","nlt","≮","nltri","⋪","nltrie","⋬","nmid","∤","nopf","𝕟","not","¬","notin","∉","notinE","⋹̸","notindot","⋵̸","notinva","∉","notinvb","⋷","notinvc","⋶","notni","∌","notniva","∌","notnivb","⋾","notnivc","⋽","npar","∦","nparallel","∦","nparsl","⫽⃥","npart","∂̸","npolint","⨔","npr","⊀","nprcue","⋠","npre","⪯̸","nprec","⊀","npreceq","⪯̸","nrArr","⇏","nrarr","↛","nrarrc","⤳̸","nrarrw","↝̸","nrightarrow","↛","nrtri","⋫","nrtrie","⋭","nsc","⊁","nsccue","⋡","nsce","⪰̸","nscr","𝓃","nshortmid","∤","nshortparallel","∦","nsim","≁","nsime","≄","nsimeq","≄","nsmid","∤","nspar","∦","nsqsube","⋢","nsqsupe","⋣","nsub","⊄","nsubE","⫅̸","nsube","⊈","nsubset","⊂⃒","nsubseteq","⊈","nsubseteqq","⫅̸","nsucc","⊁","nsucceq","⪰̸","nsup","⊅","nsupE","⫆̸","nsupe","⊉","nsupset","⊃⃒","nsupseteq","⊉","nsupseteqq","⫆̸","ntgl","≹","ntilde","ñ","ntlg","≸","ntriangleleft","⋪","ntrianglelefteq","⋬","ntriangleright","⋫","ntrianglerighteq","⋭","nu","ν","num","#","numero","№","numsp"," ","nvDash","⊭","nvHarr","⤄","nvap","≍⃒","nvdash","⊬","nvge","≥⃒","nvgt",">⃒","nvinfin","⧞","nvlArr","⤂","nvle","≤⃒","nvlt","<⃒","nvltrie","⊴⃒","nvrArr","⤃","nvrtrie","⊵⃒","nvsim","∼⃒","nwArr","⇖","nwarhk","⤣","nwarr","↖","nwarrow","↖","nwnear","⤧","oS","Ⓢ","oacute","ó","oast","⊛","ocir","⊚","ocirc","ô","ocy","о","odash","⊝","odblac","ő","odiv","⨸","odot","⊙","odsold","⦼","oelig","œ","ofcir","⦿","ofr","𝔬","ogon","˛","ograve","ò","ogt","⧁","ohbar","⦵","ohm","Ω","oint","∮","olarr","↺","olcir","⦾","olcross","⦻","oline","‾","olt","⧀","omacr","ō","omega","ω","omicron","ο","omid","⦶","ominus","⊖","oopf","𝕠","opar","⦷","operp","⦹","oplus","⊕","or","∨","orarr","↻","ord","⩝","order","ℴ","orderof","ℴ","ordf","ª","ordm","º","origof","⊶","oror","⩖","orslope","⩗","orv","⩛","oscr","ℴ","oslash","ø","osol","⊘","otilde","õ","otimes","⊗","otimesas","⨶","ouml","ö","ovbar","⌽","par","∥","para","¶","parallel","∥","parsim","⫳","parsl","⫽","part","∂","pcy","п","percnt","%","period",".","permil","‰","perp","⊥","pertenk","‱","pfr","𝔭","phi","φ","phiv","ϕ","phmmat","ℳ","phone","☎","pi","π","pitchfork","⋔","piv","ϖ","planck","ℏ","planckh","ℎ","plankv","ℏ","plus","+","plusacir","⨣","plusb","⊞","pluscir","⨢","plusdo","∔","plusdu","⨥","pluse","⩲","plusmn","±","plussim","⨦","plustwo","⨧","pm","±","pointint","⨕","popf","𝕡","pound","£","pr","≺","prE","⪳","prap","⪷","prcue","≼","pre","⪯","prec","≺","precapprox","⪷","preccurlyeq","≼","preceq","⪯","precnapprox","⪹","precneqq","⪵","precnsim","⋨","precsim","≾","prime","′","primes","ℙ","prnE","⪵","prnap","⪹","prnsim","⋨","prod","∏","profalar","⌮","profline","⌒","profsurf","⌓","prop","∝","propto","∝","prsim","≾","prurel","⊰","pscr","𝓅","psi","ψ","puncsp"," ","qfr","𝔮","qint","⨌","qopf","𝕢","qprime","⁗","qscr","𝓆","quaternions","ℍ","quatint","⨖","quest","?","questeq","≟","quot","\\"","rAarr","⇛","rArr","⇒","rAtail","⤜","rBarr","⤏","rHar","⥤","race","∽̱","racute","ŕ","radic","√","raemptyv","⦳","rang","⟩","rangd","⦒","range","⦥","rangle","⟩","raquo","»","rarr","→","rarrap","⥵","rarrb","⇥","rarrbfs","⤠","rarrc","⤳","rarrfs","⤞","rarrhk","↪","rarrlp","↬","rarrpl","⥅","rarrsim","⥴","rarrtl","↣","rarrw","↝","ratail","⤚","ratio","∶","rationals","ℚ","rbarr","⤍","rbbrk","❳","rbrace","}","rbrack","]","rbrke","⦌","rbrksld","⦎","rbrkslu","⦐","rcaron","ř","rcedil","ŗ","rceil","⌉","rcub","}","rcy","р","rdca","⤷","rdldhar","⥩","rdquo","”","rdquor","”","rdsh","↳","real","ℜ","realine","ℛ","realpart","ℜ","reals","ℝ","rect","▭","reg","®","rfisht","⥽","rfloor","⌋","rfr","𝔯","rhard","⇁","rharu","⇀","rharul","⥬","rho","ρ","rhov","ϱ","rightarrow","→","rightarrowtail","↣","rightharpoondown","⇁","rightharpoonup","⇀","rightleftarrows","⇄","rightleftharpoons","⇌","rightrightarrows","⇉","rightsquigarrow","↝","rightthreetimes","⋌","ring","˚","risingdotseq","≓","rlarr","⇄","rlhar","⇌","rlm","‏","rmoust","⎱","rmoustache","⎱","rnmid","⫮","roang","⟭","roarr","⇾","robrk","⟧","ropar","⦆","ropf","𝕣","roplus","⨮","rotimes","⨵","rpar",")","rpargt","⦔","rppolint","⨒","rrarr","⇉","rsaquo","›","rscr","𝓇","rsh","↱","rsqb","]","rsquo","’","rsquor","’","rthree","⋌","rtimes","⋊","rtri","▹","rtrie","⊵","rtrif","▸","rtriltri","⧎","ruluhar","⥨","rx","℞","sacute","ś","sbquo","‚","sc","≻","scE","⪴","scap","⪸","scaron","š","sccue","≽","sce","⪰","scedil","ş","scirc","ŝ","scnE","⪶","scnap","⪺","scnsim","⋩","scpolint","⨓","scsim","≿","scy","с","sdot","⋅","sdotb","⊡","sdote","⩦","seArr","⇘","searhk","⤥","searr","↘","searrow","↘","sect","§","semi",";","seswar","⤩","setminus","∖","setmn","∖","sext","✶","sfr","𝔰","sfrown","⌢","sharp","♯","shchcy","щ","shcy","ш","shortmid","∣","shortparallel","∥","shy","­","sigma","σ","sigmaf","ς","sigmav","ς","sim","∼","simdot","⩪","sime","≃","simeq","≃","simg","⪞","simgE","⪠","siml","⪝","simlE","⪟","simne","≆","simplus","⨤","simrarr","⥲","slarr","←","smallsetminus","∖","smashp","⨳","smeparsl","⧤","smid","∣","smile","⌣","smt","⪪","smte","⪬","smtes","⪬︀","softcy","ь","sol","/","solb","⧄","solbar","⌿","sopf","𝕤","spades","♠","spadesuit","♠","spar","∥","sqcap","⊓","sqcaps","⊓︀","sqcup","⊔","sqcups","⊔︀","sqsub","⊏","sqsube","⊑","sqsubset","⊏","sqsubseteq","⊑","sqsup","⊐","sqsupe","⊒","sqsupset","⊐","sqsupseteq","⊒","squ","□","square","□","squarf","▪","squf","▪","srarr","→","sscr","𝓈","ssetmn","∖","ssmile","⌣","sstarf","⋆","star","☆","starf","★","straightepsilon","ϵ","straightphi","ϕ","strns","¯","sub","⊂","subE","⫅","subdot","⪽","sube","⊆","subedot","⫃","submult","⫁","subnE","⫋","subne","⊊","subplus","⪿","subrarr","⥹","subset","⊂","subseteq","⊆","subseteqq","⫅","subsetneq","⊊","subsetneqq","⫋","subsim","⫇","subsub","⫕","subsup","⫓","succ","≻","succapprox","⪸","succcurlyeq","≽","succeq","⪰","succnapprox","⪺","succneqq","⪶","succnsim","⋩","succsim","≿","sum","∑","sung","♪","sup","⊃","sup1","¹","sup2","²","sup3","³","supE","⫆","supdot","⪾","supdsub","⫘","supe","⊇","supedot","⫄","suphsol","⟉","suphsub","⫗","suplarr","⥻","supmult","⫂","supnE","⫌","supne","⊋","supplus","⫀","supset","⊃","supseteq","⊇","supseteqq","⫆","supsetneq","⊋","supsetneqq","⫌","supsim","⫈","supsub","⫔","supsup","⫖","swArr","⇙","swarhk","⤦","swarr","↙","swarrow","↙","swnwar","⤪","szlig","ß","target","⌖","tau","τ","tbrk","⎴","tcaron","ť","tcedil","ţ","tcy","т","tdot","⃛","telrec","⌕","tfr","𝔱","there4","∴","therefore","∴","theta","θ","thetasym","ϑ","thetav","ϑ","thickapprox","≈","thicksim","∼","thinsp"," ","thkap","≈","thksim","∼","thorn","þ","tilde","˜","times","×","timesb","⊠","timesbar","⨱","timesd","⨰","tint","∭","toea","⤨","top","⊤","topbot","⌶","topcir","⫱","topf","𝕥","topfork","⫚","tosa","⤩","tprime","‴","trade","™","triangle","▵","triangledown","▿","triangleleft","◃","trianglelefteq","⊴","triangleq","≜","triangleright","▹","trianglerighteq","⊵","tridot","◬","trie","≜","triminus","⨺","triplus","⨹","trisb","⧍","tritime","⨻","trpezium","⏢","tscr","𝓉","tscy","ц","tshcy","ћ","tstrok","ŧ","twixt","≬","twoheadleftarrow","↞","twoheadrightarrow","↠","uArr","⇑","uHar","⥣","uacute","ú","uarr","↑","ubrcy","ў","ubreve","ŭ","ucirc","û","ucy","у","udarr","⇅","udblac","ű","udhar","⥮","ufisht","⥾","ufr","𝔲","ugrave","ù","uharl","↿","uharr","↾","uhblk","▀","ulcorn","⌜","ulcorner","⌜","ulcrop","⌏","ultri","◸","umacr","ū","uml","¨","uogon","ų","uopf","𝕦","uparrow","↑","updownarrow","↕","upharpoonleft","↿","upharpoonright","↾","uplus","⊎","upsi","υ","upsih","ϒ","upsilon","υ","upuparrows","⇈","urcorn","⌝","urcorner","⌝","urcrop","⌎","uring","ů","urtri","◹","uscr","𝓊","utdot","⋰","utilde","ũ","utri","▵","utrif","▴","uuarr","⇈","uuml","ü","uwangle","⦧","vArr","⇕","vBar","⫨","vBarv","⫩","vDash","⊨","vangrt","⦜","varepsilon","ϵ","varkappa","ϰ","varnothing","∅","varphi","ϕ","varpi","ϖ","varpropto","∝","varr","↕","varrho","ϱ","varsigma","ς","varsubsetneq","⊊︀","varsubsetneqq","⫋︀","varsupsetneq","⊋︀","varsupsetneqq","⫌︀","vartheta","ϑ","vartriangleleft","⊲","vartriangleright","⊳","vcy","в","vdash","⊢","vee","∨","veebar","⊻","veeeq","≚","vellip","⋮","verbar","|","vert","|","vfr","𝔳","vltri","⊲","vnsub","⊂⃒","vnsup","⊃⃒","vopf","𝕧","vprop","∝","vrtri","⊳","vscr","𝓋","vsubnE","⫋︀","vsubne","⊊︀","vsupnE","⫌︀","vsupne","⊋︀","vzigzag","⦚","wcirc","ŵ","wedbar","⩟","wedge","∧","wedgeq","≙","weierp","℘","wfr","𝔴","wopf","𝕨","wp","℘","wr","≀","wreath","≀","wscr","𝓌","xcap","⋂","xcirc","◯","xcup","⋃","xdtri","▽","xfr","𝔵","xhArr","⟺","xharr","⟷","xi","ξ","xlArr","⟸","xlarr","⟵","xmap","⟼","xnis","⋻","xodot","⨀","xopf","𝕩","xoplus","⨁","xotime","⨂","xrArr","⟹","xrarr","⟶","xscr","𝓍","xsqcup","⨆","xuplus","⨄","xutri","△","xvee","⋁","xwedge","⋀","yacute","ý","yacy","я","ycirc","ŷ","ycy","ы","yen","¥","yfr","𝔶","yicy","ї","yopf","𝕪","yscr","𝓎","yucy","ю","yuml","ÿ","zacute","ź","zcaron","ž","zcy","з","zdot","ż","zeetrf","ℨ","zeta","ζ","zfr","𝔷","zhcy","ж","zigrarr","⇝","zopf","𝕫","zscr","𝓏","zwj","‍","zwnj","‌"]';
var table;
function namedEntity(name) {
  if (table === void 0) {
    const flat = JSON.parse(PACKED);
    const map = /* @__PURE__ */ new Map();
    for (let i = 0; i + 1 < flat.length; i += 2)
      map.set(flat[i] ?? "", flat[i + 1] ?? "");
    table = map;
  }
  return table.get(name);
}

// dist/storefront.js
var NAME_SEPARATOR = ", ";
var RESERVED_SOURCE_LABELS = [
  "asin",
  "catalog",
  "hardcover",
  "isbn",
  "lccn",
  "oclc",
  "olid",
  "openlibrary"
];
var NUMBERED_SOURCE_LABELS = [
  "goodreads",
  "gutenberg",
  "librarything",
  "librivox"
];
var SOURCE_LABEL = /^[a-z0-9_-]{1,64}$/;
var MAX_SOURCE_VALUE_BYTES = 128;
var NAME_SUFFIXES = /* @__PURE__ */ new Set([
  "jr",
  "jr.",
  "sr",
  "sr.",
  "ii",
  "iii",
  "iv",
  "phd",
  "ph.d.",
  "md",
  "m.d.",
  "esq",
  "esq."
]);
var ENTITY = /&([^&;]*);/g;
var WS = "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
var WS_RUN = new RegExp(`[${WS}]+`, "u");
var WS_EDGES = new RegExp(`^[${WS}]+|[${WS}]+$`, "gu");
var WS_OR_CONTROL = new RegExp(`[${WS}\\p{Cc}]`, "u");
var UTF88 = new TextEncoder();
function decodeHtmlEntities(raw) {
  if (!raw.includes("&"))
    return raw;
  return raw.replace(ENTITY, (whole, body) => decodeReference(body) ?? whole);
}
function decodeReference(body) {
  if (body.startsWith("#x") || body.startsWith("#X")) {
    const digits = body.slice(2);
    return /^[0-9A-Fa-f]+$/.test(digits) ? character(parseInt(digits, 16)) : void 0;
  }
  if (body.startsWith("#")) {
    const digits = body.slice(1);
    return /^[0-9]+$/.test(digits) ? character(Number(digits)) : void 0;
  }
  return namedEntity(body);
}
function character(code) {
  if (!Number.isSafeInteger(code) || code > 1114111)
    return void 0;
  if (code >= 55296 && code <= 57343)
    return void 0;
  if (code < 32 && code !== 9 && code !== 10 && code !== 12 && code !== 13) {
    return void 0;
  }
  return String.fromCodePoint(code);
}
function splitDisplayNames(display) {
  const text2 = decodeHtmlEntities(display).split(WS_RUN).filter(Boolean).join(" ");
  const names = [];
  for (const part of text2.split(/[,;&]/)) {
    for (const raw of splitOnAnd(part)) {
      const piece = trim(raw);
      if (piece === "")
        continue;
      const last = names.length - 1;
      if (last >= 0 && NAME_SUFFIXES.has(asciiLower(piece))) {
        names[last] += NAME_SEPARATOR + piece;
      } else {
        names.push(piece);
      }
    }
  }
  return names;
}
function splitOnAnd(part) {
  const lower = asciiLower(part);
  const pieces = [];
  let start = 0;
  for (let at = lower.indexOf(" and "); at >= 0; at = lower.indexOf(" and ", start)) {
    pieces.push(part.slice(start, at));
    start = at + " and ".length;
  }
  pieces.push(part.slice(start));
  return pieces;
}
function asciiLower(text2) {
  return text2.replace(/[A-Z]/g, (c) => c.toLowerCase());
}
function trim(text2) {
  return text2.replace(WS_EDGES, "");
}
function credit(name, role) {
  const trimmed = trim(name);
  return trimmed === "" ? void 0 : { name: trimmed, role, level: "roleDefault" };
}
function creditsFromNames(names, role) {
  const out = [];
  for (const name of names) {
    const made = credit(name, role);
    if (made)
      out.push(made);
  }
  return out;
}
function creditsFromDisplay(display, role) {
  return display == null ? [] : creditsFromNames(splitDisplayNames(display), role);
}
function identifier(scheme, value, marketplace) {
  const trimmed = trim(value);
  if (trimmed === "")
    return void 0;
  const market = marketplace == null ? "" : trim(marketplace);
  return market === "" ? { scheme, value: trimmed } : { scheme, value: trimmed, marketplace: market };
}
function normalizeIdentifier(scheme, raw) {
  const value = trim(raw);
  if (value === "")
    return void 0;
  let out;
  switch (scheme) {
    case "asin":
      out = value.replace(/[a-z]/g, (c) => c.toUpperCase());
      break;
    case "isbn": {
      const compact = value.replace(/[- \u2010-\u2015]/g, "").replace(/[a-z]/g, (c) => c.toUpperCase());
      out = isbn10To13(compact) ?? compact;
      break;
    }
    case "openLibraryEdition":
    case "openLibraryWork":
    case "hardcoverBook":
    case "hardcoverEdition":
      out = value;
      break;
    case "catalogEdition":
    case "catalogWork": {
      out = value.replace(/[a-z]/g, (c) => c.toUpperCase());
      const letter = scheme === "catalogEdition" ? "E" : "W";
      if (out[0] !== letter || !/^.[0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(out))
        return void 0;
      break;
    }
    case "sourceEdition":
    case "sourceWork":
      return sourceId(value);
  }
  return out === "" ? void 0 : out;
}
function sourceId(raw) {
  const colon = raw.indexOf(":");
  if (colon < 0)
    return void 0;
  const label = raw.slice(0, colon);
  if (!SOURCE_LABEL.test(label) || RESERVED_SOURCE_LABELS.includes(label))
    return void 0;
  const value = trim(raw.slice(colon + 1)).normalize("NFC");
  if (value === "" || /\p{Cc}/u.test(value))
    return void 0;
  if (new TextEncoder().encode(value).length > MAX_SOURCE_VALUE_BYTES)
    return void 0;
  if (NUMBERED_SOURCE_LABELS.includes(label) && !/^[1-9][0-9]{0,11}$/.test(value))
    return void 0;
  return `${label}:${value}`;
}
function isbn10To13(isbn10) {
  if (!/^[0-9]{9}[0-9X]$/.test(isbn10))
    return void 0;
  let sum10 = 0;
  for (let i = 0; i < 10; i++) {
    const c = isbn10[i] ?? "";
    sum10 += (10 - i) * (c === "X" ? 10 : Number(c));
  }
  if (sum10 % 11 !== 0)
    return void 0;
  const body = `978${isbn10.slice(0, 9)}`;
  let sum13 = 0;
  for (let i = 0; i < 12; i++)
    sum13 += Number(body[i]) * (i % 2 === 0 ? 1 : 3);
  return `${body}${(10 - sum13 % 10) % 10}`;
}
function seriesEntries(name, position, storeSeriesId) {
  const series = name == null ? "" : trim(name);
  if (series === "")
    return [];
  const entry = { name: series };
  const place = position == null ? "" : trim(position);
  if (place !== "")
    entry.position = place;
  const id = storeSeriesId == null ? "" : trim(storeSeriesId);
  if (id !== "")
    entry.storeSeriesId = id;
  return [entry];
}
var MAX_ENTITY_PAGE = 100;
var DEFAULT_ENTITY_PAGE = 20;
function entityPageWindow(total, page, limit) {
  const size = limit <= 0 ? DEFAULT_ENTITY_PAGE : Math.min(limit, MAX_ENTITY_PAGE);
  const index = Math.max(1, page) - 1;
  const start = Math.min(index * size, total);
  const end = Math.min(start + size, total);
  return end < total ? { start, end, nextPage: index + 2 } : { start, end };
}
function sampleUrl(raw) {
  const url = trim(raw);
  if (!url.startsWith("https://"))
    return void 0;
  const host = url.slice("https://".length).split(/[/?#]/)[0] ?? "";
  const clean = !WS_OR_CONTROL.test(url);
  return clean && host !== "" ? url : void 0;
}
var LANGUAGE_NAMES = new Map([
  ["en", "english eng"],
  ["es", "spanish español espanol spa"],
  ["fr", "french français francais fra fre"],
  ["de", "german deutsch deu ger"],
  ["it", "italian italiano ita"],
  ["pt", "portuguese português portugues por"],
  ["ja", "japanese 日本語 jpn"],
  [
    "zh",
    "chinese 中文 chi zho mandarin cantonese chinese_simplified chinese_traditional simplified_chinese traditional_chinese"
  ],
  ["ko", "korean 한국어 kor"],
  ["nl", "dutch nederlands nld dut"],
  ["sv", "swedish svenska swe"],
  ["da", "danish dansk dan"],
  ["no", "norwegian norsk nor"],
  ["fi", "finnish suomi fin"],
  ["pl", "polish polski pol"],
  ["ru", "russian русский rus"],
  ["ar", "arabic العربية ara"],
  ["hi", "hindi हिन्दी hin"],
  ["tr", "turkish türkçe turkce tur"]
].flatMap(([code, names]) => names.split(" ").map((name) => [name, code])));
function normalizeLanguage(raw) {
  const lower = asciiLower(trim(raw));
  if (lower === "")
    return void 0;
  const primary = trim(lower.split(/[-_]/)[0] ?? "");
  if (primary === "")
    return void 0;
  const named2 = LANGUAGE_NAMES.get(primary);
  if (named2 !== void 0)
    return named2;
  const bytes = UTF88.encode(primary).length;
  return bytes === 2 || bytes === 3 ? primary : void 0;
}
var DEFAULT_PREFERRED_LANGUAGE = "en";
function languageRank(hitLanguage, preferred) {
  const pref = normalizeLanguage(preferred) ?? DEFAULT_PREFERRED_LANGUAGE;
  const code = hitLanguage == null ? void 0 : normalizeLanguage(hitLanguage);
  if (code === void 0)
    return 1;
  return code === pref ? 0 : 2;
}
function abridgementFromFlag(isAbridged) {
  if (isAbridged == null)
    return "unknown";
  return isAbridged ? "abridged" : "unabridged";
}

// dist/html.js
var VOID = /* @__PURE__ */ new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "keygen",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr"
]);
var RAW_TEXT = /* @__PURE__ */ new Set([
  "iframe",
  "noembed",
  "noframes",
  "noscript",
  "script",
  "style",
  "textarea",
  "title",
  "xmp"
]);
var RCDATA = /* @__PURE__ */ new Set(["textarea", "title"]);
var CLOSES_P = /* @__PURE__ */ new Set([
  "address",
  "article",
  "aside",
  "blockquote",
  "details",
  "div",
  "dl",
  "fieldset",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hr",
  "main",
  "menu",
  "nav",
  "ol",
  "p",
  "pre",
  "section",
  "table",
  "ul"
]);
var SCOPE = /* @__PURE__ */ new Set(["#document", "html", "body", "table", "td", "th", "caption", "button"]);
var MAX_OPEN = 512;
var SPACE = /* @__PURE__ */ new Set(["	", "\n", "\f", "\r", " "]);
var HtmlElement = class {
  /** Always `"element"`. */
  type = "element";
  /** The lower-cased tag name; the root of a parsed page is `#document`. */
  name;
  /** The parent element; `null` only for the root. */
  parent;
  /** Attributes by lower-cased name, values decoded. */
  attributes;
  /** Child elements and text, in order. */
  children = [];
  /**
   * Makes an element.
   *
   * @param name - The lower-cased tag name.
   * @param attributes - Its attributes.
   * @param parent - The parent element, or `null` for a root.
   */
  constructor(name, attributes, parent) {
    this.name = name;
    this.attributes = attributes;
    this.parent = parent;
  }
  /**
   * One attribute's value.
   *
   * @param name - The attribute name, any case.
   * @returns The decoded value, or `undefined` when absent.
   */
  attr(name) {
    return this.attributes.get(asciiLower2(name));
  }
  /**
   * The element's class names.
   *
   * @returns The `class` attribute split on white space.
   */
  classes() {
    return splitSpace(this.attr("class") ?? "");
  }
  /**
   * All the text under the element, in order, as written (raw text such as
   * a script's included).
   *
   * @returns The text.
   */
  text() {
    let out = "";
    const stack = [this];
    for (let node = stack.pop(); node !== void 0; node = stack.pop()) {
      if (node.type === "text")
        out += node.text;
      else
        for (const child of [...node.children].reverse())
          stack.push(child);
    }
    return out;
  }
  /**
   * The child elements, without text.
   *
   * @returns The elements, in order.
   */
  elements() {
    return this.children.filter((c) => c.type === "element");
  }
  /**
   * The ancestors, nearest first, ending with the root.
   *
   * @returns The ancestors.
   */
  ancestors() {
    const out = [];
    for (let at = this.parent; at !== null; at = at.parent)
      out.push(at);
    return out;
  }
  /**
   * Every descendant element matching `selector`, in document order, each
   * once. Ancestors above this element count for descendant combinators,
   * as in a browser's `querySelectorAll`.
   *
   * @param selector - A selector in the supported subset (see {@link parseSelector}).
   * @returns The matching elements.
   * @throws `SyntaxError` when the selector is outside the subset.
   */
  select(selector) {
    const parsed = typeof selector === "string" ? parseSelector(selector) : selector;
    const out = [];
    const stack = this.elements().reverse();
    for (let el = stack.pop(); el !== void 0; el = stack.pop()) {
      if (parsed.matches(el))
        out.push(el);
      for (const child of el.elements().reverse())
        stack.push(child);
    }
    return out;
  }
  /**
   * The first descendant element matching `selector`.
   *
   * @param selector - A selector in the supported subset.
   * @returns The element, or `undefined`.
   * @throws `SyntaxError` when the selector is outside the subset.
   */
  selectFirst(selector) {
    return this.select(selector)[0];
  }
};
function splitSpace(text2) {
  const out = [];
  let piece = "";
  for (const ch of text2) {
    if (SPACE.has(ch)) {
      if (piece !== "")
        out.push(piece);
      piece = "";
    } else
      piece += ch;
  }
  if (piece !== "")
    out.push(piece);
  return out;
}
function asciiLower2(text2) {
  return text2.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}
function isAsciiLetter(ch) {
  return ch !== void 0 && (ch >= "a" && ch <= "z" || ch >= "A" && ch <= "Z");
}
var TreeBuilder = class {
  /** The root. */
  root = new HtmlElement("#document", /* @__PURE__ */ new Map(), null);
  /** Open elements, root first; never longer than {@link MAX_OPEN}. */
  open = [this.root];
  /** Text read since the last tag that changed the tree, not yet added. */
  pending = [];
  /**
   * The innermost open element.
   *
   * @returns It.
   */
  current() {
    return this.open[this.open.length - 1] ?? this.root;
  }
  /**
   * Queues text for the innermost open element. Runs between tags are
   * joined once, when the next tag changes the tree, so a page cut into
   * many runs costs linear time.
   *
   * @param text - The decoded text.
   */
  text(text2) {
    if (text2 !== "")
      this.pending.push(text2);
  }
  /** Adds the queued text to the innermost open element. */
  settle() {
    if (this.pending.length === 0)
      return;
    const text2 = this.pending.join("");
    this.pending = [];
    const parent = this.current();
    const last = parent.children[parent.children.length - 1];
    if (last !== void 0 && last.type === "text") {
      parent.children[parent.children.length - 1] = {
        type: "text",
        text: last.text + text2,
        parent
      };
    } else
      parent.children.push({ type: "text", text: text2, parent });
  }
  /**
   * Index of the nearest open element named in `names`, not looking past an
   * element named in `stop`.
   *
   * @param names - Names to find.
   * @param stop - Names that end the search.
   * @returns The index in the open list, or `-1`.
   */
  find(names, stop) {
    for (let i = this.open.length - 1; i > 0; i--) {
      const name = this.open[i]?.name ?? "";
      if (names.has(name))
        return i;
      if (stop.has(name))
        return -1;
    }
    return -1;
  }
  /**
   * Closes the open elements from index `at` inwards.
   *
   * @param at - The outermost element to close.
   */
  closeFrom(at) {
    if (at > 0)
      this.open.length = at;
  }
  /**
   * Closes what a new `name` element implies.
   *
   * @param name - The new element's name.
   */
  implyEnds(name) {
    if (CLOSES_P.has(name))
      this.closeFrom(this.find(/* @__PURE__ */ new Set(["p"]), SCOPE));
    if (name === "li") {
      this.closeFrom(this.find(/* @__PURE__ */ new Set(["li"]), /* @__PURE__ */ new Set([...SCOPE, "ul", "ol", "menu"])));
    } else if (name === "dt" || name === "dd") {
      this.closeFrom(this.find(/* @__PURE__ */ new Set(["dt", "dd"]), /* @__PURE__ */ new Set([...SCOPE, "dl"])));
    } else if (name === "option" || name === "optgroup") {
      if (this.current().name === "option")
        this.open.pop();
      if (name === "optgroup" && this.current().name === "optgroup")
        this.open.pop();
    } else if (name === "tr") {
      this.closeFrom(this.find(/* @__PURE__ */ new Set(["tr"]), /* @__PURE__ */ new Set(["#document", "table"])));
    } else if (name === "td" || name === "th") {
      this.closeFrom(this.find(/* @__PURE__ */ new Set(["td", "th"]), /* @__PURE__ */ new Set(["#document", "table", "tr"])));
    } else if (name === "thead" || name === "tbody" || name === "tfoot") {
      this.closeFrom(this.find(/* @__PURE__ */ new Set(["thead", "tbody", "tfoot"]), /* @__PURE__ */ new Set(["#document", "table"])));
    }
  }
  /**
   * Opens an element (or adds a void one).
   *
   * @param name - The lower-cased name.
   * @param attributes - Its attributes.
   * @returns The element.
   */
  start(name, attributes) {
    this.settle();
    this.implyEnds(name);
    if (!VOID.has(name) && this.open.length >= MAX_OPEN) {
      this.open.pop();
      this.implyEnds(name);
    }
    const parent = this.current();
    const el = new HtmlElement(name, attributes, parent);
    parent.children.push(el);
    if (!VOID.has(name))
      this.open.push(el);
    return el;
  }
  /**
   * Closes the nearest open element named `name`; ignored when none is open.
   *
   * @param name - The lower-cased name.
   */
  end(name) {
    for (let i = this.open.length - 1; i > 0; i--) {
      if (this.open[i]?.name === name) {
        this.settle();
        this.open.length = i;
        return;
      }
    }
  }
};
function parseHtml(html) {
  const tree = new TreeBuilder();
  const n = html.length;
  let i = 0;
  let textStart = 0;
  const flush = (end) => {
    if (end > textStart)
      tree.text(decodeHtmlEntities(html.slice(textStart, end)));
  };
  const pastGt = (from) => {
    const gt = html.indexOf(">", from);
    return gt < 0 ? n : gt + 1;
  };
  while (i < n) {
    const lt = html.indexOf("<", i);
    if (lt < 0)
      break;
    i = lt;
    const next = html[i + 1];
    if (html.startsWith("<!--", i)) {
      flush(i);
      const close = html.indexOf("-->", i + 4);
      i = close < 0 ? n : close + 3;
      textStart = i;
    } else if (next === "!" || next === "?") {
      flush(i);
      i = pastGt(i + 2);
      textStart = i;
    } else if (next === "/") {
      flush(i);
      if (isAsciiLetter(html[i + 2])) {
        let j = i + 2;
        while (j < n && !SPACE.has(html[j] ?? "") && html[j] !== "/" && html[j] !== ">")
          j++;
        const name = asciiLower2(html.slice(i + 2, j));
        const end = html.indexOf(">", j);
        if (end < 0) {
          i = n;
        } else {
          tree.end(name);
          i = end + 1;
        }
      } else {
        i = pastGt(i + 2);
      }
      textStart = i;
    } else if (isAsciiLetter(next)) {
      const tag = readStartTag(html, i + 1);
      if (tag === void 0) {
        flush(i);
        i = n;
        textStart = n;
        break;
      }
      flush(i);
      tree.start(tag.name, tag.attributes);
      i = tag.end;
      textStart = i;
      if (RAW_TEXT.has(tag.name) && !VOID.has(tag.name)) {
        const close = rawTextEnd(html, i, tag.name);
        const raw = html.slice(i, close);
        tree.text(RCDATA.has(tag.name) ? decodeHtmlEntities(raw) : raw);
        tree.end(tag.name);
        i = close < n ? pastGt(close) : n;
        textStart = i;
      }
    } else {
      i++;
    }
  }
  flush(n);
  tree.settle();
  return tree.root;
}
function rawTextEnd(html, from, name) {
  let at = html.indexOf("</", from);
  while (at >= 0) {
    const after = html[at + 2 + name.length];
    if (asciiLower2(html.slice(at + 2, at + 2 + name.length)) === name && (after === void 0 || after === ">" || after === "/" || SPACE.has(after))) {
      return at;
    }
    at = html.indexOf("</", at + 2);
  }
  return html.length;
}
function readStartTag(html, from) {
  const n = html.length;
  let i = from;
  while (i < n && !SPACE.has(html[i] ?? "") && html[i] !== "/" && html[i] !== ">")
    i++;
  const name = asciiLower2(html.slice(from, i));
  const attributes = /* @__PURE__ */ new Map();
  for (; ; ) {
    while (i < n && (SPACE.has(html[i] ?? "") || html[i] === "/"))
      i++;
    if (i >= n)
      return void 0;
    if (html[i] === ">")
      return { name, attributes, end: i + 1 };
    const nameStart = i;
    i++;
    while (i < n && !SPACE.has(html[i] ?? "") && html[i] !== "/" && html[i] !== ">" && html[i] !== "=") {
      i++;
    }
    const attr = asciiLower2(html.slice(nameStart, i));
    let j = i;
    while (j < n && SPACE.has(html[j] ?? ""))
      j++;
    let value = "";
    if (html[j] === "=") {
      j++;
      while (j < n && SPACE.has(html[j] ?? ""))
        j++;
      const quote = html[j];
      if (quote === '"' || quote === "'") {
        const close = html.indexOf(quote, j + 1);
        if (close < 0)
          return void 0;
        value = html.slice(j + 1, close);
        i = close + 1;
      } else {
        const start = j;
        while (j < n && !SPACE.has(html[j] ?? "") && html[j] !== ">")
          j++;
        value = html.slice(start, j);
        i = j;
      }
    }
    if (!attributes.has(attr))
      attributes.set(attr, decodeHtmlEntities(value));
  }
}
var Selector = class {
  /** Each comma-separated alternative's steps, left to right. */
  alternatives;
  /**
   * Wraps parsed alternatives.
   *
   * @param alternatives - The steps of each alternative.
   */
  constructor(alternatives) {
    this.alternatives = alternatives;
  }
  /**
   * Whether `el` matches any alternative.
   *
   * @param el - The element.
   * @returns Whether it matches.
   */
  matches(el) {
    return this.alternatives.some((steps) => matchesFrom(el, steps, steps.length - 1, /* @__PURE__ */ new Map()));
  }
};
function matchesFrom(el, steps, at, failed) {
  let known = failed.get(at);
  if (known?.has(el) === true)
    return false;
  const matched = stepMatches(el, steps, at, failed);
  if (!matched) {
    if (known === void 0) {
      known = /* @__PURE__ */ new Set();
      failed.set(at, known);
    }
    known.add(el);
  }
  return matched;
}
function stepMatches(el, steps, at, failed) {
  const step = steps[at];
  if (step === void 0 || !matchesCompound(el, step.compound))
    return false;
  if (at === 0)
    return true;
  if (step.combinator === "child") {
    const parent = el.parent;
    return parent !== null && parent.name !== "#document" && matchesFrom(parent, steps, at - 1, failed);
  }
  for (let up = el.parent; up !== null && up.name !== "#document"; up = up.parent) {
    if (matchesFrom(up, steps, at - 1, failed))
      return true;
  }
  return false;
}
function matchesCompound(el, c) {
  if (c.tag !== void 0 && el.name !== c.tag)
    return false;
  if (c.classes.length > 0) {
    const have = el.classes();
    if (!c.classes.every((cls) => have.includes(cls)))
      return false;
  }
  if (c.ids.some((id) => el.attr("id") !== id))
    return false;
  return c.attrs.every((test) => {
    const value = el.attributes.get(test.name);
    if (value === void 0)
      return false;
    switch (test.op) {
      case "exists":
        return true;
      case "=":
        return value === test.value;
      case "*=":
        return test.value !== "" && value.includes(test.value);
      case "^=":
        return test.value !== "" && value.startsWith(test.value);
      case "$=":
        return test.value !== "" && value.endsWith(test.value);
      case "~=":
        return splitSpace(value).includes(test.value);
    }
  });
}
function isNameChar(ch) {
  return /^[A-Za-z0-9_-]$/.test(ch) || ch.charCodeAt(0) >= 128;
}
function parseSelector(text2) {
  const chars = [...text2];
  let i = 0;
  const fail = (why) => {
    throw new SyntaxError(`selector ${JSON.stringify(text2)}: ${why}`);
  };
  const skipSpace = () => {
    const start = i;
    while (i < chars.length && SPACE.has(chars[i] ?? ""))
      i++;
    return i > start;
  };
  const name = () => {
    let out = "";
    while (i < chars.length) {
      const ch = chars[i] ?? "";
      if (ch === "\\") {
        const escaped = chars[i + 1];
        if (escaped === void 0)
          fail("a trailing backslash");
        out += escaped;
        i += 2;
      } else if (isNameChar(ch)) {
        out += ch;
        i++;
      } else
        break;
    }
    if (out === "")
      fail(`a name expected at ${i}`);
    return out;
  };
  const attrTest = () => {
    i++;
    skipSpace();
    const attr = asciiLower2(name());
    skipSpace();
    if (chars[i] === "]") {
      i++;
      return { name: attr, op: "exists", value: "" };
    }
    let op;
    const two = (chars[i] ?? "") + (chars[i + 1] ?? "");
    if (["*=", "^=", "$=", "~="].includes(two)) {
      op = two;
      i += 2;
    } else if (chars[i] === "=") {
      op = "=";
      i++;
    } else {
      return fail(`an attribute operator expected at ${i}`);
    }
    skipSpace();
    let value;
    const quote = chars[i];
    if (quote === '"' || quote === "'") {
      i++;
      value = "";
      while (i < chars.length && chars[i] !== quote) {
        if (chars[i] === "\\" && i + 1 < chars.length)
          i++;
        value += chars[i] ?? "";
        i++;
      }
      if (i >= chars.length)
        fail("an unterminated string");
      i++;
    } else {
      value = name();
    }
    skipSpace();
    if (chars[i] !== "]")
      fail(`\`]\` expected at ${i}`);
    i++;
    return { name: attr, op, value };
  };
  const compound = () => {
    let tag;
    const classes = [];
    const ids = [];
    const attrs = [];
    let any = false;
    if (chars[i] === "*") {
      i++;
      any = true;
    } else if (i < chars.length && isNameChar(chars[i] ?? "")) {
      tag = asciiLower2(name());
      any = true;
    }
    for (; ; ) {
      const ch = chars[i];
      if (ch === ".") {
        i++;
        classes.push(name());
      } else if (ch === "#") {
        i++;
        ids.push(name());
      } else if (ch === "[") {
        attrs.push(attrTest());
      } else
        break;
      any = true;
    }
    if (!any)
      fail(`a selector expected at ${i}`);
    return { tag, classes, ids, attrs };
  };
  const alternatives = [];
  let steps = [];
  let combinator;
  skipSpace();
  for (; ; ) {
    steps.push({ compound: compound(), combinator });
    const spaced = skipSpace();
    const ch = chars[i];
    if (ch === void 0)
      break;
    if (ch === ",") {
      i++;
      alternatives.push(steps);
      steps = [];
      combinator = void 0;
      skipSpace();
      continue;
    }
    if (ch === ">") {
      i++;
      skipSpace();
      combinator = "child";
    } else if (spaced) {
      combinator = "descendant";
    } else {
      fail(`unexpected ${JSON.stringify(ch)} at ${i}`);
    }
  }
  alternatives.push(steps);
  return new Selector(alternatives);
}

// dist/stream-copy.js
var STREAM_COPY_COMMAND = "stream_copy";
var HEX_DIGITS = "0123456789abcdef";
async function streamCopyCommitToken(idempotencyKey, stepId, destKey) {
  const encoder = new TextEncoder();
  const parts = [
    encoder.encode(idempotencyKey),
    encoder.encode(stepId || STREAM_COPY_COMMAND),
    encoder.encode(destKey)
  ];
  const total = parts.reduce((sum, part) => sum + part.length, 0) + 2;
  const input = new Uint8Array(total);
  let at = 0;
  parts.forEach((part, index) => {
    if (index > 0)
      at += 1;
    input.set(part, at);
    at += part.length;
  });
  const digest = new Uint8Array(await globalThis.crypto.subtle.digest("SHA-256", input));
  let hex2 = "";
  for (const byte of digest.subarray(0, 16)) {
    hex2 += HEX_DIGITS.charAt(byte >> 4) + HEX_DIGITS.charAt(byte & 15);
  }
  return `sc-${hex2}`;
}
function parseSpec(payloadJson) {
  let value;
  try {
    value = JSON.parse(payloadJson);
  } catch (err) {
    throw PluginError.fromWire("invalid_params", `stream_copy spec: ${err.message}`);
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw PluginError.fromWire("invalid_params", "stream_copy spec: expected an object");
  }
  const { from, to } = value;
  if (typeof from !== "string" || typeof to !== "string") {
    throw PluginError.fromWire("invalid_params", "stream_copy spec: `from` and `to` are strings");
  }
  return { from, to };
}
async function streamCopy(controller) {
  if (controller.signal.aborted) {
    throw PluginError.fromWire("cancelled", "cancelled before stream_copy");
  }
  if (controller.type !== STREAM_COPY_COMMAND) {
    throw PluginError.fromWire("unsupported", `unsupported job command \`${controller.type}\``);
  }
  const spec2 = parseSpec(controller.payloadJson);
  const input = controller.input;
  const output = controller.output;
  if (input === null || output === null) {
    throw PluginError.fromWire("unavailable", "stream_copy needs the job's input and output");
  }
  const token = await streamCopyCommitToken(controller.idempotencyKey, controller.stepId, spec2.to);
  const abort = async () => {
    try {
      await output.abortStage(spec2.to, token);
    } catch {
    }
  };
  await controller.progress(0, "opening source");
  const read = await input.open(spec2.from);
  const options = { commitToken: token, stageOnly: true };
  if (read.meta.contentType !== void 0)
    options.contentType = read.meta.contentType;
  if (read.meta.size > 0)
    options.contentLength = read.meta.size;
  if (read.meta.sha256 !== void 0 && read.meta.sha256.length > 0)
    options.sha256 = read.meta.sha256;
  await controller.progress(10, "staging");
  let bytesWritten;
  try {
    bytesWritten = (await output.put(spec2.to, read.body, options)).bytesWritten;
  } catch (err) {
    await abort();
    throw err;
  }
  if (controller.signal.aborted) {
    await abort();
    throw PluginError.fromWire("cancelled", "cancelled after stage");
  }
  try {
    await controller.progress(90, "committing");
    await output.commit(spec2.to, token);
  } catch (err) {
    await abort();
    throw err;
  }
  await controller.progress(100, "done");
  return { message: `copied ${spec2.from} -> ${spec2.to}`, bytesCopied: bytesWritten };
}

// dist/object-store.js
var NO_FEED_CURSOR = "none";
var STAGE_FOLDER = ".bookclerk-stage";
var MAX_HOST_KEY_BYTES = 1024;
var MAX_OBJECT_KEY_BYTES = 1024;
var MAX_KEPT_EXTENSION_BYTES = 16;
var ENCODER2 = new TextEncoder();
function utf8Length(text2) {
  return ENCODER2.encode(text2).length;
}
function isControl(char) {
  const code = char.codePointAt(0) ?? 0;
  return code < 32 || code >= 127 && code <= 159;
}
function parseHostKey(key) {
  if (key.length === 0)
    throw PluginError.fromWire("invalid_params", "empty host key");
  const bytes = utf8Length(key);
  if (bytes > MAX_HOST_KEY_BYTES) {
    throw PluginError.fromWire("invalid_params", `host key is ${bytes} bytes, more than ${MAX_HOST_KEY_BYTES}`);
  }
  for (const segment of key.split("/")) {
    if (segment === "" || segment === "." || segment === "..") {
      throw PluginError.fromWire("invalid_params", `host key segment ${JSON.stringify(segment)} is empty or a dot segment`);
    }
    for (const char of segment) {
      if (char === "\\" || isControl(char)) {
        throw PluginError.fromWire("invalid_params", `host key segment ${JSON.stringify(segment)} holds a backslash or a control character`);
      }
    }
  }
  return key;
}
var OBJECT_STORE_AVOIDED = /* @__PURE__ */ new Map([
  ["{", "_"],
  ["}", "_"],
  ["^", "_"],
  ["%", "_"],
  ["`", "_"],
  ['"', "'"],
  ["<", "("],
  [">", ")"],
  ["[", "("],
  ["]", ")"],
  ["#", "_"],
  ["|", "_"],
  ["~", "_"]
]);
function keptExtension(segment) {
  const dot = segment.lastIndexOf(".");
  if (dot <= 0)
    return null;
  const ext = segment.slice(dot);
  return utf8Length(ext) <= MAX_KEPT_EXTENSION_BYTES ? ext : null;
}
function cut(text2, limit) {
  let used = 0;
  let out = "";
  for (const char of text2) {
    used += utf8Length(char);
    if (used > limit)
      break;
    out += char;
  }
  let end = out.length;
  while (end > 0 && (out[end - 1] === "." || out[end - 1] === " "))
    end -= 1;
  const trimmed = out.slice(0, end);
  if (trimmed.length > 0)
    return trimmed;
  for (const char of text2)
    return char;
  return "";
}
function shortenKeepingExtension(segment, limit) {
  if (utf8Length(segment) <= limit)
    return segment;
  const ext = keptExtension(segment);
  if (ext !== null && utf8Length(ext) < limit) {
    const stem = segment.slice(0, segment.length - ext.length);
    return `${cut(stem, limit - utf8Length(ext))}${ext}`;
  }
  return cut(segment, limit);
}
function fitTotal(segments, budget) {
  const total = () => segments.reduce((sum, segment) => sum + utf8Length(segment), 0) + Math.max(segments.length - 1, 0);
  const lastAt = segments.length - 1;
  let over = Math.max(total() - budget, 0);
  if (over === 0)
    return;
  const last = segments[lastAt];
  if (last !== void 0) {
    const ext = keptExtension(last);
    const floor = ext === null ? 1 : utf8Length(ext) + 1;
    segments[lastAt] = shortenKeepingExtension(last, Math.max(utf8Length(last) - over, floor));
  }
  while (total() > budget) {
    let index = -1;
    let longest = 0;
    for (let i = 0; i < lastAt; i++) {
      const length = utf8Length(segments[i] ?? "");
      if (length >= longest) {
        longest = length;
        index = i;
      }
    }
    if (index < 0 || longest <= 1)
      break;
    over = total() - budget;
    segments[index] = cut(segments[index] ?? "", Math.max(longest - over, 1));
  }
  over = Math.max(total() - budget, 0);
  const final = segments[lastAt];
  if (over > 0 && final !== void 0) {
    segments[lastAt] = shortenKeepingExtension(final, Math.max(utf8Length(final) - over, 1));
  }
}
function translateForObjectStore(key, prefixBytes) {
  const segments = key.split("/").map((segment) => {
    let out = "";
    for (const char of segment)
      out += OBJECT_STORE_AVOIDED.get(char) ?? char;
    return out;
  });
  fitTotal(segments, Math.max(MAX_OBJECT_KEY_BYTES - prefixBytes, 0));
  return segments.join("/");
}
function checkByteRange(range, size) {
  if (range === void 0)
    return void 0;
  const { offset, length } = range;
  if (!Number.isSafeInteger(offset) || offset < 0) {
    throw PluginError.fromWire("invalid_params", "byte range offset is not a whole number");
  }
  if (length !== void 0) {
    if (length === 0) {
      throw PluginError.fromWire("invalid_params", "byte range length 0 is ambiguous; omit length to read through EOF");
    }
    if (!Number.isSafeInteger(length) || length < 0 || !Number.isSafeInteger(offset + length)) {
      throw PluginError.fromWire("invalid_params", "byte range offset + length overflows");
    }
    if (size !== void 0 && offset + length > size) {
      throw PluginError.fromWire("invalid_params", `byte range ${offset + length} extends past object size ${size}`);
    }
  }
  if (size !== void 0 && offset > size) {
    throw PluginError.fromWire("invalid_params", `byte range offset ${offset} is past object size ${size}`);
  }
  return range;
}
function clampPageLimit(limit) {
  const requested = limit === void 0 || limit === 0 ? MAX_LIST_PAGE : limit;
  return Math.min(Math.max(Math.trunc(requested), 1), MAX_LIST_PAGE);
}
var STAGE_DIGEST_MARK = "~sha256-";
async function stageKey(token, key, prefixBytes = 0) {
  const t = token ?? "";
  if (t === "" || t.includes("/") || t.includes("\\") || t.includes("..") || t.includes("\0")) {
    throw PluginError.fromWire("invalid_params", "commit_token must be a non-empty identifier without path separators");
  }
  if (key === "")
    throw PluginError.fromWire("invalid_params", "object key required");
  const plain = `${STAGE_FOLDER}/${t}/${key}`;
  if (utf8Length(plain) + prefixBytes <= MAX_OBJECT_KEY_BYTES)
    return plain;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", ENCODER2.encode(key)));
  const hex2 = Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
  const bounded = `${STAGE_FOLDER}/${t}/${STAGE_DIGEST_MARK}${hex2}`;
  if (utf8Length(bounded) + prefixBytes > MAX_OBJECT_KEY_BYTES) {
    throw PluginError.fromWire("invalid_params", `the store's key prefix (${prefixBytes} bytes) leaves no room for a staging key`);
  }
  return bounded;
}
function writeCondition(options) {
  if (options.ifMatch !== void 0 && options.ifNoneMatch === true) {
    throw PluginError.fromWire("invalid_params", "a write takes ifMatch or ifNoneMatch, not both");
  }
  const condition = options.ifMatch !== void 0 ? { kind: "ifMatch", etag: options.ifMatch } : options.ifNoneMatch === true ? { kind: "ifNoneMatch" } : null;
  if (condition !== null && options.stageOnly === true) {
    throw PluginError.fromWire("invalid_params", "a conditional write cannot be staged");
  }
  return condition;
}
function requireBatch(length, op) {
  if (length > MAX_BATCH_KEYS) {
    throw PluginError.fromWire("invalid_params", `${op} takes at most ${MAX_BATCH_KEYS} keys`);
  }
}
function normalizedPrefix(prefix) {
  const parts = prefix.split(/[/\\]/u).filter((part) => part !== "" && part !== ".");
  let out = parts.join("/");
  if ((prefix.endsWith("/") || prefix.endsWith("\\")) && out !== "")
    out += "/";
  return out;
}
function requireDisjointPrefixes(from, to) {
  const a = normalizedPrefix(from);
  const b = normalizedPrefix(to);
  if (a === "")
    throw PluginError.fromWire("invalid_params", "a prefix move needs a non-empty source prefix");
  if (b.startsWith(a) || a.startsWith(b)) {
    throw PluginError.fromWire("invalid_params", `target prefix ${to} overlaps source prefix ${from}`);
  }
}
function outcomeError(err) {
  if (err instanceof PluginError)
    return { code: err.code, message: err.message };
  return { code: "internal", message: err instanceof Error ? err.message : String(err) };
}
function sameObject(before, after) {
  if (before.etag !== void 0 && after.etag !== void 0)
    return before.etag === after.etag;
  return before.size === after.size && before.modifiedAtMs !== void 0 && before.modifiedAtMs === after.modifiedAtMs;
}
function metadataOf(object) {
  const { commitToken: _commitToken, ...metadata } = object;
  return metadata;
}
var ObjectStoreDestination = class {
  /** The backend. */
  store;
  /** The change feed, when the plugin has one. */
  feed;
  /**
   * Wraps a backend.
   *
   * @param store - The backend.
   * @param feed - The change feed, or `null` for none (the host lists).
   */
  constructor(store, feed = null) {
    this.store = store;
    this.feed = feed;
  }
  /**
   * The `rpcFeatures` this destination supports natively, for `describe()`.
   *
   * @param store - The backend with its supported write and deletion conditions.
   * @param options - `changes: true` when the plugin serves a feed (even one
   *   that may be off; a page from a feed that is off says so).
   * @returns Feature names.
   */
  static features(store, options = {}) {
    const out = ["storage.copy", "storage.translateKeys"];
    if (store.conditionalWrites === "atomic")
      out.push("storage.conditionalWrite");
    if (store.conditionalWrites === "checked")
      out.push("storage.checkedWrite");
    if (typeof store.deleteIfMatch === "function")
      out.push("storage.deleteIfMatch");
    if (options.changes === true)
      out.push("storage.changes");
    return out;
  }
  /**
   * Metadata without a body.
   *
   * @param key - Object key.
   * @returns The metadata, or `null` when missing.
   */
  async head(key) {
    const found = await this.store.head(key);
    return found === null ? null : metadataOf(found);
  }
  /**
   * One page of keys.
   *
   * @param options - Prefix, cursor and limit.
   * @returns The page (the listing hints are not applied).
   */
  async list(options) {
    const page = await this.store.list(options.prefix ?? "", options.cursor, clampPageLimit(options.limit));
    const out = {
      objects: page.objects,
      signaturesIncluded: false,
      modifiedSinceApplied: false
    };
    if (page.nextCursor !== void 0)
      out.nextCursor = page.nextCursor;
    return out;
  }
  /**
   * Streamed read.
   *
   * @param key - Object key.
   * @param options - Optional byte range.
   * @returns Metadata and body.
   */
  async get(key, options) {
    const { object, body } = await this.store.get(key, checkByteRange(options?.range));
    return { meta: metadataOf(object), body };
  }
  /**
   * Streamed write: plain, conditional, or staged under a commit token.
   *
   * @param key - Object key.
   * @param body - The bytes.
   * @param options - Type, length, checksum, token, stage and condition.
   * @returns What was written; the etag is the commit token when one is set.
   */
  async put(key, body, options = {}) {
    let condition;
    let target;
    try {
      condition = writeCondition(options);
      target = options.stageOnly === true ? await stageKey(options.commitToken, key, this.store.prefixBytes) : key;
      if (options.sha256 !== void 0 && options.sha256.length !== 0 && options.sha256.length !== 32) {
        throw PluginError.fromWire("internal", `integrity: sha256 must be 32 bytes, got ${options.sha256.length}`);
      }
    } catch (err) {
      await body.cancel().catch(() => void 0);
      throw err;
    }
    const write = {};
    if (options.contentType !== void 0)
      write.contentType = options.contentType;
    if (options.contentLength !== void 0)
      write.contentLength = options.contentLength;
    if (options.sha256 !== void 0 && options.sha256.length === 32)
      write.sha256 = options.sha256;
    if (options.commitToken !== void 0)
      write.commitToken = options.commitToken;
    const written = condition === null ? await this.store.put(target, body, write) : await this.putConditional(target, body, write, condition);
    const out = { key, bytesWritten: written.bytesWritten };
    const etag = options.commitToken ?? written.etag;
    if (etag !== void 0)
      out.etag = etag;
    if (written.sha256 !== void 0)
      out.sha256 = written.sha256;
    if (written.conditionCheckedFirst === true)
      out.conditionCheckedFirst = true;
    return out;
  }
  /**
   * A conditional write through the backend's own, or a probe first.
   *
   * @param key - Object key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and token.
   * @param condition - The precondition.
   * @returns What was written.
   */
  async putConditional(key, body, write, condition) {
    if (this.store.conditionalWrites !== void 0 && this.store.putConditional !== void 0) {
      return this.store.putConditional(key, body, write, condition);
    }
    const current = await this.store.head(key);
    if (condition.kind === "ifNoneMatch" && current !== null) {
      await body.cancel();
      throw PluginError.fromWire("conflict", `${key} already exists`);
    }
    if (condition.kind === "ifMatch" && current?.etag !== condition.etag) {
      await body.cancel();
      throw PluginError.fromWire("conflict", `${key} changed since it was read`);
    }
    return { ...await this.store.put(key, body, write), conditionCheckedFirst: true };
  }
  /**
   * Copy within the destination.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @returns Bytes copied.
   */
  async copy(from, to) {
    return { bytesCopied: await this.store.copy(from, to) };
  }
  /**
   * Remove an object.
   *
   * @param key - Object key.
   * @returns Resolves once it is gone.
   */
  async delete(key) {
    await this.store.delete(key);
  }
  /**
   * Deletes precisely the requested source identity.
   * @param key - Object key.
   * @param etag - Identity returned by the backend.
   * @returns Resolves when the provider has removed the listed identity.
   */
  async deleteIfMatch(key, etag) {
    if (etag.length === 0)
      throw PluginError.fromWire("invalid_params", "missing object identity");
    if (typeof this.store.deleteIfMatch !== "function") {
      throw PluginError.fromWire("unsupported", "deleteIfMatch");
    }
    await this.store.deleteIfMatch(key, etag);
  }
  /**
   * Publish a staged write. Committing again after the stage is gone
   * succeeds when the object carries the same commit token.
   *
   * @param key - Object key.
   * @param commitToken - The stage's token.
   * @returns The published object.
   */
  async commit(key, commitToken) {
    const staged = await stageKey(commitToken, key, this.store.prefixBytes);
    const stage = await this.store.head(staged);
    let current = await this.store.head(key);
    let published;
    if (current !== null && current.commitToken === commitToken) {
      const digest = stage?.sha256;
      if (digest !== void 0 && current.sha256 === void 0 && stage?.size === current.size && this.store.repairPublishedDigest !== void 0) {
        await this.store.repairPublishedDigest(current, digest);
        current = { ...current, sha256: digest };
      }
      const actual = current.sha256;
      const matchesDigest = digest === void 0 || actual?.length === digest.length && digest.every((byte, index) => byte === actual[index]);
      if (stage !== null && (current.size !== stage.size || !matchesDigest)) {
        throw PluginError.fromWire("conflict", "published object differs from the staged commit");
      }
      published = current;
    } else if (stage !== null) {
      await this.store.copy(staged, key);
      published = stage;
    } else {
      throw PluginError.fromWire("not_found", `staged object missing and \`${key}\` is not commit ${commitToken}`);
    }
    if (stage !== null) {
      try {
        await this.store.delete(staged);
      } catch {
      }
    }
    const out = { key, bytesWritten: published.size, etag: commitToken };
    if (published.sha256 !== void 0)
      out.sha256 = published.sha256;
    return out;
  }
  /**
   * Discard a staged write; a missing stage is not an error.
   *
   * @param key - Object key.
   * @param commitToken - The stage's token.
   * @returns Resolves once it is gone.
   */
  async abortStage(key, commitToken) {
    const staged = await stageKey(commitToken, key, this.store.prefixBytes);
    try {
      await this.store.delete(staged);
    } catch (err) {
      if (!(err instanceof PluginError && err.code === "not_found"))
        throw err;
    }
  }
  /**
   * Copies `source` to `to` through the plugin.
   *
   * @param source - The source object.
   * @param to - Target key.
   * @param condition - A precondition on the target.
   * @param expected - Required identity of the opened source stream.
   */
  async copyStreamed(source, to, condition, expected) {
    const { object, body } = await this.store.get(source.key, void 0);
    if (expected !== void 0 && object.etag !== expected) {
      await body.cancel();
      throw PluginError.fromWire("conflict", `${source.key} changed before opening its body`);
    }
    const write = { contentLength: object.size };
    if (object.contentType !== void 0)
      write.contentType = object.contentType;
    if (object.sha256 !== void 0)
      write.sha256 = object.sha256;
    if (condition === null)
      await this.store.put(to, body, write);
    else
      await this.putConditional(to, body, write, condition);
  }
  /**
   * Moves one object: a copy, a check that it landed whole, then removing
   * the source only while it is unchanged.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @param options - Overwrite rule and source precondition.
   * @returns How the move was done.
   */
  async move(from, to, options = {}) {
    const { ifSourceMatch, noOverwrite } = options;
    const expected = ifSourceMatch === "" ? void 0 : ifSourceMatch;
    const source = await this.store.head(from);
    if (source === null) {
      if (from !== to && await this.store.head(to) !== null)
        return { atomic: false, alreadyMoved: true };
      throw PluginError.fromWire("not_found", from);
    }
    if (expected !== void 0 && source.etag !== expected) {
      throw PluginError.fromWire("conflict", `${from} changed since it was read`);
    }
    if (from === to)
      return { atomic: true, alreadyMoved: false };
    if (expected !== void 0 && typeof this.store.deleteIfMatch !== "function") {
      throw PluginError.fromWire("unsupported", "cannot enforce the source identity of this move");
    }
    if (noOverwrite === true && this.store.conditionalWrites !== void 0) {
      await this.copyStreamed(source, to, { kind: "ifNoneMatch" }, expected);
    } else {
      if (noOverwrite === true && await this.store.head(to) !== null) {
        throw PluginError.fromWire("conflict", `${to} already exists`);
      }
      if (this.store.serverCopy && expected === void 0)
        await this.store.copy(from, to);
      else
        await this.copyStreamed(source, to, null, expected);
    }
    const copied = await this.store.head(to);
    if (copied === null || copied.size !== source.size) {
      throw PluginError.fromWire("internal", `integrity: ${to} does not match ${from} after the copy; the source was kept`);
    }
    if (expected !== void 0) {
      await this.deleteIfMatch(from, expected);
      return { atomic: false, alreadyMoved: false };
    }
    const now = await this.store.head(from);
    if (now !== null) {
      if (!sameObject(source, now)) {
        throw PluginError.fromWire("conflict", `${from} changed while it was copied to ${to}; the source was kept`);
      }
      await this.store.delete(from);
    }
    return { atomic: false, alreadyMoved: false };
  }
  /**
   * Moves pairs, or one page of objects under a prefix.
   *
   * @param request - Pairs or prefix, cursor, limit and options.
   * @returns Per-key outcomes and the continuation.
   */
  async moveMany(request) {
    const options = {};
    if (request.options?.noOverwrite !== void 0)
      options.noOverwrite = request.options.noOverwrite;
    const target = request.target;
    if (target.kind === "pairs") {
      if (target.value.length > MAX_BATCH_KEYS) {
        throw PluginError.fromWire("invalid_params", `moveMany takes at most ${MAX_BATCH_KEYS} pairs`);
      }
      return this.movePairs(target.value, options);
    }
    const { from, to } = target.value;
    requireDisjointPrefixes(from, to);
    const limit = Math.min(Math.max(request.limit ?? 1, 1), MAX_BATCH_KEYS);
    const page = await this.store.list(from, request.cursor, limit);
    const pairs = page.objects.filter((object) => object.key.startsWith(from)).map((object) => ({ from: object.key, to: `${to}${object.key.slice(from.length)}` }));
    const moved = await this.movePairs(pairs, options);
    const out = {
      results: moved.results,
      atomic: false,
      objectsMoved: moved.objectsMoved ?? 0
    };
    if (page.nextCursor !== void 0)
      out.nextCursor = page.nextCursor;
    return out;
  }
  /**
   * Moves each pair in order, recording each outcome.
   *
   * @param pairs - Source and target keys.
   * @param options - The overwrite rule.
   * @returns The outcomes.
   */
  async movePairs(pairs, options) {
    const page = { results: [], atomic: true, objectsMoved: 0 };
    for (const pair of pairs) {
      try {
        const moved = await this.move(pair.from, pair.to, options);
        page.atomic = page.atomic === true && moved.atomic;
        page.objectsMoved = (page.objectsMoved ?? 0) + 1;
        page.results.push({ key: pair.from });
      } catch (err) {
        page.results.push({ key: pair.from, error: outcomeError(err) });
      }
    }
    return page;
  }
  /**
   * Removes up to {@link MAX_BATCH_KEYS} objects.
   *
   * @param keys - Object keys.
   * @returns One outcome per key.
   */
  async deleteMany(keys) {
    requireBatch(keys.length, "deleteMany");
    const out = [];
    for (const key of keys) {
      try {
        await this.store.delete(key);
        out.push({ key });
      } catch (err) {
        out.push({ key, error: outcomeError(err) });
      }
    }
    return out;
  }
  /**
   * Probes up to {@link MAX_BATCH_KEYS} objects.
   *
   * @param keys - Object keys.
   * @returns One entry per key; `null` when missing.
   */
  async headMany(keys) {
    requireBatch(keys.length, "headMany");
    const out = [];
    for (const key of keys)
      out.push(await this.head(key));
    return out;
  }
  /**
   * Translates host keys into object-store keys.
   *
   * @param keys - Host keys.
   * @returns One translated key per host key.
   */
  translateKeys(keys) {
    try {
      requireBatch(keys.length, "translateKeys");
      return Promise.resolve(keys.map((key) => translateForObjectStore(parseHostKey(key), this.store.prefixBytes)));
    } catch (err) {
      return Promise.reject(err);
    }
  }
  /**
   * One page of the change feed, or the "no feed" page (`feedOff`, so the
   * host lists on its schedule) when there is none or it is off.
   *
   * @param request - Cursor and limit.
   * @returns The page.
   */
  async changes(request) {
    const cursor = request.cursor === NO_FEED_CURSOR ? void 0 : request.cursor;
    const page = this.feed === null ? null : await this.feed.changes(cursor, request.limit ?? 0);
    return page ?? { changes: [], cursor: NO_FEED_CURSOR, more: false, complete: false, feedOff: true };
  }
};

// dist/queue-feed.js
var CURSOR_TAG = "q1";
var RECEIVE_BATCH = 10;
var MAX_PENDING_PAGES = 64;
var MAX_PAGE = 256;
var QUEUE_LEASE_MS = Math.min(12 * 60 * 60 * 1e3, MAX_WEBHOOK_VISIBILITY_MS);
function webhookQueue(webhooks, name) {
  const settle = async (acks, retries) => {
    if (acks.length === 0 && retries.length === 0)
      return;
    await webhooks.ack(name, { acks, retries });
  };
  return {
    async receive(max) {
      const batchSize = Math.min(Math.max(max, 1), MAX_WEBHOOK_PULL_BATCH);
      const page = await webhooks.pull(name, { batchSize, visibilityTimeoutMs: QUEUE_LEASE_MS });
      return {
        messages: page.messages.map((message) => ({
          body: message.body,
          receipt: message.leaseId
        })),
        missed: page.missed
      };
    },
    delete: (receipts) => settle(receipts, []),
    release: (receipts) => settle([], receipts)
  };
}
function freshState() {
  return {
    feed: crypto.randomUUID().replaceAll("-", ""),
    nextSeq: 1,
    pending: [],
    receiving: false,
    gapAt: null
  };
}
function readState(value) {
  if (typeof value !== "object" || value === null)
    return null;
  const v = value;
  const pending2 = v["pending"];
  if (typeof v["feed"] !== "string" || v["feed"] === "" || !Number.isSafeInteger(v["nextSeq"]) || !Array.isArray(pending2)) {
    return null;
  }
  const pages = [];
  for (const page of pending2) {
    if (typeof page !== "object" || page === null)
      return null;
    const p = page;
    const receipts = p["receipts"];
    if (!Number.isSafeInteger(p["seq"]) || !Array.isArray(receipts))
      return null;
    if (!receipts.every((receipt) => typeof receipt === "string"))
      return null;
    pages.push({ seq: p["seq"], receipts });
  }
  const gapAt = v["gapAt"];
  return {
    feed: v["feed"],
    nextSeq: v["nextSeq"],
    pending: pages,
    receiving: v["receiving"] === true,
    gapAt: Number.isSafeInteger(gapAt) ? gapAt : null
  };
}
function parseQueueCursor(cursor) {
  const invalid = () => PluginError.fromWire("invalid_cursor", "not a notification-queue cursor");
  const first = cursor.indexOf(".");
  const second = first < 0 ? -1 : cursor.indexOf(".", first + 1);
  if (first < 0 || second < 0 || cursor.slice(0, first) !== CURSOR_TAG)
    throw invalid();
  const feed = cursor.slice(first + 1, second);
  const digits = cursor.slice(second + 1);
  if (feed === "" || !/^\+?[0-9]+$/u.test(digits))
    throw invalid();
  const seq = Number(digits);
  if (!Number.isSafeInteger(seq))
    throw invalid();
  return { feed, seq };
}
function sequencerCompare(a, b) {
  const width = Math.max(a.length, b.length);
  const x = a.padStart(width, "0").toUpperCase();
  const y = b.padStart(width, "0").toUpperCase();
  return x < y ? -1 : x > y ? 1 : 0;
}
function orderChanges(events) {
  events.sort((a, b) => {
    if (a.time === b.time)
      return 0;
    if (a.time === null)
      return -1;
    if (b.time === null)
      return 1;
    return a.time < b.time ? -1 : 1;
  });
  const byKey = /* @__PURE__ */ new Map();
  events.forEach((event, at) => {
    if (event.sequencer === null)
      return;
    const slots = byKey.get(event.change.key) ?? [];
    slots.push(at);
    byKey.set(event.change.key, slots);
  });
  for (const slots of byKey.values()) {
    if (slots.length < 2)
      continue;
    const group = slots.map((at) => events[at]);
    group.sort((a, b) => sequencerCompare(a.sequencer ?? "", b.sequencer ?? ""));
    slots.forEach((at, i) => {
      events[at] = group[i];
    });
  }
}
var LOCKS = /* @__PURE__ */ new Map();
async function locked(key, work) {
  const before = LOCKS.get(key) ?? Promise.resolve();
  const run = before.then(work, work);
  const settled = run.then(() => void 0, () => void 0);
  LOCKS.set(key, settled);
  try {
    return await run;
  } finally {
    if (LOCKS.get(key) === settled)
      LOCKS.delete(key);
  }
}
var QueueFeed = class {
  /** The options. */
  #options;
  /**
   * Creates the feed; nothing is read until the first page.
   *
   * @param options - Queue, parser and state storage.
   */
  constructor(options) {
    this.#options = options;
  }
  /**
   * Loads the saved state, or a fresh one.
   *
   * @returns The state.
   */
  async #load() {
    const text2 = await this.#options.kv.get(this.#options.stateKey);
    let stored = null;
    if (text2 !== null) {
      try {
        stored = JSON.parse(text2);
      } catch {
        stored = null;
      }
    }
    return readState(stored) ?? freshState();
  }
  /**
   * Saves the state.
   *
   * @param state - The state.
   * @returns Resolves once stored.
   */
  async #persist(state) {
    await this.#options.kv.put(this.#options.stateKey, JSON.stringify(state));
  }
  /**
   * Releases `receipts`, a batch at a time.
   *
   * @param receipts - Leases to release.
   * @returns Whether every release went through.
   */
  async #releaseAll(receipts) {
    let released = true;
    for (let at = 0; at < receipts.length; at += RECEIVE_BATCH) {
      try {
        await this.#options.queue.release(receipts.slice(at, at + RECEIVE_BATCH));
      } catch {
        released = false;
      }
    }
    return released;
  }
  /**
   * Acknowledges pending pages up to `seq` and releases the rest.
   *
   * @param state - The state, changed in place and saved.
   * @param seq - The last page the host confirmed.
   * @returns Whether every release went through.
   */
  async #settle(state, seq) {
    if (state.pending.length === 0)
      return true;
    const read = state.pending.filter((page) => page.seq <= seq).flatMap((page) => page.receipts);
    const later = state.pending.filter((page) => page.seq > seq).flatMap((page) => page.receipts);
    for (let at = 0; at < read.length; at += RECEIVE_BATCH) {
      await this.#options.queue.delete(read.slice(at, at + RECEIVE_BATCH));
    }
    const released = await this.#releaseAll(later);
    state.pending = [];
    state.receiving = state.receiving || !released;
    await this.#persist(state);
    return released;
  }
  /**
   * Records a page and builds its cursor.
   *
   * @param state - The state, replaced on success.
   * @param events - The page's changes.
   * @param receipts - Leases of the messages it carried.
   * @param more - Whether more changes are ready.
   * @param complete - Whether the page may have missed nothing.
   * @returns The page.
   */
  async #handOut(state, events, receipts, more, complete) {
    const seq = state.nextSeq;
    const next = {
      ...state,
      pending: [...state.pending],
      nextSeq: seq + 1,
      receiving: false,
      gapAt: complete ? state.gapAt : seq
    };
    if (receipts.length > 0) {
      next.pending.push({ seq, receipts });
      while (next.pending.length > MAX_PENDING_PAGES)
        next.pending.shift();
    }
    try {
      await this.#persist(next);
    } catch (err) {
      await this.#releaseAll(receipts);
      throw err;
    }
    Object.assign(state, next);
    return {
      changes: events.map((event) => event.change),
      cursor: `${CURSOR_TAG}.${next.feed}.${seq}`,
      more,
      complete
    };
  }
  /**
   * One page of changes after `cursor`.
   *
   * Without a cursor of this feed the caller starts over: everything handed
   * out before is released and the page is only the current position (the
   * host lists). Otherwise pages up to the cursor are acknowledged and the
   * page holds the next messages' changes.
   *
   * @param cursor - The previous page's cursor, or `undefined`.
   * @param limit - Requested changes (0 for the most, 256).
   * @returns The page.
   * @throws {PluginError} `invalid_cursor` for a cursor that is not this
   *   feed's or is ahead of it; the queue's or KV's own errors.
   */
  changes(cursor, limit) {
    return locked(this.#options.stateKey, () => this.#changes(cursor, limit));
  }
  /**
   * {@link QueueFeed.changes} under the lock.
   *
   * @param cursor - The previous page's cursor, or `undefined`.
   * @param limitAsked - Requested changes.
   * @returns The page.
   */
  async #changes(cursor, limitAsked) {
    const limit = limitAsked === 0 ? MAX_PAGE : Math.min(Math.max(limitAsked, 1), MAX_PAGE);
    const state = await this.#load();
    let readUpTo = null;
    if (cursor !== void 0) {
      const { feed, seq } = parseQueueCursor(cursor);
      if (feed === state.feed && seq >= state.nextSeq) {
        throw PluginError.fromWire("invalid_cursor", "queue cursor is ahead of the feed");
      }
      if (feed === state.feed)
        readUpTo = seq;
    }
    if (readUpTo === null) {
      await this.#settle(state, 0);
      return this.#handOut(state, [], [], false, false);
    }
    let complete = await this.#settle(state, readUpTo) && !state.receiving;
    if (state.gapAt !== null) {
      if (readUpTo < state.gapAt)
        complete = false;
      else
        state.gapAt = null;
    }
    state.receiving = true;
    await this.#persist(state);
    const events = [];
    const receipts = [];
    let full = false;
    let taken = 0;
    while (events.length < limit) {
      if (taken >= limit) {
        full = true;
        break;
      }
      const want = Math.min(limit - Math.max(events.length, taken), RECEIVE_BATCH);
      let received;
      try {
        received = await this.#options.queue.receive(want);
      } catch (err) {
        await this.#releaseAll(receipts);
        throw err;
      }
      complete = complete && !received.missed;
      taken += received.messages.length;
      const overflow = [];
      for (const message of received.messages) {
        let parsed;
        try {
          parsed = this.#options.parse(message.body);
        } catch {
          receipts.push(message.receipt);
          complete = false;
          continue;
        }
        if (events.length + parsed.length <= limit) {
          events.push(...parsed);
          receipts.push(message.receipt);
        } else if (events.length === 0) {
          events.push(...parsed.slice(0, limit));
          receipts.push(message.receipt);
          complete = false;
        } else {
          overflow.push(message.receipt);
        }
      }
      if (overflow.length > 0) {
        complete = await this.#releaseAll(overflow) && complete;
        full = true;
        break;
      }
      if (received.messages.length === 0)
        break;
      if (events.length >= limit)
        full = true;
    }
    orderChanges(events);
    return this.#handOut(state, events, receipts, full, complete);
  }
};

// dist/workerd.js
var connect = createConnect(workersConnect);
export {
  AdapterDatabaseSession,
  AiEntrypoint,
  BookclerkEntrypoint,
  CliEntrypoint,
  DEFAULT_ENTITY_PAGE,
  DEFAULT_PREFERRED_LANGUAGE,
  DatabaseAdapterEntrypoint,
  Destination,
  ENTRYPOINT_BINDINGS,
  ENTRYPOINT_CLASSES,
  EventBatch,
  EventMessage,
  ExecuteStreamDecoder,
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_CHANGES,
  FEATURE_STORAGE_CHECKED_WRITE,
  FEATURE_STORAGE_CONDITIONAL_WRITE,
  FEATURE_STORAGE_CONDITIONED_MOVE,
  FEATURE_STORAGE_COPY,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STORAGE_DELETE_MANY,
  FEATURE_STORAGE_HEAD_MANY,
  FEATURE_STORAGE_MOVE,
  FEATURE_STORAGE_MOVE_MANY,
  FEATURE_STREAMS,
  FETCH_STREAM_TTL_MS,
  GUEST_READ_ONLY_REPLAY_PAYLOAD,
  GUEST_RECEIPT_CLAIM_LOST,
  GUEST_RECEIPT_PRIOR_INDEX,
  GUEST_RECEIPT_RESULT_LOST,
  GUEST_RECEIPT_STUB_SUFFIX,
  GUEST_RECEIPT_WRAP_PREFIX,
  GUEST_REPLAY_PAYLOAD_MAX_BYTES,
  HOST_MIN_STATEMENTS,
  HtmlElement,
  IngressEntrypoint,
  InvokeError,
  JobController,
  MAX_BATCH_KEYS,
  MAX_CHANGES_CURSOR_BYTES,
  MAX_CHANGES_PAGE,
  MAX_CHECKPOINT_BYTES,
  MAX_ENTITY_PAGE,
  MAX_EVENT_PAYLOAD_BYTES,
  MAX_HOST_KEY_BYTES,
  MAX_LIST_PAGE,
  MAX_OBJECT_KEY_BYTES,
  MAX_OBSERVABILITY_BATCH_BYTES,
  MAX_OBSERVABILITY_MESSAGE_BYTES,
  MAX_OBSERVABILITY_RETRY_AFTER_MS,
  MAX_PENDING_FETCH_STREAMS,
  MAX_PERSONAL_STATE_BATCH,
  MAX_PLUGIN_MIGRATION_OPS,
  MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES,
  MAX_PLUGIN_MIGRATION_TOTAL_OPS,
  MAX_REVIEW_TEXT_BYTES,
  MAX_REVIEW_TITLE_BYTES,
  MAX_SCALAR_BYTES,
  MAX_STREAM_WINDOW_BYTES,
  MAX_TAIL_ITEM_LOGS,
  MAX_TCP_FRAME_PAYLOAD,
  MAX_TLS_FAILURE_REASON_BYTES,
  MAX_WRITE_KEY_BYTES,
  METRICS_WRITE_CHUNK_BYTES,
  MediaDownloadEntrypoint,
  MetadataEntrypoint,
  MetadataFilesEntrypoint,
  NAME_SEPARATOR,
  NO_FEED_CURSOR,
  NamedEntrypoint,
  NotifierEntrypoint,
  OBSERVABILITY_DATA_POINT_EVENT,
  OTLP_JSON_CONTENT_TYPE,
  OTLP_PROTOBUF_CONTENT_TYPE,
  ObjectStoreDestination,
  ObservabilityDestinationEntrypoint,
  OidcEntrypoint,
  PLUGIN_MIGRATION_APPLY_OVERHEAD,
  PRODUCT_API_VERSION,
  PluginError,
  ProgressSink,
  ProvisioningEntrypoint,
  QUEUE_LEASE_MS,
  QueueBatch,
  QueueFeed,
  QueueMessage,
  RelayFrameDecoder,
  RemoteLibraryEntrypoint,
  SCAN_DELTA_RETENTION_SECONDS,
  SCAN_STATE_BINDING,
  STAGE_FOLDER,
  STARTTLS_HOST_SUFFIX,
  STREAM_COPY_COMMAND,
  STREAM_FRAME_TARGET_BYTES,
  SYSLOG_DEFAULT_MAX_BYTES,
  SYSLOG_DEFAULT_SD_ID,
  SYSLOG_MIN_MAX_BYTES,
  ScanDelta,
  Selector,
  Source,
  StorageEntrypoint,
  StorefrontEntrypoint,
  TAIL_HOST_SCRIPT_NAME,
  TRIGGER_FAMILIES,
  WriteChunksError,
  abridgementFromFlag,
  allowedEntrypointFamilies,
  bodyText,
  canonicalExecuteRequestHash,
  checkByteRange,
  chunkIndexes,
  clampPageLimit,
  cliArgs,
  collectExecuteStream,
  connect,
  createConnect,
  createDatabaseBinding,
  credit,
  creditsFromDisplay,
  creditsFromNames,
  dataMigrationOp,
  decodeDbValue,
  decodeExecuteRequest,
  decodeExecuteResultReply,
  decodeExecuteStream,
  decodeExtensibleConfig,
  decodeHtmlEntities,
  dispatchInvoke,
  encodeDataFrames,
  encodeDbValue,
  encodeExecuteRequest,
  encodeExecuteResultReply,
  encodeExecuteStream,
  encodeStartTlsFrame,
  entityPageWindow,
  epochSeconds,
  eventBatchResults,
  executeAdapterBatch,
  executeAdapterBatchStreamed,
  executeReplyToD1Results,
  executeStreamLimits,
  fetchResume,
  fromBridgeJson,
  gelfFieldName,
  gelfMessage,
  guestBatchIsReadOnly,
  guestReceiptFinalizeStatements,
  guestReplayPayload,
  gzip,
  hecBody,
  hecEvents,
  identifier,
  invocationOf,
  isValidFetchKey,
  jobOutcomeFor,
  jsonPayload,
  languageRank,
  levelName,
  lokiLabelName,
  lokiPush,
  metricsDatasetBinding,
  metricsWriteBodies,
  normalizeIdentifier,
  normalizeLanguage,
  observabilityOutcome,
  orderChanges,
  otlpOutcome,
  outcomeFromNetworkError,
  outcomeFromOtlpResponse,
  packEmbeddingVectors,
  packSpeechSamples,
  parseDbValue,
  parseHostKey,
  parseHtml,
  parsePartialSuccess,
  parseQueueCursor,
  parseRecords,
  parseRetryAfter,
  parseSelector,
  parseTailItems,
  parseTcpAddress,
  provisioned,
  queueBatchResults,
  rawStreamCeiling,
  readKeyed,
  recordTime,
  requireDisjointPrefixes,
  requirePluginMigrationApplyFits,
  requirePluginMigrationRegistration,
  responseValidator,
  resumableBody,
  runAdapterBatch,
  sampleUrl,
  scanDeltaMigrations,
  scanDeltaMigrationsFor,
  scanPage,
  schemaMigrationOp,
  seriesEntries,
  shouldSkipRemainingGuestWork,
  splitDisplayNames,
  stageKey,
  statementResultToD1Result,
  streamCopy,
  streamCopyCommitToken,
  streamsIncrementally,
  streamsResults,
  syslogFrame,
  syslogLine,
  syslogSdName,
  syslogSeverity,
  syslogTimestamp,
  toBridgeJson,
  translateForObjectStore,
  unpackEmbeddingVectors,
  unpackSpeechSamples,
  valueText,
  webhookQueue,
  wireDataPoint,
  wrapPluginFromBinding,
  wrapPluginFromNative,
  writeChunksOperationId,
  writeCondition
};
