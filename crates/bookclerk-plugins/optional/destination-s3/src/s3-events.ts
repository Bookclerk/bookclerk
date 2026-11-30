/**
 * Readers for what the change feed gets from Amazon SQS, without I/O: the
 * `ReceiveMessage` reply and the bucket notification each message carries.
 *
 * Three notification shapes are read:
 *
 * - an S3 event notification (`{"Records": [...]}`), sent by S3 straight to
 *   the queue (MinIO sends the same shape);
 * - the same notification wrapped in an SNS envelope
 *   (`{"Type": "Notification", "Message": "<json>"}`), when the bucket
 *   notifies a topic the queue subscribes to without raw delivery;
 * - an EventBridge event (`{"source": "aws.s3", "detail-type": ...}`), when
 *   an EventBridge rule targets the queue.
 *
 * The shape is the first of `Records`, `Event`, `Type` and `source` that
 * the message carries (not null) at its top level. S3's own test message
 * (`"Event": "s3:TestEvent"`) yields no changes. Records for another
 * bucket, or for keys outside the destination prefix, are skipped, so one
 * queue can serve several buckets. Anything else is an error: the feed
 * counts the message as a change it could not read. The `s3_event` fuzz
 * target drives these readers (it took over the Rust target of the same
 * name, with the same framing and seeds).
 */

import type { ObjectChange } from "@bookclerk/plugin-sdk/workerd";

/** Largest message body read, in bytes. SQS caps a message at 1 MiB. */
export const MAX_EVENT_MESSAGE_BYTES = 1024 * 1024;
/** Most records read from one message (S3 sends one per message). */
export const MAX_EVENT_RECORDS = 256;
/** Longest object key accepted, in bytes after decoding (S3's own limit). */
export const MAX_EVENT_KEY_BYTES = 1024;
/** Largest `ReceiveMessage` reply read, in bytes (ten 1 MiB bodies, escaped). */
export const MAX_RECEIVE_REPLY_BYTES = 24 * 1024 * 1024;
/** Most messages one receive reply may list (the SQS maximum). */
export const MAX_RECEIVE_MESSAGES = 10;
/** Longest receipt handle accepted, in bytes. */
export const MAX_RECEIPT_BYTES = 4096;
/** Longest SQS error text kept, in characters. */
export const MAX_SQS_ERROR_CHARS = 512;

/** Strict UTF-8, so a broken body is refused rather than mangled. */
const STRICT_UTF8 = new TextDecoder("utf-8", { fatal: true });
/** Shared encoder, for byte lengths. */
const ENCODER = new TextEncoder();

/** Which objects a destination owns. */
export interface EventScope {
  /** Bucket name; records for other buckets are skipped. */
  bucket: string;
  /** Normalized key prefix (empty, or ending in `/`); stripped from keys. */
  prefix: string;
}

/** One change read from a notification, with what orders it. */
export interface ParsedEvent {
  /** The change, keyed relative to the destination prefix. */
  change: ObjectChange;
  /** The event time as the message states it (ISO 8601, UTC), or `null`. */
  time: string | null;
  /** S3's per-key sequencer (hex), or `null`. */
  sequencer: string | null;
}

/** What went wrong reading a notification. */
export type EventParseErrorKind = "too_large" | "malformed" | "too_many_records" | "bad_key";

/** A notification the reader refused. */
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

/** One received message. */
export interface ReceivedMessage {
  /** The message body: the notification JSON. */
  body: Uint8Array;
  /** The receipt handle that deletes or releases it. */
  receipt: string;
}

/** What went wrong reading a receive reply. */
export type ReceiveReplyErrorKind = "too_large" | "malformed" | "too_many_messages";

/** A receive reply the reader refused. */
export class ReceiveReplyError extends Error {
  /** Why. */
  readonly kind: ReceiveReplyErrorKind;

  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind: ReceiveReplyErrorKind, message: string) {
    super(message);
    this.name = "ReceiveReplyError";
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
 * A member that must be a string.
 *
 * @param object - The object.
 * @param name - The member.
 * @returns Its value.
 * @throws {EventParseError} `malformed` when it is missing or not a string.
 */
function required(object: Record<string, unknown>, name: string): string {
  const value = object[name];
  if (typeof value !== "string") throw new EventParseError("malformed", `${name} is not a string`);
  return value;
}

/**
 * A member that may be missing or null, or else a string.
 *
 * @param object - The object.
 * @param name - The member.
 * @returns Its value, or `null`.
 * @throws {EventParseError} `malformed` for another type.
 */
function optional(object: Record<string, unknown>, name: string): string | null {
  const value = object[name];
  if (value === undefined || value === null) return null;
  if (typeof value !== "string") throw new EventParseError("malformed", `${name} is not a string`);
  return value;
}

/**
 * A size member that may be missing or null, or else a whole byte count.
 *
 * @param object - The object.
 * @param name - The member.
 * @returns Its value, or `null`.
 * @throws {EventParseError} `malformed` for anything else.
 */
function optionalSize(object: Record<string, unknown>, name: string): number | null {
  const value = object[name];
  if (value === undefined || value === null) return null;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new EventParseError("malformed", `${name} is not a byte count`);
  }
  return value;
}

/**
 * A member that must be an object.
 *
 * @param object - The object.
 * @param name - The member.
 * @returns Its value.
 * @throws {EventParseError} `malformed` when it is missing or not an object.
 */
function child(object: Record<string, unknown>, name: string): Record<string, unknown> {
  const value = object[name];
  if (!isObject(value)) throw new EventParseError("malformed", `${name} is not an object`);
  return value;
}

/** What an event means for the feed. */
type Effect = "upserted" | "removed" | "changed" | "ignored";

/** The listing fields an event carries about its object. */
interface ObjectFields {
  /** Size in bytes. */
  size: number | null;
  /** Entity tag without quotes. */
  etag: string | null;
  /** Version id. */
  versionId: string | null;
}

/**
 * The ETag as S3 lists it: in double quotes. Notifications leave them off.
 *
 * @param etag - The ETag.
 * @returns It, quoted once.
 */
function quotedEtag(etag: string): string {
  return etag.length >= 2 && etag.startsWith('"') && etag.endsWith('"') ? etag : `"${etag}"`;
}

/**
 * The change for one event, or `null` when the key is the prefix itself
 * or the event is one the feed ignores.
 *
 * @param fullKey - The object's full key (under the prefix).
 * @param effect - What the event means.
 * @param scope - The destination's bucket and prefix.
 * @param fields - Size, ETag and version.
 * @param time - The event time.
 * @param sequencer - The per-key sequencer.
 * @returns The change.
 */
function eventFor(
  fullKey: string,
  effect: Effect,
  scope: EventScope,
  fields: ObjectFields,
  time: string | null,
  sequencer: string | null,
): ParsedEvent | null {
  if (!fullKey.startsWith(scope.prefix)) return null;
  const key = fullKey.slice(scope.prefix.length);
  if (key === "") return null;
  let change: ObjectChange;
  switch (effect) {
    case "ignored":
      return null;
    case "removed":
      change = { key, kind: "removed" };
      break;
    case "changed":
      change = { key, kind: "changed" };
      break;
    case "upserted": {
      change = { key, kind: "upserted" };
      if (fields.size !== null) {
        const info: NonNullable<ObjectChange["info"]> = { key, size: fields.size };
        if (fields.etag !== null && fields.etag !== "") {
          info.etag = quotedEtag(fields.etag);
          info.signature = info.etag;
        }
        if (fields.versionId !== null && fields.versionId !== "") info.versionId = fields.versionId;
        change.info = info;
      }
      break;
    }
  }
  return { change, time, sequencer };
}

/**
 * What an S3 notification's `eventName` means.
 *
 * Only the actions known to write or delete the whole object are reported
 * as such; an action this reader does not know (MinIO adds several, such as
 * `ObjectCreated:PutRetention`) is a change the host settles by reading the
 * object. Deleting one version of a versioned object may leave another
 * current, so that is a change, not a removal.
 *
 * @param eventName - The record's `eventName`.
 * @param versionId - The object's version id.
 * @returns The effect.
 */
function recordEffect(eventName: string, versionId: string | null): Effect {
  const name = eventName.startsWith("s3:") ? eventName.slice(3) : eventName;
  const colon = name.indexOf(":");
  const family = colon < 0 ? name : name.slice(0, colon);
  const action = colon < 0 ? "" : name.slice(colon + 1);
  const versioned = versionId !== null && versionId !== "";
  if (family === "ObjectCreated") {
    if (["Put", "Post", "Copy", "CompleteMultipartUpload"].includes(action)) return "upserted";
    return "changed";
  }
  if (family === "ObjectRemoved" || family === "LifecycleExpiration") {
    if (action === "DeleteMarkerCreated") return "removed";
    if (action === "Delete") return versioned ? "changed" : "removed";
    return "changed";
  }
  if (
    [
      "ObjectTagging",
      "ObjectAcl",
      "LifecycleTransition",
      "IntelligentTiering",
      "ObjectAccessed",
      "s3",
    ].includes(family)
  ) {
    return "ignored";
  }
  return "changed";
}

/**
 * What an EventBridge `detail-type` means. Permanently deleting one
 * version of a versioned object may leave another current, so that is a
 * change.
 *
 * @param detailType - The event's `detail-type`.
 * @param deletionType - The detail's `deletion-type`.
 * @param versionId - The object's version id.
 * @returns The effect.
 */
function bridgeEffect(
  detailType: string,
  deletionType: string | null,
  versionId: string | null,
): Effect {
  switch (detailType) {
    case "Object Created":
      return "upserted";
    case "Object Deleted":
      return deletionType === "Permanently Deleted" && versionId !== null && versionId !== ""
        ? "changed"
        : "removed";
    case "Object Tags Added":
    case "Object Tags Deleted":
    case "Object ACL Updated":
    case "Object Storage Class Changed":
    case "Object Access Tier Changed":
    case "Object Restore Initiated":
    case "Object Restore Expired":
      return "ignored";
    default:
      return "changed";
  }
}

/**
 * The value of one hex digit.
 *
 * @param byte - The digit's byte.
 * @returns The value, or `null`.
 */
function hexValue(byte: number | undefined): number | null {
  if (byte === undefined) return null;
  if (byte >= 0x30 && byte <= 0x39) return byte - 0x30;
  if (byte >= 0x61 && byte <= 0x66) return byte - 0x61 + 10;
  if (byte >= 0x41 && byte <= 0x46) return byte - 0x41 + 10;
  return null;
}

/**
 * Form-decodes an S3 notification key: `+` is a space and `%XX` a byte. A
 * broken escape is kept as it is and reported, so the caller can still
 * tell whether the key is in scope before refusing it.
 *
 * @param encoded - The key as the record states it.
 * @returns The decoded bytes, and `true` when every escape was well formed.
 */
export function decodeFormBytes(encoded: string): { bytes: Uint8Array; clean: boolean } {
  const input = ENCODER.encode(encoded);
  const out: number[] = [];
  let clean = true;
  let i = 0;
  while (i < input.length) {
    const byte = input[i] as number;
    if (byte === 0x2b) {
      out.push(0x20);
      i += 1;
    } else if (byte === 0x25) {
      const hi = hexValue(input[i + 1]);
      const lo = hexValue(input[i + 2]);
      if (hi !== null && lo !== null) {
        out.push((hi << 4) | lo);
        i += 3;
      } else {
        clean = false;
        out.push(0x25);
        i += 1;
      }
    } else {
      out.push(byte);
      i += 1;
    }
  }
  return { bytes: Uint8Array.from(out), clean };
}

/**
 * Whether `bytes` starts with `prefix`.
 *
 * @param bytes - The bytes.
 * @param prefix - The prefix.
 * @returns `true` when it does.
 */
function startsWithBytes(bytes: Uint8Array, prefix: Uint8Array): boolean {
  if (prefix.length > bytes.length) return false;
  for (let i = 0; i < prefix.length; i++) if (bytes[i] !== prefix[i]) return false;
  return true;
}

/**
 * Turns decoded key bytes into a storage key.
 *
 * @param bytes - The decoded bytes.
 * @param clean - Whether every escape was well formed.
 * @returns The key.
 * @throws {EventParseError} `bad_key` for a broken escape, bytes that are
 *   not UTF-8, a NUL byte, or a key over {@link MAX_EVENT_KEY_BYTES}.
 */
function validKey(bytes: Uint8Array, clean: boolean): string {
  if (!clean || bytes.length > MAX_EVENT_KEY_BYTES || bytes.includes(0)) {
    throw new EventParseError("bad_key", "notification record has an unreadable key");
  }
  try {
    return STRICT_UTF8.decode(bytes);
  } catch {
    throw new EventParseError("bad_key", "notification record has an unreadable key");
  }
}

/** One record, type-checked. */
interface Record_ {
  /** What happened. */
  eventName: string;
  /** When. */
  eventTime: string | null;
  /** The bucket. */
  bucket: string;
  /** The key as stated (form-encoded). */
  key: string;
  /** Listing fields. */
  fields: ObjectFields;
  /** Per-key sequencer. */
  sequencer: string | null;
}

/**
 * The changes in an S3 event notification's records.
 *
 * @param records - The `Records` member.
 * @param scope - The destination's bucket and prefix.
 * @returns The changes, in the order listed.
 */
function recordsEvents(records: unknown, scope: EventScope): ParsedEvent[] {
  if (!Array.isArray(records)) throw new EventParseError("malformed", "Records is not a list");
  // Every record is read first, so a record of the wrong shape refuses the
  // message wherever it is.
  const read: Record_[] = records.map((value: unknown) => {
    if (!isObject(value)) throw new EventParseError("malformed", "a record is not an object");
    const s3 = child(value, "s3");
    const object = child(s3, "object");
    return {
      eventName: required(value, "eventName"),
      eventTime: optional(value, "eventTime"),
      bucket: required(child(s3, "bucket"), "name"),
      key: required(object, "key"),
      fields: {
        size: optionalSize(object, "size"),
        etag: optional(object, "eTag"),
        versionId: optional(object, "versionId"),
      },
      sequencer: optional(object, "sequencer"),
    };
  });
  if (read.length > MAX_EVENT_RECORDS) {
    throw new EventParseError("too_many_records", `more than ${MAX_EVENT_RECORDS} records`);
  }
  const prefix = ENCODER.encode(scope.prefix);
  const out: ParsedEvent[] = [];
  for (const record of read) {
    if (record.bucket !== scope.bucket) continue;
    // Scope comes before validation: a broken key in a part of the bucket
    // this destination does not own must not fail the whole message.
    const { bytes, clean } = decodeFormBytes(record.key);
    if (!startsWithBytes(bytes, prefix)) continue;
    const key = validKey(bytes, clean);
    const event = eventFor(
      key,
      recordEffect(record.eventName, record.fields.versionId),
      scope,
      record.fields,
      record.eventTime,
      record.sequencer,
    );
    if (event !== null) out.push(event);
  }
  return out;
}

/**
 * The change in an EventBridge event, if it is one the feed reports.
 *
 * @param event - The event.
 * @param scope - The destination's bucket and prefix.
 * @returns The change, or none.
 */
function bridgeEvents(event: Record<string, unknown>, scope: EventScope): ParsedEvent[] {
  const detailType = required(event, "detail-type");
  const time = optional(event, "time");
  const detail = child(event, "detail");
  const deletionType = optional(detail, "deletion-type");
  const bucket = required(child(detail, "bucket"), "name");
  const object = child(detail, "object");
  const key = required(object, "key");
  const fields: ObjectFields = {
    size: optionalSize(object, "size"),
    etag: optional(object, "etag"),
    versionId: optional(object, "version-id"),
  };
  const sequencer = optional(object, "sequencer");
  if (bucket !== scope.bucket || !key.startsWith(scope.prefix)) return [];
  if (ENCODER.encode(key).length > MAX_EVENT_KEY_BYTES || key.includes("\0")) {
    throw new EventParseError("bad_key", "notification record has an unreadable key");
  }
  const parsed = eventFor(
    key,
    bridgeEffect(detailType, deletionType, fields.versionId),
    scope,
    fields,
    time,
    sequencer,
  );
  return parsed === null ? [] : [parsed];
}

/**
 * Reads one notification message into changes for `scope`, unwrapping at
 * most one SNS envelope.
 *
 * @param body - The message body.
 * @param scope - The destination's bucket and prefix.
 * @param depth - Envelopes already unwrapped.
 * @returns The changes.
 */
function parseAtDepth(body: Uint8Array, scope: EventScope, depth: number): ParsedEvent[] {
  if (body.length > MAX_EVENT_MESSAGE_BYTES) {
    throw new EventParseError(
      "too_large",
      `notification message is over ${MAX_EVENT_MESSAGE_BYTES} bytes`,
    );
  }
  const value = json(body);
  if (value === undefined) throw new EventParseError("malformed", "the message is not JSON");
  if (!isObject(value)) throw new EventParseError("malformed", "not a JSON object");
  const member = (name: string): unknown => (value[name] === null ? undefined : value[name]);
  if (member("Records") !== undefined) return recordsEvents(value["Records"], scope);
  const event = member("Event");
  if (event !== undefined) {
    if (event === "s3:TestEvent") return [];
    throw new EventParseError("malformed", "unknown S3 message");
  }
  const kind = member("Type");
  if (kind !== undefined) {
    if (kind !== "Notification" || depth > 0) {
      throw new EventParseError("malformed", "unexpected SNS message");
    }
    return parseAtDepth(ENCODER.encode(required(value, "Message")), scope, depth + 1);
  }
  if (member("source") === "aws.s3") return bridgeEvents(value, scope);
  throw new EventParseError("malformed", "not an S3 event");
}

/**
 * Reads one notification message into changes for `scope`, in the order
 * the message lists them.
 *
 * @param body - The message body as the queue delivered it.
 * @param scope - The destination's bucket and key prefix.
 * @returns The changes for objects under `scope`; none for a test message
 *   or a message about other buckets or keys.
 * @throws {EventParseError} When the body is too large, is not one of the
 *   known shapes, holds too many records, or names an unreadable key.
 */
export function parseS3Event(body: Uint8Array, scope: EventScope): ParsedEvent[] {
  return parseAtDepth(body, scope, 0);
}

/**
 * Reads an SQS `ReceiveMessage` reply (JSON protocol).
 *
 * @param reply - The reply body.
 * @returns The messages, oldest first (none when the queue was empty).
 * @throws {ReceiveReplyError} For an oversized or malformed reply, or one
 *   that lists too many messages or a bad receipt handle.
 */
export function parseReceiveReply(reply: Uint8Array): ReceivedMessage[] {
  if (reply.length > MAX_RECEIVE_REPLY_BYTES) {
    throw new ReceiveReplyError(
      "too_large",
      `receive reply is over ${MAX_RECEIVE_REPLY_BYTES} bytes`,
    );
  }
  const value = json(reply);
  if (!isObject(value))
    throw new ReceiveReplyError("malformed", "receive reply is not a JSON object");
  const listed = value["Messages"];
  if (listed === undefined || listed === null) return [];
  if (!Array.isArray(listed)) throw new ReceiveReplyError("malformed", "Messages is not a list");
  if (listed.length > MAX_RECEIVE_MESSAGES) {
    throw new ReceiveReplyError(
      "too_many_messages",
      `receive reply lists more than ${MAX_RECEIVE_MESSAGES} messages`,
    );
  }
  return listed.map((message: unknown) => {
    if (!isObject(message)) throw new ReceiveReplyError("malformed", "a message is not an object");
    const body = message["Body"];
    const receipt = message["ReceiptHandle"];
    if (typeof body !== "string" || typeof receipt !== "string") {
      throw new ReceiveReplyError("malformed", "a message has no body or receipt handle");
    }
    if (
      receipt === "" ||
      ENCODER.encode(receipt).length > MAX_RECEIPT_BYTES ||
      !/^[\x21-\x7e]+$/.test(receipt)
    ) {
      throw new ReceiveReplyError("malformed", "bad receipt handle");
    }
    return { body: ENCODER.encode(body), receipt };
  });
}

/**
 * The error an SQS JSON reply names, for the operator.
 *
 * @param reply - The reply body.
 * @returns `<code>: <message>` (the code without its namespace), or `""`
 *   when the reply names none. Never throws.
 */
export function sqsErrorText(reply: Uint8Array): string {
  const value = json(reply.length > MAX_RECEIVE_REPLY_BYTES ? new Uint8Array(0) : reply);
  if (!isObject(value)) return "";
  const type = value["__type"];
  const message = value["message"] ?? value["Message"];
  const code = typeof type === "string" ? (type.split("#").pop() ?? "") : "";
  const text = typeof message === "string" ? message : "";
  const said = code === "" ? text : text === "" ? code : `${code}: ${text}`;
  // Control characters would let a reply forge log lines.
  return Array.from(said.replace(/[\u0000-\u001f\u007f]/g, " "))
    .slice(0, MAX_SQS_ERROR_CHARS)
    .join("");
}
