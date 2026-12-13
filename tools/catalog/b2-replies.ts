// Checks of the B2 native API's JSON replies that the bucket client uses
// (bucket.ts). The SDK parses the JSON; these checks decide what of it the
// Worker trusts, so a reply from a compromised or misrouted host cannot
// send the bucket's token elsewhere or hand the import an oversized list.
// Sans-IO and fuzzed by b2-replies.fuzz.test.ts.

/** An API or download host: one label under backblazeb2.com. */
const B2_URL = /^https:\/\/[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.backblazeb2\.com$/;

/** An upload host: one label under backblazeb2.com or backblaze.com, where upload pods live. */
const UPLOAD_URL =
  /^https:\/\/[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.(?:backblazeb2|backblaze)\.com$/;

/** Longest token accepted, in characters. */
export const MAX_TOKEN_CHARS = 4096;

/** Most names in one listing page. */
export const MAX_LIST_NAMES = 1000;

/** Longest object name B2 accepts, in UTF-8 bytes. */
export const MAX_NAME_BYTES = 1024;

/** UTF-8 encoder, for name lengths. */
const utf8 = new TextEncoder();

/** A signed-in session for one bucket. */
export interface Session {
  /** The account authorization token. */
  readonly token: string;
  /** The API host, for list, upload-URL and delete calls. */
  readonly apiUrl: string;
  /** The download host. */
  readonly downloadUrl: string;
  /** The bucket's id. */
  readonly bucketId: string;
}

/** One listing page. */
export interface ListPage {
  /** The names, in the order the reply gave them. */
  readonly keys: string[];
  /** The name to start the next page from; absent on the last one. */
  readonly cursor?: string;
}

/** One version of a file. */
export interface FileVersion {
  /** The file's name. */
  readonly name: string;
  /** The version's id. */
  readonly id: string;
}

/** One page of versions. */
export interface VersionPage {
  /** The versions on the page. */
  readonly versions: FileVersion[];
  /** Where the next page starts; absent on the last one. */
  readonly next?: FileVersion;
}

/** An upload URL and its token. */
export interface UploadTarget {
  /** Where to POST the file. */
  readonly url: string;
  /** The upload token. */
  readonly token: string;
}

/**
 * The value as a plain object.
 *
 * @param value - Untrusted value.
 * @returns The object, or undefined when the value is not one.
 */
function record(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

/**
 * Whether a value is a token: a non-empty string without control characters.
 *
 * @param value - Untrusted value.
 * @returns True when it is.
 */
function isToken(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_TOKEN_CHARS &&
    /^[\x21-\x7e]+$/.test(value)
  );
}

/**
 * Whether a value is a B2 host URL.
 *
 * @param value - Untrusted value.
 * @returns True for `https://<label>.backblazeb2.com`.
 */
function isB2Url(value: unknown): value is string {
  return typeof value === "string" && B2_URL.test(value);
}

/**
 * Whether a value is an object name B2 accepts.
 *
 * @param value - Untrusted value.
 * @returns True for a non-empty string of at most MAX_NAME_BYTES UTF-8 bytes.
 */
function isName(value: unknown): value is string {
  return (
    typeof value === "string" && value.length > 0 && utf8.encode(value).length <= MAX_NAME_BYTES
  );
}

/**
 * Reads the session from a `b2_authorize_account` reply.
 *
 * @param value - The reply, untrusted.
 * @param bucketName - The catalog bucket's name; the key must be allowed
 *   to use it.
 * @returns The session, or undefined when the reply is malformed, its
 *   hosts are not B2's, or the key does not name the bucket.
 */
export function parseSession(value: unknown, bucketName: string): Session | undefined {
  const reply = record(value);
  const storage = record(record(reply?.["apiInfo"])?.["storageApi"]);
  const allowed = record(storage?.["allowed"]);
  if (reply === undefined || storage === undefined || allowed === undefined) return undefined;
  const token = reply["authorizationToken"];
  const apiUrl = storage["apiUrl"];
  const downloadUrl = storage["downloadUrl"];
  if (!isToken(token) || !isB2Url(apiUrl) || !isB2Url(downloadUrl)) return undefined;
  const buckets = allowed["buckets"];
  let bucketId: unknown;
  if (Array.isArray(buckets)) {
    for (const item of buckets) {
      const bucket = record(item);
      if (bucket?.["name"] === bucketName) bucketId = bucket["id"];
    }
  } else if (allowed["bucketName"] === bucketName) bucketId = allowed["bucketId"];
  if (!isToken(bucketId)) return undefined;
  return { token, apiUrl, downloadUrl, bucketId };
}

/**
 * Reads a `b2_list_file_names` reply.
 *
 * @param value - The reply, untrusted.
 * @returns The page, or undefined when it is malformed or holds more than
 *   MAX_LIST_NAMES names.
 */
export function parseFileNames(value: unknown): ListPage | undefined {
  const reply = record(value);
  const files = reply?.["files"];
  const next = reply?.["nextFileName"];
  if (!Array.isArray(files) || files.length > MAX_LIST_NAMES) return undefined;
  if (next !== null && next !== undefined && !isName(next)) return undefined;
  const keys: string[] = [];
  for (const item of files) {
    const name = record(item)?.["fileName"];
    if (!isName(name)) return undefined;
    keys.push(name);
  }
  return typeof next === "string" ? { keys, cursor: next } : { keys };
}

/**
 * Reads a `b2_list_file_versions` reply.
 *
 * @param value - The reply, untrusted.
 * @returns The page, or undefined when it is malformed, holds more than
 *   MAX_LIST_NAMES versions, or names only half of the next start.
 */
export function parseVersions(value: unknown): VersionPage | undefined {
  const reply = record(value);
  const files = reply?.["files"];
  if (!Array.isArray(files) || files.length > MAX_LIST_NAMES) return undefined;
  const versions: FileVersion[] = [];
  for (const item of files) {
    const file = record(item);
    const name = file?.["fileName"];
    const id = file?.["fileId"];
    if (!isName(name) || !isToken(id)) return undefined;
    versions.push({ name, id });
  }
  const nextName = reply?.["nextFileName"] ?? null;
  const nextId = reply?.["nextFileId"] ?? null;
  if (nextName === null && nextId === null) return { versions };
  if (!isName(nextName) || !isToken(nextId)) return undefined;
  return { versions, next: { name: nextName, id: nextId } };
}

/**
 * Reads a `b2_get_upload_url` reply.
 *
 * @param value - The reply, untrusted.
 * @returns The target, or undefined when malformed or not on a B2 host.
 */
export function parseUploadTarget(value: unknown): UploadTarget | undefined {
  const reply = record(value);
  const url = reply?.["uploadUrl"];
  const token = reply?.["authorizationToken"];
  if (typeof url !== "string" || !isToken(token)) return undefined;
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return undefined;
  }
  // The URL as written must name the same host the parser read, so an
  // internationalized or escaped host cannot pass as a B2 one.
  if (
    !UPLOAD_URL.test(parsed.origin) ||
    parsed.username !== "" ||
    parsed.password !== "" ||
    !(url === parsed.origin || url.startsWith(`${parsed.origin}/`))
  )
    return undefined;
  return { url, token };
}

/** Longest error message kept from a B2 reply, in characters. */
export const MAX_ERROR_MESSAGE = 200;

/** What a B2 error reply says, as the SDK's classifyError takes it. */
export interface ErrorReply {
  /** The HTTP status. */
  readonly status: number;
  /** B2's error code, or `unknown` when the reply names none. */
  readonly code: string;
  /** B2's message, cut to MAX_ERROR_MESSAGE characters; empty when none. */
  readonly message: string;
}

/**
 * Reads a B2 error reply.
 *
 * The code decides how the failure is handled (an expired token signs in
 * again), so only a short lowercase code is taken from the reply.
 *
 * @param value - The reply body, untrusted; undefined when it was not JSON.
 * @param status - The reply's HTTP status.
 * @returns The error; never fails.
 */
export function parseErrorReply(value: unknown, status: number): ErrorReply {
  const reply = record(value);
  const code = reply?.["code"];
  const message = reply?.["message"];
  return {
    status,
    code: typeof code === "string" && /^[a-z_]{1,64}$/.test(code) ? code : "unknown",
    message: typeof message === "string" ? message.slice(0, MAX_ERROR_MESSAGE) : "",
  };
}
