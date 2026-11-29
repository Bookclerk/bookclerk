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

/** How long a registered body waits for the host before it is dropped, in milliseconds. */
export const FETCH_STREAM_TTL_MS = 60 * 60 * 1000;

/**
 * How long the rest of a reply waits once the host has started reading it,
 * in milliseconds: a day, like the Rust SDK's scratch sweep, so a slow
 * transfer of one large file does not outlive its siblings.
 */
export const FETCH_STREAM_READING_TTL_MS = 24 * 60 * 60 * 1000;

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
}

/** One registered body. */
interface PendingStream extends BodyEntry {
  /** The reply it belongs to. */
  reply: PendingReply;
  /** When the entry expires (epoch milliseconds). */
  expires: number;
}

/** One registered reply: its bodies are renewed and evicted together. */
interface PendingReply {
  /** Whether the host has opened one of its bodies. */
  reading: boolean;
  /** Ids of its bodies not opened yet. */
  ids: Set<string>;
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
 * make room (a host that gave up on a reply never opens the rest of it).
 *
 * @param entries - The reply's bodies.
 * @returns One handle per entry.
 * @throws {PluginError} `unavailable` when replies the host is reading fill the registry.
 * @internal
 */
export function registerFetchReply(entries: readonly BodyEntry[]): FetchStreamRef[] {
  const now = Date.now();
  sweep(now);
  for (const old of replies) {
    if (pending.size + entries.length <= MAX_PENDING_FETCH_STREAMS) break;
    if (old.reading) continue;
    for (const id of [...old.ids]) {
      const entry = pending.get(id);
      if (entry) forget(id, entry);
    }
  }
  if (pending.size + entries.length > MAX_PENDING_FETCH_STREAMS) {
    throw PluginError.fromWire(
      "unavailable",
      `more than ${MAX_PENDING_FETCH_STREAMS} fetched files are waiting for the host`,
    );
  }
  const reply: PendingReply = { reading: false, ids: new Set() };
  const refs = entries.map(({ open, startOffset, validator }) => {
    const id = crypto.randomUUID();
    pending.set(id, { open, startOffset, validator, reply, expires: now + FETCH_STREAM_TTL_MS });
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
 * Each id opens once.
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
  const entry = pending.get(id);
  if (!entry) {
    throw PluginError.fromWire("not_found", "no such fetched file stream");
  }
  forget(id, entry);
  // The host reads a reply's files one after another; once it has started,
  // the rest of that reply waits a day, however long one file takes.
  entry.reply.reading = true;
  const expires = Date.now() + FETCH_STREAM_READING_TTL_MS;
  for (const other of entry.reply.ids) {
    const sibling = pending.get(other);
    if (sibling) sibling.expires = expires;
  }
  const value = await entry.open();
  return bodyStream(value, entry.startOffset, entry.validator);
}

/**
 * The stream of one opened body, checking a `Response` against the promised offset.
 *
 * A `200` for a body promised from a later offset is the whole file again
 * (a store that ignores `Range`); when it is the same file, its validator
 * equal to the reply's (or neither has one), the bytes the host holds are
 * skipped instead of failing every retry.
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
    if (endsAt(value, startOffset)) {
      void value.body?.cancel();
      return emptyStream();
    }
    const begins = responseStart(value);
    if (begins === undefined) {
      void value.body?.cancel();
      throw PluginError.fromWire("unavailable", `store answered HTTP ${value.status}`);
    }
    if (!reachesEnd(value)) {
      void value.body?.cancel();
      throw PluginError.fromWire(
        "unavailable",
        `store answered ${value.headers.get("content-range") ?? ""}, not the rest of the file`,
      );
    }
    if (begins === 0 && startOffset > 0 && (responseValidator(value) ?? undefined) === validator) {
      return skipBytes(value.body ?? emptyStream(), startOffset);
    }
    if (begins !== startOffset) {
      void value.body?.cancel();
      throw PluginError.fromWire(
        "unavailable",
        `store answered from byte ${begins}, not the promised ${startOffset}`,
      );
    }
    return value.body ?? emptyStream();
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
    start(controller) {
      controller.close();
    },
  });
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
 * Parses a `bytes start-end/total` (or `/*`) `Content-Range` value.
 *
 * @param value - Header value.
 * @returns The range, or `undefined` when malformed.
 */
function parseContentRange(value: string | null): ContentRange | undefined {
  if (!value) return undefined;
  const m = /^bytes (\d{1,15})-(\d{1,15})\/(\d{1,15}|\*)$/.exec(value.trim());
  if (!m) return undefined;
  const start = Number(m[1]);
  const end = Number(m[2]);
  if (end < start) return undefined;
  const total = m[3] === "*" ? undefined : Number(m[3]);
  if (total !== undefined && end >= total) return undefined;
  return { start, end, total };
}

/**
 * Where a `Response` body begins in the file: `0` for a `200`, the
 * `Content-Range` start for a `206`, `undefined` for anything else.
 *
 * @param response - The store's answer.
 * @returns The offset, or `undefined` when the answer is not a body.
 */
function responseStart(response: Response): number | undefined {
  if (response.status === 200) return 0;
  if (response.status === 206) {
    return parseContentRange(response.headers.get("content-range"))?.start;
  }
  return undefined;
}

/**
 * Whether a `206` runs to the end of the file: its range ends at the last
 * byte of the stated total (a body must be the file's whole suffix, not a
 * shorter range a server chose to send). A `200`, or a total of `*`, counts.
 *
 * @param response - The store's answer.
 * @returns `false` when the range stops before the stated end.
 */
function reachesEnd(response: Response): boolean {
  if (response.status !== 206) return true;
  const range = parseContentRange(response.headers.get("content-range"));
  return range !== undefined && (range.total === undefined || range.end + 1 === range.total);
}

/**
 * Whether a `416` says the file ends exactly where the host's copy does:
 * `Content-Range: bytes *\/<startOffset>` for a resumed request. The host
 * already holds the whole file then, so the body is empty rather than a
 * failure (a range from a file's end is unsatisfiable).
 *
 * @param response - The store's answer.
 * @param startOffset - Offset the reply promised.
 * @returns `true` when nothing is left to read.
 */
function endsAt(response: Response, startOffset: number): boolean {
  if (response.status !== 416 || startOffset <= 0) return false;
  const m = /^bytes \*\/(\d{1,15})$/.exec((response.headers.get("content-range") ?? "").trim());
  return m !== null && Number(m[1]) === startOffset;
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
 * Whether `key` is a valid fetched-file key: 1 to `MAX_FETCH_KEY_BYTES` of `[a-z0-9-]`.
 *
 * @param key - Candidate key.
 * @returns `true` when the host accepts it.
 */
export function isValidFetchKey(key: string): boolean {
  return key.length >= 1 && key.length <= MAX_FETCH_KEY_BYTES && /^[a-z0-9-]+$/.test(key);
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
 * The stream after its first `count` bytes.
 *
 * @param stream - The whole file.
 * @param count - Bytes to drop from the front.
 * @returns The rest of the stream.
 * @throws {PluginError} `unavailable` (on read) when the stream is shorter than `count`.
 */
function skipBytes(stream: ReadableStream<Uint8Array>, count: number): ReadableStream<Uint8Array> {
  let left = count;
  return stream.pipeThrough(
    new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, controller) {
        if (left >= chunk.length) {
          left -= chunk.length;
          return;
        }
        controller.enqueue(chunk.slice(left));
        left = 0;
      },
      flush() {
        if (left > 0) {
          throw PluginError.fromWire(
            "unavailable",
            `store sent ${count - left} of the ${count} bytes the host holds`,
          );
        }
      },
    }),
  );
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
 * @returns The reply, each `body` a {@link FetchStreamRef}.
 * @throws {PluginError} `internal` when a file carries no marker.
 * @internal
 */
export function adoptFetchReply(
  marked: MarkedFetch,
  open: (id: string) => Promise<ReadableStream<Uint8Array>>,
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
    })),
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
  return adoptFetchReply(prepareFetchReply(fetched), openFetchStream);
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
  pending.clear();
  replies.clear();
}
