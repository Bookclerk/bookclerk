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

import { readBounded } from "./oauth.ts";

/** Longest a send may take, in milliseconds; the host's call deadline is 30 s. */
export const SEND_TIMEOUT_MS = 25_000;

/** Content type of every body these plugins send. */
export const PROTOBUF = "application/x-protobuf";

/**
 * Largest answer body read, in bytes. OTLP answers are a few bytes (a
 * partial success names a count and a message); a longer body is dropped
 * unread so a receiver cannot fill the isolate's memory.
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
 * Reading the answer's body is part of the exchange: a body that stalls
 * past the timeout or breaks off is a network failure, worth retrying. At
 * most {@link MAX_ANSWER_BYTES} of it are read; a longer one is judged by
 * its status alone.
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
  if (post.sign !== undefined) headers = new Headers([...(await post.sign(headers, body))]);
  try {
    const response = await fetcher(post.url, {
      method: "POST",
      headers,
      body,
      redirect: "manual",
      signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
    });
    const answer = await readBounded(response, MAX_ANSWER_BYTES);
    const { status, statusText, headers: answerHeaders } = response;
    return await outcomeFromOtlpResponse(
      new Response(answer === null || answer.length === 0 ? null : answer, {
        status,
        statusText,
        headers: answerHeaders,
      }),
    );
  } catch (err) {
    return outcomeFromNetworkError(err);
  }
}
