/**
 * The one network call the Open Library guest makes.
 *
 * `fetch` is passed in so the unit tests can answer it; in the isolate it is
 * the global `fetch`, which the host's egress gate limits to the hosts
 * `plugin.toml` declares.
 */

import type {
  MetadataEditions,
  MetadataEditionsParams,
  MetadataLookupParams,
  MetadataRecord,
  MetadataSearchParams,
} from "@bookclerk/plugin-sdk/workerd";
import {
  ProviderFailure,
  audioEditionsFromSearch,
  editionGroups,
  planAudioEditions,
  planEditions,
  planLookup,
  planSearch,
  recordsFromSearch,
  retryAfterMs,
  userAgent,
  worksFromPlacement,
  type SearchRequest,
} from "./openlibrary.ts";

/** The subset of `fetch` the client calls. */
export type Fetch = (url: string, init: RequestInit) => Promise<Response>;

/** Longest a request may take before it is abandoned, in milliseconds. */
export const REQUEST_TIMEOUT_MS = 15_000;

/**
 * Largest response body read, in bytes; a search with 20 hits, or a
 * placement search listing every ISBN of 50 works, is far smaller.
 */
export const MAX_BODY_BYTES = 4 * 1024 * 1024;

/**
 * Shortest gap between two requests of one `editions` call, in
 * milliseconds: Open Library asks clients to stay at about one request a
 * second.
 */
export const REQUEST_GAP_MS = 1_000;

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

/** How the client reaches Open Library. */
export interface ClientOptions {
  /** `fetch` to call. */
  fetch: Fetch;
  /** Plugin version, sent in `User-Agent`. */
  version: string;
  /** The `contact_email` setting, sent in `User-Agent` when plausible. */
  contactEmail: unknown;
  /** Waits `ms` milliseconds; the tests pass one that returns at once. */
  sleep?: (ms: number) => Promise<void>;
}

/**
 * Reads a response body as JSON, refusing one larger than `MAX_BODY_BYTES`.
 *
 * @param response - The response to read.
 * @returns The parsed body.
 * @throws {ProviderFailure} `unavailable` when the body is too large or not JSON.
 */
async function readJson(response: Response): Promise<unknown> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (declared > MAX_BODY_BYTES) {
    throw new ProviderFailure("unavailable", "Open Library sent a response that is too large");
  }
  let bytes: Uint8Array | undefined;
  try {
    bytes = await readCapped(response, MAX_BODY_BYTES);
  } catch (err) {
    // The body streams after the headers, so a dropped connection or the
    // request timeout can still fail it here.
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `Open Library response failed: ${reason}`);
  }
  if (bytes === undefined) {
    throw new ProviderFailure("unavailable", "Open Library sent a response that is too large");
  }
  try {
    return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
  } catch {
    throw new ProviderFailure("unavailable", "Open Library sent a response that is not JSON");
  }
}

/**
 * Sends one `search.json` request and reads its JSON body.
 *
 * @param options - How to reach Open Library.
 * @param url - The planned URL.
 * @returns The parsed body, or `undefined` when Open Library answers 404.
 * @throws {ProviderFailure} `rate_limited` on HTTP 429 (with its
 *   `Retry-After`), `unavailable` when the request fails, times out or gets
 *   another error status.
 */
async function getJson(options: ClientOptions, url: string): Promise<unknown> {
  let response: Response;
  try {
    response = await options.fetch(url, {
      method: "GET",
      headers: {
        accept: "application/json",
        "user-agent": userAgent(options.version, options.contactEmail),
      },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `Open Library request failed: ${reason}`);
  }
  if (response.status === 404) return undefined;
  if (response.status === 429) {
    throw new ProviderFailure(
      "rate_limited",
      "Open Library asked for fewer requests (HTTP 429)",
      retryAfterMs(response.headers.get("retry-after"), Date.now()),
    );
  }
  if (!response.ok) {
    throw new ProviderFailure("unavailable", `Open Library answered HTTP ${response.status}`);
  }
  return readJson(response);
}

/**
 * Sends one planned search and maps its answer.
 *
 * @param options - How to reach Open Library.
 * @param request - The planned request.
 * @returns The records; empty when Open Library answers 404.
 * @throws {ProviderFailure} `rate_limited` on HTTP 429, `unavailable` when
 *   the request fails, times out or gets another error status.
 */
export async function runSearch(
  options: ClientOptions,
  request: SearchRequest,
): Promise<MetadataRecord[]> {
  const body = await getJson(options, request.url);
  return body === undefined ? [] : recordsFromSearch(body, request);
}

/**
 * Answers `MetadataProvider.lookup`.
 *
 * @param options - How to reach Open Library.
 * @param params - Lookup params from the host.
 * @returns Records for the identified edition or work; empty when no
 *   identifier is one Open Library serves.
 * @throws {ProviderFailure} When the params are invalid or the request fails.
 */
export async function lookup(
  options: ClientOptions,
  params: MetadataLookupParams,
): Promise<MetadataRecord[]> {
  const request = planLookup(params);
  return request === undefined ? [] : runSearch(options, request);
}

/**
 * Answers `MetadataProvider.search`.
 *
 * @param options - How to reach Open Library.
 * @param params - Search params from the host.
 * @returns Records whose title overlaps the asked title.
 * @throws {ProviderFailure} When the params are invalid or the request fails.
 */
export async function search(
  options: ClientOptions,
  params: MetadataSearchParams,
): Promise<MetadataRecord[]> {
  return runSearch(options, planSearch(params));
}

/**
 * Answers `MetadataProvider.editions` with at most two requests: one
 * placement search for every asked ISBN, which finds each ISBN's work and
 * all its edition ISBNs, then, when audio is wanted, one search for those
 * works' audio editions, a second later.
 *
 * @param options - How to reach Open Library.
 * @param params - The identifiers to place and the wanted carriers.
 * @returns One group per asked ISBN Open Library could place.
 * @throws {ProviderFailure} When the params are invalid or a request fails.
 */
export async function editions(
  options: ClientOptions,
  params: MetadataEditionsParams,
): Promise<MetadataEditions> {
  const plan = planEditions(params.identifiers);
  if (plan.url === undefined) return { groups: [] };
  const placed = await getJson(options, plan.url);
  const works = placed === undefined ? [] : worksFromPlacement(placed, new Set(plan.asked.keys()));
  const wantsAudio = params.mediaKinds.length === 0 || params.mediaKinds.includes("audio");
  const audioUrl = wantsAudio ? planAudioEditions(works.map((w) => w.work)) : undefined;
  let audio = new Map<string, MetadataRecord[]>();
  if (audioUrl !== undefined) {
    const sleep = options.sleep ?? ((ms: number) => new Promise((r) => setTimeout(r, ms)));
    await sleep(REQUEST_GAP_MS);
    const found = await getJson(options, audioUrl);
    if (found !== undefined) audio = audioEditionsFromSearch(found);
  }
  return { groups: editionGroups(plan, works, audio) };
}
