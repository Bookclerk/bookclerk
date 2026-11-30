/**
 * Readers for what the change feed gets from Cloudflare, without I/O: the
 * Queues HTTP pull reply and the R2 event notification each message
 * carries.
 *
 * An event is reported only for this account, bucket and prefix; writes
 * are upserts with the listed size and ETag, deletes are removals, and an
 * action this reader does not know is a change the host settles by reading
 * the object. The `r2_event` fuzz target drives both readers.
 */

import type { ObjectChange } from "@bookclerk/plugin-sdk/workerd";

import { quoted } from "@bookclerk/bucket-store/s3-xml";

/** Largest pull reply read, in bytes. */
export const MAX_PULL_REPLY_BYTES = 24 * 1024 * 1024;
/** Most messages one pull reply may list. */
export const MAX_PULL_MESSAGES = 100;
/** Longest lease id, in bytes. */
export const MAX_LEASE_ID_BYTES = 4096;
/** Largest event message, in bytes. */
export const MAX_EVENT_MESSAGE_BYTES = 1024 * 1024;
/** Longest object key an event may name, in bytes. */
export const MAX_EVENT_KEY_BYTES = 1024;

/** Strict UTF-8, so a broken body is refused rather than mangled. */
const STRICT_UTF8 = new TextDecoder("utf-8", { fatal: true });
/** Shared encoder, for byte lengths. */
const ENCODER = new TextEncoder();

/** Which events are this destination's. */
export interface R2EventScope {
  /** The account id (32 lower-case hex digits). */
  account: string;
  /** The bucket. */
  bucket: string;
  /** The key prefix (empty or ending in `/`). */
  prefix: string;
}

/** One pulled message. */
export interface PulledMessage {
  /** The message body: the event JSON. */
  body: Uint8Array;
  /** The lease to acknowledge or retry it by. */
  leaseId: string;
}

/** One change an event stands for, with its time. */
export interface ParsedEvent {
  /** The change, key relative to the prefix. */
  change: ObjectChange;
  /** The event time as sent, or `null`. */
  time: string | null;
  /** R2 events carry no sequencer. */
  sequencer: null;
}

/** What went wrong reading a pull reply. */
export type PullReplyErrorKind = "too_large" | "malformed" | "refused" | "too_many_messages";

/** A pull reply the reader refused. */
export class PullReplyError extends Error {
  /** Why. */
  readonly kind: PullReplyErrorKind;

  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind: PullReplyErrorKind, message: string) {
    super(message);
    this.name = "PullReplyError";
    this.kind = kind;
  }
}

/** What went wrong reading an event. */
export type EventParseErrorKind = "too_large" | "malformed" | "bad_key";

/** An event the reader refused. */
export class EventParseError extends Error {
  /** Why. */
  readonly kind: EventParseErrorKind;

  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind: EventParseErrorKind, message: string) {
    super(message);
    this.name = "EventParseError";
    this.kind = kind;
  }
}

/**
 * Whether `value` is a plain JSON object.
 *
 * @param value - Any value.
 * @returns `true` for an object that is not an array.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Parses strict UTF-8 JSON.
 *
 * @param bytes - The bytes.
 * @returns The value, or `undefined` when the bytes are not JSON.
 */
function json(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(STRICT_UTF8.decode(bytes)) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * Decodes standard base64 (padding required, surrounding space ignored).
 *
 * @param text - The text.
 * @returns The bytes, or `null` when the text is not base64.
 */
export function decodeBase64(text: string): Uint8Array | null {
  const trimmed = text.trim();
  if (trimmed.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/.test(trimmed)) return null;
  try {
    const binary = atob(trimmed);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

/**
 * A message body as sent: base64 of JSON when the queue encoded it, the
 * text itself otherwise.
 *
 * @param body - The `body` field.
 * @returns The body bytes.
 */
export function decodeBody(body: string): Uint8Array {
  const decoded = decodeBase64(body);
  if (decoded !== null && json(decoded) !== undefined) return decoded;
  return ENCODER.encode(body);
}

/**
 * The text of a refusal's errors.
 *
 * @param errors - The `errors` field.
 * @returns `code message` per error, joined by `; `.
 */
function refusalText(errors: unknown): string {
  if (!Array.isArray(errors)) return "";
  return errors
    .map((entry: unknown) => {
      if (!isObject(entry)) return "";
      const code = Number.isSafeInteger(entry["code"]) ? String(entry["code"]) : "";
      const message = typeof entry["message"] === "string" ? entry["message"] : "";
      return `${code} ${message}`.trim();
    })
    .join("; ");
}

/**
 * Reads a Queues HTTP pull (or ack) reply.
 *
 * @param reply - The reply body.
 * @returns The messages, oldest first.
 * @throws {PullReplyError} For an oversized, malformed or refused reply, or
 *   one that lists too many messages or a bad lease id.
 */
export function parsePullReply(reply: Uint8Array): PulledMessage[] {
  if (reply.length > MAX_PULL_REPLY_BYTES) {
    throw new PullReplyError("too_large", `queue pull reply is over ${MAX_PULL_REPLY_BYTES} bytes`);
  }
  const value = json(reply);
  if (value === undefined) throw new PullReplyError("malformed", "queue pull reply is not JSON");
  if (!isObject(value)) {
    throw new PullReplyError("malformed", "a pull reply and its messages are JSON objects");
  }
  const result = value["result"] ?? null;
  if (result !== null && !isObject(result)) {
    throw new PullReplyError("malformed", "a pull reply and its messages are JSON objects");
  }
  const listed = result === null ? undefined : result["messages"];
  if (Array.isArray(listed) && listed.some((m: unknown) => !isObject(m))) {
    throw new PullReplyError("malformed", "a pull reply and its messages are JSON objects");
  }
  if (typeof value["success"] !== "boolean") {
    throw new PullReplyError("malformed", "the reply does not say whether it succeeded");
  }
  if (value["errors"] !== undefined && !Array.isArray(value["errors"])) {
    throw new PullReplyError("malformed", "errors is not a list");
  }
  if (!value["success"]) throw new PullReplyError("refused", refusalText(value["errors"]));
  if (listed !== undefined && listed !== null && !Array.isArray(listed)) {
    throw new PullReplyError("malformed", "messages is not a list");
  }
  const messages = (listed ?? []) as Record<string, unknown>[];
  if (messages.length > MAX_PULL_MESSAGES) {
    throw new PullReplyError(
      "too_many_messages",
      `queue pull reply lists more than ${MAX_PULL_MESSAGES} messages`,
    );
  }
  return messages.map((message) => {
    const body = message["body"];
    const leaseId = message["lease_id"];
    if (typeof body !== "string" || typeof leaseId !== "string") {
      throw new PullReplyError("malformed", "a message has no body or lease id");
    }
    if (leaseId === "" || ENCODER.encode(leaseId).length > MAX_LEASE_ID_BYTES) {
      throw new PullReplyError("malformed", "bad lease id");
    }
    return { body: decodeBody(body), leaseId };
  });
}

/**
 * Reads one R2 event notification.
 *
 * @param body - The message body.
 * @param scope - This destination's account, bucket and prefix.
 * @returns The change (none for another account, bucket or prefix).
 * @throws {EventParseError} For an oversized or malformed event, or a key
 *   under the prefix that is too long or holds NUL.
 */
export function parseR2Event(body: Uint8Array, scope: R2EventScope): ParsedEvent[] {
  if (body.length > MAX_EVENT_MESSAGE_BYTES) {
    throw new EventParseError("too_large", `event is over ${MAX_EVENT_MESSAGE_BYTES} bytes`);
  }
  const value = json(body);
  if (value === undefined) throw new EventParseError("malformed", "the event is not JSON");
  if (!isObject(value) || !isObject(value["object"])) {
    throw new EventParseError("malformed", "an R2 event and its object are JSON objects");
  }
  const object = value["object"];
  const { account, action, bucket, eventTime } = value;
  const { key, size, eTag } = object;
  if (
    typeof action !== "string" ||
    typeof bucket !== "string" ||
    typeof key !== "string" ||
    (account !== undefined && account !== null && typeof account !== "string") ||
    (eventTime !== undefined && eventTime !== null && typeof eventTime !== "string") ||
    (size !== undefined &&
      size !== null &&
      !(Number.isSafeInteger(size) && (size as number) >= 0)) ||
    (eTag !== undefined && eTag !== null && typeof eTag !== "string")
  ) {
    throw new EventParseError("malformed", "an event field has the wrong type");
  }
  if ((typeof account === "string" && account !== scope.account) || bucket !== scope.bucket) {
    return [];
  }
  if (!key.startsWith(scope.prefix)) return [];
  if (ENCODER.encode(key).length > MAX_EVENT_KEY_BYTES || key.includes("\0")) {
    throw new EventParseError("bad_key", "the event key is too long or holds NUL");
  }
  const relative = key.slice(scope.prefix.length);
  if (relative === "") return [];
  const time = typeof eventTime === "string" ? eventTime : null;
  let change: ObjectChange;
  switch (action) {
    case "PutObject":
    case "CopyObject":
    case "CompleteMultipartUpload": {
      change = { key: relative, kind: "upserted" };
      if (typeof size === "number") {
        const info: NonNullable<ObjectChange["info"]> = { key: relative, size };
        if (typeof eTag === "string" && eTag !== "") {
          info.etag = quoted(eTag);
          info.signature = info.etag;
        }
        change.info = info;
      }
      break;
    }
    case "DeleteObject":
    case "LifecycleDeletion":
      change = { key: relative, kind: "removed" };
      break;
    default:
      change = { key: relative, kind: "changed" };
  }
  return [{ change, time, sequencer: null }];
}
