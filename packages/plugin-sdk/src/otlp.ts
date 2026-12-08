/**
 * Helpers for observability destinations that send OTLP over HTTP.
 *
 * An `observabilityDestination` handler receives a batch whose `body` is
 * already one OTLP export request, so most destinations only `fetch` it and
 * turn the answer into an {@link ObservabilityOutcome}. These helpers follow
 * the OTLP/HTTP specification for that answer: `200` with an optional
 * partial success, `408`, `429`, `502`, `503` and `504` worth retrying
 * (honouring `Retry-After`), and anything else refused for good.
 *
 * The parsing is sans-IO: {@link otlpOutcome} takes the status, the
 * `Retry-After` header, the content type and the body bytes, so tests drive
 * the same code a destination runs.
 */

import { MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_RETRY_AFTER_MS } from "./abi.js";
import type { ObservabilityOutcome } from "./generated.js";

/**
 * Reads UTF-8 with replacement and keeps a leading byte order mark, as
 * Rust's `from_utf8_lossy` does, so the SDKs read a body alike.
 */
const UTF8 = new TextDecoder("utf-8", { ignoreBOM: true });

/** HTTP statuses the OTLP/HTTP specification says to retry. */
const RETRYABLE_STATUSES: ReadonlySet<number> = new Set([408, 429, 502, 503, 504]);

/**
 * The largest rejected-record count read from an answer (2^53 - 1), as in
 * the Rust and Python SDKs; a larger count is read as this one.
 */
export const MAX_REJECTED_RECORDS = Number.MAX_SAFE_INTEGER;

/** Content type of an OTLP/HTTP protobuf body. */
export const OTLP_PROTOBUF_CONTENT_TYPE = "application/x-protobuf";

/** Content type of an OTLP/HTTP JSON body. */
export const OTLP_JSON_CONTENT_TYPE = "application/json";

/** What an OTLP export response's `partial_success` says. */
export interface OtlpPartialSuccess {
  /** Records (log records, spans or data points) the receiver refused. */
  rejected: number;
  /** The receiver's reason or warning; empty when it gave none. */
  message: string;
}

/**
 * Turns one OTLP/HTTP answer into an outcome.
 *
 * @param status - The HTTP status code.
 * @param retryAfter - The `Retry-After` header, or `null`.
 * @param contentType - The `Content-Type` header, or `null`.
 * @param body - The response body.
 * @param nowMs - The current time in Unix milliseconds, for an HTTP-date
 *   `Retry-After`.
 * @returns `ok`, `partial` (some records refused, never retried), `retry`
 *   (with the receiver's wait, capped at `MAX_OBSERVABILITY_RETRY_AFTER_MS`)
 *   or `failed`.
 */
export function otlpOutcome(
  status: number,
  retryAfter: string | null,
  contentType: string | null,
  body: Uint8Array,
  nowMs: number = Date.now(),
): ObservabilityOutcome {
  if (status >= 200 && status < 300) {
    const partial = parsePartialSuccess(contentType, body);
    if (partial !== null && partial.rejected > 0) {
      return {
        kind: "partial",
        value: { rejectedRecords: partial.rejected, message: clip(partial.message) || undefined },
      };
    }
    return { kind: "ok" };
  }
  const reason = clip(`HTTP ${status}${statusMessage(contentType, body)}`);
  if (RETRYABLE_STATUSES.has(status)) {
    return {
      kind: "retry",
      value: { retryAfterMs: parseRetryAfter(retryAfter, nowMs), message: reason },
    };
  }
  return { kind: "failed", value: reason };
}

/**
 * Reads a `fetch` answer from an OTLP/HTTP receiver and turns it into an
 * outcome; see {@link otlpOutcome}.
 *
 * @param res - The receiver's response. Its body is consumed.
 * @returns What became of the batch.
 */
export async function outcomeFromOtlpResponse(res: Response): Promise<ObservabilityOutcome> {
  const body = new Uint8Array(await res.arrayBuffer());
  return otlpOutcome(
    res.status,
    res.headers.get("retry-after"),
    res.headers.get("content-type"),
    body,
  );
}

/**
 * Turns a failed `fetch` (no answer at all) into an outcome worth retrying.
 *
 * @param error - What `fetch` threw.
 * @returns A `retry` outcome that lets the host back off.
 */
export function outcomeFromNetworkError(error: unknown): ObservabilityOutcome {
  const message = error instanceof Error ? error.message : String(error);
  return { kind: "retry", value: { message: clip(`network: ${message}`) } };
}

/**
 * Compresses a body with gzip, for receivers that want
 * `Content-Encoding: gzip`.
 *
 * @param body - The bytes to compress.
 * @returns The gzip stream's bytes.
 */
export async function gzip(body: Uint8Array): Promise<Uint8Array> {
  const stream = new CompressionStream("gzip");
  const writer = stream.writable.getWriter();
  const written = writer.write(new Uint8Array(body)).then(() => writer.close());
  const compressed = new Uint8Array(await new Response(stream.readable).arrayBuffer());
  await written;
  return compressed;
}

/**
 * Parses a `Retry-After` header: delay seconds or an HTTP date.
 *
 * @param value - The header, or `null`.
 * @param nowMs - The current time in Unix milliseconds.
 * @returns The wait in milliseconds, capped at
 *   `MAX_OBSERVABILITY_RETRY_AFTER_MS`, or `undefined` when the header is
 *   absent or unreadable (the host then backs off on its own).
 */
export function parseRetryAfter(value: string | null, nowMs: number): number | undefined {
  if (value === null) return undefined;
  const text = value.trim();
  if (text === "") return undefined;
  let waitMs: number;
  if (/^\d+$/.test(text)) {
    waitMs = Number(text) * 1000;
  } else {
    const at = Date.parse(text);
    if (Number.isNaN(at)) return undefined;
    waitMs = at - nowMs;
  }
  if (!Number.isFinite(waitMs)) return MAX_OBSERVABILITY_RETRY_AFTER_MS;
  return Math.min(Math.max(0, Math.round(waitMs)), MAX_OBSERVABILITY_RETRY_AFTER_MS);
}

/**
 * Reads the `partial_success` of an OTLP export response, in either
 * encoding. The three signals share its layout: field 1 holds the rejected
 * count, field 2 the message.
 *
 * @param contentType - The `Content-Type` header, or `null`.
 * @param body - The response body.
 * @returns The partial success, or `null` when the body has none or cannot
 *   be read (an unreadable `200` body still means the batch was taken).
 */
export function parsePartialSuccess(
  contentType: string | null,
  body: Uint8Array,
): OtlpPartialSuccess | null {
  if (body.length === 0) return null;
  return isJson(contentType) ? jsonPartialSuccess(body) : protobufPartialSuccess(body);
}

/**
 * Says whether a content type is JSON.
 *
 * @param contentType - The `Content-Type` header, or `null`.
 * @returns `true` for `application/json` (with or without parameters).
 */
function isJson(contentType: string | null): boolean {
  return (contentType ?? "").split(";")[0]?.trim().toLowerCase() === OTLP_JSON_CONTENT_TYPE;
}

/**
 * Reads a JSON `partialSuccess` object.
 *
 * @param body - The response body.
 * @returns The partial success, or `null`.
 */
function jsonPartialSuccess(body: Uint8Array): OtlpPartialSuccess | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(UTF8.decode(body));
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const partial = (parsed as Record<string, unknown>)["partialSuccess"];
  if (typeof partial !== "object" || partial === null) return null;
  const fields = partial as Record<string, unknown>;
  let rejected = 0;
  for (const key of ["rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"]) {
    const count = jsonCount(fields[key]);
    if (count > 0) rejected = count;
  }
  const message = typeof fields["errorMessage"] === "string" ? fields["errorMessage"] : "";
  return { rejected, message };
}

/**
 * Reads a JSON rejected count: a string of ASCII digits (protobuf JSON's
 * spelling of a 64-bit integer) or a whole, non-negative number.
 *
 * @param value - The field's value.
 * @returns The count, at most {@link MAX_REJECTED_RECORDS}; `0` for
 *   anything else.
 */
function jsonCount(value: unknown): number {
  let count = 0;
  if (typeof value === "string" && /^[0-9]+$/.test(value)) count = Number(value);
  else if (typeof value === "number" && Number.isInteger(value) && value > 0) count = value;
  return Math.min(count, MAX_REJECTED_RECORDS);
}

/**
 * Reads a protobuf `partial_success` (field 1 of the export response).
 *
 * @param body - The response body.
 * @returns The partial success, or `null` when it is absent or malformed.
 */
function protobufPartialSuccess(body: Uint8Array): OtlpPartialSuccess | null {
  const outer = protobufFields(body);
  if (outer === null) return null;
  const inner = outer.find((f) => f.number === 1 && f.bytes !== undefined)?.bytes;
  if (inner === undefined) return null;
  const fields = protobufFields(inner);
  if (fields === null) return null;
  let rejected = 0;
  let message = "";
  for (const field of fields) {
    if (field.number === 1 && field.varint !== undefined) {
      rejected =
        field.varint > BigInt(Number.MAX_SAFE_INTEGER)
          ? Number.MAX_SAFE_INTEGER
          : Number(field.varint);
    } else if (field.number === 2 && field.bytes !== undefined) {
      message = UTF8.decode(field.bytes);
    }
  }
  return { rejected, message };
}

/** One protobuf field: a varint or a length-delimited value. */
interface ProtobufField {
  /** The field number. */
  number: number;
  /** The value of a varint field. */
  varint?: bigint;
  /** The value of a length-delimited field. */
  bytes?: Uint8Array;
}

/**
 * Splits a protobuf message into its fields, skipping fixed-width ones.
 *
 * @param data - The message bytes.
 * @returns The fields, or `null` when the message is malformed.
 */
function protobufFields(data: Uint8Array): ProtobufField[] | null {
  const fields: ProtobufField[] = [];
  let at = 0;
  while (at < data.length) {
    const key = readVarint(data, at);
    if (key === null) return null;
    at = key.next;
    const number = Number(key.value >> 3n);
    const wire = Number(key.value & 7n);
    if (number === 0) return null;
    if (wire === 0) {
      const value = readVarint(data, at);
      if (value === null) return null;
      fields.push({ number, varint: value.value });
      at = value.next;
    } else if (wire === 2) {
      const length = readVarint(data, at);
      if (length === null || length.value > BigInt(data.length - length.next)) return null;
      const end = length.next + Number(length.value);
      fields.push({ number, bytes: data.subarray(length.next, end) });
      at = end;
    } else if (wire === 1 || wire === 5) {
      at += wire === 1 ? 8 : 4;
      if (at > data.length) return null;
    } else {
      return null;
    }
  }
  return fields;
}

/**
 * Reads one base-128 varint.
 *
 * @param data - The message bytes.
 * @param at - Where the varint starts.
 * @returns The value and the offset after it, or `null` when it runs past
 *   the end or past ten bytes.
 */
function readVarint(data: Uint8Array, at: number): { value: bigint; next: number } | null {
  let value = 0n;
  for (let i = 0; i < 10; i++) {
    const byte = data[at + i];
    if (byte === undefined) return null;
    value |= BigInt(byte & 0x7f) << BigInt(7 * i);
    if ((byte & 0x80) === 0) return { value: BigInt.asUintN(64, value), next: at + i + 1 };
  }
  return null;
}

/**
 * Reads the message of an error body (`google.rpc.Status`), if any.
 *
 * @param contentType - The `Content-Type` header, or `null`.
 * @param body - The response body.
 * @returns `": <message>"`, or an empty string.
 */
function statusMessage(contentType: string | null, body: Uint8Array): string {
  if (body.length === 0) return "";
  if (isJson(contentType)) {
    try {
      const parsed: unknown = JSON.parse(UTF8.decode(body));
      if (typeof parsed === "object" && parsed !== null) {
        const message = (parsed as Record<string, unknown>)["message"];
        if (typeof message === "string" && message !== "") return `: ${message}`;
      }
    } catch {
      // Not the JSON it claims to be: fall through to no message.
    }
    return "";
  }
  if ((contentType ?? "").toLowerCase().startsWith(OTLP_PROTOBUF_CONTENT_TYPE)) {
    const message = protobufFields(body)?.find(
      (f) => f.number === 2 && f.bytes !== undefined,
    )?.bytes;
    const text = message === undefined ? "" : UTF8.decode(message);
    return text === "" ? "" : `: ${text}`;
  }
  if ((contentType ?? "").toLowerCase().startsWith("text/")) {
    const text = UTF8.decode(body.subarray(0, MAX_OBSERVABILITY_MESSAGE_BYTES)).trim();
    return text === "" ? "" : `: ${text}`;
  }
  return "";
}

/**
 * Cuts a message to `MAX_OBSERVABILITY_MESSAGE_BYTES` UTF-8 bytes on a
 * character boundary.
 *
 * @param message - The message.
 * @returns The message, cut if it was too long.
 */
function clip(message: string): string {
  const bytes = new TextEncoder().encode(message);
  if (bytes.length <= MAX_OBSERVABILITY_MESSAGE_BYTES) return message;
  let end = MAX_OBSERVABILITY_MESSAGE_BYTES;
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end--;
  return UTF8.decode(bytes.subarray(0, end));
}
