// The catalog's published files, in a Backblaze B2 bucket reached over
// B2's native API through Backblaze's SDK
// (docs/adr/global-catalog.md#storage-published-files-in-b2-fast-changing-data-in-d1).
//
// B2 charges nothing for API calls but event notifications, and nothing
// for egress to Cloudflare, so a lookup that misses the cache costs no
// more than one that hits it. The client signs in with an application key
// restricted to the catalog bucket, kept as Worker secrets, and reuses the
// session until it expires. b2-replies.ts checks every reply it uses.

import {
  B2Error,
  B2RedirectError,
  B2SsrfError,
  classifyError,
  bucketId as toBucketId,
  ExpiredAuthTokenError,
  BadAuthTokenError,
  FetchTransport,
  fileId as toFileId,
  NetworkError,
  RawClient,
  type HttpTransport,
} from "@backblaze-labs/b2-sdk";

import {
  parseErrorReply,
  parseFileNames,
  parseSession,
  parseUploadTarget,
  parseVersions,
  type ListPage,
  type Session,
  type UploadTarget,
} from "./b2-replies.ts";

/** What the catalog does with its bucket. */
export interface CatalogBucket {
  /**
   * Reads an object or a byte range of one.
   *
   * @returns The bytes, or undefined when the object does not exist.
   */
  get(key: string, range?: { offset: number; length: number }): Promise<Uint8Array | undefined>;
  /** Writes an object. */
  put(key: string, bytes: Uint8Array): Promise<void>;
  /** Lists up to 1,000 keys under a prefix, from a cursor. */
  list(prefix: string, cursor?: string): Promise<ListPage>;
  /** Deletes every version of objects; a missing one is not an error. */
  delete(keys: string[]): Promise<void>;
}

/** The bucket's settings: a wrangler.toml var and Worker secrets. */
export interface BucketEnv {
  /** The bucket's name. */
  readonly B2_BUCKET: string;
  /** The application key id (a secret). */
  readonly B2_KEY_ID: string;
  /** The application key, restricted to the bucket (a secret). */
  readonly B2_APPLICATION_KEY: string;
}

/** A checked bucket configuration. */
export interface BucketConfig {
  /** Optional expected bucket id for a workstation release job. */
  readonly bucketId?: string;
  /** The bucket name. */
  readonly bucket: string;
  /** The application key id. */
  readonly keyId: string;
  /** The application key. */
  readonly key: string;
}

/** Largest whole object read without a range: manifests and claims. */
export const MAX_OBJECT_BYTES = 64 * 1024 * 1024;

/** A session is signed in again after this long; B2's last 24 hours. */
export const SESSION_MS = 23 * 60 * 60 * 1000;

/**
 * How long a call that failed for a moment waits before each new try, in
 * milliseconds. B2 answers 503 when the server a file is on is busy and
 * wants the call repeated.
 */
export const RETRY_WAITS_MS: readonly number[] = [150, 450, 1350];

/** Deletes sent at once. */
const DELETE_CONCURRENCY = 32;

/**
 * Checks the bucket settings.
 *
 * @param env - The vars and secrets.
 * @returns The configuration.
 * @throws Error naming the setting that is missing or malformed (never its value).
 */
export function bucketConfig(env: BucketEnv): BucketConfig {
  // B2 bucket names: 6 to 63 letters, digits and hyphens.
  if (!/^[A-Za-z0-9-]{6,63}$/.test(env.B2_BUCKET ?? ""))
    throw new Error("B2_BUCKET is not a bucket name");
  if (!env.B2_KEY_ID || !env.B2_APPLICATION_KEY)
    throw new Error("B2_KEY_ID and B2_APPLICATION_KEY must be set as secrets");
  return { bucket: env.B2_BUCKET, keyId: env.B2_KEY_ID, key: env.B2_APPLICATION_KEY };
}

/**
 * Whether an SDK error says the object or version does not exist.
 *
 * @param error - What was thrown.
 * @returns True for a B2 404.
 */
function isMissing(error: unknown): boolean {
  return error instanceof B2Error && error.status === 404;
}

/** A download refused for its token, which the SDK answers rather than throws. */
class StaleDownloadToken extends Error {}

/** A download B2 did not answer for a moment, which the SDK answers rather than throws. */
class BusyDownload extends Error {}

/**
 * Whether a call may work when it is made again shortly: B2 was busy or the
 * connection failed.
 *
 * @param error - What was thrown.
 * @returns True for a failure that passes.
 */
export function isPassing(error: unknown): boolean {
  return (
    error instanceof BusyDownload ||
    error instanceof NetworkError ||
    (error instanceof B2Error && error.retryable && !isStaleToken(error))
  );
}

/**
 * Waits.
 *
 * @param ms - Milliseconds.
 */
async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Whether an SDK error says the session's token is no longer good.
 *
 * @param error - What was thrown.
 * @returns True for an expired or bad token.
 */
function isStaleToken(error: unknown): boolean {
  return (
    error instanceof ExpiredAuthTokenError ||
    error instanceof BadAuthTokenError ||
    error instanceof StaleDownloadToken
  );
}

/**
 * Wraps a transport so B2's error replies become thrown SDK errors.
 *
 * The SDK's raw client reads every reply as a result, so without this an
 * upload or delete that B2 refused would look like it succeeded. Downloads
 * (paths under `/file/`) pass through: `get` reads their status itself. A
 * connection that failed becomes a NetworkError.
 *
 * @param inner - The transport that sends requests.
 * @returns The checked transport.
 */
export function checkedTransport(inner: HttpTransport): HttpTransport {
  return {
    async send(request) {
      let response: Awaited<ReturnType<HttpTransport["send"]>>;
      try {
        response = await inner.send(request);
      } catch (error) {
        const refused =
          error instanceof B2Error ||
          error instanceof B2SsrfError ||
          error instanceof B2RedirectError;
        if (refused) throw error;
        // fetch names a lost connection in no way of its own.
        throw new NetworkError("the connection to B2 failed", error);
      }
      if (response.status < 300 || new URL(request.url).pathname.startsWith("/file/"))
        return response;
      let reply: unknown;
      try {
        reply = await response.json();
      } catch {
        // A reply that is not JSON is classified by its status alone.
      }
      throw classifyError(
        parseErrorReply(reply, response.status) as Parameters<typeof classifyError>[0],
      );
    },
  };
}

/**
 * SHA-1 of bytes in hex, which B2 checks an upload against.
 *
 * @param bytes - The bytes.
 * @returns 40 lowercase hex digits.
 */
async function sha1Hex(bytes: Uint8Array): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-1", bytes));
  return [...digest].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Reads a body up to a limit.
 *
 * @param body - The body; null reads as empty.
 * @param limit - Most bytes accepted.
 * @returns The bytes.
 * @throws Error when the body is longer than limit.
 */
async function bodyAtMost(
  body: ReadableStream<Uint8Array> | null,
  limit: number,
): Promise<Uint8Array> {
  const chunks: Uint8Array[] = [];
  let length = 0;
  if (body !== null) {
    const reader = body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      length += value.length;
      if (length > limit) {
        await reader.cancel();
        throw new Error(`reply longer than ${limit} bytes`);
      }
      chunks.push(value);
    }
  }
  const out = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}

/**
 * Parses a Content-Range header's first byte.
 *
 * @param header - The header, untrusted.
 * @returns The first byte, or undefined when the header is not `bytes A-B/N`.
 */
export function contentRangeStart(header: string | null): number | undefined {
  const m = header === null ? null : /^bytes (\d{1,15})-(\d{1,15})\/(\d{1,15}|\*)$/.exec(header);
  if (m === null) return undefined;
  const start = Number(m[1]);
  return start <= Number(m[2]) ? start : undefined;
}

/**
 * Reads at most `limit` bytes of a body and cancels the rest, so a server
 * that sends more than the range asked for cannot make the step buffer it.
 *
 * @param body - The response body; null reads as empty.
 * @param limit - Most bytes to keep.
 * @returns The first `limit` bytes, or the whole body when shorter.
 */
export async function readAtMost(
  body: ReadableStream<Uint8Array> | null,
  limit: number,
): Promise<Uint8Array> {
  if (body === null) return new Uint8Array(0);
  const out = new Uint8Array(limit);
  let filled = 0;
  const reader = body.getReader();
  try {
    while (filled < limit) {
      const { done, value } = await reader.read();
      if (done) break;
      const take = Math.min(value.length, limit - filled);
      out.set(value.subarray(0, take), filled);
      filled += take;
    }
    if (filled >= limit) await reader.cancel();
  } finally {
    reader.releaseLock();
  }
  return filled === limit ? out : out.slice(0, filled);
}

/**
 * The catalog bucket in B2.
 *
 * @param config - The checked settings.
 * @param transport - HTTP for the SDK; tests replace it.
 * @param clock - Milliseconds since the epoch, for session expiry; tests replace it.
 * @param wait - Waits some milliseconds before a new try; tests replace it.
 * @returns The bucket.
 */
export function b2Bucket(
  config: BucketConfig,
  transport: HttpTransport = new FetchTransport(),
  clock: () => number = Date.now,
  wait: (ms: number) => Promise<void> = sleep,
): CatalogBucket {
  const raw = new RawClient({ transport: checkedTransport(transport) });
  /** The current session and when it was made, shared by concurrent calls. */
  let current: { session: Promise<Session>; at: number } | undefined;
  /** Upload targets not in use; B2 lets one writer use a target at a time. */
  const idle: UploadTarget[] = [];

  /**
   * The session, signing in when there is none, it is old, or `fresh`.
   *
   * @param fresh - Sign in again even if a session is held.
   * @returns The session.
   */
  const session = (fresh = false): Promise<Session> => {
    const now = clock();
    if (current === undefined || fresh || now - current.at >= SESSION_MS) {
      const signing = raw.authorizeAccount(config.keyId, config.key).then((reply) => {
        const parsed = parseSession(reply, config.bucket);
        if (
          parsed === undefined ||
          (config.bucketId !== undefined && parsed.bucketId !== config.bucketId)
        )
          throw new Error(
            `B2 sign-in reply is malformed or the key is not limited to ${config.bucket}`,
          );
        return parsed;
      });
      current = { session: signing, at: now };
      // A failed sign-in is not kept.
      signing.catch(() => {
        if (current?.session === signing) current = undefined;
      });
    }
    return current.session;
  };

  /**
   * Runs a call with the session, signing in again once if its token went
   * stale, and again after each of RETRY_WAITS_MS while B2 is busy. Every
   * call may be made twice: a second upload is one more version of the same
   * bytes, and a delete removes every version.
   *
   * @param call - The call.
   * @returns What the call returns.
   */
  const withSession = async <T>(call: (s: Session) => Promise<T>): Promise<T> => {
    let renewed = false;
    let fresh = false;
    let tries = 0;
    for (;;) {
      try {
        const signedIn = session(fresh);
        fresh = false;
        return await call(await signedIn);
      } catch (error) {
        const pause = RETRY_WAITS_MS[tries];
        if (isStaleToken(error) && !renewed) {
          idle.length = 0;
          renewed = true;
          fresh = true;
        } else if (isPassing(error) && pause !== undefined) {
          tries++;
          // At different moments, so calls that failed together do not return together.
          await wait(pause * (0.5 + Math.random() / 2));
        } else throw error;
      }
    }
  };

  /**
   * Deletes every version of one name.
   *
   * @param s - The session.
   * @param key - The name.
   */
  const deleteVersions = async (s: Session, key: string): Promise<void> => {
    let start: { name: string; id: string } | undefined = { name: key, id: "" };
    while (start !== undefined) {
      const reply = await raw.listFileVersions(s.apiUrl, s.token, {
        bucketId: toBucketId(s.bucketId),
        prefix: key,
        startFileName: start.name,
        ...(start.id === "" ? {} : { startFileId: toFileId(start.id) }),
        maxFileCount: 100,
      });
      const page = parseVersions(reply);
      if (page === undefined) throw new Error(`B2 version listing of ${key} was malformed`);
      for (const version of page.versions) {
        if (version.name !== key) continue;
        try {
          await raw.deleteFileVersion(s.apiUrl, s.token, {
            fileName: version.name,
            fileId: toFileId(version.id),
          });
        } catch (error) {
          if (!isMissing(error)) throw error;
        }
      }
      start = page.next?.name === key ? page.next : undefined;
    }
  };

  return {
    get(key, range) {
      return withSession(async (s) => {
        let reply: Awaited<ReturnType<RawClient["downloadFileByName"]>>;
        try {
          reply = await raw.downloadFileByName(
            s.downloadUrl,
            s.token,
            config.bucket,
            key,
            range === undefined
              ? {}
              : { range: `bytes=${range.offset}-${range.offset + range.length - 1}` },
          );
        } catch (error) {
          if (isMissing(error)) return undefined;
          throw error;
        }
        // Downloads answer B2's error statuses instead of throwing them.
        if (reply.status !== 200 && reply.status !== 206) {
          await reply.body?.cancel();
          if (reply.status === 404) return undefined;
          if (reply.status === 401) throw new StaleDownloadToken();
          const why = `B2 read of ${key} failed: HTTP ${reply.status}`;
          const passing = reply.status >= 500 || reply.status === 429 || reply.status === 408;
          throw passing ? new BusyDownload(why) : new Error(why);
        }
        if (range === undefined) return bodyAtMost(reply.body, MAX_OBJECT_BYTES);
        // A server that ignores the range answers 200 with the whole object.
        if (
          reply.status !== 206 ||
          contentRangeStart(reply.headers.get("content-range")) !== range.offset
        ) {
          await reply.body?.cancel();
          throw new Error(`B2 read of ${key} did not honour the range`);
        }
        return readAtMost(reply.body, range.length);
      });
    },
    async put(key, bytes) {
      const sha1 = await sha1Hex(bytes);
      await withSession(async (s) => {
        let target = idle.pop();
        if (target === undefined) {
          const reply = await raw.getUploadUrl(s.apiUrl, s.token, {
            bucketId: toBucketId(s.bucketId),
          });
          target = parseUploadTarget(reply);
          if (target === undefined) throw new Error("B2 upload URL reply was malformed");
        }
        // A target that failed is dropped: B2 asks for a new one after an error.
        await raw.uploadFile(
          target.url,
          {
            authorization: target.token,
            fileName: key,
            contentType: "application/octet-stream",
            contentLength: bytes.length,
            contentSha1: sha1,
          },
          bytes,
        );
        idle.push(target);
      });
    },
    list(prefix, cursor) {
      return withSession(async (s) => {
        const reply = await raw.listFileNames(s.apiUrl, s.token, {
          bucketId: toBucketId(s.bucketId),
          prefix,
          maxFileCount: 1000,
          ...(cursor === undefined ? {} : { startFileName: cursor }),
        });
        const page = parseFileNames(reply);
        if (page === undefined) throw new Error(`B2 listing of ${prefix} was malformed`);
        return page;
      });
    },
    async delete(keys) {
      for (let i = 0; i < keys.length; i += DELETE_CONCURRENCY)
        await Promise.all(
          keys
            .slice(i, i + DELETE_CONCURRENCY)
            .map((key) => withSession((s) => deleteVersions(s, key))),
        );
    },
  };
}
