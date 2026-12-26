/**
 * Streamed `fetchTitle` files: a storefront returns each file with a body,
 * the way a Worker returns a `Response`, and the host drains the bodies into
 * its own cache one file at a time, in list order.
 *
 * A file's `body` is bytes, or a function returning a `Response`, a
 * `ReadableStream` or bytes. The function is called on the host's first read
 * of that file, inside the request that reads it, so a guest returns
 * `() => fetch(url, { headers: { Range } })` and nothing is transferred until
 * the host wants that file. An already-made `Response` or stream is refused:
 * workerd does not let one request read I/O another request opened, and the
 * host reads each file in a later request than `fetchTitle`. A stream the
 * function makes should be byte-oriented (`new ReadableStream({ type:
 * "bytes", ... })`, or a `Response` body), the kind workerd's RPC carries
 * between isolates. This matches the Rust SDK's `FetchBody::lazy`
 * and the Python SDK's streamed fetch: the same keys, offsets and checks.
 *
 * @module
 */

import { MAX_FETCHED_FILES, MAX_FETCH_KEY_BYTES, MAX_FETCH_VALIDATOR_BYTES } from "./abi.js";
import { PluginError } from "./errors.js";
import type { FetchResume, FetchTitleParams, FetchedStream, PlainFetch } from "./generated.js";

/** A file body a storefront hands back, opened when the host first reads it. */
export type FetchBodyValue = Response | ReadableStream<Uint8Array> | Uint8Array;

/**
 * A file body: bytes, or a function that makes the body on the host's first
 * read (a `Response` there must be a `200`, or a `206` starting at the
 * file's `startOffset`).
 */
export type FetchBodySource = Uint8Array | (() => FetchBodyValue | Promise<FetchBodyValue>);

/** One file of a streamed fetch, as a storefront returns it. */
export interface FetchedFile extends Omit<FetchedStream, "body" | "startOffset"> {
  /**
   * Byte offset of the file where `body` begins: `0` (the default) or the
   * offset the host asked for in `FetchTitleParams.resume`.
   */
  startOffset?: number;
  /** The file's bytes from `startOffset` to the end. */
  body: FetchBodySource;
}

/** What `fetchTitle` returns: the reply with streamed files. */
export interface StreamedFetch extends Omit<PlainFetch, "files"> {
  /** The files, in the order the host drains them. */
  files: FetchedFile[];
}

/**
 * Isolate-side handle of one registered file body. Exported through the
 * reply capability table as `{ kind: "fetchStream", id }`.
 *
 * @internal
 */
export class FetchStreamRef {
  /**
   * @param id - Registry id the host's `GET /fetch/stream?id=` names.
   */
  constructor(readonly id: string) {}
}

/**
 * How long a registered body waits for the host's first read of its reply
 * before it is dropped, in milliseconds. Once the host has opened one of a
 * reply's bodies, the rest wait until the host opens them or lets them go
 * (`DELETE /fetch/stream`), however long one file takes.
 */
export const FETCH_STREAM_TTL_MS = 60 * 60 * 1000;

/** Most bodies one isolate holds waiting for the host. */
export const MAX_PENDING_FETCH_STREAMS = 4 * MAX_FETCHED_FILES;

/** One body to register: how to make it and the offset its reply promises. */
interface BodyEntry {
  /** Makes the body. */
  open: () => FetchBodyValue | Promise<FetchBodyValue>;
  /** Offset the reply promised for this body. */
  startOffset: number;
  /** The file's validator in the reply, if any. */
  validator?: string;
  /** The body's id in the storefront isolate, when it lives there. */
  remoteId?: string;
}

/** One registered body. */
interface PendingStream extends BodyEntry {
  /** The reply it belongs to. */
  reply: PendingReply;
  /**
   * When the entry expires (epoch milliseconds); `Infinity` once the host
   * reads its reply.
   */
  expires: number;
}

/** Releases bodies in the storefront isolate by their ids there. */
type ReleaseRemote = (ids: string[]) => Promise<void>;

/** One registered reply: its bodies are kept and dropped together. */
interface PendingReply {
  /** Whether the host has opened one of its bodies. */
  reading: boolean;
  /** Ids of its bodies not opened yet. */
  ids: Set<string>;
  /** Releases its bodies' storefront-isolate halves, when there are any. */
  releaseRemote?: ReleaseRemote;
}

/** Bodies waiting for their first read, by id. */
const pending = new Map<string, PendingStream>();

/** Replies with bodies still pending, oldest first. */
const replies = new Set<PendingReply>();

/**
 * Forgets one pending body.
 *
 * @param id - Its id.
 * @param entry - Its entry.
 */
function forget(id: string, entry: PendingStream): void {
  pending.delete(id);
  entry.reply.ids.delete(id);
  if (entry.reply.ids.size === 0) replies.delete(entry.reply);
}

/**
 * Forgets every pending body of a reply and queues the release of their
 * storefront-isolate halves.
 *
 * @param reply - The reply.
 */
function forgetReply(reply: PendingReply): void {
  for (const id of [...reply.ids]) {
    const entry = pending.get(id);
    if (!entry) continue;
    forget(id, entry);
    queueRelease(id, entry);
  }
  replies.delete(reply);
}

/**
 * Most bodies whose storefront-isolate release may wait unconfirmed. Past
 * it, new replies are refused until the storefront confirms some, so no
 * release is ever given up.
 */
const MAX_UNCONFIRMED_RELEASES = MAX_PENDING_FETCH_STREAMS;

/** A storefront-isolate release not confirmed yet. */
interface UnconfirmedRelease {
  /** The reply's remote release. */
  release: ReleaseRemote;
  /** The body's id in the storefront isolate. */
  remoteId: string;
}

/**
 * Releases the storefront isolate has not confirmed yet, by the body's id
 * here, oldest first. An entry stays until a release carrying it succeeds,
 * so the host releasing the same id again sends it again.
 */
const unconfirmed = new Map<string, UnconfirmedRelease>();

/**
 * Queues the release of a forgotten body's storefront-isolate half, when it
 * has one.
 *
 * @param id - The body's id here.
 * @param entry - Its entry.
 */
function queueRelease(id: string, entry: PendingStream): void {
  const release = entry.reply.releaseRemote;
  if (entry.remoteId && release) {
    unconfirmed.set(id, { release, remoteId: entry.remoteId });
  }
}

/**
 * Asks the storefront isolate to forget every queued body, one call per
 * remote release. A call that fails leaves its bodies queued for the next
 * registry call (a registration, an open or a release) to try again; one
 * that succeeds removes them. The storefront ignores ids it no longer
 * holds, so sending one twice is harmless. Never throws.
 */
async function flushReleases(): Promise<void> {
  const groups = new Map<ReleaseRemote, Array<[string, UnconfirmedRelease]>>();
  for (const [id, queued] of unconfirmed) {
    const group = groups.get(queued.release);
    if (group) group.push([id, queued]);
    else groups.set(queued.release, [[id, queued]]);
  }
  for (const [release, group] of groups) {
    try {
      await release(group.map(([, queued]) => queued.remoteId));
    } catch {
      continue;
    }
    for (const [id, queued] of group) {
      if (unconfirmed.get(id) === queued) unconfirmed.delete(id);
    }
  }
}

/** Retries queued releases without waiting for them (synchronous callers). */
function flushReleasesLater(): void {
  if (unconfirmed.size > 0) void flushReleases();
}

/**
 * Drops expired entries.
 *
 * @param now - Current time (epoch milliseconds).
 */
function sweep(now: number): void {
  for (const [id, entry] of pending) {
    if (entry.expires <= now) forget(id, entry);
  }
}

/**
 * Registers one reply's bodies together and returns their handles, in
 * order. Either every body registers or none does. When the registry is
 * full, the oldest replies the host never started reading are dropped to
 * make room (a host that gave up on a reply never opens the rest of it),
 * but only when that makes enough room: a refused reply drops nothing.
 *
 * @param entries - The reply's bodies.
 * @param release - Releases the bodies' storefront-isolate halves (the
 *   adapter side), if any.
 * @param keep - Ids whose replies must not be dropped for this one (the
 *   storefront-side ids it adopts, when both live in this isolate).
 * @param pinned - The reply answers work that already committed (a
 *   database write's frames): it is registered even past
 *   {@link MAX_PENDING_FETCH_STREAMS} and never dropped to make room, so
 *   the host is not told a committed batch failed. It still expires after
 *   {@link FETCH_STREAM_TTL_MS} unread.
 * @returns One handle per entry.
 * @throws {PluginError} `unavailable` when replies the host is reading leave
 *   too little room (never for a pinned reply).
 * @internal
 */
export function registerFetchReply(
  entries: readonly BodyEntry[],
  release?: ReleaseRemote,
  keep?: ReadonlySet<string>,
  pinned = false,
): FetchStreamRef[] {
  const now = Date.now();
  sweep(now);
  flushReleasesLater();
  if (pinned) return addReply(entries, now, release, true);
  if (release && unconfirmed.size >= MAX_UNCONFIRMED_RELEASES) {
    throw PluginError.fromWire(
      "unavailable",
      `the storefront has not confirmed releasing ${unconfirmed.size} fetched files`,
    );
  }
  // A reply this one is adopted from (in the same isolate, as in the test
  // kit) is about to be read: never dropped to make room for it.
  const droppableReply = (old: PendingReply): boolean =>
    !old.reading && !(keep && [...old.ids].some((id) => keep.has(id)));
  if (pending.size + entries.length > MAX_PENDING_FETCH_STREAMS) {
    let droppable = 0;
    for (const old of replies) if (droppableReply(old)) droppable += old.ids.size;
    if (pending.size - droppable + entries.length > MAX_PENDING_FETCH_STREAMS) {
      throw PluginError.fromWire(
        "unavailable",
        `more than ${MAX_PENDING_FETCH_STREAMS} fetched files are waiting for the host`,
      );
    }
    // The replies to drop, oldest first, and the storefront releases that
    // dropping them queues: planned before anything is dropped, so the
    // release limit holds for them too.
    const drop: PendingReply[] = [];
    let left = pending.size;
    let queued = 0;
    for (const old of replies) {
      if (left + entries.length <= MAX_PENDING_FETCH_STREAMS) break;
      if (!droppableReply(old)) continue;
      drop.push(old);
      left -= old.ids.size;
      if (old.releaseRemote) {
        for (const id of old.ids) if (pending.get(id)?.remoteId) queued += 1;
      }
    }
    if (queued > 0 && unconfirmed.size + queued > MAX_UNCONFIRMED_RELEASES) {
      throw PluginError.fromWire(
        "unavailable",
        `the storefront has not confirmed releasing ${unconfirmed.size} fetched files`,
      );
    }
    for (const old of drop) forgetReply(old);
    flushReleasesLater();
  }
  return addReply(entries, now, release, false);
}

/**
 * Adds one reply's bodies to the registry, room already made.
 *
 * @param entries - The reply's bodies.
 * @param now - Current time (epoch milliseconds).
 * @param release - Releases the bodies' other-isolate halves, if any.
 * @param pinned - Never dropped to make room (see {@link registerFetchReply}).
 * @returns One handle per entry.
 */
function addReply(
  entries: readonly BodyEntry[],
  now: number,
  release: ReleaseRemote | undefined,
  pinned: boolean,
): FetchStreamRef[] {
  // A pinned reply counts as one the host is reading: never dropped for room.
  const reply: PendingReply = { reading: pinned, ids: new Set() };
  if (release) reply.releaseRemote = release;
  const refs = entries.map((body) => {
    const id = crypto.randomUUID();
    pending.set(id, { ...body, reply, expires: now + FETCH_STREAM_TTL_MS });
    reply.ids.add(id);
    return new FetchStreamRef(id);
  });
  if (reply.ids.size > 0) replies.add(reply);
  return refs;
}

/**
 * Registers one body as a reply of its own and returns its handle.
 *
 * @param open - Makes the body on the first read.
 * @param startOffset - Offset the reply promises.
 * @returns The handle for the reply capability table.
 * @throws {PluginError} `unavailable` when the registry is full.
 * @internal
 */
export function registerFetchStream(
  open: () => FetchBodyValue | Promise<FetchBodyValue>,
  startOffset: number,
): FetchStreamRef {
  const [ref] = registerFetchReply([{ open, startOffset }]);
  if (!ref) throw PluginError.fromWire("internal", "no fetched file stream registered");
  return ref;
}

/**
 * Opens a registered body for the host (the bridge's `GET /fetch/stream`).
 * Each id opens once. The host reads a reply's files one after another, so
 * once it opens one, the rest of that reply are kept until it opens or
 * releases them. A body that fails to open ends the host's drain, so the
 * rest of its reply are dropped with it, in both isolates.
 *
 * @param id - The handle's id.
 * @returns The body stream.
 * @throws {PluginError} `not_found` for an unknown or expired id;
 *   `unavailable` when a `Response` body is an HTTP failure or starts at
 *   another offset than the reply promised.
 * @internal
 */
export async function openFetchStream(id: string): Promise<ReadableStream<Uint8Array>> {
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
      if (sibling) sibling.expires = Number.POSITIVE_INFINITY;
    }
  }
  try {
    const value = await entry.open();
    return recordingFailure(id, bodyStream(value, entry.startOffset, entry.validator));
  } catch (err) {
    // The storefront may still hold the body that failed to open, as well
    // as the rest of its reply; releasing one it already let go of is
    // harmless.
    queueRelease(id, entry);
    forgetReply(reply);
    await flushReleases();
    throw err;
  }
}

/**
 * How long a body's mid-stream failure waits for the host to ask for it
 * (`GET /fetch/stream/failure`), in milliseconds. The host asks as soon as
 * its read fails.
 */
export const FETCH_STREAM_FAILURE_TTL_MS = 5 * 60 * 1000;

/** A body's recorded mid-stream failure and when it is dropped. */
interface RecordedFailure {
  /** The failure, settled for an RPC hop. */
  failure: SettledFailure;
  /** When the record expires (epoch milliseconds). */
  expires: number;
}

/**
 * Failures of opened bodies that broke after sending bytes, by id. The
 * bridge has already answered `200` by then, so the host reads the error
 * here instead of from the body.
 */
const failures = new Map<string, RecordedFailure>();

/**
 * Whether `err` names its own wire code: a {@link PluginError}, or one from
 * another copy of the SDK read structurally. Anything else (a runtime
 * `TypeError` from a dropped connection, say) carries no code to keep.
 *
 * @param err - The thrown value.
 * @returns `true` when the error carries a string `wireCode`.
 */
function isTypedFailure(err: unknown): boolean {
  return (
    err !== null &&
    typeof err === "object" &&
    typeof (err as { wireCode?: unknown }).wireCode === "string"
  );
}

/**
 * Records `err` as the mid-stream failure of body `id`, dropping expired
 * records and, past {@link MAX_PENDING_FETCH_STREAMS}, the oldest.
 *
 * Only a typed failure is recorded: an untyped one would settle as
 * `internal`, so it is left out and the host keeps the transport error its
 * read already failed with (an interrupted download stays retryable).
 *
 * @param id - The body's id.
 * @param err - What its stream failed with.
 */
function recordFailure(id: string, err: unknown): void {
  const now = Date.now();
  for (const [key, recorded] of failures) {
    if (recorded.expires <= now) failures.delete(key);
  }
  failures.delete(id);
  if (!isTypedFailure(err)) return;
  while (failures.size >= MAX_PENDING_FETCH_STREAMS) {
    const oldest = failures.keys().next().value;
    if (oldest === undefined) break;
    failures.delete(oldest);
  }
  failures.set(id, { failure: settledFailure(err), expires: now + FETCH_STREAM_FAILURE_TTL_MS });
}

/**
 * The stream of an opened body, recording the error it fails with after
 * sending bytes so the host can ask for it by id.
 *
 * @param id - The body's id.
 * @param source - The body.
 * @returns The same bytes; a failure is recorded, then passed on.
 */
function recordingFailure(
  id: string,
  source: ReadableStream<Uint8Array>,
): ReadableStream<Uint8Array> {
  const reader = source.getReader();
  return new ReadableStream<Uint8Array>({
    type: "bytes",
    async pull(controller) {
      let next: Awaited<ReturnType<typeof reader.read>>;
      try {
        next = await reader.read();
      } catch (err) {
        recordFailure(id, err);
        throw err;
      }
      if (next.done) {
        controller.close();
        (controller as ReadableByteStreamController).byobRequest?.respond(0);
        return;
      }
      // A copy (a Node `Buffer` slice is a view): enqueuing hands its
      // buffer to the stream.
      if (next.value.length > 0) controller.enqueue(new Uint8Array(next.value));
    },
    cancel(reason) {
      return reader.cancel(reason);
    },
  });
}

/**
 * Takes the recorded mid-stream failure of body `id` (the bridge's
 * `GET /fetch/stream/failure`); each record is answered once.
 *
 * @param id - The body's id.
 * @returns The failure, or `null` when its body did not fail after
 *   opening, or the record expired.
 * @internal
 */
export function takeFetchStreamFailure(id: string): SettledFailure | null {
  const recorded = failures.get(id);
  failures.delete(id);
  if (!recorded || recorded.expires <= Date.now()) return null;
  return recorded.failure;
}

/**
 * A body received from the storefront isolate whose mid-stream failure is
 * read back from there: a stream error loses its code and details on the
 * RPC hop, so when `source` fails, `lookup` asks the storefront for what
 * its body failed with and the stream fails with that.
 *
 * Bytes and a `Response` (how a Python storefront may answer) pass through
 * as they are: the reader checks a `Response` against the file's offset, and
 * neither has a recorded failure to ask for.
 *
 * @param source - The body as it crossed the hop.
 * @param lookup - Asks the storefront for the body's recorded failure.
 * @returns The same bytes, failing with the storefront's error when it
 *   recorded one, else with the error as it arrived.
 * @internal
 */
export function withRemoteFailure(
  source: FetchBodyValue,
  lookup: () => Promise<unknown>,
): FetchBodyValue {
  if (!(source instanceof ReadableStream)) return source;
  const reader = source.getReader();
  return new ReadableStream<Uint8Array>({
    type: "bytes",
    async pull(controller) {
      let next: Awaited<ReturnType<typeof reader.read>>;
      try {
        next = await reader.read();
      } catch (err) {
        let recorded: unknown = null;
        try {
          recorded = await lookup();
        } catch {
          recorded = null;
        }
        const failure = recorded as Partial<SettledFailure> | null;
        if (failure && typeof failure === "object" && typeof failure.code === "string") {
          throw PluginError.fromWire(
            failure.code || "internal",
            typeof failure.message === "string" ? failure.message : "",
            typeof failure.details === "string" ? failure.details : "",
          );
        }
        throw err;
      }
      if (next.done) {
        controller.close();
        (controller as ReadableByteStreamController).byobRequest?.respond(0);
        return;
      }
      // A copy (a Node `Buffer` slice is a view): enqueuing hands its
      // buffer to the stream.
      if (next.value.length > 0) controller.enqueue(new Uint8Array(next.value));
    },
    cancel(reason) {
      return reader.cancel(reason);
    },
  });
}

/** A failure as it crosses a Workers RPC hop: code, message and details text. */
export interface SettledFailure {
  /** Wire error code, as {@link PluginError.wireCode}. */
  code: string;
  /** Operator-facing message. */
  message: string;
  /** `details` as JSON object text; empty when there is none. */
  details: string;
}

/**
 * The outcome of opening a body, settled for a Workers RPC hop: the body, or
 * the failure as data. A thrown error loses its code and details on that
 * hop, so the storefront and the adapter answer with this instead and only
 * the final reader turns a failure back into a {@link PluginError}.
 */
export type SettledOpen = { ok: ReadableStream<Uint8Array> } | { err: SettledFailure };

/**
 * A thrown value as a {@link SettledFailure}, read structurally so an error
 * from another copy of the SDK keeps its code and details.
 *
 * @param err - The thrown value.
 * @returns Its code, message and details text.
 */
export function settledFailure(err: unknown): SettledFailure {
  const e = err as { wireCode?: unknown; code?: unknown; details?: unknown } | null;
  const code =
    e && typeof e === "object"
      ? typeof e.wireCode === "string"
        ? e.wireCode
        : typeof e.code === "string"
          ? e.code
          : "internal"
      : "internal";
  const message = err instanceof Error ? err.message : typeof err === "string" ? err : String(err);
  let details = "";
  if (err instanceof PluginError) {
    details = err.detailsText;
  } else {
    const raw = e && typeof e === "object" ? e.details : undefined;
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

/**
 * Opens a registered body and settles the outcome for an RPC hop (the
 * storefront's `openFetchStream`, and the adapter's for the bridge).
 *
 * @param id - The body's id here.
 * @returns The body, or the failure as data.
 * @internal
 */
export async function settleOpenFetchStream(id: string): Promise<SettledOpen> {
  try {
    return { ok: await openFetchStream(id) };
  } catch (err) {
    return { err: settledFailure(err) };
  }
}

/**
 * The body a settled open answered with, or its failure thrown again as a
 * {@link PluginError} with its code and details.
 *
 * @param reply - What the other isolate's `openFetchStream` returned.
 * @returns The body.
 * @throws {PluginError} The settled failure; `internal` for a reply that is
 *   neither arm.
 * @internal
 */
export function openedFetchBody(reply: unknown): FetchBodyValue {
  const settled = reply as { ok?: unknown; err?: Partial<SettledFailure> } | null;
  if (settled && typeof settled === "object" && settled.err && typeof settled.err === "object") {
    const { code, message, details } = settled.err;
    throw PluginError.fromWire(
      typeof code === "string" && code ? code : "internal",
      typeof message === "string" ? message : "",
      typeof details === "string" ? details : "",
    );
  }
  if (settled && typeof settled === "object" && "ok" in settled && settled.ok != null) {
    return settled.ok as FetchBodyValue;
  }
  throw PluginError.fromWire("internal", "openFetchStream answered neither a body nor an error");
}

/**
 * Releases one body the host let go of without opening it (the bridge's
 * `DELETE /fetch/stream`), here and in the storefront isolate. Releasing an
 * id whose storefront release is still unconfirmed sends it again; any
 * other unknown id is ignored.
 *
 * @param id - The handle's id.
 * @internal
 */
export async function releaseFetchStream(id: string): Promise<void> {
  const entry = pending.get(id);
  if (entry) {
    forget(id, entry);
    queueRelease(id, entry);
  }
  if (unconfirmed.size > 0) await flushReleases();
}

/**
 * The stream of one opened body, checking a `Response` against the promised
 * offset with {@link answerStep}.
 *
 * @param value - The opened body.
 * @param startOffset - Offset the reply promised.
 * @param validator - The file's validator in the reply, if any.
 * @returns The bytes.
 * @throws {PluginError} `unavailable` on an HTTP failure or offset mismatch.
 */
function bodyStream(
  value: FetchBodyValue,
  startOffset: number,
  validator?: string,
): ReadableStream<Uint8Array> {
  if (value instanceof Uint8Array) {
    return new Response(value).body ?? emptyStream();
  }
  if (value instanceof Response) {
    const step = answerStep(
      {
        status: value.status,
        contentRange: value.headers.get("content-range"),
        validator: responseValidator(value),
      },
      startOffset,
      validator,
    );
    switch (step.kind) {
      case "body":
        if (step.length === undefined) return value.body ?? emptyStream();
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

/**
 * An empty byte stream.
 *
 * @returns A stream that is already closed.
 */
function emptyStream(): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    type: "bytes",
    start(controller) {
      controller.close();
    },
  });
}

/** The parts of a store's answer that decide what happens to its body. */
export interface StoreAnswer {
  /** HTTP status. */
  status: number;
  /** The `Content-Range` value as sent, or `null` when absent. */
  contentRange: string | null;
  /** The answer's validator ({@link responseValidator}), if any. */
  validator: string | undefined;
}

/**
 * What to do with a store's answer to a body request.
 *
 * - `body`: the answer's body is the rest of the file, as promised; a `206`
 *   states its `length`, and a body that ends sooner or runs longer fails.
 * - `skip`: the answer is the whole file again; drop the first `count` bytes
 *   (and expect `length` more after them, from a `206`).
 * - `empty`: the host already holds the whole file; nothing is left to read.
 * - `fail`: the answer is not the promised bytes; `message` says why.
 */
export type AnswerStep =
  | { kind: "body"; length?: number }
  | { kind: "skip"; count: number; length?: number }
  | { kind: "empty" }
  | { kind: "fail"; message: string };

/**
 * Decides what to do with a store's answer to a body request (sans-IO).
 *
 * The rules, in order:
 *
 * 1. For a resumed request, an answer whose validator differs from the
 *    reply's (both present) is another version of the file: it fails,
 *    whatever its status.
 * 2. A `416` with `Content-Range: bytes *\/<startOffset>` for a resumed
 *    request is `empty`: the host already holds the whole file.
 * 3. Only a `200` (from byte 0) or a `206` with a valid
 *    `bytes start-end/total` range carries a body; anything else fails.
 *    The `bytes` unit matches in any letter case.
 * 4. A `206` must run to the file's end (`end + 1 == total`, or a total of
 *    `*`), never a shorter range a server chose to send.
 * 5. A body from byte 0 (a `200`, or a `206` from 0) for a resumed request
 *    whose validator equals the reply's (or neither has one) is the same
 *    file again (a store that ignores `Range`): `skip` the bytes the host
 *    holds.
 * 6. Otherwise the body must start exactly at `startOffset`.
 *
 * @param answer - The store's status, `Content-Range` and validator.
 * @param startOffset - Offset the reply promised.
 * @param validator - The file's validator in the reply, if any.
 * @returns The step.
 */
export function answerStep(
  answer: StoreAnswer,
  startOffset: number,
  validator?: string,
): AnswerStep {
  if (
    startOffset > 0 &&
    answer.validator !== undefined &&
    validator !== undefined &&
    answer.validator !== validator
  ) {
    return { kind: "fail", message: "store answered another version of the file" };
  }
  if (answer.status === 416 && startOffset > 0) {
    const held = parseUnsatisfiedRange(answer.contentRange);
    if (held === startOffset) return { kind: "empty" };
  }
  let range: ContentRange | undefined;
  if (answer.status === 206) {
    range = parseContentRange(answer.contentRange);
    if (range === undefined) {
      return { kind: "fail", message: "store answered HTTP 206 with a bad Content-Range" };
    }
    if (range.total !== undefined && range.end + 1 !== range.total) {
      return {
        kind: "fail",
        message: `store answered ${answer.contentRange ?? ""}, not the rest of the file`,
      };
    }
  } else if (answer.status !== 200) {
    return { kind: "fail", message: `store answered HTTP ${answer.status}` };
  }
  const begins = range?.start ?? 0;
  const length = range === undefined ? undefined : range.end - range.start + 1;
  if (begins === 0 && startOffset > 0 && answer.validator === validator) {
    if (length === undefined) return { kind: "skip", count: startOffset };
    if (length < startOffset) {
      return {
        kind: "fail",
        message: `store answered ${length} bytes, fewer than the ${startOffset} the host holds`,
      };
    }
    return { kind: "skip", count: startOffset, length: length - startOffset };
  }
  if (begins !== startOffset) {
    return {
      kind: "fail",
      message: `store answered from byte ${begins}, not the promised ${startOffset}`,
    };
  }
  return length === undefined ? { kind: "body" } : { kind: "body", length };
}

/** Parsed `Content-Range: bytes start-end/total`. */
interface ContentRange {
  /** First byte. */
  start: number;
  /** Last byte (inclusive). */
  end: number;
  /** Total length, when stated. */
  total?: number;
}

/**
 * Trims HTTP optional whitespace (spaces and tabs) from both ends.
 *
 * @param value - Header value.
 * @returns The value without leading or trailing spaces and tabs.
 */
function trimOws(value: string): string {
  return value.replace(/^[ \t]+|[ \t]+$/g, "");
}

/**
 * Parses a `bytes start-end/total` (or `/*`) `Content-Range` value. Numbers
 * are 1 to 15 ASCII digits, so they stay exact as JavaScript numbers.
 *
 * @param value - Header value.
 * @returns The range, or `undefined` when malformed.
 */
function parseContentRange(value: string | null): ContentRange | undefined {
  if (!value) return undefined;
  const m = /^bytes ([0-9]{1,15})-([0-9]{1,15})\/([0-9]{1,15}|\*)$/i.exec(trimOws(value));
  if (!m) return undefined;
  const start = Number(m[1]);
  const end = Number(m[2]);
  if (end < start) return undefined;
  const total = m[3] === "*" ? undefined : Number(m[3]);
  if (total !== undefined && end >= total) return undefined;
  return { start, end, total };
}

/**
 * Parses the `bytes *\/<length>` `Content-Range` of a `416`.
 *
 * @param value - Header value.
 * @returns The length, or `undefined` when malformed.
 */
function parseUnsatisfiedRange(value: string | null): number | undefined {
  const m = /^bytes \*\/([0-9]{1,15})$/i.exec(trimOws(value ?? ""));
  return m ? Number(m[1]) : undefined;
}

/**
 * The validator a `Response` carries: a strong `ETag`, else `Last-Modified`,
 * when it fits `MAX_FETCH_VALIDATOR_BYTES`.
 *
 * @param response - The store's answer.
 * @returns The validator, or `undefined`.
 */
export function responseValidator(response: Response): string | undefined {
  const etag = response.headers.get("etag");
  const candidate =
    etag && !etag.startsWith("W/") ? etag : (response.headers.get("last-modified") ?? undefined);
  if (!candidate) return undefined;
  return new TextEncoder().encode(candidate).length <= MAX_FETCH_VALIDATOR_BYTES
    ? candidate
    : undefined;
}

/**
 * Whether `key` is a valid fetched-file key: 1 to `MAX_FETCH_KEY_BYTES` of `[a-z0-9-]`,
 * and not a name Windows keeps for a device (`con`, `prn`, `aux`, `nul`,
 * `com0`-`com9`, `lpt0`-`lpt9`), which the host refuses on every platform.
 *
 * @param key - Candidate key.
 * @returns `true` when the host accepts it.
 */
export function isValidFetchKey(key: string): boolean {
  return (
    key.length >= 1 &&
    key.length <= MAX_FETCH_KEY_BYTES &&
    /^[a-z0-9-]+$/.test(key) &&
    !/^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])$/.test(key)
  );
}

/**
 * The resume entry the host sent for `key`, if any.
 *
 * @param params - The `fetchTitle` params.
 * @param key - File key.
 * @returns The host's held offset and echoed validator, or `undefined`.
 */
export function fetchResume(params: FetchTitleParams, key: string): FetchResume | undefined {
  return (params.resume ?? []).find((entry) => entry.key === key);
}

/**
 * A lazy body that downloads `url` from where the host left off.
 *
 * When the host holds part of `key` and `validator` (the store's current
 * one) matches the echoed one, or neither has one, the body asks for
 * `Range: bytes=<offset>-` (with `If-Range` when there is a validator) and
 * the file's `startOffset` is that offset; otherwise it starts at 0. The
 * request is made on the host's first read.
 *
 * @param params - The `fetchTitle` params.
 * @param key - File key.
 * @param url - Where the file is.
 * @param init - Extra request options (headers are merged).
 * @param validator - The store's current validator, when the guest knows it.
 * @returns `startOffset`, `body` and `validator` (when given) for a {@link FetchedFile}.
 */
export function resumableBody(
  params: FetchTitleParams,
  key: string,
  url: string,
  init: RequestInit = {},
  validator?: string,
): Pick<FetchedFile, "startOffset" | "body" | "validator"> {
  const held = fetchResume(params, key);
  const same = (held?.validator ?? undefined) === validator;
  const startOffset = held && held.offset > 0 && same ? held.offset : 0;
  const body = async (): Promise<FetchBodyValue> => {
    const headers = new Headers(init.headers);
    headers.delete("range");
    headers.delete("if-range");
    if (startOffset > 0) {
      headers.set("range", `bytes=${startOffset}-`);
      if (validator) headers.set("if-range", validator);
    }
    return fetch(url, { ...init, headers });
  };
  return validator === undefined ? { startOffset, body } : { startOffset, body, validator };
}

/**
 * A byte stream of `source` after its first `skip` bytes, holding it to the
 * `length` the store stated, when it stated one.
 *
 * @param source - The store's body.
 * @param skip - Bytes to drop from the front (the ones the host holds).
 * @param length - Bytes expected after them, if known.
 * @returns The rest of the stream.
 * @throws {PluginError} `unavailable` (on read) when the source ends before
 *   `skip` bytes, or before or past `length` bytes after them.
 */
function trimmedStream(
  source: ReadableStream<Uint8Array>,
  skip: number,
  length?: number,
): ReadableStream<Uint8Array> {
  const reader = source.getReader();
  let skipLeft = skip;
  let sent = 0;
  return new ReadableStream<Uint8Array>({
    type: "bytes",
    async pull(controller) {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) {
          if (skipLeft > 0) {
            throw PluginError.fromWire(
              "unavailable",
              `store sent ${skip - skipLeft} of the ${skip} bytes the host holds`,
            );
          }
          if (length !== undefined && sent < length) {
            throw PluginError.fromWire(
              "unavailable",
              `store sent ${sent} of the ${length} bytes it promised`,
            );
          }
          controller.close();
          // A BYOB read waiting at the end completes with zero bytes: closing
          // alone does not answer it.
          (controller as ReadableByteStreamController).byobRequest?.respond(0);
          return;
        }
        let chunk = value;
        if (skipLeft > 0) {
          const dropped = Math.min(skipLeft, chunk.length);
          skipLeft -= dropped;
          chunk = chunk.subarray(dropped);
        }
        if (chunk.length === 0) continue;
        if (length !== undefined && sent + chunk.length > length) {
          void reader.cancel();
          throw PluginError.fromWire(
            "unavailable",
            `store sent more than the ${length} bytes it promised`,
          );
        }
        sent += chunk.length;
        // A copy: enqueuing hands its buffer to the stream.
        controller.enqueue(chunk.slice());
        return;
      }
    },
    cancel(reason) {
      return reader.cancel(reason);
    },
  });
}

/**
 * A registered body as it crosses from the storefront entrypoint to the
 * adapter: the author isolate keeps the body and hands back its id.
 *
 * @internal
 */
export interface FetchStreamMarker {
  /** Registry id in the storefront's isolate. */
  fetchStream: string;
}

/** A fetch reply whose bodies are {@link FetchStreamMarker}s. */
export interface MarkedFetch extends Omit<PlainFetch, "files"> {
  /** The files, bodies replaced by markers. */
  files: Array<Omit<FetchedStream, "body"> & { body: FetchStreamMarker }>;
}

/**
 * Storefront side: checks a streamed fetch, registers each body in this
 * isolate and replaces it with a marker.
 *
 * @param fetched - What `fetchTitle` returned.
 * @returns The reply with markers.
 * @throws {PluginError} `invalid_params` for a bad or repeated key, too
 *   many files, or an already-made `Response` or stream body.
 * @internal
 */
export function prepareFetchReply(fetched: StreamedFetch): MarkedFetch {
  const files = Array.isArray(fetched.files) ? fetched.files : [];
  if (files.length > MAX_FETCHED_FILES) {
    throw PluginError.fromWire(
      "invalid_params",
      `fetch returned ${files.length} files, more than ${MAX_FETCHED_FILES}`,
    );
  }
  const seen = new Set<string>();
  const checked = files.map((file) => {
    if (!isValidFetchKey(file.key) || seen.has(file.key)) {
      throw PluginError.fromWire("invalid_params", `bad or repeated fetched file key ${file.key}`);
    }
    seen.add(file.key);
    const { body, ...meta } = file;
    if (body instanceof Response || body instanceof ReadableStream) {
      throw PluginError.fromWire(
        "invalid_params",
        `fetched file ${file.key}: return a function that makes the body, so it is opened when the host reads the file`,
      );
    }
    const startOffset = file.startOffset ?? 0;
    const open = typeof body === "function" ? body : (): FetchBodyValue => body;
    return { meta, startOffset, open, validator: file.validator ?? undefined };
  });
  // Every file checked; register the whole reply at once.
  const refs = registerFetchReply(checked);
  const marked = checked.map(({ meta, startOffset }, i) => ({
    ...meta,
    startOffset,
    body: { fetchStream: refs[i]?.id ?? "" },
  }));
  return { ...fetched, files: marked };
}

/**
 * Adapter side: turns a marked reply into the wire reply, registering one
 * adapter-side body per file that opens the storefront's body through
 * `open` on the host's first read.
 *
 * @param marked - The storefront's marked reply.
 * @param open - Opens one storefront-side body by its marker id.
 * @param release - Releases storefront-side bodies by their marker ids, when
 *   the host lets go of a file unopened or a body fails to open.
 * @returns The reply, each `body` a {@link FetchStreamRef}.
 * @throws {PluginError} `internal` when a file carries no marker.
 * @internal
 */
export function adoptFetchReply(
  marked: MarkedFetch,
  open: (id: string) => Promise<FetchBodyValue>,
  release?: (ids: string[]) => Promise<void>,
): PlainFetch {
  const listed = Array.isArray(marked?.files) ? marked.files : [];
  const ids = listed.map((file) => {
    const id = file.body?.fetchStream;
    if (typeof id !== "string" || !id) {
      throw PluginError.fromWire("internal", `fetched file ${file.key} has no body`);
    }
    return id;
  });
  const refs = registerFetchReply(
    listed.map((file, i) => ({
      open: () => open(ids[i] ?? ""),
      startOffset: file.startOffset,
      validator: file.validator ?? undefined,
      remoteId: ids[i] ?? "",
    })),
    release,
    new Set(ids),
  );
  const files = listed.map((file, i) => ({
    ...file,
    body: refs[i] as unknown as FetchedStream["body"],
  }));
  return { ...marked, files };
}

/**
 * Both sides in one isolate (tests and the testkit): checks, registers and
 * returns the wire reply.
 *
 * @param fetched - What `fetchTitle` returned.
 * @returns The wire reply.
 * @internal
 */
export function toWireFetch(fetched: StreamedFetch): PlainFetch {
  const marked = prepareFetchReply(fetched);
  try {
    return adoptFetchReply(marked, openFetchStream);
  } catch (err) {
    // Refused for room: the storefront half goes too, not left behind.
    releaseFetchStreams(marked.files.map((file) => file.body.fetchStream));
    throw err;
  }
}

/**
 * Drops the named bodies that are still pending (a drain that ended before
 * opening them); other ids are left alone.
 *
 * @param ids - Registry ids.
 * @internal
 */
export function releaseFetchStreams(ids: readonly string[]): void {
  for (const id of ids) {
    const entry = pending.get(id);
    if (entry) forget(id, entry);
  }
}

/**
 * Drops every pending body (tests).
 *
 * @internal
 */
export function clearFetchStreams(): void {
  failures.clear();
  pending.clear();
  replies.clear();
  unconfirmed.clear();
}
