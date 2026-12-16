/**
 * Posts one OTLP batch the way every cloud destination does: the host's
 * protobuf export request, gzipped, in one `POST` that never follows a
 * redirect, with the answer mapped by the SDK's OTLP helpers.
 *
 * @module
 */

import {
  gzip,
  outcomeFromNetworkError,
  outcomeFromOtlpResponse,
  type ObservabilityBatch,
  type ObservabilityOutcome,
} from "@bookclerk/plugin-sdk/workerd";

/** Longest a send may take, in milliseconds; the host's call deadline is 30 s. */
export const SEND_TIMEOUT_MS = 25_000;

/** Content type of every body these plugins send. */
export const PROTOBUF = "application/x-protobuf";

/**
 * Largest answer body read whole, in bytes. OTLP answers are a few bytes
 * (a partial success names a count and a message); reading stops one byte
 * past this so a receiver cannot fill the isolate's memory.
 */
export const MAX_ANSWER_BYTES = 65_536;

/** Sends one HTTP request (the isolate's `fetch`, or a test double). */
export type Fetcher = (input: string, init: RequestInit) => Promise<Response>;

/** One planned request. */
export interface Post {
  /** The full URL. */
  url: string;
  /** Headers other than `content-type` and `content-encoding`. */
  headers: Iterable<[string, string]>;
  /** The body as sent, before compression. */
  body: Uint8Array;
  /**
   * Signs the request (AWS SigV4): given the headers so far and the
   * gzipped body, returns the headers to send in their place.
   */
  sign?: (headers: Headers, body: Uint8Array) => Promise<Iterable<[string, string]>>;
}

/**
 * The outcome for a batch this plugin cannot send as encoded, or
 * `undefined` when it is OTLP protobuf.
 *
 * @param batch - The host's batch.
 * @returns `failed` for any other encoding.
 */
export function unsupportedEncoding(batch: ObservabilityBatch): ObservabilityOutcome | undefined {
  return batch.encoding === "otlpProtobuf"
    ? undefined
    : { kind: "failed", value: `the host sent ${batch.encoding}; this plugin sends protobuf` };
}

/**
 * Gzips and posts one OTLP protobuf body.
 *
 * The answer is judged by its status, and by its body when one is read: at
 * most {@link MAX_ANSWER_BYTES} of it. A body that stalls past the timeout
 * or breaks off is judged by its status alone, so a `401` is still a
 * refused token. A longer `2xx` body is a partial success with a long
 * message: its rejected count is read from the part that was read (see
 * {@link rejectedInPrefix}). Only a request that got no answer is a network
 * failure.
 *
 * A signed request is signed without its `user-agent`: the host may put its
 * own in place of the plugin's on the way out, which would break a
 * signature that covered it.
 *
 * @param post - Where and what to send.
 * @param fetcher - Sends the request; the global `fetch` when absent.
 * @returns What became of the batch.
 */
export async function postOtlp(
  post: Post,
  fetcher: Fetcher = (input, init) => fetch(input, init),
): Promise<ObservabilityOutcome> {
  let headers = new Headers([...post.headers]);
  headers.set("content-type", PROTOBUF);
  headers.set("content-encoding", "gzip");
  // A copy owns a plain ArrayBuffer, which `fetch` takes as a body.
  const body = new Uint8Array(await gzip(post.body));
  if (post.sign !== undefined) {
    const agent = headers.get("user-agent");
    headers.delete("user-agent");
    headers = new Headers([...(await post.sign(headers, body))]);
    if (agent !== null) headers.set("user-agent", agent);
  }
  let response: Response;
  try {
    response = await fetcher(post.url, {
      method: "POST",
      headers,
      body,
      redirect: "manual",
      signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
    });
  } catch (err) {
    return outcomeFromNetworkError(err);
  }
  const { status, statusText, headers: answerHeaders } = response;
  let answer: AnswerPrefix;
  try {
    answer = await readPrefix(response, MAX_ANSWER_BYTES);
  } catch {
    answer = { bytes: new Uint8Array(), complete: false };
  }
  if (!answer.complete && answer.bytes.length > MAX_ANSWER_BYTES && status >= 200 && status < 300) {
    const rejected = isJson(answerHeaders.get("content-type"))
      ? null
      : rejectedInPrefix(answer.bytes);
    if (rejected !== null && rejected > 0) {
      return {
        kind: "partial",
        value: {
          rejectedRecords: rejected,
          message: `the receiver's answer was over ${MAX_ANSWER_BYTES} bytes; its message was not read`,
        },
      };
    }
    return { kind: "ok" };
  }
  return await outcomeFromOtlpResponse(
    new Response(answer.complete && answer.bytes.length > 0 ? answer.bytes : null, {
      status,
      statusText,
      headers: answerHeaders,
    }),
  );
}

/** The start of an answer's body. */
export interface AnswerPrefix {
  /** The bytes read: the whole body, or one byte past the limit. */
  bytes: Uint8Array<ArrayBuffer>;
  /** Whether `bytes` is the whole body. */
  complete: boolean;
}

/**
 * Reads a body up to one byte past `limit`, then stops.
 *
 * @param response - The answer.
 * @param limit - The most bytes kept as a whole body.
 * @returns The bytes read and whether they are the whole body.
 * @throws {unknown} What reading the body threw (a stall past the timeout
 *   or a body that broke off).
 */
export async function readPrefix(response: Response, limit: number): Promise<AnswerPrefix> {
  if (response.body === null) return { bytes: new Uint8Array(), complete: true };
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let length = 0;
  let complete = true;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    const room = limit + 1 - length;
    const take = value.length > room ? value.subarray(0, room) : value;
    chunks.push(take);
    length += take.length;
    if (length > limit) {
      complete = false;
      await reader.cancel().catch(() => undefined);
      break;
    }
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return { bytes, complete };
}

/**
 * Whether a content type is OTLP JSON.
 *
 * @param contentType - The `Content-Type` header, or `null`.
 * @returns Whether its media type is `application/json`.
 */
function isJson(contentType: string | null): boolean {
  return (contentType ?? "").split(";")[0]?.trim().toLowerCase() === "application/json";
}

/** The largest count read (2^53 - 1), as the SDK's answer reader caps it. */
const MAX_REJECTED = Number.MAX_SAFE_INTEGER;

/**
 * Reads the rejected count from the start of a protobuf export answer
 * whose body was cut short.
 *
 * The answer's `partial_success` (field 1) holds the count (field 1, a
 * varint) and then the message (field 2). Encoders write fields in number
 * order, so the count comes before a long message and survives the cut.
 * The walk stops at the first field that runs past the bytes read, and
 * ignores fields it does not know.
 *
 * @param prefix - The first bytes of the body.
 * @returns The count (capped at 2^53 - 1), or `null` when the bytes read
 *   hold no count or are not protobuf.
 */
export function rejectedInPrefix(prefix: Uint8Array): number | null {
  let at = 0;
  while (at < prefix.length) {
    const key = varint(prefix, at);
    if (key === null) return null;
    const number = key.value >> 3n;
    const wire = Number(key.value & 7n);
    if (number === 0n) return null;
    if (number === 1n && wire === 2) {
      const length = varint(prefix, key.next);
      if (length === null) return null;
      const end = BigInt(length.next) + length.value;
      const stop = end < BigInt(prefix.length) ? Number(end) : prefix.length;
      return countIn(prefix.subarray(length.next, stop));
    }
    const next = skip(prefix, key.next, wire);
    if (next === null) return null;
    at = next;
  }
  return null;
}

/**
 * Reads field 1 (a varint) of a `partial_success` that may be cut short.
 *
 * @param inner - The message's bytes read.
 * @returns The last count seen, or `null` when none was.
 */
function countIn(inner: Uint8Array): number | null {
  let count: number | null = null;
  let at = 0;
  while (at < inner.length) {
    const key = varint(inner, at);
    if (key === null) break;
    const number = key.value >> 3n;
    const wire = Number(key.value & 7n);
    if (number === 0n) break;
    if (number === 1n && wire === 0) {
      const value = varint(inner, key.next);
      if (value === null) break;
      count = value.value > BigInt(MAX_REJECTED) ? MAX_REJECTED : Number(value.value);
      at = value.next;
      continue;
    }
    const next = skip(inner, key.next, wire);
    if (next === null) break;
    at = next;
  }
  return count;
}

/**
 * Skips one field's value.
 *
 * @param data - The bytes.
 * @param at - Where the value starts.
 * @param wire - The field's wire type.
 * @returns The offset after the value, or `null` when it runs past the end
 *   or the wire type is not one an answer uses.
 */
function skip(data: Uint8Array, at: number, wire: number): number | null {
  if (wire === 0) return varint(data, at)?.next ?? null;
  if (wire === 1 || wire === 5) {
    const end = at + (wire === 1 ? 8 : 4);
    return end <= data.length ? end : null;
  }
  if (wire === 2) {
    const length = varint(data, at);
    if (length === null || length.value > BigInt(data.length - length.next)) return null;
    return length.next + Number(length.value);
  }
  return null;
}

/**
 * Reads one base-128 varint of at most ten bytes.
 *
 * @param data - The bytes.
 * @param at - Where it starts.
 * @returns The value (as an unsigned 64-bit integer) and the offset after
 *   it, or `null` when it runs past the end or past ten bytes.
 */
function varint(data: Uint8Array, at: number): { value: bigint; next: number } | null {
  let value = 0n;
  for (let i = 0; i < 10; i++) {
    const byte = data[at + i];
    if (byte === undefined) return null;
    value |= BigInt(byte & 0x7f) << BigInt(7 * i);
    if ((byte & 0x80) === 0) return { value: BigInt.asUintN(64, value), next: at + i + 1 };
  }
  return null;
}
