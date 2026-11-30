/**
 * AWS Signature Version 4, without I/O.
 *
 * {@link signRequest} takes a method, URL, headers and the payload's
 * SHA-256 and returns the headers to send: the given ones plus
 * `x-amz-date`, `x-amz-content-sha256`, `x-amz-security-token` for
 * temporary credentials, and `authorization`. Every header passed in is
 * signed, so a header added later cannot change what the signature covers.
 * Paths are encoded once per segment, as S3 expects (not twice, as the
 * other AWS services do); the other services this signs for (SQS) post to
 * `/`, where the two agree.
 *
 * The R2 and S3 guests carry byte-identical copies of this module; the S3
 * guest's tests check that they stay so.
 */

import { hex, hmacSha256, sha256Hex } from "./hash.ts";

/** The payload hash of an empty body. */
export const EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/** Shared encoder for text. */
const ENCODER = new TextEncoder();

/** The access key a request is signed with. */
export interface S3Credentials {
  /** The access key id (sent in the clear, in `authorization`). */
  accessKeyId: string;
  /** The secret access key (never sent). */
  secretAccessKey: string;
  /**
   * The session token of temporary credentials (sent, and signed, as
   * `x-amz-security-token`); absent for a long-term key.
   */
  sessionToken?: string;
}

/** What one request signs. */
export interface SigningInput {
  /** HTTP method, upper case. */
  method: string;
  /** The full request URL. */
  url: URL;
  /** Headers to send and sign; names in any case. */
  headers: Record<string, string>;
  /** Lower-case hex SHA-256 of the body ({@link EMPTY_SHA256} for none). */
  payloadSha256: string;
  /** The region in the credential scope (`auto` on R2). */
  region: string;
  /** The service in the credential scope; `s3` when absent. */
  service?: string;
  /** When the request is signed. */
  now: Date;
}

/**
 * One byte as `%XX`.
 *
 * @param byte - The byte.
 * @returns Upper-case percent encoding.
 */
function percent(byte: number): string {
  return `%${byte.toString(16).toUpperCase().padStart(2, "0")}`;
}

/**
 * RFC 3986 encoding with SigV4's rules: unreserved characters stay, every
 * other UTF-8 byte is `%XX`.
 *
 * @param text - The text.
 * @param keepSlash - Whether `/` stays (paths) or is encoded (query parts).
 * @returns The encoded text.
 */
export function uriEncode(text: string, keepSlash: boolean): string {
  let out = "";
  for (const byte of ENCODER.encode(text)) {
    const unreserved =
      (byte >= 0x41 && byte <= 0x5a) ||
      (byte >= 0x61 && byte <= 0x7a) ||
      (byte >= 0x30 && byte <= 0x39) ||
      byte === 0x2d ||
      byte === 0x2e ||
      byte === 0x5f ||
      byte === 0x7e;
    if (unreserved || (keepSlash && byte === 0x2f)) out += String.fromCharCode(byte);
    else out += percent(byte);
  }
  return out;
}

/**
 * The path of `bucket`/`key` as it is sent and signed (path style).
 *
 * @param bucket - The bucket.
 * @param key - The full object key, or `""` for the bucket itself.
 * @returns `/bucket/key`, each byte that needs it percent-encoded.
 */
export function objectPath(bucket: string, key: string): string {
  return key === ""
    ? `/${uriEncode(bucket, false)}`
    : `/${uriEncode(bucket, false)}/${uriEncode(key, true)}`;
}

/**
 * The canonical query string: each name and value encoded, sorted by name
 * then value.
 *
 * @param url - The URL.
 * @returns The query, without `?`.
 */
export function canonicalQuery(url: URL): string {
  const pairs: [string, string][] = [];
  for (const [name, value] of url.searchParams) {
    pairs.push([uriEncode(name, false), uriEncode(value, false)]);
  }
  pairs.sort((a, b) =>
    a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0,
  );
  return pairs.map(([name, value]) => `${name}=${value}`).join("&");
}

/**
 * `YYYYMMDDTHHMMSSZ` for `now`.
 *
 * @param now - The time.
 * @returns The ISO 8601 basic form SigV4 uses.
 */
export function amzDate(now: Date): string {
  return now
    .toISOString()
    .replace(/[-:]/g, "")
    .replace(/\.\d{3}/, "");
}

/**
 * The canonical request and signed header list.
 *
 * @param input - The request.
 * @param headers - The headers to sign, names lower case, values as sent.
 * @returns Both.
 */
export function canonicalRequest(
  input: Pick<SigningInput, "method" | "url" | "payloadSha256">,
  headers: Record<string, string>,
): { request: string; signedHeaders: string } {
  const names = Object.keys(headers).sort();
  const lines = names.map(
    (name) => `${name}:${(headers[name] ?? "").trim().replace(/ +/g, " ")}\n`,
  );
  const signedHeaders = names.join(";");
  const request = [
    input.method,
    // The URL keeps the path exactly as built (already encoded once).
    input.url.pathname,
    canonicalQuery(input.url),
    lines.join(""),
    signedHeaders,
    input.payloadSha256,
  ].join("\n");
  return { request, signedHeaders };
}

/**
 * Signs a request.
 *
 * @param input - The request.
 * @param credentials - The access key.
 * @returns The headers to send (lower-case names), `authorization`
 *   included.
 */
export async function signRequest(
  input: SigningInput,
  credentials: S3Credentials,
): Promise<Record<string, string>> {
  const date = amzDate(input.now);
  const day = date.slice(0, 8);
  const headers: Record<string, string> = {};
  for (const [name, value] of Object.entries(input.headers)) headers[name.toLowerCase()] = value;
  headers["host"] = input.url.host;
  headers["x-amz-date"] = date;
  headers["x-amz-content-sha256"] = input.payloadSha256;
  if (credentials.sessionToken !== undefined && credentials.sessionToken !== "") {
    headers["x-amz-security-token"] = credentials.sessionToken;
  }
  const service = input.service ?? "s3";
  const { request, signedHeaders } = canonicalRequest(input, headers);
  const scope = `${day}/${input.region}/${service}/aws4_request`;
  const toSign = ["AWS4-HMAC-SHA256", date, scope, await sha256Hex(request)].join("\n");
  let key = await hmacSha256(ENCODER.encode(`AWS4${credentials.secretAccessKey}`), day);
  key = await hmacSha256(key, input.region);
  key = await hmacSha256(key, service);
  key = await hmacSha256(key, "aws4_request");
  const signature = hex(await hmacSha256(key, toSign));
  headers["authorization"] =
    `AWS4-HMAC-SHA256 Credential=${credentials.accessKeyId}/${scope}, ` +
    `SignedHeaders=${signedHeaders}, Signature=${signature}`;
  // `host` comes from the URL; the runtime sets it.
  delete headers["host"];
  return headers;
}
