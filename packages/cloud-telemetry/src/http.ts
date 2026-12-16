/**
 * Posts one batch to a receiver that does not speak OTLP (Loki, Splunk HEC,
 * a GELF HTTP input) and judges its answer by HTTP status: the body as
 * sent, optionally gzipped, in one `POST` that never follows a redirect.
 *
 * Only the first {@link MAX_ANSWER_BYTES} of an answer are read, so a
 * receiver cannot fill the isolate's memory.
 *
 * @module
 */

import {
  MAX_OBSERVABILITY_MESSAGE_BYTES,
  gzip,
  outcomeFromNetworkError,
  parseRetryAfter,
  type ObservabilityOutcome,
} from "@bookclerk/plugin-sdk/workerd";

import { MAX_ANSWER_BYTES, SEND_TIMEOUT_MS, readPrefix, type Fetcher } from "./send.ts";

/** Statuses worth sending the batch again for. */
export const RETRY_STATUSES: ReadonlySet<number> = new Set([408, 429, 500, 502, 503, 504]);

/** A receiver's answer, its body read up to {@link MAX_ANSWER_BYTES}. */
export interface Answer {
  /** The HTTP status. */
  status: number;
  /** The `Retry-After` header, or `null`. */
  retryAfter: string | null;
  /** The `Content-Type` header, or `null`. */
  contentType: string | null;
  /** The body's first bytes: all of it when `complete`. */
  bytes: Uint8Array;
  /** Whether `bytes` is the whole body. */
  complete: boolean;
}

/** One planned request. */
export interface BodyPost {
  /** The full URL. */
  url: string;
  /** Headers other than `content-type` and `content-encoding`. */
  headers: Iterable<[string, string]>;
  /** The body as sent, before compression. */
  body: Uint8Array;
  /** The body's content type. */
  contentType: string;
  /** Whether to gzip the body (`Content-Encoding: gzip`). */
  gzip: boolean;
}

/**
 * Posts one body and judges the answer.
 *
 * @param post - Where and what to send.
 * @param judge - Turns the answer into an outcome; {@link httpOutcome}
 *   suits most receivers.
 * @param fetcher - Sends the request; the global `fetch` when absent.
 * @returns `retry` when no answer came, else what `judge` says.
 */
export async function postBody(
  post: BodyPost,
  judge: (answer: Answer) => ObservabilityOutcome,
  fetcher: Fetcher = (input, init) => fetch(input, init),
): Promise<ObservabilityOutcome> {
  const headers = new Headers([...post.headers]);
  headers.set("content-type", post.contentType);
  let body = post.body;
  if (post.gzip) {
    headers.set("content-encoding", "gzip");
    body = await gzip(post.body);
  }
  let response: Response;
  try {
    response = await fetcher(post.url, {
      method: "POST",
      headers,
      // A copy owns a plain ArrayBuffer, which `fetch` takes as a body.
      body: new Uint8Array(body),
      redirect: "manual",
      signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
    });
  } catch (err) {
    return outcomeFromNetworkError(err);
  }
  let read: { bytes: Uint8Array; complete: boolean };
  try {
    read = await readPrefix(response, MAX_ANSWER_BYTES);
  } catch {
    read = { bytes: new Uint8Array(), complete: false };
  }
  return judge({
    status: response.status,
    retryAfter: response.headers.get("retry-after"),
    contentType: response.headers.get("content-type"),
    bytes: read.bytes.subarray(0, MAX_ANSWER_BYTES),
    complete: read.complete,
  });
}

/**
 * Judges an answer by its status alone: `2xx` took the batch; `408`,
 * `429`, `500`, `502`, `503` and `504` are worth a retry (after the
 * receiver's `Retry-After`); anything else, a redirect included, refused
 * it for good.
 *
 * @param answer - The answer.
 * @param nowMs - The current time in Unix milliseconds, for an HTTP-date
 *   `Retry-After`.
 * @returns The outcome, its message `HTTP <status>` and the answer's text.
 */
export function httpOutcome(answer: Answer, nowMs: number = Date.now()): ObservabilityOutcome {
  if (answer.status >= 200 && answer.status < 300) return { kind: "ok" };
  const message = failureMessage(answer);
  if (RETRY_STATUSES.has(answer.status)) {
    const wait = parseRetryAfter(answer.retryAfter, nowMs);
    return {
      kind: "retry",
      value: wait === undefined ? { message } : { retryAfterMs: wait, message },
    };
  }
  return { kind: "failed", value: message };
}

/**
 * `HTTP <status>`, then the answer's text when it has any.
 *
 * @param answer - The answer.
 * @returns The message, at most `MAX_OBSERVABILITY_MESSAGE_BYTES` bytes.
 */
export function failureMessage(answer: Answer): string {
  const text = answerText(answer);
  return clip(text === "" ? `HTTP ${answer.status}` : `HTTP ${answer.status}: ${text}`);
}

/**
 * An answer's body as one line of text: UTF-8 with replacement, control
 * characters and runs of white space as one space, trimmed.
 *
 * @param answer - The answer.
 * @returns The text; empty for an empty body.
 */
export function answerText(answer: Answer): string {
  const text = new TextDecoder("utf-8", { ignoreBOM: true }).decode(
    answer.bytes.subarray(0, MAX_OBSERVABILITY_MESSAGE_BYTES * 2),
  );
  // Control characters (C0, DEL, C1) and white space, as one space.
  // oxlint-disable-next-line no-control-regex
  return text.replace(/[\s\x00-\x1f\x7f-\x9f]+/gu, " ").trim();
}

/**
 * Cuts a message to `MAX_OBSERVABILITY_MESSAGE_BYTES` UTF-8 bytes on a
 * character boundary.
 *
 * @param message - The message.
 * @returns The message, cut if it was too long.
 */
export function clip(message: string): string {
  const bytes = new TextEncoder().encode(message);
  if (bytes.length <= MAX_OBSERVABILITY_MESSAGE_BYTES) return message;
  let end = MAX_OBSERVABILITY_MESSAGE_BYTES;
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end--;
  return new TextDecoder().decode(bytes.subarray(0, end));
}
