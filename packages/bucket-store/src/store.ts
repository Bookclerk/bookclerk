/**
 * A bucket behind an S3 API as an SDK `ObjectStore`: Cloudflare R2, Amazon
 * S3, or an S3-compatible store such as MinIO.
 *
 * Requests are signed with {@link signRequest} and replies read with the
 * `s3-xml` readers. Objects keep what the native guests wrote, so a bucket
 * moves between them without a rewrite:
 *
 * - The body's SHA-256 and the commit token ride as `x-amz-meta-sha256`
 *   and `x-amz-meta-commit-token`.
 * - A multipart write whose digest was not declared up front records it
 *   afterwards in a sidecar, `<key>.bookclerk-integrity/<hex of ETag>.json`,
 *   which a read trusts only while the object still has that ETag. Sidecars
 *   are hidden from listings and removed with their object.
 *
 * R2 and Amazon S3 enforce `If-Match` and `If-None-Match` on `PutObject`
 * and `CompleteMultipartUpload` atomically. Some S3-compatible stores accept
 * the headers and ignore them, so a store built with `conditions: "probe"`
 * trusts them only after it has seen the store refuse both on a scratch
 * object; until then, and on a store that does not, a conditional write
 * checks the object first and is not atomic. `If-Match` on `DeleteObject` is
 * separate: Amazon S3 enforces it, R2 documents no conditional delete, and
 * many compatible stores ignore the header and delete anyway. A
 * version-checked delete there is refused as `unsupported` until a scratch
 * object has shown that the store keeps an object whose ETag differs; it
 * never becomes a check followed by a plain delete. A failed multipart upload is
 * aborted; one left behind by an isolate that stopped mid-write is removed
 * by the bucket's lifecycle rule (R2 has one by default, aborting after
 * seven days).
 *
 * The R2 and S3 guests carry byte-identical copies of this module; the S3
 * guest's tests check that they stay so.
 */

import {
  PluginError,
  type ByteRange,
  type ObjectInfo,
  type ObjectPage,
  type ObjectStore,
  type ObjectWrite,
  type StoredObject,
  type WriteCondition,
  type WrittenObject,
} from "@bookclerk/plugin-sdk/workerd";

import {
  BodyTally,
  discard,
  readPart,
  readReply,
  remote,
  sizedBody,
  type PartSource,
} from "./body.ts";
import { hex, parseSha256Hex, Sha256Stream, sha256Hex } from "./hash.ts";
import {
  MAX_S3_REPLY_BYTES,
  S3ReplyError,
  completeBody,
  count,
  keyProblem,
  parseErrorReply,
  parseListResult,
  parseResultEtag,
  parseUploadId,
  quoted,
} from "./s3-xml.ts";
import { EMPTY_SHA256, objectPath, signRequest, uriEncode, type S3Credentials } from "./sigv4.ts";

/** Tries per retryable request. */
const ATTEMPTS = 4;
/** Smallest part of a multipart write (R2 asks at least 5 MiB). */
export const MULTIPART_PART_SIZE = 8 * 1024 * 1024;
/** Most parts in one upload. */
export const MAX_PARTS = 10_000;
/** Parts one write may send, within the isolate's subrequest limit. */
export const PART_REQUEST_BUDGET = 900;
/** Largest part: the isolate holds a part in memory. */
const MAX_PART_BYTES = 64 * 1024 * 1024;
/** Largest object a write can reach. */
export const MAX_OBJECT_BYTES = MAX_PART_BYTES * PART_REQUEST_BUDGET;
/** Largest single `CopyObject`; bigger objects are copied in parts. */
const COPY_OBJECT_MAX_BYTES = 5 * 1024 * 1024 * 1024;
/** Part size of a copy in parts. */
const COPY_PART_BYTES = 1024 * 1024 * 1024;
/** Listing pages that may come back empty (all sidecars) before giving up. */
const MAX_EMPTY_HOPS = 8;
/** How long a request may wait for its reply headers. */
const SEND_DEADLINE_MS = 300_000;
/** Largest sidecar read. */
const MAX_SIDECAR_BYTES = 4096;
/** Folder under each object that holds its integrity sidecars. */
const SIDECAR_FOLDER = ".bookclerk-integrity/";

/** The `If-Match` value the condition probe sends, which no real ETag equals. */
const PROBE_MISMATCH = '"bookclerk-probe-mismatch"';

/** The `fetch` the store sends with (the isolate's own, or a test double). */
export type Fetcher = (input: string, init: RequestInit) => Promise<Response>;

/**
 * Hands out the access key for the next request. A source of temporary
 * credentials caches them and refreshes them before they expire.
 */
export type CredentialSource = () => Promise<S3Credentials>;

/** How requests name the bucket. */
export type Addressing = "path" | "virtual";

/** How far the store trusts the service with write conditions. */
export type ConditionTrust = "enforced" | "probe";

/** How to reach one bucket. */
export interface BucketSettings {
  /**
   * The S3 endpoint origin, such as `https://<account>.r2.cloudflarestorage.com`
   * or `https://s3.us-east-1.amazonaws.com`.
   */
  endpoint: string;
  /** The bucket's name. */
  bucket: string;
  /** Prefix under which every key is stored (may be empty). */
  prefix: string;
  /** The access key, or where to get it before each request. */
  credentials: S3Credentials | CredentialSource;
  /** The region requests are signed for; `auto` when absent (R2). */
  region?: string;
  /**
   * `path` sends `/<bucket>/<key>` to the endpoint (the default); `virtual`
   * sends `/<key>` to `<bucket>.<endpoint host>`. A bucket name that is not
   * a plain DNS label (dots, upper case) always uses `path`, because a
   * dotted host breaks the endpoint's TLS wildcard.
   */
  addressing?: Addressing;
  /**
   * `enforced` (the default) when the service is known to refuse failed
   * write conditions; `probe` to check once before trusting them.
   */
  conditions?: ConditionTrust;
  /**
   * Whether `DeleteObject` is known to refuse a failed `If-Match`:
   * `enforced` for Amazon S3, `probe` (the default) to check once before
   * trusting it.
   */
  deleteConditions?: ConditionTrust;
  /** The service's name in errors, such as `R2` or `S3`; `S3` when absent. */
  label?: string;
  /**
   * Whether an `http://` endpoint is accepted (a store on the operator's
   * own network); only `https://` when absent.
   */
  allowHttp?: boolean;
}

/** What the store runs on; tests replace each. */
export interface BucketRuntime {
  /** Sends requests. */
  fetch: Fetcher;
  /** Waits between retries; `setTimeout` when absent. */
  sleep?: (ms: number) => Promise<void>;
  /** The clock requests are signed with. */
  now?: () => Date;
  /** Smallest part size, in bytes; {@link MULTIPART_PART_SIZE} when absent. */
  partFloor?: number;
  /** Largest single-call copy, in bytes (tests shrink it). */
  copyObjectMaxBytes?: number;
  /** Part size of a copy in parts, in bytes (tests shrink it). */
  copyPartBytes?: number;
}

/** One request to send. */
interface Call {
  /** HTTP method. */
  method: "GET" | "HEAD" | "PUT" | "POST" | "DELETE";
  /** The full object key, or `""` for the bucket. */
  key: string;
  /** Query parameters. */
  query?: [string, string][];
  /** Headers to send and sign. */
  headers?: Record<string, string>;
  /** The body. */
  body?: Uint8Array<ArrayBuffer>;
  /** Whether a 5xx, 429 or network failure is tried again. */
  retry: boolean;
  /** The operation, for errors. */
  what: string;
}

/** A sidecar record: the digest and token of one object body, by its ETag. */
interface Sidecar {
  /** The ETag of the body the record describes. */
  etag: string;
  /** Lower-case hex SHA-256 of that body. */
  sha256_hex?: string;
  /** The commit token it was written under. */
  commit_token?: string;
}

/** Builds a plugin error. */
const fail = (code: string, message: string): PluginError => PluginError.fromWire(code, message);

/**
 * Normalizes a key prefix: no leading `/`, and a trailing `/` unless empty.
 *
 * @param prefix - The setting.
 * @returns The prefix keys are stored under.
 */
export function normalizePrefix(prefix: string): string {
  let trimmed = prefix.trim();
  while (trimmed.startsWith("/")) trimmed = trimmed.slice(1);
  if (trimmed === "") return "";
  return trimmed.endsWith("/") ? trimmed : `${trimmed}/`;
}

/**
 * The part size of a write: at least `floor`, grown so a declared length
 * fits in {@link PART_REQUEST_BUDGET} parts.
 *
 * @param floor - The smallest part.
 * @param declared - The declared length, when known.
 * @returns The part size.
 * @throws {PluginError} `payload_too_large` when the object cannot fit.
 */
export function partSizeFor(floor: number, declared?: number): number {
  let size = floor;
  if (declared !== undefined && declared > size * PART_REQUEST_BUDGET) {
    const mib = 1024 * 1024;
    size = Math.max(size, Math.ceil(declared / PART_REQUEST_BUDGET / mib) * mib);
  }
  if (size > MAX_PART_BYTES) {
    throw fail("payload_too_large", `object length ${declared ?? 0} is too large for one write`);
  }
  return size;
}

/**
 * Whether `value` may be sent as a header value as it is: printable ASCII
 * and spaces, no surrounding space.
 *
 * @param value - The value.
 * @returns `true` when it may.
 */
export function headerSafe(value: string): boolean {
  return value === value.trim() && /^[\x20-\x7e]*$/.test(value);
}

/**
 * The sidecar key of an object's body.
 *
 * @param fullKey - The object's full key.
 * @param etag - The body's quoted ETag.
 * @returns `<key>.bookclerk-integrity/<hex of the ETag's bytes>.json`.
 */
export function sidecarKey(fullKey: string, etag: string): string {
  return `${fullKey}${SIDECAR_FOLDER}${hex(new TextEncoder().encode(etag))}.json`;
}

/**
 * Whether a full key is a sidecar.
 *
 * @param fullKey - The key.
 * @returns `true` for keys inside an integrity folder.
 */
export function isSidecar(fullKey: string): boolean {
  return fullKey.includes(SIDECAR_FOLDER);
}

/**
 * The `If-Match` value for deleting the body with `etag`: exactly one
 * strong, quoted ETag. Anything a service could read as more than that one
 * body (`*`, a list, a weak tag) is refused, as are spaces, control and
 * non-ASCII characters, so no identity can widen what a delete removes. The
 * ETags of S3 and R2 hold none of these.
 *
 * @param etag - The ETag a listing or probe reported, quoted or bare.
 * @returns The header value, or `null` when `etag` is not one strong ETag.
 */
export function deleteCondition(etag: string): string | null {
  const value = quoted(etag);
  // Printable ASCII between the quotes, without `"`, `*` and `,`.
  return /^"[\x21\x23-\x29\x2b\x2d-\x7e]+"$/.test(value) ? value : null;
}

/**
 * Reads a sidecar record.
 *
 * @param bytes - The sidecar body.
 * @param etag - The ETag the object has now.
 * @returns The record, or `null` when it is unreadable or describes
 *   another body.
 */
export function parseSidecar(bytes: Uint8Array, etag: string): Sidecar | null {
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes)) as unknown;
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  if (record["etag"] !== etag) return null;
  const out: Sidecar = { etag };
  if (typeof record["sha256_hex"] === "string") out.sha256_hex = record["sha256_hex"];
  if (typeof record["commit_token"] === "string") out.commit_token = record["commit_token"];
  return out;
}

/**
 * The HTTP date in a header, as Unix milliseconds.
 *
 * @param value - The header value.
 * @returns The time, or `undefined`.
 */
function httpDateMs(value: string | null): number | undefined {
  if (value === null) return undefined;
  const ms = Date.parse(value);
  return Number.isFinite(ms) && ms >= 0 ? ms : undefined;
}

/**
 * The precondition header of a write.
 *
 * @param condition - The condition, or `null`.
 * @returns The header, or nothing.
 */
function conditionHeaders(condition: WriteCondition | null): Record<string, string> {
  if (condition === null) return {};
  return condition.kind === "ifNoneMatch"
    ? { "if-none-match": "*" }
    : { "if-match": condition.etag };
}

/**
 * Whether a bucket name may lead a virtual-hosted host name: lower-case
 * letters, digits and hyphens, 3 to 63 characters, no dots.
 *
 * @param bucket - The bucket's name.
 * @returns `true` when it may.
 */
export function virtualHostable(bucket: string): boolean {
  return /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(bucket);
}

/**
 * Whether a probe request was refused for its precondition.
 *
 * @param reply - The reply.
 * @returns `true` for 412, or 409 (a conditional request conflict).
 */
function refusedPrecondition(reply: Response): boolean {
  return reply.status === 412 || reply.status === 409;
}

/**
 * Whether a refused probe says nothing about the store's conditions: the key
 * lacks a permission, or the service is busy or failing. `501 Not
 * Implemented` does say something: the header is not supported.
 *
 * @param reply - The reply.
 * @returns `true` when the probe should be asked again later.
 */
function inconclusive(reply: Response): boolean {
  const { status } = reply;
  return status === 401 || status === 403 || status === 429 || (status >= 500 && status !== 501);
}

/** A bucket; see the module docs. */
export class BucketStore implements ObjectStore {
  /** Copies run on the service. */
  readonly serverCopy = true;
  /**
   * Conditional writes are atomic where the service enforces them; on a
   * store a probe finds does not, each checks first (see the module docs).
   */
  readonly conditionalWrites = "atomic" as const;
  /** UTF-8 bytes of the prefix. */
  readonly prefixBytes: number;
  /** The bucket's name. */
  readonly bucket: string;
  /** The normalized prefix (empty or ending in `/`). */
  readonly prefix: string;
  /** The origin requests go to (with the bucket in front when virtual). */
  readonly #origin: string;
  /** Whether the bucket is in the host name rather than the path. */
  readonly #virtual: boolean;
  /** Where the access key comes from. */
  readonly #credentials: CredentialSource;
  /** The region requests are signed for. */
  readonly #region: string;
  /** The service's name in errors. */
  readonly #label: string;
  /** Whether write conditions need the probe first. */
  readonly #probeConditions: boolean;
  /** The probe's answer, once asked. */
  #conditionsHold: Promise<boolean> | null = null;
  /** Whether a delete's `If-Match` needs its own probe first. */
  readonly #probeDeletes: boolean;
  /** The delete probe's answer, once asked. */
  #deletesHold: Promise<boolean> | null = null;
  /** What the store runs on. */
  readonly #runtime: BucketRuntime;

  /**
   * A store for a bucket. Nothing is sent until the first call.
   *
   * @param settings - Endpoint, bucket, prefix, key and how to address it.
   * @param runtime - `fetch` and the test knobs.
   * @throws {PluginError} `invalid_params` for an endpoint that is not a
   *   plain https origin (or http, with `allowHttp`), an empty bucket or
   *   key, or a prefix no key could be stored under.
   */
  constructor(settings: BucketSettings, runtime: BucketRuntime) {
    const label = settings.label ?? "S3";
    let endpoint: URL;
    try {
      endpoint = new URL(settings.endpoint);
    } catch {
      throw fail("invalid_params", `the ${label} endpoint is not a URL`);
    }
    if (
      (endpoint.protocol !== "https:" &&
        (endpoint.protocol !== "http:" || settings.allowHttp !== true)) ||
      endpoint.username !== "" ||
      endpoint.password !== "" ||
      endpoint.search !== "" ||
      endpoint.hash !== "" ||
      (endpoint.pathname !== "/" && endpoint.pathname !== "")
    ) {
      throw fail(
        "invalid_params",
        `the ${label} endpoint must be a plain ${settings.allowHttp === true ? "http(s)" : "https"} origin`,
      );
    }
    const bucket = settings.bucket.trim();
    if (bucket === "") throw fail("invalid_params", `the ${label} bucket is empty`);
    const credentials = settings.credentials;
    if (typeof credentials !== "function") {
      if (credentials.accessKeyId === "" || credentials.secretAccessKey === "") {
        throw fail("invalid_params", `the ${label} access key is empty`);
      }
    }
    const prefix = normalizePrefix(settings.prefix);
    if (prefix !== "") {
      const problem = keyProblem(prefix);
      if (problem !== null) throw fail("invalid_params", `${label} prefix: ${problem}`);
    }
    this.#virtual = settings.addressing === "virtual" && virtualHostable(bucket);
    this.#origin = this.#virtual
      ? `${endpoint.protocol}//${bucket}.${endpoint.host}`
      : endpoint.origin;
    this.#credentials =
      typeof credentials === "function" ? credentials : () => Promise.resolve(credentials);
    this.#region = settings.region ?? "auto";
    this.#label = label;
    this.#probeConditions = settings.conditions === "probe";
    this.#probeDeletes = settings.deleteConditions !== "enforced";
    this.#runtime = runtime;
    this.bucket = bucket;
    this.prefix = prefix;
    this.prefixBytes = new TextEncoder().encode(prefix).length;
  }

  // -------------------------------------------------------------------------
  // Plumbing
  // -------------------------------------------------------------------------

  /**
   * Waits before try `attempt + 1`: 250 ms, 500 ms, 1 s.
   *
   * @param attempt - The try that failed, from 1.
   * @returns Resolves after the wait.
   */
  async #backoff(attempt: number): Promise<void> {
    const ms = 250 * 2 ** Math.min(Math.max(attempt - 1, 0), 4);
    const sleep =
      this.#runtime.sleep ??
      ((wait: number) =>
        new Promise<void>((resolve) => {
          setTimeout(resolve, wait);
        }));
    await sleep(ms);
  }

  /**
   * The full key of a host key.
   *
   * @param key - The host key.
   * @returns The prefixed key.
   * @throws {PluginError} `invalid_params` for a key the service cannot
   *   hold or a reply could not carry back.
   */
  #full(key: string): string {
    const full = `${this.prefix}${key}`;
    const problem = keyProblem(full);
    if (problem !== null) throw fail("invalid_params", `${key}: ${problem}`);
    if (full.split("/").some((segment) => segment === "." || segment === "..")) {
      throw fail("invalid_params", `${key}: a dot segment would be resolved away`);
    }
    return full;
  }

  /**
   * Signs and sends one request, trying a retryable one again on a 5xx, a
   * 429 or a network failure.
   *
   * @param call - The request.
   * @returns The last reply.
   */
  async #send(call: Call): Promise<Response> {
    const path = this.#virtual
      ? call.key === ""
        ? "/"
        : `/${uriEncode(call.key, true)}`
      : objectPath(this.bucket, call.key);
    const url = new URL(`${this.#origin}${path}`);
    for (const [name, value] of call.query ?? []) url.searchParams.append(name, value);
    const payload = call.body === undefined ? EMPTY_SHA256 : await sha256Hex(call.body);
    for (let attempt = 1; ; attempt++) {
      let credentials: S3Credentials;
      try {
        credentials = await this.#credentials();
      } catch (err) {
        if (err instanceof PluginError) throw err;
        throw remote(call.what, err);
      }
      const headers = await signRequest(
        {
          method: call.method,
          url,
          headers: call.headers ?? {},
          payloadSha256: payload,
          region: this.#region,
          now: (this.#runtime.now ?? (() => new Date()))(),
        },
        credentials,
      );
      const abort = new AbortController();
      const timer = setTimeout(() => {
        abort.abort();
      }, SEND_DEADLINE_MS);
      let reply: Response | null = null;
      let failure: unknown = null;
      try {
        const init: RequestInit = {
          method: call.method,
          headers,
          signal: abort.signal,
          redirect: "manual",
        };
        if (call.body !== undefined) init.body = call.body;
        reply = await this.#runtime.fetch(url.toString(), init);
      } catch (err) {
        failure = abort.signal.aborted ? "no reply before the deadline" : err;
      } finally {
        clearTimeout(timer);
      }
      const retryable =
        reply === null || reply.status === 429 || (reply.status >= 500 && reply.status <= 599);
      if (!call.retry || !retryable || attempt >= ATTEMPTS) {
        if (reply === null) throw remote(call.what, failure);
        return reply;
      }
      if (reply !== null) await discard(reply.body);
      await this.#backoff(attempt);
    }
  }

  /**
   * The error a failed reply stands for.
   *
   * @param reply - The reply (status not 2xx).
   * @param what - The operation.
   * @param key - The host key, when the call was about one object.
   * @returns The error.
   */
  async #failure(reply: Response, what: string, key?: string): Promise<PluginError> {
    const error = parseErrorReply(await readReply(reply, MAX_S3_REPLY_BYTES));
    const said = `${this.#label} ${what}: ${reply.status}${error.code === "" ? "" : ` ${error.code}`}${
      error.message === "" ? "" : ` ${error.message}`
    }`;
    if (reply.status === 404 && error.code === "NoSuchBucket") {
      return fail("internal", `${said} (the bucket ${this.bucket} does not exist)`);
    }
    if (reply.status === 404) return fail("not_found", key ?? said);
    if (reply.status === 412) return fail("conflict", `${key ?? what}: precondition failed`);
    if (reply.status === 401 || reply.status === 403) return fail("forbidden", said);
    if (reply.status === 429) return fail("rate_limited", said);
    if (error.code === "EntityTooLarge") return fail("payload_too_large", said);
    if (reply.status >= 500) return fail("unavailable", said);
    return fail("internal", said);
  }

  /**
   * Reads a successful reply with an `s3-xml` reader.
   *
   * @param reply - The reply.
   * @param what - The operation.
   * @param parse - The reader.
   * @returns What the reader returns.
   */
  async #parse<T>(reply: Response, what: string, parse: (bytes: Uint8Array) => T): Promise<T> {
    const bytes = await readReply(reply, MAX_S3_REPLY_BYTES);
    try {
      return parse(bytes);
    } catch (err) {
      if (err instanceof S3ReplyError) throw remote(what, err.message);
      throw err;
    }
  }

  /**
   * The quoted ETag a reply carries.
   *
   * @param reply - The reply.
   * @param what - The operation.
   * @returns The ETag.
   */
  #etagOf(reply: Response, what: string): string {
    const etag = (reply.headers.get("etag") ?? "").trim();
    if (etag === "" || !headerSafe(etag)) throw remote(what, "the reply has no usable ETag");
    return quoted(etag);
  }

  /**
   * The digest and token a sidecar holds for `fullKey` at `etag`.
   *
   * @param fullKey - The object's full key.
   * @param etag - Its ETag now.
   * @returns The record, or `null`.
   */
  async #readSidecar(fullKey: string, etag: string): Promise<Sidecar | null> {
    const reply = await this.#send({
      method: "GET",
      key: sidecarKey(fullKey, etag),
      retry: true,
      what: "read integrity",
    });
    if (reply.status === 404) {
      await discard(reply.body);
      return null;
    }
    if (!reply.ok) throw await this.#failure(reply, "read integrity");
    return parseSidecar(await readReply(reply, MAX_SIDECAR_BYTES), etag);
  }

  /**
   * Records a body's digest and token in a sidecar bound to its ETag.
   *
   * @param fullKey - The object's full key.
   * @param record - The record.
   * @returns Resolves once stored.
   */
  async #writeSidecar(fullKey: string, record: Sidecar): Promise<void> {
    if (record.sha256_hex === undefined && record.commit_token === undefined) return;
    const body = new TextEncoder().encode(JSON.stringify(record));
    const reply = await this.#send({
      method: "PUT",
      key: sidecarKey(fullKey, record.etag),
      headers: { "content-type": "application/json" },
      body,
      retry: true,
      what: "write integrity",
    });
    if (!reply.ok) throw await this.#failure(reply, "write integrity");
    await discard(reply.body);
  }

  /**
   * Removes every sidecar of `fullKey`, and the older single-file record.
   *
   * @param fullKey - The object's full key.
   * @returns Resolves once they are gone.
   */
  async #dropSidecars(fullKey: string): Promise<void> {
    if (isSidecar(fullKey)) return;
    const folder = `${fullKey}${SIDECAR_FOLDER}`;
    let token: string | undefined;
    for (let page = 0; page < 64; page++) {
      const query: [string, string][] = [
        ["list-type", "2"],
        ["prefix", folder],
        ["max-keys", "1000"],
      ];
      if (token !== undefined) query.push(["continuation-token", token]);
      const reply = await this.#send({ method: "GET", key: "", query, retry: true, what: "list" });
      if (!reply.ok) throw await this.#failure(reply, "list");
      const listed = await this.#parse(reply, "list", (bytes) => parseListResult(bytes, 1000));
      for (const object of listed.objects) {
        if (!object.key.startsWith(folder)) continue;
        await this.#deleteFull(object.key);
      }
      if (listed.nextToken === undefined || listed.nextToken === token) break;
      token = listed.nextToken;
    }
    // Best effort: the older record may never have existed.
    await this.#deleteFull(`${fullKey}.bookclerk-meta.json`).catch(() => undefined);
  }

  /**
   * Deletes one full key; a missing object is not an error.
   *
   * @param fullKey - The key.
   * @returns Resolves once it is gone.
   */
  async #deleteFull(fullKey: string): Promise<void> {
    const reply = await this.#send({ method: "DELETE", key: fullKey, retry: true, what: "delete" });
    if (reply.ok || reply.status === 404) {
      await discard(reply.body);
      return;
    }
    throw await this.#failure(reply, "delete");
  }

  /**
   * The object a reply's headers describe.
   *
   * @param key - The host key.
   * @param fullKey - Its full key.
   * @param reply - A HEAD or GET reply.
   * @param size - The object's whole size.
   * @returns The object, the sidecar consulted when its digest is not in
   *   its metadata.
   */
  async #objectOf(
    key: string,
    fullKey: string,
    reply: Response,
    size: number,
  ): Promise<StoredObject> {
    const out: StoredObject = { key, size };
    const etag = (reply.headers.get("etag") ?? "").trim();
    const type = reply.headers.get("content-type");
    if (type !== null && type !== "") out.contentType = type;
    const modified = httpDateMs(reply.headers.get("last-modified"));
    if (modified !== undefined) out.modifiedAtMs = modified;
    let sha = reply.headers.get("x-amz-meta-sha256");
    let token = reply.headers.get("x-amz-meta-commit-token");
    if (etag !== "") {
      out.etag = quoted(etag);
      out.signature = out.etag;
      if (sha === null && !isSidecar(fullKey)) {
        const record = await this.#readSidecar(fullKey, out.etag);
        sha = record?.sha256_hex ?? null;
        token ??= record?.commit_token ?? null;
      }
    }
    const digest = sha === null ? null : parseSha256Hex(sha);
    if (digest !== null) out.sha256 = digest;
    if (token !== null && token !== "") out.commitToken = token;
    return out;
  }

  // -------------------------------------------------------------------------
  // Writes
  // -------------------------------------------------------------------------

  /**
   * Stores `body` at `key`, in one `PutObject` when it fits in a part and
   * as a multipart upload otherwise, with the condition (when there is
   * one) sent on the request that commits the object.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @param condition - The precondition, or `null`.
   * @returns What was stored.
   */
  async #write(
    key: string,
    body: ReadableStream<Uint8Array>,
    write: ObjectWrite,
    condition: WriteCondition | null,
  ): Promise<WrittenObject> {
    let reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
    try {
      const full = this.#full(key);
      const expectedSha = write.sha256 === undefined ? undefined : hex(write.sha256);
      const declared = write.contentLength;
      if (declared !== undefined && declared > MAX_OBJECT_BYTES) {
        throw fail(
          "payload_too_large",
          `object length ${declared} is too large for ${this.#label}`,
        );
      }
      const headers: Record<string, string> = {};
      if (write.contentType !== undefined && write.contentType !== "") {
        if (!headerSafe(write.contentType)) {
          throw fail("invalid_params", "the content type is not a valid header value");
        }
        headers["content-type"] = write.contentType;
      }
      if (write.commitToken !== undefined) {
        if (!headerSafe(write.commitToken)) {
          throw fail("invalid_params", "the commit token is not a valid header value");
        }
        headers["x-amz-meta-commit-token"] = write.commitToken;
      }
      const partSize = partSizeFor(this.#runtime.partFloor ?? MULTIPART_PART_SIZE, declared);
      const tally = new BodyTally(declared, MAX_OBJECT_BYTES);
      reader = body.getReader();
      const source: PartSource = { reader, carry: new Uint8Array(0) };
      const first = await readPart(source, partSize);
      await tally.take(first);
      const second =
        first.length === partSize ? await readPart(source, partSize) : new Uint8Array(0);
      if (second.length === 0) {
        const digest = await tally.finish(expectedSha);
        const reply = await this.#send({
          method: "PUT",
          key: full,
          headers: { ...headers, "x-amz-meta-sha256": digest, ...conditionHeaders(condition) },
          body: first,
          // A retried conditional write could refuse its own first try.
          retry: condition === null,
          what: "put",
        });
        if (!reply.ok) throw await this.#failure(reply, "put", key);
        const etag = this.#etagOf(reply, "put");
        await discard(reply.body);
        return this.#written(tally.total, digest, etag);
      }
      await tally.take(second);
      if (expectedSha !== undefined) headers["x-amz-meta-sha256"] = expectedSha;
      return await this.#multipart(
        key,
        full,
        headers,
        condition,
        source,
        partSize,
        tally,
        [first, second],
        expectedSha,
      );
    } catch (err) {
      if (reader === null) await discard(body);
      else await reader.cancel().catch(() => undefined);
      throw err;
    }
  }

  /**
   * The multipart half of {@link BucketStore.#write}.
   *
   * @param key - The host key.
   * @param full - Its full key.
   * @param headers - Type, digest and token headers for the upload.
   * @param condition - The precondition, or `null`.
   * @param source - The rest of the body.
   * @param partSize - The part size.
   * @param tally - The running length and digest (first parts taken).
   * @param firstParts - The parts already read.
   * @param expectedSha - The declared digest, as hex.
   * @returns What was stored.
   */
  async #multipart(
    key: string,
    full: string,
    headers: Record<string, string>,
    condition: WriteCondition | null,
    source: PartSource,
    partSize: number,
    tally: BodyTally,
    firstParts: Uint8Array<ArrayBuffer>[],
    expectedSha: string | undefined,
  ): Promise<WrittenObject> {
    const created = await this.#send({
      method: "POST",
      key: full,
      query: [["uploads", ""]],
      headers,
      retry: true,
      what: "start upload",
    });
    if (!created.ok) throw await this.#failure(created, "start upload", key);
    const uploadId = await this.#parse(created, "start upload", parseUploadId);
    try {
      const etags: string[] = [];
      const upload = async (part: Uint8Array<ArrayBuffer>): Promise<void> => {
        const number = etags.length + 1;
        if (number > MAX_PARTS || number > PART_REQUEST_BUDGET) {
          throw fail(
            "payload_too_large",
            `${this.#label} upload exceeded ${PART_REQUEST_BUDGET} parts`,
          );
        }
        const reply = await this.#send({
          method: "PUT",
          key: full,
          query: [
            ["partNumber", String(number)],
            ["uploadId", uploadId],
          ],
          body: part,
          retry: true,
          what: `upload part ${number}`,
        });
        if (!reply.ok) throw await this.#failure(reply, `upload part ${number}`, key);
        etags.push(this.#etagOf(reply, `upload part ${number}`));
        await discard(reply.body);
      };
      for (const part of firstParts) await upload(part);
      for (;;) {
        const part = await readPart(source, partSize);
        if (part.length === 0) break;
        await tally.take(part);
        await upload(part);
      }
      const digest = await tally.finish(expectedSha);
      const reply = await this.#send({
        method: "POST",
        key: full,
        query: [["uploadId", uploadId]],
        headers: { "content-type": "application/xml", ...conditionHeaders(condition) },
        body: new TextEncoder().encode(completeBody(etags)),
        retry: condition === null,
        what: "finish upload",
      });
      if (!reply.ok) throw await this.#failure(reply, "finish upload", key);
      const etag = await this.#parse(reply, "finish upload", (bytes) =>
        parseResultEtag(bytes, "CompleteMultipartUploadResult"),
      );
      if (expectedSha === undefined) {
        const record: Sidecar = { etag, sha256_hex: digest };
        const token = headers["x-amz-meta-commit-token"];
        if (token !== undefined) record.commit_token = token;
        await this.#writeSidecar(full, record);
      }
      return this.#written(tally.total, digest, etag);
    } catch (err) {
      await this.#abort(full, uploadId);
      throw err;
    }
  }

  /**
   * Aborts an unfinished upload, best effort (the bucket's lifecycle rule
   * removes one that stays).
   *
   * @param full - The full key.
   * @param uploadId - The upload.
   * @returns Resolves once tried.
   */
  async #abort(full: string, uploadId: string): Promise<void> {
    try {
      const reply = await this.#send({
        method: "DELETE",
        key: full,
        query: [["uploadId", uploadId]],
        retry: true,
        what: "abort upload",
      });
      await discard(reply.body);
    } catch {
      // Best effort.
    }
  }

  /**
   * What a write reports.
   *
   * @param total - Bytes stored.
   * @param digest - The body's SHA-256, as hex.
   * @param etag - The stored object's ETag.
   * @returns The report.
   */
  #written(total: number, digest: string, etag: string): WrittenObject {
    const out: WrittenObject = { bytesWritten: total, etag };
    const sha = parseSha256Hex(digest);
    if (sha !== null) out.sha256 = sha;
    return out;
  }

  // -------------------------------------------------------------------------
  // ObjectStore
  // -------------------------------------------------------------------------

  /**
   * Rebuild the ETag-bound sidecar if a copy published the object before
   * its sidecar write failed. Only hash the matching published version.
   *
   * @param current - The published object's identity and expected size.
   * @param expected - The digest of the retained stage.
   */
  async repairPublishedDigest(current: StoredObject, expected: Uint8Array): Promise<void> {
    const { key, etag, commitToken } = current;
    const { object, body } = await this.get(key, undefined);
    if (
      !etag ||
      !commitToken ||
      object.etag !== etag ||
      object.commitToken !== commitToken ||
      object.size !== current.size
    ) {
      await discard(body);
      throw fail("conflict", `${key} changed before its integrity metadata could be repaired`);
    }
    const hasher = new Sha256Stream();
    await body.pipeTo(new WritableStream({ write: (chunk) => hasher.update(chunk) }));
    const digest = await hasher.finish();
    if (digest !== hex(expected)) {
      throw fail("conflict", `published bytes of ${key} differ from the staged commit`);
    }
    await this.#writeSidecar(this.#full(key), {
      etag,
      sha256_hex: digest,
      commit_token: commitToken,
    });
    const repaired = await this.head(key);
    if (
      repaired?.etag !== etag ||
      repaired.commitToken !== commitToken ||
      !repaired.sha256 ||
      hex(repaired.sha256) !== digest
    ) {
      throw fail("conflict", `${key} changed while its integrity metadata was repaired`);
    }
  }

  /**
   * The object at `key` and the headers it was read from.
   *
   * @param key - The host key.
   * @returns Both, or `null` when there is no object.
   */
  async #stat(key: string): Promise<{ object: StoredObject; headers: Headers } | null> {
    const full = this.#full(key);
    const reply = await this.#send({ method: "HEAD", key: full, retry: true, what: "head" });
    if (reply.status === 404) {
      await discard(reply.body);
      return null;
    }
    if (!reply.ok) throw await this.#failure(reply, "head", key);
    await discard(reply.body);
    let size: number;
    try {
      size = count(reply.headers.get("content-length"), "Content-Length");
    } catch (err) {
      throw remote("head", err);
    }
    return { object: await this.#objectOf(key, full, reply, size), headers: reply.headers };
  }

  /**
   * The object at `key`, or `null` when there is none.
   *
   * @param key - The host key.
   * @returns The object.
   */
  async head(key: string): Promise<StoredObject | null> {
    return (await this.#stat(key))?.object ?? null;
  }

  /**
   * One page of objects under `prefix`, sidecars left out. A page whose
   * objects were all sidecars is skipped, up to {@link MAX_EMPTY_HOPS}.
   *
   * @param prefix - Key prefix.
   * @param cursor - The previous page's cursor.
   * @param limit - Most objects.
   * @returns The page.
   */
  async list(prefix: string, cursor: string | undefined, limit: number): Promise<ObjectPage> {
    const full = `${this.prefix}${prefix}`;
    let token = cursor;
    for (let hops = 0; ; hops++) {
      const query: [string, string][] = [
        ["list-type", "2"],
        ["prefix", full],
        ["max-keys", String(limit)],
      ];
      if (token !== undefined) query.push(["continuation-token", token]);
      const reply = await this.#send({ method: "GET", key: "", query, retry: true, what: "list" });
      if (!reply.ok) {
        const err = await this.#failure(reply, "list");
        // R2 answers a continuation token it cannot read with 400.
        if (reply.status === 400 && token !== undefined) {
          throw fail("invalid_cursor", err.message);
        }
        throw err;
      }
      const listed = await this.#parse(reply, "list", (bytes) => parseListResult(bytes, limit));
      if (listed.nextToken !== undefined && listed.nextToken === token) {
        throw fail("invalid_cursor", `the ${this.#label} continuation token did not advance`);
      }
      const objects: ObjectInfo[] = [];
      for (const object of listed.objects) {
        if (!object.key.startsWith(full)) {
          throw remote("list", "the page lists a key outside the prefix");
        }
        if (isSidecar(object.key)) continue;
        const info: ObjectInfo = { key: object.key.slice(this.prefix.length), size: object.size };
        if (object.etag !== undefined) {
          info.etag = object.etag;
          info.signature = object.etag;
        }
        if (object.modifiedAtMs !== undefined) info.modifiedAtMs = object.modifiedAtMs;
        objects.push(info);
      }
      if (objects.length === 0 && listed.nextToken !== undefined && hops < MAX_EMPTY_HOPS) {
        token = listed.nextToken;
        continue;
      }
      const page: ObjectPage = { objects };
      if (listed.nextToken !== undefined) page.nextCursor = listed.nextToken;
      return page;
    }
  }

  /**
   * Streams the object at `key`, pinned to the ETag its reply reports.
   *
   * @param key - The host key.
   * @param range - The checked range, or `undefined` for all of it.
   * @returns The object and its body.
   */
  async get(
    key: string,
    range: ByteRange | undefined,
  ): Promise<{ object: StoredObject; body: ReadableStream<Uint8Array> }> {
    const full = this.#full(key);
    const call: Call = { method: "GET", key: full, retry: true, what: "download" };
    if (range !== undefined) {
      call.headers = {
        range:
          range.length === undefined
            ? `bytes=${range.offset}-`
            : `bytes=${range.offset}-${range.offset + range.length - 1}`,
      };
    }
    const reply = await this.#send(call);
    if (reply.status === 404) {
      await discard(reply.body);
      throw fail("not_found", key);
    }
    if (reply.status === 416 && range !== undefined) {
      await discard(reply.body);
      // A read that starts exactly at the end is empty, as on the other
      // backends; anything past the end is refused.
      const found = await this.head(key);
      if (found === null) throw fail("not_found", key);
      if (range.length === undefined && range.offset === found.size) {
        return { object: found, body: new Blob([]).stream() };
      }
      throw fail(
        "invalid_params",
        `byte range offset ${range.offset} is past object size ${found.size}`,
      );
    }
    if (!reply.ok) throw await this.#failure(reply, "download", key);
    let size: number;
    let offset = 0;
    let expected: number;
    try {
      expected = count(reply.headers.get("content-length"), "Content-Length");
      if (reply.status === 206) {
        const match = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(
          (reply.headers.get("content-range") ?? "").trim(),
        );
        if (match === null) throw new S3ReplyError("a partial reply has no Content-Range");
        offset = count(match[1], "the range start");
        const end = count(match[2], "the range end");
        size = count(match[3], "the object size");
        if (end < offset || end - offset + 1 !== expected) {
          throw new S3ReplyError("Content-Range and Content-Length disagree");
        }
      } else {
        size = expected;
      }
    } catch (err) {
      await discard(reply.body);
      throw remote("download", err);
    }
    if (range !== undefined) {
      const wanted = range.length ?? size - range.offset;
      if (range.offset + wanted > size) {
        await discard(reply.body);
        throw fail("invalid_params", `byte range extends past object size ${size}`);
      }
      if (offset !== range.offset || expected !== wanted) {
        await discard(reply.body);
        throw remote("download", "the reply is not the range asked for");
      }
    } else if (reply.status !== 200) {
      await discard(reply.body);
      throw remote("download", "a whole read got a partial reply");
    }
    let object: StoredObject;
    try {
      object = await this.#objectOf(key, full, reply, size);
    } catch (err) {
      await discard(reply.body);
      throw err;
    }
    return { object, body: sizedBody(reply.body, expected) };
  }

  /**
   * Stores `body` at `key`, replacing what is there.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @returns What was stored.
   */
  put(key: string, body: ReadableStream<Uint8Array>, write: ObjectWrite): Promise<WrittenObject> {
    return this.#write(key, body, write, null);
  }

  /**
   * Stores `body` at `key` only while `condition` holds. Where the service
   * enforces conditions it decides as part of the write; otherwise the
   * object is checked first and the write is not atomic.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @param condition - The precondition.
   * @returns What was stored; `conflict` when the condition failed.
   */
  async putConditional(
    key: string,
    body: ReadableStream<Uint8Array>,
    write: ObjectWrite,
    condition: WriteCondition,
  ): Promise<WrittenObject> {
    let enforced: boolean;
    try {
      enforced = await this.#conditionsEnforced();
    } catch (err) {
      await discard(body);
      throw err;
    }
    if (enforced) return this.#write(key, body, write, condition);
    let current: StoredObject | null;
    try {
      current = await this.head(key);
    } catch (err) {
      await discard(body);
      throw err;
    }
    if (condition.kind === "ifNoneMatch" && current !== null) {
      await discard(body);
      throw fail("conflict", `${key} already exists`);
    }
    if (condition.kind === "ifMatch" && current?.etag !== condition.etag) {
      await discard(body);
      throw fail("conflict", `${key} changed since it was read`);
    }
    // The service ignores conditions: the probe above kept it, so the
    // write is reported as not atomic.
    return { ...(await this.#write(key, body, write, null)), conditionCheckedFirst: true };
  }

  /**
   * Whether the service refuses failed write conditions: always for a
   * store built with `conditions: "enforced"`, otherwise as the probe
   * found, asked once per store.
   *
   * @returns `true` when conditional writes may go to the service.
   */
  #conditionsEnforced(): Promise<boolean> {
    if (!this.#probeConditions) return Promise.resolve(true);
    this.#conditionsHold ??= this.#probe().catch((err: unknown) => {
      // A probe that could not finish is asked again next time.
      this.#conditionsHold = null;
      throw err;
    });
    return this.#conditionsHold;
  }

  /**
   * Checks on a scratch object that `PutObject` and
   * `CompleteMultipartUpload` refuse `If-None-Match: *` on an existing key
   * and a mismatched `If-Match`, then removes the scratch object.
   *
   * @returns `true` when all four were refused.
   * @throws {PluginError} When the scratch object cannot be written.
   */
  async #probe(): Promise<boolean> {
    const full = this.#full(`.bookclerk-probe/conditional-${crypto.randomUUID()}`);
    const body = new TextEncoder().encode("probe");
    const put = (headers: Record<string, string>): Promise<Response> =>
      this.#send({ method: "PUT", key: full, headers, body, retry: false, what: "probe" });
    const refused = async (reply: Response): Promise<boolean> => {
      await discard(reply.body);
      return refusedPrecondition(reply);
    };
    try {
      const created = await put({});
      if (!created.ok) throw await this.#failure(created, "probe");
      await discard(created.body);
      if (!(await refused(await put({ "if-none-match": "*" })))) return false;
      if (!(await refused(await put({ "if-match": PROBE_MISMATCH })))) return false;
      if (!(await this.#probeComplete(full, body, { "if-none-match": "*" }, refused))) {
        return false;
      }
      return await this.#probeComplete(full, body, { "if-match": PROBE_MISMATCH }, refused);
    } finally {
      await this.#deleteFull(full).catch(() => undefined);
    }
  }

  /**
   * The multipart half of {@link BucketStore.#probe}: one upload of one
   * part completed under `condition`, aborted whatever happened (a store
   * may drop an upload whose completion it refused, so each condition gets
   * its own).
   *
   * @param full - The scratch object's full key (it exists).
   * @param body - The one part's bytes.
   * @param condition - The precondition header.
   * @param refused - Reads a reply and says whether it refused its
   *   precondition.
   * @returns `true` when the completion was refused.
   */
  async #probeComplete(
    full: string,
    body: Uint8Array<ArrayBuffer>,
    condition: Record<string, string>,
    refused: (reply: Response) => Promise<boolean>,
  ): Promise<boolean> {
    const created = await this.#send({
      method: "POST",
      key: full,
      query: [["uploads", ""]],
      retry: false,
      what: "probe",
    });
    if (!created.ok) {
      await discard(created.body);
      return false;
    }
    const uploadId = await this.#parse(created, "probe", parseUploadId);
    try {
      const part = await this.#send({
        method: "PUT",
        key: full,
        query: [
          ["partNumber", "1"],
          ["uploadId", uploadId],
        ],
        body,
        retry: false,
        what: "probe",
      });
      if (!part.ok) {
        await discard(part.body);
        return false;
      }
      const etag = this.#etagOf(part, "probe");
      await discard(part.body);
      return await refused(
        await this.#send({
          method: "POST",
          key: full,
          query: [["uploadId", uploadId]],
          headers: { "content-type": "application/xml", ...condition },
          body: new TextEncoder().encode(completeBody([etag])),
          retry: false,
          what: "probe",
        }),
      );
    } finally {
      await this.#abort(full, uploadId);
    }
  }

  /**
   * Server-side copy of `from` to `to`, pinned to the source's ETag so a
   * rewrite during the copy fails it rather than mixing bodies. Metadata
   * is copied; a digest the source kept in a sidecar gets one for the
   * target's ETag.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @returns Bytes copied.
   */
  async copy(from: string, to: string): Promise<number> {
    const found = await this.#stat(from);
    if (found === null) throw fail("not_found", from);
    const { object: source, headers: sourceHeaders } = found;
    const sourceFull = this.#full(from);
    const targetFull = this.#full(to);
    const etag = source.etag;
    if (etag === undefined) throw remote("copy", "the source has no ETag");
    const copySource = objectPath(this.bucket, sourceFull);
    const maxSingle = this.#runtime.copyObjectMaxBytes ?? COPY_OBJECT_MAX_BYTES;
    // A digest on the object itself travels with the copied metadata; one
    // from a sidecar needs a sidecar for the target's ETag.
    const digestOnObject = sourceHeaders.get("x-amz-meta-sha256") !== null;
    let targetEtag: string;
    if (source.size <= maxSingle) {
      const reply = await this.#send({
        method: "PUT",
        key: targetFull,
        headers: {
          "x-amz-copy-source": copySource,
          "x-amz-copy-source-if-match": etag,
          "x-amz-metadata-directive": "COPY",
        },
        retry: true,
        what: "copy",
      });
      if (reply.status === 412) {
        await discard(reply.body);
        throw fail("conflict", `${from} changed while it was copied to ${to}`);
      }
      if (reply.status === 404) {
        await discard(reply.body);
        throw fail("not_found", from);
      }
      if (!reply.ok) throw await this.#failure(reply, "copy", from);
      targetEtag = await this.#parse(reply, "copy", (bytes) =>
        parseResultEtag(bytes, "CopyObjectResult"),
      );
    } else {
      targetEtag = await this.#copyInParts(from, to, source, sourceHeaders, sourceFull, targetFull);
    }
    if (!digestOnObject && (source.sha256 !== undefined || source.commitToken !== undefined)) {
      const record: Sidecar = { etag: targetEtag };
      if (source.sha256 !== undefined) record.sha256_hex = hex(source.sha256);
      if (source.commitToken !== undefined) record.commit_token = source.commitToken;
      await this.#writeSidecar(targetFull, record);
    }
    return source.size;
  }

  /**
   * Copies a source too large for one `CopyObject` with `UploadPartCopy`,
   * each part pinned to the source's ETag.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @param source - The source.
   * @param sourceHeaders - The source's HEAD headers (its metadata is
   *   restated on the target).
   * @param sourceFull - Its full key.
   * @param targetFull - The target's full key.
   * @returns The target's ETag.
   */
  async #copyInParts(
    from: string,
    to: string,
    source: StoredObject,
    sourceHeaders: Headers,
    sourceFull: string,
    targetFull: string,
  ): Promise<string> {
    const etag = source.etag ?? "";
    const headers: Record<string, string> = {};
    for (const [name, value] of sourceHeaders) {
      if (name.startsWith("x-amz-meta-") && headerSafe(value)) headers[name] = value;
    }
    if (source.contentType !== undefined && headerSafe(source.contentType)) {
      headers["content-type"] = source.contentType;
    }
    const created = await this.#send({
      method: "POST",
      key: targetFull,
      query: [["uploads", ""]],
      headers,
      retry: true,
      what: "start copy",
    });
    if (!created.ok) throw await this.#failure(created, "start copy", to);
    const uploadId = await this.#parse(created, "start copy", parseUploadId);
    try {
      const partBytes = this.#runtime.copyPartBytes ?? COPY_PART_BYTES;
      const etags: string[] = [];
      for (let start = 0; start < source.size; start += partBytes) {
        const end = Math.min(start + partBytes, source.size) - 1;
        const number = etags.length + 1;
        const reply = await this.#send({
          method: "PUT",
          key: targetFull,
          query: [
            ["partNumber", String(number)],
            ["uploadId", uploadId],
          ],
          headers: {
            "x-amz-copy-source": objectPath(this.bucket, sourceFull),
            "x-amz-copy-source-if-match": etag,
            "x-amz-copy-source-range": `bytes=${start}-${end}`,
          },
          retry: true,
          what: `copy part ${number}`,
        });
        if (reply.status === 412) {
          await discard(reply.body);
          throw fail("conflict", `${from} changed while it was copied to ${to}`);
        }
        if (!reply.ok) throw await this.#failure(reply, `copy part ${number}`, from);
        etags.push(
          await this.#parse(reply, `copy part ${number}`, (bytes) =>
            parseResultEtag(bytes, "CopyPartResult"),
          ),
        );
      }
      const reply = await this.#send({
        method: "POST",
        key: targetFull,
        query: [["uploadId", uploadId]],
        headers: { "content-type": "application/xml" },
        body: new TextEncoder().encode(completeBody(etags)),
        retry: true,
        what: "finish copy",
      });
      if (!reply.ok) throw await this.#failure(reply, "finish copy", to);
      return await this.#parse(reply, "finish copy", (bytes) =>
        parseResultEtag(bytes, "CompleteMultipartUploadResult"),
      );
    } catch (err) {
      await this.#abort(targetFull, uploadId);
      throw err;
    }
  }

  /**
   * Removes the object at `key` and its sidecars; a missing object is not
   * an error.
   *
   * @param key - The host key.
   * @returns Resolves once it is gone.
   */
  async delete(key: string): Promise<void> {
    const full = this.#full(key);
    await this.#deleteFull(full);
    await this.#dropSidecars(full);
  }

  /**
   * Removes the object at `key` only while it still has `etag`, with the
   * condition sent on the `DeleteObject` itself, so an object written at any
   * moment before the removal is kept.
   *
   * An object that is already gone counts as removed: a retried request may
   * find that its first try succeeded. In a versioned bucket the condition
   * applies to the current version and the delete adds a delete marker, so
   * no older version comes back into view.
   *
   * @param key - The host key.
   * @param etag - The ETag a listing or probe reported.
   * @returns Resolves once that version is gone.
   * @throws {PluginError} `conflict` when the object changed (it is kept),
   *   `unsupported` when the service does not enforce the condition (nothing
   *   is sent to the object), `invalid_params` for a value that is not one
   *   ETag.
   */
  async deleteIfMatch(key: string, etag: string): Promise<void> {
    const full = this.#full(key);
    const wanted = deleteCondition(etag);
    if (wanted === null) throw fail("invalid_params", `${key}: not an ETag`);
    if (!(await this.#deletesEnforced())) {
      throw fail(
        "unsupported",
        `this ${this.#label} service does not enforce If-Match on DeleteObject, so ${key} was kept`,
      );
    }
    const reply = await this.#send({
      method: "DELETE",
      key: full,
      headers: { "if-match": wanted },
      retry: true,
      what: "delete",
    });
    if (reply.ok) {
      await discard(reply.body);
    } else {
      // 404 is a missing object (or bucket), 412 a changed or missing one,
      // 409 a write that raced this delete.
      const refusal = await this.#failure(reply, "delete", key);
      const settled = reply.status === 412 || reply.status === 409 || refusal.code === "not_found";
      if (!settled) throw refusal;
      if ((await this.head(key)) !== null) {
        throw fail("conflict", `${key} changed since it was read; it was kept`);
      }
    }
    // Only the record of the removed body: a newer upload may already have
    // its own. A leftover is hidden, and no other body reads it.
    if (!isSidecar(full)) {
      await this.#deleteFull(sidecarKey(full, wanted)).catch(() => undefined);
    }
  }

  /**
   * Whether the service refuses a delete whose `If-Match` fails: always for
   * a store built with `deleteConditions: "enforced"`, otherwise as the
   * probe found, asked once per store.
   *
   * @returns `true` when a version-checked delete may go to the service.
   */
  #deletesEnforced(): Promise<boolean> {
    if (!this.#probeDeletes) return Promise.resolve(true);
    this.#deletesHold ??= this.#probeDelete().catch((err: unknown) => {
      // A probe that could not finish is asked again next time.
      this.#deletesHold = null;
      throw err;
    });
    return this.#deletesHold;
  }

  /**
   * Checks on a scratch object that `DeleteObject` keeps an object whose
   * ETag differs from `If-Match` and removes one whose ETag matches.
   *
   * @returns `true` when it did both.
   * @throws {PluginError} When the scratch object cannot be written or read,
   *   or a delete failed for a reason unrelated to its condition.
   */
  async #probeDelete(): Promise<boolean> {
    const full = this.#full(`.bookclerk-probe/delete-${crypto.randomUUID()}`);
    const send = (method: "PUT" | "HEAD" | "DELETE", more: Partial<Call> = {}): Promise<Response> =>
      this.#send({ method, key: full, retry: false, what: "probe", ...more });
    const exists = async (): Promise<boolean> => {
      const reply = await send("HEAD", { retry: true });
      if (reply.status !== 404 && !reply.ok) throw await this.#failure(reply, "probe");
      await discard(reply.body);
      return reply.ok;
    };
    const created = await send("PUT", { body: new TextEncoder().encode("probe") });
    if (!created.ok) throw await this.#failure(created, "probe");
    try {
      const etag = this.#etagOf(created, "probe");
      await discard(created.body);
      const mismatched = await send("DELETE", { headers: { "if-match": PROBE_MISMATCH } });
      if (inconclusive(mismatched)) throw await this.#failure(mismatched, "probe");
      await discard(mismatched.body);
      if (!refusedPrecondition(mismatched) || !(await exists())) return false;
      const matched = await send("DELETE", { headers: { "if-match": etag } });
      if (inconclusive(matched)) throw await this.#failure(matched, "probe");
      await discard(matched.body);
      return matched.ok && !(await exists());
    } finally {
      await this.#deleteFull(full).catch(() => undefined);
    }
  }
}
