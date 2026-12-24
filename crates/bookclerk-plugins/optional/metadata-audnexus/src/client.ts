/**
 * The network calls the Audnexus guest makes.
 *
 * `fetch` is passed in so the unit tests can answer it; in the isolate it is
 * the global `fetch`, which the host's egress gate limits to the hosts
 * `plugin.toml` declares.
 */

import type {
  MetadataChapters,
  MetadataChaptersParams,
  MetadataLookupParams,
  MetadataPerson,
  MetadataPersonParams,
  MetadataRecord,
} from "@bookclerk/plugin-sdk/workerd";
import {
  ProviderFailure,
  asinRequests,
  authorRequest,
  authorUrl,
  bookUrl,
  chaptersFromBody,
  chaptersUrl,
  clampLimit,
  notFound,
  personFromAuthor,
  recordFromBook,
} from "./audnexus.ts";

/** The subset of `fetch` the client calls. */
export type Fetch = (url: string, init: RequestInit) => Promise<Response>;

/** Longest a request may take before it is abandoned, in milliseconds. */
export const REQUEST_TIMEOUT_MS = 15_000;

/** Largest response body read, in bytes; a long layout is far smaller. */
export const MAX_BODY_BYTES = 4 * 1024 * 1024;

/**
 * Reads a response body, stopping as soon as it passes `max` bytes.
 *
 * The body is consumed chunk by chunk and the stream is cancelled once the
 * cap is passed, so a body without `Content-Length` (a chunked response)
 * never buffers more than `max` bytes plus one chunk.
 *
 * @param response - The response to read.
 * @param max - Most bytes accepted.
 * @returns The body, or `undefined` when it is larger than `max`.
 */
export async function readCapped(response: Response, max: number): Promise<Uint8Array | undefined> {
  const reader = response.body?.getReader();
  if (reader === undefined) return new Uint8Array();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) {
      await reader.cancel();
      return undefined;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.byteLength;
  }
  return out;
}

/** How the client reaches Audnexus. */
export interface ClientOptions {
  /** `fetch` to call. */
  fetch: Fetch;
  /** Plugin version, sent in `User-Agent`. */
  version: string;
}

/**
 * GETs `url` and parses its JSON body.
 *
 * @param options - How to reach Audnexus.
 * @param url - URL to read.
 * @returns The body, or `undefined` when Audnexus answers 404.
 * @throws {ProviderFailure} `unavailable` when the request fails, times out,
 *   gets an error status, or the body is too large or not JSON.
 */
export async function getJson(options: ClientOptions, url: string): Promise<unknown> {
  let response: Response;
  try {
    response = await options.fetch(url, {
      method: "GET",
      headers: {
        accept: "application/json",
        "user-agent": `Bookclerk-Audnexus/${options.version} (https://bookclerk.app)`,
      },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `Audnexus request failed: ${reason}`);
  }
  if (response.status === 404) return undefined;
  if (!response.ok) {
    throw new ProviderFailure("unavailable", `Audnexus answered HTTP ${response.status}`);
  }
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (declared > MAX_BODY_BYTES) {
    throw new ProviderFailure("unavailable", "Audnexus sent a response that is too large");
  }
  let bytes: Uint8Array | undefined;
  try {
    bytes = await readCapped(response, MAX_BODY_BYTES);
  } catch (err) {
    // The body streams after the headers, so a dropped connection or the
    // request timeout can still fail it here.
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `Audnexus response failed: ${reason}`);
  }
  if (bytes === undefined) {
    throw new ProviderFailure("unavailable", "Audnexus sent a response that is too large");
  }
  try {
    return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
  } catch {
    throw new ProviderFailure("unavailable", "Audnexus sent a response that is not JSON");
  }
}

/**
 * Answers `MetadataProvider.lookup`: one request per ASIN, up to the limit.
 *
 * @param options - How to reach Audnexus.
 * @param params - Lookup params from the host.
 * @returns A record for each ASIN Audnexus knows, in the caller's order.
 * @throws {ProviderFailure} When the params are invalid or a request fails.
 */
export async function lookup(
  options: ClientOptions,
  params: MetadataLookupParams,
): Promise<MetadataRecord[]> {
  const records: MetadataRecord[] = [];
  for (const request of asinRequests(
    params.identifiers,
    params.marketplace,
    clampLimit(params.limit),
  )) {
    const record = recordFromBook(await getJson(options, bookUrl(request)), request);
    if (record !== undefined) records.push(record);
  }
  return records;
}

/**
 * Answers `MetadataProvider.chapters` for the first ASIN given.
 *
 * @param options - How to reach Audnexus.
 * @param params - Chapters params from the host.
 * @returns The layout, or a not-found layout when there is no ASIN or
 *   Audnexus has none.
 * @throws {ProviderFailure} When the params are invalid or the request fails.
 */
export async function chapters(
  options: ClientOptions,
  params: MetadataChaptersParams,
): Promise<MetadataChapters> {
  const [request] = asinRequests(params.identifiers, params.marketplace, 1);
  if (request === undefined) return notFound();
  const body = await getJson(options, chaptersUrl(request));
  return body === undefined ? notFound() : chaptersFromBody(body);
}

/**
 * Answers `MetadataProvider.person` for a person with an Audible author
 * ASIN: one request for their author page.
 *
 * @param options - How to reach Audnexus.
 * @param params - The person's ids and the wanted languages.
 * @returns The biography and picture on the page; both lists are empty when
 *   the person has no author ASIN or Audnexus does not know it.
 * @throws {ProviderFailure} When the request fails.
 */
export async function person(
  options: ClientOptions,
  params: MetadataPersonParams,
): Promise<MetadataPerson> {
  const request = authorRequest(params);
  if (request === undefined) return { biographies: [], pictures: [] };
  return personFromAuthor(await getJson(options, authorUrl(request)), request, params.languages);
}
