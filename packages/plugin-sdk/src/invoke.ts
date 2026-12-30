/**
 * `POST /invoke` dispatch for the trusted adapter isolate: decodes one
 * `<Interface>.<method>$Params` Cap'n Proto message, calls the author class
 * through its `bookclerk*` dispatch surface, and encodes the
 * `<Interface>.<method>$Results` reply. See `docs/internals/workerd-bridge.md`.
 *
 * Author failures ride inside the reply union (`result.err`); only transport
 * failures (unknown method, malformed bytes, missing binding) surface as
 * {@link InvokeError} with the HTTP status the bridge answers with.
 *
 * @internal
 * @module
 */

import {
  FetchStreamRef,
  type MarkedFetch,
  adoptFetchReply,
  openedFetchBody,
  withRemoteFailure,
} from "./fetch-stream.js";
import type { CapTable } from "./db-capnp.js";
import { adoptStreamedFrames } from "./db-stream-reply.js";
import { MAX_BATCH_KEYS, MAX_SCALAR_BYTES, PLUGIN_ERROR_CODES } from "./abi.js";
import { PluginError } from "./errors.js";
import type {
  NotifyDeliverabilityAdvice,
  ObservabilityOutcome,
  ObservabilityHotReply,
  ObservabilityRows,
  NotifyDeliverabilityCheck,
  NotifyRecipientResult,
  NotifySendState,
  AdapterDatabaseSession as WireAdapterDatabaseSession,
  AdapterExecuteRequest,
  AiModel,
  AiSpeechToTextOutput,
  AiSpeechWord,
  AiTextEmbeddingsOutput,
  CatalogHit,
  DbBootstrap,
  DbCapabilities,
  DbNotifications,
  DbSubscription,
  DbUnitHandle,
  EventResult,
  ExecuteReply,
  ExecuteStreamReply,
  ExternalUser,
  IdentityHighWater,
  JobController as WireJobController,
  JobOutcome,
  ListeningProgress,
  ListeningSession,
  ListeningSessionsResult,
  DownloadResult,
  MetadataFileRecord,
  MetadataRecord,
  KeyOutcome as WireKeyOutcome,
  ObjectMetadata as WireObjectMetadata,
  OidcClientTemplate,
  PluginError as WirePluginError,
  PluginMigration as WirePluginMigration,
  Provisioned,
  ProvisionedSecret,
  PurchaseHint,
  PurchaseHintResult,
  QueueResult,
  SocketMessageOk,
  WebhookResponse,
  SourceAccount,
  StagedUnitCommit,
} from "./generated.js";
import * as W from "./generated-wire.js";
import type {
  AuthorStub,
  BridgeContext,
  EntrypointName,
  EventOutcome,
  GrantedContext,
  CancelWatchLike,
  GrantedJobCapabilities,
  JobOutcomeRecord,
  ChangesRequest,
  KeyOutcome,
  ListOptions,
  MoveManyPage,
  MoveManyRequest,
  MoveOptions,
  NamedStub,
  ObjectMetadata,
  PluginMigration,
  PurchaseHintAnswer,
  QueueOutcome,
} from "./plugin.js";

/**
 * One `X-Bookclerk-Caps` entry: capability index `i` of the message is
 * described by entry `i`.
 *
 * @internal
 */
export interface CapDescriptor {
  /** `source` / `destination` / `progress` / `cancellation` / … / `adapterSession` / `fetchStream`. */
  kind: string;
  /** Grant token for host-served kinds. */
  token?: string;
  /** Binding name for `guestDatabase`. */
  binding?: string;
  /** Isolate object id for `adapterSession` and `fetchStream`. */
  id?: string;
}

/**
 * Successful `/invoke` reply: `$Results` bytes plus the descriptors of
 * capabilities the reply exported.
 *
 * @internal
 */
export interface InvokeReply {
  /** Unpacked single-segment Cap'n message (`<Interface>.<method>$Results`). */
  body: Uint8Array;
  /** Reply capability table (`X-Bookclerk-Caps` on the response). */
  caps: CapDescriptor[];
}

/**
 * Transport-level `/invoke` failure as a plain value (Workers RPC drops own
 * properties of thrown errors, so the adapter returns this instead of
 * throwing across the service binding).
 *
 * @internal
 */
export interface InvokeFailure {
  /** HTTP status the bridge answers with (`400` / `404` / `500`). */
  status: number;
  /** JSON error body. */
  error: { code: string; message: string };
}

/**
 * What the adapter's `invoke` resolves to.
 *
 * @internal
 */
export type InvokeOutcome = InvokeReply | InvokeFailure;

/**
 * Transport-level `/invoke` failure (never an author failure): unknown
 * interface/method, malformed message, bad capability table, or a missing
 * binding.
 *
 * @internal
 */
export class InvokeError extends PluginError {
  /** HTTP status the bridge answers with. */
  readonly status: number;

  constructor(status: number, code: string, message: string) {
    super(code, message);
    this.name = "InvokeError";
    this.status = status;
  }
}

/**
 * Adapter hooks the dispatcher calls back into.
 *
 * @internal
 */
export interface InvokeHost {
  /** Default author entrypoint (`PLUGIN`), or `undefined` when unbound. */
  author(): AuthorStub | undefined;
  /** Named author entrypoint, or `undefined` when the isolate does not export it. */
  named(name: EntrypointName): NamedStub | undefined;
  /** Bridge context → author-facing granted context. */
  bindContext(ctx: BridgeContext | undefined): GrantedContext;
  /**
   * Resolve one request capability descriptor; `undefined` for an unknown
   * kind. `stop` aborts when the call returns.
   */
  importCap(descriptor: CapDescriptor, stop: AbortSignal): unknown;
}

interface CallContext {
  host: InvokeHost;
  ctx: BridgeContext | undefined;
  target: string | null;
  stop: AbortController;
}

type Stub = AuthorStub | NamedStub;

interface MethodSpec<P, R> {
  params: W.StructCodec<P>;
  results: W.StructCodec<{ result: R }>;
  /** Named entrypoint, or `author` for the default `PLUGIN` stub. */
  stub: EntrypointName | "author";
  /** Calls the author and returns the `ok` payload of the reply union. */
  call(stub: Stub, params: P, cx: CallContext): Promise<unknown>;
  /** Wraps the `ok` payload as the reply union (`undefined` → `{ kind: "ok" }`). */
  ok(value: unknown): R;
}

type AnySpec = MethodSpec<unknown, unknown>;

function okValue<V>(value: V): { kind: "ok"; value: V } {
  return { kind: "ok", value };
}

// Typed structs the author returns pass through as the `ok` payload unchanged.
function okPass<R>(value: unknown): R {
  return { kind: "ok", value } as unknown as R;
}

function okEmpty(): { kind: "ok" } {
  return { kind: "ok" };
}

function named(stub: Stub, ctx: GrantedContext, method: string, args: unknown[]): Promise<unknown> {
  return (stub as NamedStub).bookclerkInvoke(ctx, method, ...args);
}

function spec<P, R>(entry: MethodSpec<P, R>): AnySpec {
  return entry as unknown as AnySpec;
}

// `{ params }` in, `[params]` to the author.
function withParams<P extends { params: unknown }, R>(
  stub: EntrypointName,
  method: string,
  params: W.StructCodec<P>,
  results: W.StructCodec<{ result: R }>,
  ok: (value: unknown) => R,
): AnySpec {
  return spec<P, R>({
    params,
    results,
    stub,
    call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), method, [p.params]),
    ok,
  });
}

// No params, `[]` to the author.
function withoutParams<P, R>(
  stub: EntrypointName,
  method: string,
  params: W.StructCodec<P>,
  results: W.StructCodec<{ result: R }>,
  ok: (value: unknown) => R,
): AnySpec {
  return spec<P, R>({
    params,
    results,
    stub,
    call: (s, _p, cx) => named(s, cx.host.bindContext(cx.ctx), method, []),
    ok,
  });
}

const asList = <T>(value: unknown): T[] => (Array.isArray(value) ? (value as T[]) : []);

/**
 * One `purchaseHint` answer as the wire's `PurchaseHintResult`: a bare
 * hint, `null`, or a {@link PurchaseHintAnswer} with title-search records or
 * the mark of an unfinished lookup.
 *
 * @param value - What the plugin's method returned for one query.
 * @returns `found`, the hint, any records and whether the lookup is unfinished.
 */
function hintResult(value: unknown): PurchaseHintResult {
  if (value != null && typeof value === "object" && ("records" in value || "incomplete" in value)) {
    const answer = value as PurchaseHintAnswer;
    return {
      found: answer.hint != null,
      // The wire leaves `hint` unset when not found.
      hint: (answer.hint ?? undefined) as PurchaseHint,
      records: Array.isArray(answer.records) ? answer.records : [],
      incomplete: answer.incomplete === true,
    };
  }
  return {
    found: value != null,
    hint: (value ?? undefined) as PurchaseHint,
    records: [],
    incomplete: false,
  };
}

const okListeningSessions = (value: unknown) => {
  const page = (value ?? {}) as Partial<ListeningSessionsResult>;
  return okValue({
    items: asList<ListeningSession>(page.items),
    cursor: page.cursor ?? "",
    more: page.more === true,
  });
};
const okHits = (value: unknown) => okValue({ hits: asList<CatalogHit>(value) });
/**
 * Wraps a metadata provider's `lookup` / `search` return as `MetadataRecords`.
 * Anything but an array is an author bug, not an empty answer.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the records.
 * @throws {PluginError} `internal` when `value` is not an array.
 */
const okRecords = (value: unknown) => {
  if (!Array.isArray(value)) {
    throw PluginError.fromWire("internal", "metadata provider must return a MetadataRecord[]");
  }
  return okValue({ records: value as MetadataRecord[] });
};
/**
 * Wraps a media downloader's `downloadMedia` return as `DownloadResults`. The Rust
 * client checks the count and URLs against the request.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the per-URL answers.
 * @throws {PluginError} `internal` when `value` is not an array.
 */
const okDownloadResults = (value: unknown) => {
  if (!Array.isArray(value)) {
    throw PluginError.fromWire("internal", "media downloader must return a DownloadResult[]");
  }
  return okValue({ downloads: value as DownloadResult[] });
};
/**
 * Wraps a metadata-file dialect's `parse` return as `MetadataFileParsed`. The
 * Rust client checks the record against the ABI caps.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the record.
 * @throws {PluginError} `internal` when `value` is not an object with a
 *   `present` list.
 */
const okFileRecord = (value: unknown) => {
  if (
    value === null ||
    typeof value !== "object" ||
    !Array.isArray((value as { present?: unknown }).present)
  ) {
    throw PluginError.fromWire(
      "internal",
      "metadata file dialect must return a MetadataFileRecord",
    );
  }
  return okValue({ record: value as MetadataFileRecord });
};
/**
 * Wraps a metadata-file dialect's `render` return as `MetadataFileRendered`;
 * a string becomes its UTF-8 bytes.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the bytes.
 * @throws {PluginError} `internal` when `value` is neither bytes nor a string.
 */
const okFileBytes = (value: unknown) => {
  if (typeof value === "string") {
    return okValue({ bytes: new TextEncoder().encode(value) });
  }
  if (!(value instanceof Uint8Array)) {
    throw PluginError.fromWire(
      "internal",
      "metadata file dialect must render a Uint8Array or string",
    );
  }
  return okValue({ bytes: value });
};
/**
 * Passes a storefront's `listFeeds` return through as `FeedList`, refusing
 * one without a `feeds` list: a missing list would read as a store that
 * offers no feeds.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the list.
 * @throws {PluginError} `internal` when `value` has no `feeds` list.
 */
const okFeedList = <R>(value: unknown): R => {
  const v = (value ?? {}) as { feeds?: unknown };
  if (!Array.isArray(v.feeds)) {
    throw PluginError.fromWire("internal", "listFeeds must return an object with a feeds list");
  }
  return okPass<R>(value);
};
/**
 * Passes a storefront's `readFeed` return through as `FeedPage`, refusing
 * one without an `entries` list: a missing list would read as the feed's
 * last page with nothing on it, and clear its stored entries.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the page.
 * @throws {PluginError} `internal` when `value` has no `entries` list.
 */
const okFeedPage = <R>(value: unknown): R => {
  const v = (value ?? {}) as { entries?: unknown };
  if (!Array.isArray(v.entries)) {
    throw PluginError.fromWire("internal", "readFeed must return an object with an entries list");
  }
  return okPass<R>(value);
};
/**
 * Passes a storefront's `readPersonalState` return through, refusing one
 * without an `entries` list: a missing list would read as a store that
 * holds no state for any asked title.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the entries.
 * @throws {PluginError} `internal` when `value` has no `entries` list.
 */
const okPersonalEntries = <R>(value: unknown): R => {
  const v = (value ?? {}) as { entries?: unknown };
  if (!Array.isArray(v.entries)) {
    throw PluginError.fromWire(
      "internal",
      "readPersonalState must return an object with an entries list",
    );
  }
  return okPass<R>(value);
};
/**
 * Passes a storefront's `writePersonalState` return through, refusing one
 * without an `outcomes` list: a missing list would read as every change
 * failed and retry them all.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the outcomes.
 * @throws {PluginError} `internal` when `value` has no `outcomes` list.
 */
const okPersonalOutcomes = <R>(value: unknown): R => {
  const v = (value ?? {}) as { outcomes?: unknown };
  if (!Array.isArray(v.outcomes)) {
    throw PluginError.fromWire(
      "internal",
      "writePersonalState must return an object with an outcomes list",
    );
  }
  return okPass<R>(value);
};
/**
 * Passes a storefront's `listWantedTitles` return through, refusing one
 * without a `titles` list: a missing list would read as a patron who wants
 * nothing any more.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the titles.
 * @throws {PluginError} `internal` when `value` has no `titles` list.
 */
const okWantedTitles = <R>(value: unknown): R => {
  const v = (value ?? {}) as { titles?: unknown };
  if (!Array.isArray(v.titles)) {
    throw PluginError.fromWire(
      "internal",
      "listWantedTitles must return an object with a titles list",
    );
  }
  return okPass<R>(value);
};
/**
 * Passes a storefront's `listEpisodes` return through, refusing one that
 * neither says `unchanged` nor has an `episodes` list: it would read as a
 * show whose episodes are all gone.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the page.
 * @throws {PluginError} `internal` when `value` has no `episodes` list.
 */
const okEpisodePage = <R>(value: unknown): R => {
  const v = (value ?? {}) as { episodes?: unknown; unchanged?: unknown };
  if (v.unchanged !== true && !Array.isArray(v.episodes)) {
    throw PluginError.fromWire(
      "internal",
      "listEpisodes must return an object with an episodes list or unchanged: true",
    );
  }
  return okPass<R>(value);
};
/**
 * Passes a metadata provider's `editions` return through as
 * `MetadataEditions`, refusing one without a `groups` list: a missing list
 * would read as a provider that knows none of the identifiers.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the groups.
 * @throws {PluginError} `internal` when `value` has no `groups` list.
 */
const okEditions = <R>(value: unknown): R => {
  const v = (value ?? {}) as { groups?: unknown };
  if (!Array.isArray(v.groups)) {
    throw PluginError.fromWire("internal", "editions must return an object with a groups list");
  }
  return okPass<R>(value);
};
/**
 * Passes a metadata provider's `passages` return through as
 * `MetadataPassages`, refusing one without a `passages` list: a missing list
 * would read as a provider that found nothing.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the passages.
 * @throws {PluginError} `internal` when `value` has no `passages` list.
 */
const okPassages = <R>(value: unknown): R => {
  const v = (value ?? {}) as { passages?: unknown };
  if (!Array.isArray(v.passages)) {
    throw PluginError.fromWire("internal", "passages must return an object with a passages list");
  }
  return okPass<R>(value);
};
/**
 * Passes a metadata provider's `person` return through as `MetadataPerson`,
 * refusing one without both lists: a missing list would read as a provider
 * that does not know the person.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the biographies and pictures.
 * @throws {PluginError} `internal` when `value` lacks a `biographies` or `pictures` list.
 */
const okPerson = <R>(value: unknown): R => {
  const v = (value ?? {}) as { biographies?: unknown; pictures?: unknown };
  if (!Array.isArray(v.biographies) || !Array.isArray(v.pictures)) {
    throw PluginError.fromWire(
      "internal",
      "person must return an object with biographies and pictures lists",
    );
  }
  return okPass<R>(value);
};
/**
 * Wraps a model plugin's `models` return as `AiModelList`. The Rust client
 * checks every model.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the listing.
 * @throws {PluginError} `internal` when `value` has no `models` list.
 */
const okAiModels = (value: unknown) => {
  const v = (value ?? {}) as { models?: unknown };
  if (!Array.isArray(v.models)) {
    throw PluginError.fromWire("internal", "models must return an object with a models list");
  }
  return okValue({ models: v.models as AiModel[] });
};
/**
 * Wraps a model plugin's `run` return as `AiRunOk`. The host checks the
 * output against the model's listing.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the output.
 * @throws {PluginError} `internal` when `value` has neither a text-embedding
 *   output with `vectors` bytes nor a speech-to-text output with `text`.
 */
// A guided setup's answer, with absent lists and settings filled in.
const okProvisioned = (value: unknown) => {
  const out = (value ?? {}) as Partial<Provisioned>;
  return okValue({
    settingsJson: typeof out.settingsJson === "string" ? out.settingsJson : "{}",
    secrets: asList<ProvisionedSecret>(out.secrets).map((secret) => ({
      key: String(secret.key ?? ""),
      value: String(secret.value ?? ""),
    })),
    summary: asList<string>(out.summary).map(String),
  });
};

// The empty output of the task a run was not for.
const NO_VECTORS: AiTextEmbeddingsOutput = {
  dimensions: 0,
  vectors: new Uint8Array(),
  revision: "",
  fallbacks: [],
};
const NO_SPEECH: AiSpeechToTextOutput = { text: "", words: [], revision: "" };

const okAiRun = (value: unknown) => {
  const output = (
    (value ?? {}) as {
      output?: { textEmbeddings?: AiTextEmbeddingsOutput; speechToText?: AiSpeechToTextOutput };
    }
  ).output;
  const heard = output?.speechToText;
  if (heard && !output?.textEmbeddings) {
    if (typeof heard.text !== "string") {
      throw PluginError.fromWire("internal", "run must return output.speechToText with text");
    }
    const speechToText: AiSpeechToTextOutput = {
      text: heard.text,
      words: asList<AiSpeechWord>(heard.words).map((word) => ({
        text: String(word.text ?? ""),
        startMs: Number(word.startMs),
        endMs: Number(word.endMs),
      })),
      revision: String(heard.revision ?? ""),
    };
    if (heard.language) speechToText.language = String(heard.language);
    if (heard.confidence) speechToText.confidence = Number(heard.confidence);
    return okValue({ output: { textEmbeddings: NO_VECTORS, speechToText } });
  }
  const out = output?.textEmbeddings;
  if (!out || !(out.vectors instanceof Uint8Array)) {
    throw PluginError.fromWire(
      "internal",
      "run must return output.textEmbeddings with vectors as a Uint8Array, or output.speechToText",
    );
  }
  return okValue({
    output: {
      textEmbeddings: {
        dimensions: Number(out.dimensions),
        vectors: out.vectors,
        revision: String(out.revision ?? ""),
        fallbacks: Array.isArray(out.fallbacks) ? out.fallbacks.map(Number) : [],
      },
      speechToText: NO_SPEECH,
    },
  });
};
/**
 * Wraps a notifier's `send` return as `NotifySent`; `undefined` means the
 * service took the message and gave no message id and no place. The Rust client checks
 * the states, ids and recipients.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the ids, the place, the state and any
 *   recipients.
 */
const okNotifySent = (value: unknown) => {
  const v = (value ?? {}) as {
    providerId?: unknown;
    messageId?: unknown;
    place?: unknown;
    state?: unknown;
    recipients?: unknown;
  };
  const id = (raw: unknown) => (raw === undefined || raw === null ? "" : String(raw));
  const providerId = id(v.providerId);
  const messageId = id(v.messageId);
  const place = id(v.place);
  return okValue({
    ...(providerId ? { providerId } : {}),
    ...(messageId ? { messageId } : {}),
    ...(place ? { place } : {}),
    state: (v.state ?? "accepted") as NotifySendState,
    recipients: asList<NotifyRecipientResult>(v.recipients),
  });
};
/**
 * Wraps a notifier's `validateDestination` return as `NotifyValidated`. The
 * Rust client checks the address document and label.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the normalised address and label.
 * @throws {PluginError} `internal` when `value` has no string `addressJson`.
 */
const okNotifyValidated = (value: unknown) => {
  const v = (value ?? {}) as { addressJson?: unknown; label?: unknown };
  if (typeof v.addressJson !== "string") {
    throw PluginError.fromWire(
      "internal",
      "validateDestination must return an object with an addressJson string",
    );
  }
  const label = typeof v.label === "string" ? v.label : "";
  return okValue(label ? { addressJson: v.addressJson, label } : { addressJson: v.addressJson });
};
/**
 * Wraps a notifier's `checkDeliverability` return as
 * `NotifyDeliverabilityReport`. The Rust client bounds the lists and cuts
 * the text.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the checks and advice.
 */
const okNotifyDeliverabilityReport = (value: unknown) => {
  const v = (value ?? {}) as { checks?: unknown; advice?: unknown };
  return okValue({
    checks: asList<NotifyDeliverabilityCheck>(v.checks),
    advice: asList<NotifyDeliverabilityAdvice>(v.advice),
  });
};
const okLines = (value: unknown) =>
  okValue({ lines: asList<unknown>(value).map((l) => String(l)) });
const okHealth = (value: unknown) => {
  const v = (value ?? {}) as { ok?: unknown; detail?: unknown };
  return okValue({ ok: Boolean(v.ok), detail: String(v.detail ?? "") });
};

/**
 * Wraps an observability destination handler's return as an
 * `ObservabilityOutcome`. The host checks the numbers and message lengths
 * again; this only keeps the shape.
 *
 * @param value - The author method's return value.
 * @returns The `ok` arm carrying the outcome.
 * @throws {PluginError} `internal` when `value` is not an outcome.
 */
const okObservabilityOutcome = (value: unknown) => {
  const v = (value ?? {}) as { kind?: unknown; value?: unknown };
  const inner = (v.value ?? {}) as {
    rejectedRecords?: unknown;
    retryAfterMs?: unknown;
    message?: unknown;
  };
  const message =
    inner.message === undefined || inner.message === null ? undefined : String(inner.message);
  switch (v.kind) {
    case "ok":
      return okValue<ObservabilityOutcome>({ kind: "ok" });
    case "partial":
      return okValue<ObservabilityOutcome>({
        kind: "partial",
        value: {
          rejectedRecords: Math.max(0, Math.trunc(Number(inner.rejectedRecords) || 0)),
          message,
        },
      });
    case "retry": {
      const wait = Number(inner.retryAfterMs);
      return okValue<ObservabilityOutcome>({
        kind: "retry",
        value: {
          retryAfterMs: Number.isFinite(wait) && wait > 0 ? Math.trunc(wait) : undefined,
          message,
        },
      });
    }
    case "failed":
      return okValue<ObservabilityOutcome>({ kind: "failed", value: String(v.value ?? "") });
    default:
      throw new PluginError(
        "internal",
        "an observability handler must return an ObservabilityOutcome",
      );
  }
};

/**
 * Spec for one observability signal handler: the batch goes to the author
 * as the only argument.
 *
 * @param method - `logs`, `traces`, `metrics`, `dataPoints` or `tail`.
 * @param params - The method's params codec.
 * @param results - The method's results codec.
 * @returns The method's invoke spec.
 */
function observabilitySpec<P extends { batch: unknown }>(
  method: "logs" | "traces" | "metrics" | "dataPoints" | "tail",
  params: W.StructCodec<P>,
  results: W.StructCodec<{ result: W.ObservabilityDestinationLogsResults["result"] }>,
): AnySpec {
  return spec<P, W.ObservabilityDestinationLogsResults["result"]>({
    params,
    results,
    stub: "observabilityDestination",
    call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), method, [p.batch]),
    ok: okObservabilityOutcome,
  });
}

/**
 * Normalizes a store's `hotRows` answer: `{ kind: "rows", value }` with its
 * tables' names and Parquet bytes and the skip keys as strings,
 * `{ kind: "pagedOutFiles", value }` with its keys as strings,
 * `{ kind: "pagedOut" }`, or the author's own `{ kind: "err", value }` with
 * its code and message kept. The host checks the sizes and keys.
 *
 * @param value - What the author's `hotRows` resolved to.
 * @returns The hot rows reply.
 * @throws PluginError `internal` for any other answer.
 */
const okObservabilityHotReply = (value: unknown): ObservabilityHotReply => {
  const v = (value ?? {}) as { kind?: unknown; value?: unknown };
  if (v.kind === "pagedOut") return { kind: "pagedOut" };
  if (v.kind === "err") {
    // The author's own failure, with its code, message and details kept.
    const e = (v.value ?? {}) as { code?: unknown; message?: unknown; details?: unknown };
    return {
      kind: "err",
      value: {
        code: typeof e.code === "string" ? e.code : "internal",
        message: typeof e.message === "string" ? e.message : "",
        details: typeof e.details === "string" ? e.details : wireDetails(e),
      },
    } as ObservabilityHotReply;
  }
  if (v.kind === "pagedOutFiles") {
    // Refused rather than read as "no files named", so a store learns that
    // its files may refuse a query they could have been left out of.
    const keys = (v.value as { keys?: unknown } | null | undefined)?.keys;
    if (!Array.isArray(keys) || !keys.every((k): k is string => typeof k === "string")) {
      throw new PluginError(
        "internal",
        "hotRows answered pagedOutFiles with a value that is not { keys: string[] }",
      );
    }
    return { kind: "pagedOutFiles", value: { keys } };
  }
  if (v.kind === "rows") {
    // A malformed answer is refused rather than read as "no rows", which
    // would leave this replica's rows out of a query without a note.
    const malformed = (what: string): PluginError =>
      new PluginError("internal", `hotRows answered rows with ${what}`);
    if (typeof v.value !== "object" || v.value === null || Array.isArray(v.value)) {
      throw malformed("a value that is not { tables, skipKeys }");
    }
    const rows = v.value as { tables?: unknown; skipKeys?: unknown };
    if (rows.tables !== undefined && !Array.isArray(rows.tables)) {
      throw malformed("tables that is not a list");
    }
    if (rows.skipKeys !== undefined && !Array.isArray(rows.skipKeys)) {
      throw malformed("skipKeys that is not a list");
    }
    return {
      kind: "rows",
      value: {
        tables: asList<unknown>(rows.tables).map((entry) => {
          const t = (entry ?? {}) as { table?: unknown; parquet?: unknown };
          if (typeof t.table !== "string" || !(t.parquet instanceof Uint8Array)) {
            throw malformed("a table that is not { table: string, parquet: Uint8Array }");
          }
          return { table: t.table, parquet: t.parquet };
        }),
        skipKeys: asList<unknown>(rows.skipKeys).map((k) => {
          if (typeof k !== "string") throw malformed("a skip key that is not a string");
          return k;
        }),
      },
    };
  }
  throw new PluginError(
    "internal",
    'hotRows must answer { kind: "rows" }, { kind: "pagedOutFiles" }, { kind: "pagedOut" } or { kind: "err" }',
  );
};

/**
 * Normalizes a store's `query` answer: column names as strings, the rows
 * body as bytes (a string is UTF-8 encoded, any other value JSON encoded),
 * the truncated flag as a boolean and the omitted keys as strings (none
 * when the store named none). The host checks the shape and size.
 *
 * @param value - What the author's `query` resolved to.
 * @returns The `ok` arm of the query reply.
 */
const okObservabilityRows = (value: unknown) => {
  const v = (value ?? {}) as {
    columns?: unknown;
    rows?: unknown;
    truncated?: unknown;
    omittedKeys?: unknown;
  };
  const rows =
    v.rows instanceof Uint8Array
      ? v.rows
      : new TextEncoder().encode(
          typeof v.rows === "string" ? v.rows : JSON.stringify(v.rows ?? []),
        );
  return okValue<ObservabilityRows>({
    columns: asList<unknown>(v.columns).map((c) => String(c)),
    rows,
    truncated: Boolean(v.truncated),
    omittedKeys: asList<unknown>(v.omittedKeys).map((k) => String(k)),
  });
};

function queueResult(outcome: QueueOutcome): QueueResult {
  switch (outcome.kind) {
    case "ack":
      return { kind: "ack" };
    case "retry":
      return {
        kind: "retry",
        value: {
          delaySeconds: Number(outcome.delaySeconds) || 0,
          reason: String(outcome.reason ?? ""),
        },
      };
    default:
      return { kind: "retry", value: { delaySeconds: 0, reason: "unknown queue outcome" } };
  }
}

function eventResult(outcome: EventOutcome): EventResult {
  switch (outcome.kind) {
    case "ack":
      return { kind: "ack", value: { dummy: undefined } };
    case "retry":
      return {
        kind: "retry",
        value: {
          retryAtUnixMs: Number(outcome.retryAtUnixMs) || 0,
          reason: String(outcome.reason ?? ""),
        },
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
          wakeOnFilterJson: String(outcome.wakeOnFilterJson ?? ""),
        },
      };
    default:
      throw PluginError.fromWire(
        "internal",
        `unknown event outcome ${String((outcome as { kind: unknown }).kind)}`,
      );
  }
}

function jobOutcome(record: JobOutcomeRecord): JobOutcome {
  switch (record.kind) {
    case "completed":
      return {
        kind: "completed",
        value: {
          message: String(record.message ?? ""),
          bytesCopied: Number(record.bytesCopied) || 0,
        },
      };
    case "retryable":
      return {
        kind: "retryable",
        value: {
          message: String(record.message ?? ""),
          retryAfterUnixMs: Number(record.retryAfterUnixMs) || 0,
        },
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
          wakeAtUnixMs: Number(record.wakeAtUnixMs) || 0,
        },
      };
    default:
      throw PluginError.fromWire(
        "internal",
        `unknown job outcome ${String((record as { kind: unknown }).kind)}`,
      );
  }
}

function wireMigration(migration: PluginMigration): WirePluginMigration {
  const ops = Array.isArray(migration?.operations) ? migration.operations : [];
  return {
    id: String(migration?.id ?? ""),
    operations: ops.map((op) => {
      const o = (op ?? {}) as { kind?: unknown; value?: unknown; schema?: unknown; data?: unknown };
      if (typeof o.schema === "string") return { kind: "schema", value: o.schema };
      if (typeof o.data === "string") return { kind: "data", value: o.data };
      if (o.kind === "schema" || o.kind === "data")
        return { kind: o.kind, value: String(o.value ?? "") };
      throw PluginError.fromWire(
        "invalid_params",
        `migration \`${String(migration?.id)}\` has an op without schema/data`,
      );
    }),
  };
}

/**
 * Maps wire listing options to the author's, turning each zero value (the
 * wire's "absent") into `undefined`, hints included.
 *
 * @param options - Decoded wire options, or `undefined` when none were sent.
 * @returns The options handed to `Destination.list`.
 */
function listOptions(
  options: Partial<W.DestinationListParams["options"]> | undefined,
): ListOptions {
  return {
    prefix: options?.prefix || undefined,
    cursor: options?.cursor || undefined,
    limit: options?.limit || undefined,
    withSignatures: options?.withSignatures || undefined,
    modifiedSinceMs: options?.modifiedSinceMs || undefined,
  };
}

/**
 * Maps wire move options to the author's; `false` and empty text become
 * `undefined`.
 *
 * @param options - Decoded wire options, or `undefined` when none were sent.
 * @returns The options handed to `move` and `moveMany`.
 */
function moveOptions(
  options: Partial<W.DestinationMoveParams["options"]> | undefined,
): MoveOptions {
  return {
    noOverwrite: options?.noOverwrite || undefined,
    ifSourceMatch: options?.ifSourceMatch || undefined,
  };
}

/**
 * Maps a wire `moveMany` request to the author's, refusing more than
 * `MAX_BATCH_KEYS` explicit pairs. A prefix target is not counted: its page
 * size is the author's `limit`.
 *
 * @param request - Decoded wire request, or `undefined` when none was sent.
 * @returns The request handed to `moveMany`.
 * @throws PluginError `payload_too_large` above the pair cap.
 */
function moveManyRequest(
  request: Partial<W.DestinationMoveManyParams["request"]> | undefined,
): MoveManyRequest {
  const target = request?.target ?? { kind: "pairs", value: [] };
  if (target.kind === "pairs" && target.value.length > MAX_BATCH_KEYS) {
    throw new PluginError("payload_too_large", `moveMany of ${target.value.length} pairs`);
  }
  return {
    target,
    cursor: request?.cursor || undefined,
    limit: request?.limit || undefined,
    options: moveOptions(request?.options),
  };
}

/**
 * Checks a batch call's key list before the author's handler sees it. The
 * host never sends an empty list or more than `MAX_BATCH_KEYS` keys.
 *
 * @param keys - Decoded wire keys, or `undefined` when none were sent.
 * @returns The keys as strings, in the order sent.
 * @throws PluginError `invalid_params` for no keys, `payload_too_large`
 *   above the cap.
 */
function batchKeys(keys: string[] | undefined): string[] {
  const list = keys ?? [];
  if (list.length === 0) {
    throw new PluginError("invalid_params", "a batch call needs at least one key");
  }
  if (list.length > MAX_BATCH_KEYS) {
    throw new PluginError("payload_too_large", `batch of ${list.length} keys`);
  }
  return list.map(String);
}

/**
 * Maps the author's per-key outcomes to the wire's.
 *
 * An author outcome without `error` is a success and goes out with an empty
 * wire code, which is how the wire spells success. An author outcome with
 * `error` is a failure even when its code is empty, so an empty code goes
 * out as `internal` rather than as success.
 *
 * @param outcomes - The author's outcomes, one per key.
 * @returns Wire outcomes in the same order.
 */
function wireOutcomes(outcomes: KeyOutcome[]): WireKeyOutcome[] {
  return outcomes.map((o) => ({
    key: String(o.key ?? ""),
    error: {
      code: o.error ? String(o.error.code ?? "") || "internal" : "",
      message: o.error ? String(o.error.message ?? "") : "",
      details: "",
    },
  }));
}

function sessionCall(method: string): AnySpec["call"] {
  return (s, p, cx) => {
    if (!cx.target) {
      throw new InvokeError(
        400,
        "invalid_params",
        `AdapterDatabaseSession.${method} requires X-Bookclerk-Target`,
      );
    }
    const params = p as Record<string, unknown>;
    const args = sessionArgs(method, params);
    const reply = named(s, cx.host.bindContext(cx.ctx), "session", [cx.target, method, ...args]);
    return method === "commitTransaction" ? reply.catch(lostCommitReply) : reply;
  };
}

/** ABI error codes: the only codes a commit answer may settle with. */
const ABI_ERROR_CODE_SET: ReadonlySet<string> = new Set<string>(PLUGIN_ERROR_CODES);

/**
 * A commit whose settled reply never came back is `outcome_unknown`.
 *
 * The adapter's session already settles its own failures into typed
 * errors (an untyped one becomes `outcome_unknown` there), so a
 * {@link PluginError} with an ABI code here is the adapter's answer and passes through. Any
 * other rejection means the hop to the adapter failed, possibly after the
 * engine committed: answering `internal` would read as a rollback, so the
 * host must reconcile from its receipt instead.
 *
 * @param err - Why the settled commit call rejected.
 * @returns Never.
 * @throws {PluginError} `err` when it is typed, else `outcome_unknown`.
 */
function lostCommitReply(err: unknown): never {
  if (err instanceof PluginError && ABI_ERROR_CODE_SET.has(err.wireCode)) throw err;
  throw PluginError.fromWire(
    "outcome_unknown",
    `the commit reply was lost (${err instanceof Error ? err.message : String(err)}); the transaction may or may not have committed`,
  );
}

/**
 * Positional arguments of one `AdapterDatabaseSession` method, in the order
 * the adapter's session method takes them.
 *
 * @param method - Session method name.
 * @param params - Decoded params envelope.
 * @returns The arguments to spread after the method name.
 */
function sessionArgs(method: string, params: Record<string, unknown>): unknown[] {
  switch (method) {
    case "execute":
    case "executeStreamed":
      return [params.request as AdapterExecuteRequest];
    case "importIdentity":
      return [params.rows as IdentityHighWater[]];
    case "dropUserRelations":
      return [params.names as string[]];
    case "executeOnHandle":
      return [String(params.handle ?? ""), params.request as AdapterExecuteRequest];
    case "importHandleIdentity":
      return [String(params.handle ?? ""), params.rows as IdentityHighWater[]];
    case "exportHandleIdentity":
    case "assertHandleConstraints":
    case "commitStagedUnit":
    case "closeHandle":
    case "commitTransaction":
    case "rollbackTransaction":
      return [String(params.handle ?? "")];
    case "subscribe":
      return [params.channels as string[]];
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

function session<P, R>(
  method: string,
  params: W.StructCodec<P>,
  results: W.StructCodec<{ result: R }>,
  ok: (value: unknown) => R,
): AnySpec {
  return spec<P, R>({ params, results, stub: "databaseAdapter", call: sessionCall(method), ok });
}

const METHODS: Readonly<Record<string, Readonly<Record<string, AnySpec>>>> = {
  PluginWorker: {
    databaseMigrations: spec<
      W.PluginWorkerDatabaseMigrationsParams,
      W.PluginWorkerDatabaseMigrationsResults["result"]
    >({
      params: W.PluginWorkerDatabaseMigrationsParamsCodec,
      results: W.PluginWorkerDatabaseMigrationsResultsCodec,
      stub: "author",
      call: (s, p) => (s as AuthorStub).bookclerkDatabaseMigrations(String(p.binding ?? "")),
      ok: (value) => okValue({ migrations: asList<PluginMigration>(value).map(wireMigration) }),
    }),
  },
  ContentSource: {
    login: withParams(
      "storefront",
      "login",
      W.ContentSourceLoginParamsCodec,
      W.ContentSourceLoginResultsCodec,
      okPass,
    ),
    scan: withParams(
      "storefront",
      "scan",
      W.ContentSourceScanParamsCodec,
      W.ContentSourceScanResultsCodec,
      okPass,
    ),
    fetchTitle: spec<W.ContentSourceFetchTitleParams, W.ContentSourceFetchTitleResults["result"]>({
      params: W.ContentSourceFetchTitleParamsCodec,
      results: W.ContentSourceFetchTitleResultsCodec,
      stub: "storefront",
      call: async (s, p, cx) => {
        const marked = (await named(s, cx.host.bindContext(cx.ctx), "fetchTitle", [
          p.params,
        ])) as MarkedFetch;
        // Each body opens later, when the host reads that file, through the
        // storefront's own `openFetchStream` (and is dropped there through
        // `releaseFetchStreams`); neither needs granted bindings.
        const opener = {} as GrantedContext;
        return adoptFetchReply(
          marked,
          // The storefront settles the open: its failure arrives as data, with
          // its code and details, and is thrown again here.
          // A body that breaks after sending bytes loses its error on the
          // hop too, so it is read back from the storefront by id.
          async (id) =>
            withRemoteFailure(
              openedFetchBody(await named(s, opener, "openFetchStream", [id])),
              () => named(s, opener, "fetchStreamFailure", [id]),
            ),
          async (ids) => {
            await named(s, opener, "releaseFetchStreams", [ids]);
          },
        );
      },
      ok: okPass,
    }),
    listAccounts: withoutParams(
      "storefront",
      "listAccounts",
      W.ContentSourceListAccountsParamsCodec,
      W.ContentSourceListAccountsResultsCodec,
      (value) => okValue({ accounts: asList<SourceAccount>(value) }),
    ),
    loginStart: withParams(
      "storefront",
      "loginStart",
      W.ContentSourceLoginStartParamsCodec,
      W.ContentSourceLoginStartResultsCodec,
      okPass,
    ),
    loginComplete: withParams(
      "storefront",
      "loginComplete",
      W.ContentSourceLoginCompleteParamsCodec,
      W.ContentSourceLoginCompleteResultsCodec,
      okPass,
    ),
    loginRequest: withParams(
      "storefront",
      "loginRequest",
      W.ContentSourceLoginRequestParamsCodec,
      W.ContentSourceLoginRequestResultsCodec,
      okPass,
    ),
    searchCatalog: withParams(
      "storefront",
      "searchCatalog",
      W.ContentSourceSearchCatalogParamsCodec,
      W.ContentSourceSearchCatalogResultsCodec,
      okHits,
    ),
    expandCandidates: withParams(
      "storefront",
      "expandCandidates",
      W.ContentSourceExpandCandidatesParamsCodec,
      W.ContentSourceExpandCandidatesResultsCodec,
      okHits,
    ),
    purchaseHint: withParams(
      "storefront",
      "purchaseHint",
      W.ContentSourcePurchaseHintParamsCodec,
      W.ContentSourcePurchaseHintResultsCodec,
      (value) => okValue(hintResult(value)),
    ),
    purchaseHints: withParams(
      "storefront",
      "purchaseHints",
      W.ContentSourcePurchaseHintsParamsCodec,
      W.ContentSourcePurchaseHintsResultsCodec,
      (value) =>
        okValue({
          results: asList<PurchaseHint | PurchaseHintAnswer | null>(value).map(hintResult),
        }),
    ),
    listDeals: withParams(
      "storefront",
      "listDeals",
      W.ContentSourceListDealsParamsCodec,
      W.ContentSourceListDealsResultsCodec,
      okHits,
    ),
    health: withoutParams(
      "storefront",
      "health",
      W.ContentSourceHealthParamsCodec,
      W.ContentSourceHealthResultsCodec,
      okHealth,
    ),
    diagnose: withoutParams(
      "storefront",
      "diagnose",
      W.ContentSourceDiagnoseParamsCodec,
      W.ContentSourceDiagnoseResultsCodec,
      okLines,
    ),
    catalogDetail: withParams(
      "storefront",
      "catalogDetail",
      W.ContentSourceCatalogDetailParamsCodec,
      W.ContentSourceCatalogDetailResultsCodec,
      (value) => okValue({ found: value != null, hit: (value ?? undefined) as CatalogHit }),
    ),
    revokeAccount: withParams(
      "storefront",
      "revokeAccount",
      W.ContentSourceRevokeAccountParamsCodec,
      W.ContentSourceRevokeAccountResultsCodec,
      okEmpty,
    ),
    qualityOffers: withParams(
      "storefront",
      "qualityOffers",
      W.ContentSourceQualityOffersParamsCodec,
      W.ContentSourceQualityOffersResultsCodec,
      okPass,
    ),
    refreshCredentials: withParams(
      "storefront",
      "refreshCredentials",
      W.ContentSourceRefreshCredentialsParamsCodec,
      W.ContentSourceRefreshCredentialsResultsCodec,
      okPass,
    ),
    listSeries: withParams(
      "storefront",
      "listSeries",
      W.ContentSourceListSeriesParamsCodec,
      W.ContentSourceListSeriesResultsCodec,
      okPass,
    ),
    listContributor: withParams(
      "storefront",
      "listContributor",
      W.ContentSourceListContributorParamsCodec,
      W.ContentSourceListContributorResultsCodec,
      okPass,
    ),
    listFeeds: withoutParams(
      "storefront",
      "listFeeds",
      W.ContentSourceListFeedsParamsCodec,
      W.ContentSourceListFeedsResultsCodec,
      okFeedList,
    ),
    readFeed: withParams(
      "storefront",
      "readFeed",
      W.ContentSourceReadFeedParamsCodec,
      W.ContentSourceReadFeedResultsCodec,
      okFeedPage,
    ),
    readPersonalState: withParams(
      "storefront",
      "readPersonalState",
      W.ContentSourceReadPersonalStateParamsCodec,
      W.ContentSourceReadPersonalStateResultsCodec,
      okPersonalEntries,
    ),
    writePersonalState: withParams(
      "storefront",
      "writePersonalState",
      W.ContentSourceWritePersonalStateParamsCodec,
      W.ContentSourceWritePersonalStateResultsCodec,
      okPersonalOutcomes,
    ),
    listWantedTitles: withParams(
      "storefront",
      "listWantedTitles",
      W.ContentSourceListWantedTitlesParamsCodec,
      W.ContentSourceListWantedTitlesResultsCodec,
      okWantedTitles,
    ),
    listEpisodes: withParams(
      "storefront",
      "listEpisodes",
      W.ContentSourceListEpisodesParamsCodec,
      W.ContentSourceListEpisodesResultsCodec,
      okEpisodePage,
    ),
  },
  Destination: {
    head: spec<W.DestinationHeadParams, W.DestinationHeadResults["result"]>({
      params: W.DestinationHeadParamsCodec,
      results: W.DestinationHeadResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "head", [String(p.key ?? "")]),
      ok: (value) => {
        const meta = (value ?? null) as ObjectMetadata | null;
        return okValue({
          found: meta != null,
          meta: (meta ?? undefined) as unknown as WireObjectMetadata,
        });
      },
    }),
    list: spec<W.DestinationListParams, W.DestinationListResults["result"]>({
      params: W.DestinationListParamsCodec,
      results: W.DestinationListResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "list", [listOptions(p.options)]),
      ok: okPass,
    }),
    copy: spec<W.DestinationCopyParams, W.DestinationCopyResults["result"]>({
      params: W.DestinationCopyParamsCodec,
      results: W.DestinationCopyResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "copy", [String(p.from ?? ""), String(p.to ?? "")]),
      ok: okPass,
    }),
    delete: spec<W.DestinationDeleteParams, W.DestinationDeleteResults["result"]>({
      params: W.DestinationDeleteParamsCodec,
      results: W.DestinationDeleteResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "delete", [String(p.key ?? "")]),
      ok: okEmpty,
    }),
    deleteIfMatch: spec<
      W.DestinationDeleteIfMatchParams,
      W.DestinationDeleteIfMatchResults["result"]
    >({
      params: W.DestinationDeleteIfMatchParamsCodec,
      results: W.DestinationDeleteIfMatchResultsCodec,
      stub: "storage",
      call: (s, p, cx) => {
        if (!p.key || !p.etag)
          throw PluginError.fromWire("invalid_params", "deleteIfMatch requires a key and identity");
        return named(s, cx.host.bindContext(cx.ctx), "deleteIfMatch", [p.key, p.etag]);
      },
      ok: okEmpty,
    }),
    commit: spec<W.DestinationCommitParams, W.DestinationCommitResults["result"]>({
      params: W.DestinationCommitParamsCodec,
      results: W.DestinationCommitResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "commit", [
          String(p.key ?? ""),
          String(p.commitToken ?? ""),
        ]),
      ok: okPass,
    }),
    abortStage: spec<W.DestinationAbortStageParams, W.DestinationAbortStageResults["result"]>({
      params: W.DestinationAbortStageParamsCodec,
      results: W.DestinationAbortStageResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "abortStage", [
          String(p.key ?? ""),
          String(p.commitToken ?? ""),
        ]),
      ok: okEmpty,
    }),
    move: spec<W.DestinationMoveParams, W.DestinationMoveResults["result"]>({
      params: W.DestinationMoveParamsCodec,
      results: W.DestinationMoveResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "move", [
          String(p.from ?? ""),
          String(p.to ?? ""),
          moveOptions(p.options),
        ]),
      ok: okPass,
    }),
    moveMany: spec<W.DestinationMoveManyParams, W.DestinationMoveManyResults["result"]>({
      params: W.DestinationMoveManyParamsCodec,
      results: W.DestinationMoveManyResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "moveMany", [moveManyRequest(p.request)]),
      ok: (value) => {
        const page = (value ?? { results: [] }) as MoveManyPage;
        return okValue({
          results: wireOutcomes(asList<KeyOutcome>(page.results)),
          nextCursor: page.nextCursor ?? "",
          atomic: page.atomic ?? false,
          objectsMoved: page.objectsMoved ?? 0,
        });
      },
    }),
    deleteMany: spec<W.DestinationDeleteManyParams, W.DestinationDeleteManyResults["result"]>({
      params: W.DestinationDeleteManyParamsCodec,
      results: W.DestinationDeleteManyResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "deleteMany", [batchKeys(p.keys)]),
      ok: (value) => okValue({ results: wireOutcomes(asList<KeyOutcome>(value)) }),
    }),
    headMany: spec<W.DestinationHeadManyParams, W.DestinationHeadManyResults["result"]>({
      params: W.DestinationHeadManyParamsCodec,
      results: W.DestinationHeadManyResultsCodec,
      stub: "storage",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "headMany", [batchKeys(p.keys)]),
      ok: (value) =>
        okValue({
          objects: asList<ObjectMetadata | null>(value).map((meta) => ({
            found: meta != null,
            meta: (meta ?? undefined) as unknown as WireObjectMetadata,
          })),
        }),
    }),
    translateKeys: spec<
      W.DestinationTranslateKeysParams,
      W.DestinationTranslateKeysResults["result"]
    >({
      params: W.DestinationTranslateKeysParamsCodec,
      results: W.DestinationTranslateKeysResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "translateKeys", [batchKeys(p.keys)]),
      ok: (value) => okValue({ keys: asList<unknown>(value).map(String) }),
    }),
    changes: spec<W.DestinationChangesParams, W.DestinationChangesResults["result"]>({
      params: W.DestinationChangesParamsCodec,
      results: W.DestinationChangesResultsCodec,
      stub: "storage",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "changes", [
          {
            cursor: p.request?.cursor || undefined,
            limit: p.request?.limit || undefined,
          } satisfies ChangesRequest,
        ]),
      ok: okPass,
    }),
  },
  RemoteLibrary: {
    health: withoutParams(
      "remoteLibrary",
      "health",
      W.RemoteLibraryHealthParamsCodec,
      W.RemoteLibraryHealthResultsCodec,
      okHealth,
    ),
    start: withoutParams(
      "remoteLibrary",
      "start",
      W.RemoteLibraryStartParamsCodec,
      W.RemoteLibraryStartResultsCodec,
      okEmpty,
    ),
    stop: withoutParams(
      "remoteLibrary",
      "stop",
      W.RemoteLibraryStopParamsCodec,
      W.RemoteLibraryStopResultsCodec,
      okEmpty,
    ),
    diagnose: withoutParams(
      "remoteLibrary",
      "diagnose",
      W.RemoteLibraryDiagnoseParamsCodec,
      W.RemoteLibraryDiagnoseResultsCodec,
      okLines,
    ),
    scanLibrary: withParams(
      "remoteLibrary",
      "scanLibrary",
      W.RemoteLibraryScanLibraryParamsCodec,
      W.RemoteLibraryScanLibraryResultsCodec,
      okEmpty,
    ),
    syncListening: withoutParams(
      "remoteLibrary",
      "syncListening",
      W.RemoteLibrarySyncListeningParamsCodec,
      W.RemoteLibrarySyncListeningResultsCodec,
      (value) => okValue({ items: asList<ListeningProgress>(value) }),
    ),
    pollEvents: withParams(
      "remoteLibrary",
      "pollEvents",
      W.RemoteLibraryPollEventsParamsCodec,
      W.RemoteLibraryPollEventsResultsCodec,
      (value) => okValue({ users: asList<ExternalUser>(value) }),
    ),
    ackEvents: withParams(
      "remoteLibrary",
      "ackEvents",
      W.RemoteLibraryAckEventsParamsCodec,
      W.RemoteLibraryAckEventsResultsCodec,
      okEmpty,
    ),
    listeningSessions: withParams(
      "remoteLibrary",
      "listeningSessions",
      W.RemoteLibraryListeningSessionsParamsCodec,
      W.RemoteLibraryListeningSessionsResultsCodec,
      okListeningSessions,
    ),
  },
  EventConsumer: {
    event: spec<W.EventConsumerEventParams, W.EventConsumerEventResults["result"]>({
      params: W.EventConsumerEventParamsCodec,
      results: W.EventConsumerEventResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkEvent(cx.host.bindContext(cx.ctx), {
          events: Array.isArray(p.batch?.events) ? p.batch.events : [],
        }),
      ok: (value) => okValue(asList<EventOutcome>(value).map(eventResult)),
    }),
  },
  QueueConsumer: {
    queue: spec<W.QueueConsumerQueueParams, W.QueueConsumerQueueResults["result"]>({
      params: W.QueueConsumerQueueParamsCodec,
      results: W.QueueConsumerQueueResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkQueue(cx.host.bindContext(cx.ctx), {
          queue: String(p.batch?.queue ?? ""),
          messages: Array.isArray(p.batch?.messages) ? p.batch.messages : [],
        }),
      ok: (value) => okValue({ results: asList<QueueOutcome>(value).map(queueResult) }),
    }),
  },
  ScheduledHandler: {
    scheduled: spec<
      W.ScheduledHandlerScheduledParams,
      W.ScheduledHandlerScheduledResults["result"]
    >({
      params: W.ScheduledHandlerScheduledParamsCodec,
      results: W.ScheduledHandlerScheduledResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkScheduled(
          cx.host.bindContext(cx.ctx),
          p.controller ?? {},
          (p.cancel ?? null) as CancelWatchLike | null,
        ),
      ok: okEmpty,
    }),
  },
  SocketHandler: {
    message: spec<W.SocketHandlerMessageParams, W.SocketHandlerMessageResults["result"]>({
      params: W.SocketHandlerMessageParamsCodec,
      results: W.SocketHandlerMessageResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkSocketMessage(cx.host.bindContext(cx.ctx), p.event ?? {}),
      ok: (value) =>
        okValue({
          pollEvents: (value as Partial<SocketMessageOk> | undefined)?.pollEvents === true,
        }),
    }),
    closed: spec<W.SocketHandlerClosedParams, W.SocketHandlerClosedResults["result"]>({
      params: W.SocketHandlerClosedParamsCodec,
      results: W.SocketHandlerClosedResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkSocketClosed(cx.host.bindContext(cx.ctx), p.event ?? {}),
      ok: okEmpty,
    }),
  },
  WebhookHandler: {
    delivered: spec<W.WebhookHandlerDeliveredParams, W.WebhookHandlerDeliveredResults["result"]>({
      params: W.WebhookHandlerDeliveredParamsCodec,
      results: W.WebhookHandlerDeliveredResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkWebhookDelivered(cx.host.bindContext(cx.ctx), p.event ?? {}),
      ok: okEmpty,
    }),
    respond: spec<W.WebhookHandlerRespondParams, W.WebhookHandlerRespondResults["result"]>({
      params: W.WebhookHandlerRespondParamsCodec,
      results: W.WebhookHandlerRespondResultsCodec,
      stub: "author",
      call: (s, p, cx) =>
        (s as AuthorStub).bookclerkWebhookRequest(cx.host.bindContext(cx.ctx), p.request ?? {}),
      ok: (value) => okValue(value as WebhookResponse),
    }),
  },
  JobRunner: {
    job: spec<W.JobRunnerJobParams, W.JobRunnerJobResults["result"]>({
      params: W.JobRunnerJobParamsCodec,
      results: W.JobRunnerJobResultsCodec,
      stub: "author",
      call: (s, p, cx) => {
        const controller = (p.controller ?? {}) as Partial<WireJobController>;
        const granted: GrantedJobCapabilities = {
          input: (controller.input ?? null) as GrantedJobCapabilities["input"],
          output: (controller.output ?? null) as GrantedJobCapabilities["output"],
          progress: (controller.progress ?? null) as GrantedJobCapabilities["progress"],
          cancel: (controller.cancel ?? null) as GrantedJobCapabilities["cancel"],
        };
        return (s as AuthorStub).bookclerkJob(
          cx.host.bindContext(cx.ctx),
          controller.invocation ?? {},
          granted,
        );
      },
      ok: (value) => okValue(jobOutcome(value as JobOutcomeRecord)),
    }),
  },
  PluginCli: {
    describe: withoutParams(
      "cli",
      "describe",
      W.PluginCliDescribeParamsCodec,
      W.PluginCliDescribeResultsCodec,
      okPass,
    ),
    invoke: withParams(
      "cli",
      "invoke",
      W.PluginCliInvokeParamsCodec,
      W.PluginCliInvokeResultsCodec,
      okPass,
    ),
  },
  Oidc: {
    clients: withoutParams(
      "oidc",
      "clients",
      W.OidcClientsParamsCodec,
      W.OidcClientsResultsCodec,
      (value) => okValue({ clients: asList<OidcClientTemplate>(value) }),
    ),
    authenticateUser: withParams(
      "oidc",
      "authenticateUser",
      W.OidcAuthenticateUserParamsCodec,
      W.OidcAuthenticateUserResultsCodec,
      okPass,
    ),
  },
  MetadataProvider: {
    health: withoutParams(
      "metadata",
      "health",
      W.MetadataProviderHealthParamsCodec,
      W.MetadataProviderHealthResultsCodec,
      okHealth,
    ),
    lookup: withParams(
      "metadata",
      "lookup",
      W.MetadataProviderLookupParamsCodec,
      W.MetadataProviderLookupResultsCodec,
      okRecords,
    ),
    search: withParams(
      "metadata",
      "search",
      W.MetadataProviderSearchParamsCodec,
      W.MetadataProviderSearchResultsCodec,
      okRecords,
    ),
    chapters: withParams(
      "metadata",
      "chapters",
      W.MetadataProviderChaptersParamsCodec,
      W.MetadataProviderChaptersResultsCodec,
      okPass,
    ),
    editions: withParams(
      "metadata",
      "editions",
      W.MetadataProviderEditionsParamsCodec,
      W.MetadataProviderEditionsResultsCodec,
      okEditions,
    ),
    passages: withParams(
      "metadata",
      "passages",
      W.MetadataProviderPassagesParamsCodec,
      W.MetadataProviderPassagesResultsCodec,
      okPassages,
    ),
    person: withParams(
      "metadata",
      "person",
      W.MetadataProviderPersonParamsCodec,
      W.MetadataProviderPersonResultsCodec,
      okPerson,
    ),
  },
  MediaDownloader: {
    health: withoutParams(
      "mediaDownload",
      "health",
      W.MediaDownloaderHealthParamsCodec,
      W.MediaDownloaderHealthResultsCodec,
      okHealth,
    ),
    downloadMedia: spec<
      W.MediaDownloaderDownloadMediaParams,
      W.MediaDownloaderDownloadMediaResults["result"]
    >({
      params: W.MediaDownloaderDownloadMediaParamsCodec,
      results: W.MediaDownloaderDownloadMediaResultsCodec,
      stub: "mediaDownload",
      call: (s, p, cx) => {
        if (!p.sink) {
          throw PluginError.fromWire("invalid_params", "downloadMedia needs a sink");
        }
        return named(s, cx.host.bindContext(cx.ctx), "downloadMedia", [p.params, p.sink]);
      },
      ok: okDownloadResults,
    }),
  },
  AiModels: {
    health: withoutParams(
      "ai",
      "health",
      W.AiModelsHealthParamsCodec,
      W.AiModelsHealthResultsCodec,
      okHealth,
    ),
    models: withoutParams(
      "ai",
      "models",
      W.AiModelsModelsParamsCodec,
      W.AiModelsModelsResultsCodec,
      okAiModels,
    ),
    run: withParams("ai", "run", W.AiModelsRunParamsCodec, W.AiModelsRunResultsCodec, okAiRun),
  },
  Provisioning: {
    provision: spec<W.ProvisioningProvisionParams, W.ProvisioningProvisionResults["result"]>({
      params: W.ProvisioningProvisionParamsCodec,
      results: W.ProvisioningProvisionResultsCodec,
      stub: "provisioning",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "provision", [p.request ?? {}]),
      ok: okProvisioned,
    }),
    deprovision: spec<W.ProvisioningDeprovisionParams, W.ProvisioningDeprovisionResults["result"]>({
      params: W.ProvisioningDeprovisionParamsCodec,
      results: W.ProvisioningDeprovisionResultsCodec,
      stub: "provisioning",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "deprovision", [p.request ?? {}]),
      ok: okEmpty,
    }),
  },
  Notifier: {
    health: withoutParams(
      "notifier",
      "health",
      W.NotifierHealthParamsCodec,
      W.NotifierHealthResultsCodec,
      okHealth,
    ),
    send: withParams(
      "notifier",
      "send",
      W.NotifierSendParamsCodec,
      W.NotifierSendResultsCodec,
      okNotifySent,
    ),
    validateDestination: withParams(
      "notifier",
      "validateDestination",
      W.NotifierValidateDestinationParamsCodec,
      W.NotifierValidateDestinationResultsCodec,
      okNotifyValidated,
    ),
    checkDeliverability: withParams(
      "notifier",
      "checkDeliverability",
      W.NotifierCheckDeliverabilityParamsCodec,
      W.NotifierCheckDeliverabilityResultsCodec,
      okNotifyDeliverabilityReport,
    ),
  },
  ObservabilityDestination: {
    health: withoutParams(
      "observabilityDestination",
      "health",
      W.ObservabilityDestinationHealthParamsCodec,
      W.ObservabilityDestinationHealthResultsCodec,
      okHealth,
    ),
    logs: observabilitySpec(
      "logs",
      W.ObservabilityDestinationLogsParamsCodec,
      W.ObservabilityDestinationLogsResultsCodec,
    ),
    traces: observabilitySpec(
      "traces",
      W.ObservabilityDestinationTracesParamsCodec,
      W.ObservabilityDestinationTracesResultsCodec,
    ),
    metrics: observabilitySpec(
      "metrics",
      W.ObservabilityDestinationMetricsParamsCodec,
      W.ObservabilityDestinationMetricsResultsCodec,
    ),
    dataPoints: observabilitySpec(
      "dataPoints",
      W.ObservabilityDestinationDataPointsParamsCodec,
      W.ObservabilityDestinationDataPointsResultsCodec,
    ),
    tail: observabilitySpec(
      "tail",
      W.ObservabilityDestinationTailParamsCodec,
      W.ObservabilityDestinationTailResultsCodec,
    ),
    query: spec<
      W.ObservabilityDestinationQueryParams,
      W.ObservabilityDestinationQueryResults["result"]
    >({
      params: W.ObservabilityDestinationQueryParamsCodec,
      results: W.ObservabilityDestinationQueryResultsCodec,
      stub: "observabilityDestination",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "query", [p.request]),
      ok: okObservabilityRows,
    }),
    hotRows: spec<
      W.ObservabilityDestinationHotRowsParams,
      W.ObservabilityDestinationHotRowsResults["result"]
    >({
      params: W.ObservabilityDestinationHotRowsParamsCodec,
      results: W.ObservabilityDestinationHotRowsResultsCodec,
      stub: "observabilityDestination",
      call: (s, p, cx) => named(s, cx.host.bindContext(cx.ctx), "hotRows", [p.request]),
      ok: okObservabilityHotReply,
    }),
  },
  MetadataFiles: {
    health: withoutParams(
      "metadataFiles",
      "health",
      W.MetadataFilesHealthParamsCodec,
      W.MetadataFilesHealthResultsCodec,
      okHealth,
    ),
    parse: withParams(
      "metadataFiles",
      "parse",
      W.MetadataFilesParseParamsCodec,
      W.MetadataFilesParseResultsCodec,
      okFileRecord,
    ),
    render: withParams(
      "metadataFiles",
      "render",
      W.MetadataFilesRenderParamsCodec,
      W.MetadataFilesRenderResultsCodec,
      okFileBytes,
    ),
  },
  Ingress: {
    start: withoutParams(
      "ingress",
      "start",
      W.IngressStartParamsCodec,
      W.IngressStartResultsCodec,
      okPass,
    ),
    health: withoutParams(
      "ingress",
      "health",
      W.IngressHealthParamsCodec,
      W.IngressHealthResultsCodec,
      okPass,
    ),
    stop: withoutParams(
      "ingress",
      "stop",
      W.IngressStopParamsCodec,
      W.IngressStopResultsCodec,
      okEmpty,
    ),
  },
  Database: {
    openSession: spec<W.DatabaseOpenSessionParams, W.DatabaseOpenSessionResults["result"]>({
      params: W.DatabaseOpenSessionParamsCodec,
      results: W.DatabaseOpenSessionResultsCodec,
      stub: "databaseAdapter",
      call: async (s, _p, cx) => {
        const id = await named(s, cx.host.bindContext(cx.ctx), "openSession", []);
        if (typeof id !== "string" || !id) {
          throw PluginError.fromWire("internal", "openSession returned no session id");
        }
        return id;
      },
      // The session id is exported through the reply CapTable as `adapterSession`.
      ok: (value) => okValue(value as unknown as WireAdapterDatabaseSession),
    }),
    dropUnit: spec<W.DatabaseDropUnitParams, W.DatabaseDropUnitResults["result"]>({
      params: W.DatabaseDropUnitParamsCodec,
      results: W.DatabaseDropUnitResultsCodec,
      stub: "databaseAdapter",
      call: (s, p, cx) =>
        named(s, cx.host.bindContext(cx.ctx), "dropUnit", [String(p.unitRef ?? "")]),
      ok: okEmpty,
    }),
  },
  AdapterDatabaseSession: {
    // An isolate adapter's streamed frames travel inside one invoke reply,
    // so a streamed budget above one scalar could not be delivered; the
    // advertisement is clamped so the host's budget is one the adapter can
    // honour before it commits.
    capabilities: session(
      "capabilities",
      W.AdapterDatabaseSessionCapabilitiesParamsCodec,
      W.AdapterDatabaseSessionCapabilitiesResultsCodec,
      (value) => okValue(value as DbCapabilities),
    ),
    execute: session(
      "execute",
      W.AdapterDatabaseSessionExecuteParamsCodec,
      W.AdapterDatabaseSessionExecuteResultsCodec,
      (value) => okValue(value as ExecuteReply),
    ),
    close: session(
      "close",
      W.AdapterDatabaseSessionCloseParamsCodec,
      W.AdapterDatabaseSessionCloseResultsCodec,
      okEmpty,
    ),
    bootstrap: session(
      "bootstrap",
      W.AdapterDatabaseSessionBootstrapParamsCodec,
      W.AdapterDatabaseSessionBootstrapResultsCodec,
      (value) => okValue(value as DbBootstrap),
    ),
    exportIdentity: session(
      "exportIdentity",
      W.AdapterDatabaseSessionExportIdentityParamsCodec,
      W.AdapterDatabaseSessionExportIdentityResultsCodec,
      (value) => okValue(asList<IdentityHighWater>(value)),
    ),
    importIdentity: session(
      "importIdentity",
      W.AdapterDatabaseSessionImportIdentityParamsCodec,
      W.AdapterDatabaseSessionImportIdentityResultsCodec,
      okEmpty,
    ),
    listUserRelations: session(
      "listUserRelations",
      W.AdapterDatabaseSessionListUserRelationsParamsCodec,
      W.AdapterDatabaseSessionListUserRelationsResultsCodec,
      (value) => okValue(asList<unknown>(value).map((n) => String(n))),
    ),
    prepareUnitRestore: session(
      "prepareUnitRestore",
      W.AdapterDatabaseSessionPrepareUnitRestoreParamsCodec,
      W.AdapterDatabaseSessionPrepareUnitRestoreResultsCodec,
      okEmpty,
    ),
    dropUserRelations: session(
      "dropUserRelations",
      W.AdapterDatabaseSessionDropUserRelationsParamsCodec,
      W.AdapterDatabaseSessionDropUserRelationsResultsCodec,
      okEmpty,
    ),
    assertRestoreConstraints: session(
      "assertRestoreConstraints",
      W.AdapterDatabaseSessionAssertRestoreConstraintsParamsCodec,
      W.AdapterDatabaseSessionAssertRestoreConstraintsResultsCodec,
      okEmpty,
    ),
    // Frames within one scalar travel inline in the invoke reply. Larger
    // frames, and frames the adapter makes on the host's read, stay in the
    // adapter's isolate behind a marker and go out as a `ByteSource` the
    // launcher reads from `GET /fetch/stream`, opened through the adapter's
    // own `openFetchStream` (and dropped there through `releaseFetchStreams`).
    executeStreamed: spec<
      W.AdapterDatabaseSessionExecuteStreamedParams,
      W.AdapterDatabaseSessionExecuteStreamedResults["result"]
    >({
      params: W.AdapterDatabaseSessionExecuteStreamedParamsCodec,
      results: W.AdapterDatabaseSessionExecuteStreamedResultsCodec,
      stub: "databaseAdapter",
      call: async (s, p, cx) => {
        const crossed = await sessionCall("executeStreamed")(s, p, cx);
        const opener = {} as GrantedContext;
        return adoptStreamedFrames(
          crossed,
          async (id) =>
            withRemoteFailure(
              openedFetchBody(await named(s, opener, "openFetchStream", [id])),
              () => named(s, opener, "fetchStreamFailure", [id]),
            ),
          async (ids) => {
            await named(s, opener, "releaseFetchStreams", [ids]);
          },
        );
      },
      ok: (value) => streamReply(value),
    }),
    openReadView: session(
      "openReadView",
      W.AdapterDatabaseSessionOpenReadViewParamsCodec,
      W.AdapterDatabaseSessionOpenReadViewResultsCodec,
      (value) => okValue(value as DbUnitHandle),
    ),
    openStagedUnit: session(
      "openStagedUnit",
      W.AdapterDatabaseSessionOpenStagedUnitParamsCodec,
      W.AdapterDatabaseSessionOpenStagedUnitResultsCodec,
      (value) => okValue(value as DbUnitHandle),
    ),
    executeOnHandle: session(
      "executeOnHandle",
      W.AdapterDatabaseSessionExecuteOnHandleParamsCodec,
      W.AdapterDatabaseSessionExecuteOnHandleResultsCodec,
      (value) => okValue(value as ExecuteReply),
    ),
    exportHandleIdentity: session(
      "exportHandleIdentity",
      W.AdapterDatabaseSessionExportHandleIdentityParamsCodec,
      W.AdapterDatabaseSessionExportHandleIdentityResultsCodec,
      (value) => okValue(asList<IdentityHighWater>(value)),
    ),
    importHandleIdentity: session(
      "importHandleIdentity",
      W.AdapterDatabaseSessionImportHandleIdentityParamsCodec,
      W.AdapterDatabaseSessionImportHandleIdentityResultsCodec,
      okEmpty,
    ),
    assertHandleConstraints: session(
      "assertHandleConstraints",
      W.AdapterDatabaseSessionAssertHandleConstraintsParamsCodec,
      W.AdapterDatabaseSessionAssertHandleConstraintsResultsCodec,
      okEmpty,
    ),
    commitStagedUnit: session(
      "commitStagedUnit",
      W.AdapterDatabaseSessionCommitStagedUnitParamsCodec,
      W.AdapterDatabaseSessionCommitStagedUnitResultsCodec,
      (value) => okValue(value as StagedUnitCommit),
    ),
    closeHandle: session(
      "closeHandle",
      W.AdapterDatabaseSessionCloseHandleParamsCodec,
      W.AdapterDatabaseSessionCloseHandleResultsCodec,
      okEmpty,
    ),
    subscribe: session(
      "subscribe",
      W.AdapterDatabaseSessionSubscribeParamsCodec,
      W.AdapterDatabaseSessionSubscribeResultsCodec,
      (value) => okValue(value as DbSubscription),
    ),
    awaitNotifications: session(
      "awaitNotifications",
      W.AdapterDatabaseSessionAwaitNotificationsParamsCodec,
      W.AdapterDatabaseSessionAwaitNotificationsResultsCodec,
      (value) => okValue(value as DbNotifications),
    ),
    unsubscribe: session(
      "unsubscribe",
      W.AdapterDatabaseSessionUnsubscribeParamsCodec,
      W.AdapterDatabaseSessionUnsubscribeResultsCodec,
      okEmpty,
    ),
    openSnapshot: session(
      "openSnapshot",
      W.AdapterDatabaseSessionOpenSnapshotParamsCodec,
      W.AdapterDatabaseSessionOpenSnapshotResultsCodec,
      (value) => okValue(value as DbUnitHandle),
    ),
    beginTransaction: session(
      "beginTransaction",
      W.AdapterDatabaseSessionBeginTransactionParamsCodec,
      W.AdapterDatabaseSessionBeginTransactionResultsCodec,
      (value) => okValue(value as DbUnitHandle),
    ),
    commitTransaction: session(
      "commitTransaction",
      W.AdapterDatabaseSessionCommitTransactionParamsCodec,
      W.AdapterDatabaseSessionCommitTransactionResultsCodec,
      okEmpty,
    ),
    rollbackTransaction: session(
      "rollbackTransaction",
      W.AdapterDatabaseSessionRollbackTransactionParamsCodec,
      W.AdapterDatabaseSessionRollbackTransactionResultsCodec,
      okEmpty,
    ),
  },
};

const CAP_KINDS: ReadonlySet<string> = new Set([
  "source",
  "destination",
  "progress",
  "cancellation",
]);

function requestCapTable(caps: CapDescriptor[], host: InvokeHost, stop: AbortSignal): CapTable {
  const resolved = new Map<number, unknown>();
  return {
    exportCap(): number {
      throw new InvokeError(400, "invalid_params", "request message cannot export capabilities");
    },
    importCap(index: number | null): unknown {
      if (index === null) return null;
      if (resolved.has(index)) return resolved.get(index);
      const descriptor = caps[index];
      if (!descriptor || typeof descriptor !== "object" || typeof descriptor.kind !== "string") {
        throw new InvokeError(400, "invalid_params", `capability index ${index} has no descriptor`);
      }
      if (!CAP_KINDS.has(descriptor.kind)) {
        throw new InvokeError(
          400,
          "invalid_params",
          `unsupported request capability kind ${descriptor.kind}`,
        );
      }
      const value = host.importCap(descriptor, stop);
      if (value === undefined) {
        throw new InvokeError(
          400,
          "invalid_params",
          `unsupported request capability kind ${descriptor.kind}`,
        );
      }
      resolved.set(index, value);
      return value;
    },
  };
}

function replyCapTable(caps: CapDescriptor[]): CapTable {
  return {
    exportCap(value: unknown): number {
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
    importCap(): unknown {
      throw new InvokeError(500, "internal", "reply message cannot import capabilities");
    },
  };
}

/**
 * The invoke reply for an isolate adapter's streamed frames: bytes within
 * one scalar travel `inline`, a registered body as a `stream`.
 *
 * Only a real `Uint8Array` is encoded: a look-alike object could report a
 * small `byteLength` and a huge `length`, and the encoder would size its
 * buffer from the latter.
 *
 * @param value - What {@link adoptStreamedFrames} answered.
 * @returns The `ExecuteStreamReply` the launcher relays to the host.
 */
function streamReply(value: unknown): ExecuteStreamReply {
  if (value instanceof FetchStreamRef) {
    return { kind: "stream", value } as unknown as ExecuteStreamReply;
  }
  if (!(value instanceof Uint8Array)) {
    throw new InvokeError(500, "internal", "executeStreamed must return a Uint8Array of frames");
  }
  if (value.byteLength > MAX_SCALAR_BYTES) {
    // The adapter side registers frames past one scalar; bytes this large
    // here came from an adapter that skipped it.
    return {
      kind: "err",
      value: wireError(
        PluginError.limitExceeded({
          limit: "maxScalarBytes",
          cap: MAX_SCALAR_BYTES,
          used: value.byteLength,
        }),
      ),
    };
  }
  return { kind: "inline", value };
}

function wireError(err: unknown): WirePluginError {
  const e = err as { wireCode?: unknown; code?: unknown; message?: unknown } | null;
  const code =
    e && typeof e === "object"
      ? typeof e.wireCode === "string"
        ? e.wireCode
        : typeof e.code === "string"
          ? e.code
          : "internal"
      : "internal";
  const message = err instanceof Error ? err.message : typeof err === "string" ? err : String(err);
  return { code, message, details: wireDetails(err) };
}

/**
 * Reads `details` structurally, so a `PluginError` from another copy of the
 * SDK (a bundled dependency, another realm) keeps its details on the wire.
 *
 * @param err - Thrown value.
 * @returns `details` as JSON object text, or `""` when there is none.
 */
function wireDetails(err: unknown): string {
  if (err instanceof PluginError) return err.detailsText;
  const details = (err as { details?: unknown } | null)?.details;
  if (details === null || typeof details !== "object" || Array.isArray(details)) return "";
  try {
    return JSON.stringify(details) ?? "";
  } catch {
    return "";
  }
}

function resolveStub(entry: AnySpec, host: InvokeHost): Stub {
  if (entry.stub === "author") {
    const author = host.author();
    if (!author) throw new InvokeError(500, "unavailable", "PLUGIN binding missing");
    return author;
  }
  const stub = host.named(entry.stub);
  if (!stub) throw new InvokeError(404, "unsupported", `${entry.stub} entrypoint not exported`);
  return stub;
}

/**
 * Dispatch one `/invoke` call.
 *
 * @param iface - Cap'n interface name (`X-Bookclerk-Interface`).
 * @param method - Method name (`X-Bookclerk-Method`).
 * @param context - Decoded bridge context, or `undefined` for `PluginWorker.*`.
 * @param caps - Request capability descriptors (`X-Bookclerk-Caps`).
 * @param target - Isolate object id (`X-Bookclerk-Target`), or `null`.
 * @param body - `$Params` message bytes.
 * @param host - Adapter hooks.
 * @returns `$Results` bytes plus reply capability descriptors.
 * @throws {InvokeError} On transport-level failures (`400` / `404` / `500`).
 * @internal
 */
export async function dispatchInvoke(
  iface: string,
  method: string,
  context: BridgeContext | undefined,
  caps: CapDescriptor[],
  target: string | null,
  body: Uint8Array,
  host: InvokeHost,
): Promise<InvokeReply> {
  const table = Object.hasOwn(METHODS, iface) ? METHODS[iface] : undefined;
  const entry = table && Object.hasOwn(table, method) ? table[method] : undefined;
  if (!entry) {
    throw new InvokeError(400, "invalid_params", `unknown /invoke method ${iface}.${method}`);
  }
  const stop = new AbortController();
  let params: unknown;
  try {
    params = W.decodeMessage(entry.params, body, requestCapTable(caps, host, stop.signal));
  } catch (err) {
    stop.abort();
    if (err instanceof InvokeError) throw err;
    throw new InvokeError(
      400,
      "invalid_params",
      `malformed ${iface}.${method} params: ${wireError(err).message}`,
    );
  }
  let reply: unknown;
  try {
    const stub = resolveStub(entry, host);
    const cx: CallContext = { host, ctx: context, target, stop };
    try {
      reply = entry.ok(await entry.call(stub, params, cx));
    } catch (err) {
      if (err instanceof InvokeError) throw err;
      reply = { kind: "err", value: wireError(err) };
    }
  } finally {
    stop.abort();
  }
  const replyCaps: CapDescriptor[] = [];
  const bytes = W.encodeMessage(entry.results, { result: reply }, replyCapTable(replyCaps));
  return { body: bytes, caps: replyCaps };
}
