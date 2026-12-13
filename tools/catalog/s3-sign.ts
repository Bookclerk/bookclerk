// AWS Signature Version 4 for S3-compatible requests, as Backblaze B2's
// S3 API expects them (docs/adr/global-catalog.md#storage-published-files-in-b2-fast-changing-data-in-d1).
//
// Pure: given the request's parts, a key and a time, it returns the
// headers to send. The catalog signs every request itself rather than
// pulling in an SDK; the tests check it against the published S3 examples.

/** An access key pair. The secret never leaves this module's HMAC calls. */
export interface S3Credentials {
  /** The key id (B2's application key id). */
  readonly keyId: string;
  /** The secret (B2's application key). */
  readonly secret: string;
}

/** The parts of a request that the signature covers. */
export interface S3Request {
  /** HTTP method, upper case. */
  readonly method: "GET" | "PUT" | "DELETE" | "HEAD";
  /** Host, without scheme or port, such as `s3.us-west-004.backblazeb2.com`. */
  readonly host: string;
  /** Path, already URI-encoded (s3Path), starting with `/`. */
  readonly path: string;
  /** Query parameters, unencoded. */
  readonly query?: Readonly<Record<string, string>>;
  /** Extra headers to sign and send, names in lower case (such as `range`). */
  readonly headers?: Readonly<Record<string, string>>;
  /** The body, for PUT. */
  readonly body?: Uint8Array;
}

/** SHA-256 of the empty string, the payload hash of a request with no body. */
export const EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/** UTF-8 encoder for strings that are signed. */
const encoder = new TextEncoder();

/**
 * Bytes as lower-case hex.
 *
 * @param bytes - The bytes.
 * @returns Two hex digits per byte.
 */
function hex(bytes: ArrayBuffer | Uint8Array): string {
  return [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * SHA-256 of some bytes, as hex.
 *
 * @param bytes - The bytes.
 * @returns The digest in lower-case hex.
 */
export async function sha256Hex(bytes: Uint8Array): Promise<string> {
  return hex(await crypto.subtle.digest("SHA-256", bytes));
}

/**
 * HMAC-SHA256.
 *
 * @param key - The key.
 * @param data - The message.
 * @returns The MAC.
 */
async function hmac(key: Uint8Array, data: string): Promise<Uint8Array> {
  const imported = await crypto.subtle.importKey(
    "raw",
    key,
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  return new Uint8Array(await crypto.subtle.sign("HMAC", imported, encoder.encode(data)));
}

/**
 * URI-encodes a string the way SigV4 wants: every byte but the unreserved
 * characters as `%XX` in upper case, and `/` kept when asked.
 *
 * @param text - The string.
 * @param keepSlash - Keep `/` (paths) or encode it (query parts).
 * @returns The encoded string.
 */
export function s3Encode(text: string, keepSlash: boolean): string {
  let out = "";
  for (const byte of encoder.encode(text)) {
    const c = String.fromCharCode(byte);
    if (/[A-Za-z0-9\-._~]/.test(c) || (keepSlash && c === "/")) out += c;
    else out += `%${byte.toString(16).toUpperCase().padStart(2, "0")}`;
  }
  return out;
}

/**
 * The path of an object in a bucket, path-style and encoded.
 *
 * @param bucket - Bucket name.
 * @param key - Object key; empty for the bucket itself.
 * @returns `/<bucket>/<key>`, encoded.
 */
export function s3Path(bucket: string, key: string): string {
  return `/${s3Encode(bucket, false)}/${s3Encode(key, true)}`;
}

/**
 * A query string in SigV4's canonical form, which is also how the request
 * sends it: names and values encoded, sorted by name.
 *
 * @param query - Parameters, unencoded.
 * @returns `a=1&b=2`, or the empty string.
 */
export function canonicalQuery(query: Readonly<Record<string, string>>): string {
  return Object.entries(query)
    .map(([k, v]) => [s3Encode(k, false), s3Encode(v, false)] as const)
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([k, v]) => `${k}=${v}`)
    .join("&");
}

/**
 * The time as SigV4 wants it.
 *
 * @param time - Milliseconds since the epoch.
 * @returns `YYYYMMDDTHHMMSSZ`.
 */
export function amzDate(time: number): string {
  return new Date(time)
    .toISOString()
    .replace(/[-:]/g, "")
    .replace(/\.\d{3}/, "");
}

/**
 * Signs a request.
 *
 * @param request - What is sent.
 * @param credentials - The key pair.
 * @param region - The signing region, such as `us-west-004`.
 * @param time - The request time, milliseconds since the epoch.
 * @returns The headers to send: the request's own, `x-amz-date`,
 *   `x-amz-content-sha256` and `authorization`.
 */
export async function signS3(
  request: S3Request,
  credentials: S3Credentials,
  region: string,
  time: number,
): Promise<Record<string, string>> {
  const date = amzDate(time);
  const day = date.slice(0, 8);
  const payloadHash = request.body === undefined ? EMPTY_SHA256 : await sha256Hex(request.body);
  const headers: Record<string, string> = {
    ...request.headers,
    host: request.host,
    "x-amz-content-sha256": payloadHash,
    "x-amz-date": date,
  };
  const names = Object.keys(headers).sort();
  const canonicalHeaders = names.map((name) => `${name}:${headers[name]?.trim()}\n`).join("");
  const signedHeaders = names.join(";");
  const query = canonicalQuery(request.query ?? {});
  const canonical = [
    request.method,
    request.path,
    query,
    canonicalHeaders,
    signedHeaders,
    payloadHash,
  ].join("\n");
  const scope = `${day}/${region}/s3/aws4_request`;
  const toSign = ["AWS4-HMAC-SHA256", date, scope, await sha256Hex(encoder.encode(canonical))].join(
    "\n",
  );
  let key = await hmac(encoder.encode(`AWS4${credentials.secret}`), day);
  for (const part of [region, "s3", "aws4_request"]) key = await hmac(key, part);
  const signature = hex(await hmac(key, toSign));
  const { host: _host, ...sent } = headers;
  return {
    ...sent,
    authorization: `AWS4-HMAC-SHA256 Credential=${credentials.keyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`,
  };
}
