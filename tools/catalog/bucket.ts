// The catalog's published files, in a Backblaze B2 bucket reached over its
// S3-compatible API (docs/adr/global-catalog.md#storage-published-files-in-b2-fast-changing-data-in-d1).
//
// B2 charges nothing for API calls but event notifications, and nothing
// for egress to Cloudflare, so a lookup that misses the cache costs no
// more than one that hits it. The Worker signs each request with the
// bucket's application key, kept as a Worker secret.

import { MAX_LIST_BYTES, parseListObjects, type ListPage } from "./s3-list.ts";
import { canonicalQuery, s3Path, signS3, type S3Credentials } from "./s3-sign.ts";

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
  /** Deletes objects; deleting one that does not exist is not an error. */
  delete(keys: string[]): Promise<void>;
}

/** The bucket's settings: wrangler.toml vars and Worker secrets. */
export interface BucketEnv {
  /** The bucket's S3 endpoint, `https://s3.<region>.backblazeb2.com`. */
  readonly B2_ENDPOINT: string;
  /** The bucket's name. */
  readonly B2_BUCKET: string;
  /** The application key id (a secret). */
  readonly B2_KEY_ID: string;
  /** The application key (a secret). */
  readonly B2_APPLICATION_KEY: string;
}

/** A checked bucket configuration. */
export interface BucketConfig {
  /** The endpoint's host, such as `s3.us-west-004.backblazeb2.com`. */
  readonly host: string;
  /** The signing region, such as `us-west-004`. */
  readonly region: string;
  /** The bucket name. */
  readonly bucket: string;
  /** The key pair. */
  readonly credentials: S3Credentials;
}

/** Largest whole object read without a range: manifests and claims. */
export const MAX_OBJECT_BYTES = 64 * 1024 * 1024;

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
  const endpoint = /^https:\/\/(s3\.([a-z0-9-]{1,32})\.backblazeb2\.com)\/?$/.exec(
    env.B2_ENDPOINT ?? "",
  );
  if (endpoint === null) throw new Error("B2_ENDPOINT is not https://s3.<region>.backblazeb2.com");
  if (!/^[a-z0-9][a-z0-9-]{4,48}[a-z0-9]$/.test(env.B2_BUCKET ?? ""))
    throw new Error("B2_BUCKET is not a bucket name");
  if (!env.B2_KEY_ID || !env.B2_APPLICATION_KEY)
    throw new Error("B2_KEY_ID and B2_APPLICATION_KEY must be set as secrets");
  return {
    host: endpoint[1] ?? "",
    region: endpoint[2] ?? "",
    bucket: env.B2_BUCKET,
    credentials: { keyId: env.B2_KEY_ID, secret: env.B2_APPLICATION_KEY },
  };
}

/**
 * Reads a body up to a limit.
 *
 * @param response - The reply.
 * @param limit - Most bytes accepted.
 * @returns The bytes.
 * @throws Error when the body is longer than limit.
 */
async function bodyAtMost(response: Response, limit: number): Promise<Uint8Array> {
  const chunks: Uint8Array[] = [];
  let length = 0;
  if (response.body !== null) {
    const reader = response.body.getReader();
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
 * @param fetcher - fetch; tests replace it.
 * @param clock - Milliseconds since the epoch, for signing; tests replace it.
 * @returns The bucket.
 */
export function b2Bucket(
  config: BucketConfig,
  fetcher: typeof fetch = fetch,
  clock: () => number = Date.now,
): CatalogBucket {
  /**
   * Sends one signed request.
   *
   * @param method - HTTP method.
   * @param key - Object key; empty for the bucket.
   * @param extra - Query, headers and body.
   * @returns The reply.
   */
  const send = async (
    method: "GET" | "PUT" | "DELETE",
    key: string,
    extra: {
      query?: Record<string, string>;
      headers?: Record<string, string>;
      body?: Uint8Array;
    } = {},
  ): Promise<Response> => {
    const path = s3Path(config.bucket, key);
    const headers = await signS3(
      { method, host: config.host, path, ...extra },
      config.credentials,
      config.region,
      clock(),
    );
    const query = canonicalQuery(extra.query ?? {});
    const url = `https://${config.host}${path}${query === "" ? "" : `?${query}`}`;
    return fetcher(url, {
      method,
      headers,
      ...(extra.body === undefined ? {} : { body: extra.body }),
    });
  };

  /**
   * Fails on an unexpected status, naming the operation but not the key
   * material or the reply body.
   *
   * @param response - The reply.
   * @param what - The operation, for the message.
   * @throws Error when the status is not 2xx.
   */
  const expectOk = async (response: Response, what: string): Promise<void> => {
    if (response.ok) return;
    await response.body?.cancel();
    throw new Error(`B2 ${what} failed: HTTP ${response.status}`);
  };

  return {
    async get(key, range) {
      const response = await send(
        "GET",
        key,
        range === undefined
          ? {}
          : { headers: { range: `bytes=${range.offset}-${range.offset + range.length - 1}` } },
      );
      if (response.status === 404) {
        await response.body?.cancel();
        return undefined;
      }
      await expectOk(response, `read of ${key}`);
      if (range === undefined) return bodyAtMost(response, MAX_OBJECT_BYTES);
      // A server that ignores the range answers 200 with the whole object.
      if (
        response.status !== 206 ||
        contentRangeStart(response.headers.get("content-range")) !== range.offset
      ) {
        await response.body?.cancel();
        throw new Error(`B2 read of ${key} did not honour the range`);
      }
      return readAtMost(response.body, range.length);
    },
    async put(key, bytes) {
      await expectOk(await send("PUT", key, { body: bytes }), `write of ${key}`);
    },
    async list(prefix, cursor) {
      const response = await send("GET", "", {
        query: {
          "list-type": "2",
          prefix,
          "max-keys": "1000",
          ...(cursor === undefined ? {} : { "continuation-token": cursor }),
        },
      });
      await expectOk(response, `listing of ${prefix}`);
      const page = parseListObjects(await bodyAtMost(response, MAX_LIST_BYTES));
      if (page === undefined) throw new Error(`B2 listing of ${prefix} was malformed`);
      return page;
    },
    async delete(keys) {
      for (let i = 0; i < keys.length; i += DELETE_CONCURRENCY)
        await Promise.all(
          keys.slice(i, i + DELETE_CONCURRENCY).map(async (key) => {
            const response = await send("DELETE", key);
            // S3 answers 204 whether or not the object existed; B2 may say 404.
            if (response.status === 404) {
              await response.body?.cancel();
              return;
            }
            await expectOk(response, `delete of ${key}`);
          }),
        );
    },
  };
}
