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
 * host reads each file in a later request than `fetchTitle`. This matches the Rust SDK's `FetchBody::lazy`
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

/** One registered body. */
interface PendingStream {
  /** Makes the body. */
  open: () => FetchBodyValue | Promise<FetchBodyValue>;
  /** Offset the reply promised for this body. */
  startOffset: number;
  /** When the entry expires (epoch milliseconds). */
  expires: number;
}

/** Bodies waiting for their first read, by id. */
const pending = new Map<string, PendingStream>();

/**
 * Drops expired entries.
 *
 * @param now - Current time (epoch milliseconds).
 */
function sweep(now: number): void {
  for (const [id, entry] of pending) {
    if (entry.expires <= now) pending.delete(id);
  }
}

/**
 * Registers one body and returns its handle.
 *
 * @param open - Makes the body on the first read.
 * @param startOffset - Offset the reply promises.
 * @returns The handle for the reply capability table.
 * @throws {PluginError} `unavailable` when too many bodies are pending.
 * @internal
 */
export function registerFetchStream(
  open: () => FetchBodyValue | Promise<FetchBodyValue>,
  startOffset: number,
): FetchStreamRef {
  const now = Date.now();
  sweep(now);
  if (pending.size >= MAX_PENDING_FETCH_STREAMS) {
    throw PluginError.fromWire(
      "unavailable",
      `more than ${MAX_PENDING_FETCH_STREAMS} fetched files are waiting for the host`,
    );
  }
  const id = crypto.randomUUID();
  pending.set(id, { open, startOffset, expires: now + FETCH_STREAM_TTL_MS });
  return new FetchStreamRef(id);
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
  pending.delete(id);
  // The host reads files one after another; once it has started, the rest
  // of the reply waits a day, however long one file takes to transfer.
  const expires = Date.now() + FETCH_STREAM_READING_TTL_MS;
  for (const other of pending.values()) other.expires = expires;
  const value = await entry.open();
  return bodyStream(value, entry.startOffset);
}

/**
 * The stream of one opened body, checking a `Response` against the promised offset.
 *
 * @param value - The opened body.
 * @param startOffset - Offset the reply promised.
 * @returns The bytes.
 * @throws {PluginError} `unavailable` on an HTTP failure or offset mismatch.
 */
function bodyStream(value: FetchBodyValue, startOffset: number): ReadableStream<Uint8Array> {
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
  return { start, total };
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
 * @returns `startOffset` and `body` for a {@link FetchedFile}.
 */
export function resumableBody(
  params: FetchTitleParams,
  key: string,
  url: string,
  init: RequestInit = {},
  validator?: string,
): Pick<FetchedFile, "startOffset" | "body"> {
  const held = fetchResume(params, key);
  const same = (held?.validator ?? undefined) === validator;
  const startOffset = held && held.offset > 0 && same ? held.offset : 0;
  const body = async (): Promise<FetchBodyValue> => {
    const headers = new Headers(init.headers);
    if (startOffset > 0) {
      headers.set("range", `bytes=${startOffset}-`);
      if (validator) headers.set("if-range", validator);
    }
    return fetch(url, { ...init, headers });
  };
  return { startOffset, body };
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
  const marked = files.map((file) => {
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
    const ref = registerFetchStream(open, startOffset);
    return { ...meta, startOffset, body: { fetchStream: ref.id } };
  });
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
  const files = (Array.isArray(marked?.files) ? marked.files : []).map((file) => {
    const id = file.body?.fetchStream;
    if (typeof id !== "string" || !id) {
      throw PluginError.fromWire("internal", `fetched file ${file.key} has no body`);
    }
    return {
      ...file,
      body: registerFetchStream(
        () => open(id),
        file.startOffset,
      ) as unknown as FetchedStream["body"],
    };
  });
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
 * Drops every pending body (tests).
 *
 * @internal
 */
export function clearFetchStreams(): void {
  pending.clear();
}
