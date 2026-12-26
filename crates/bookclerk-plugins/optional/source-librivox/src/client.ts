/**
 * Requests to LibriVox and the Internet Archive.
 *
 * LibriVox welcomes other programs on its API and asks them to leave time
 * between requests, so each request to it takes the next free start time,
 * {@link MIN_GAP_MS} after the one before, and an answer is reused for a
 * while instead of being asked for again. The isolate serves several calls
 * at once and a call may not wait on another's I/O, so what they share is
 * plain data: start times and parsed books, never a promise. Requests carry
 * Bookclerk's own `User-Agent` (the host sets it), which the Internet
 * Archive asks of automated clients.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import { itemMp3s, searchTitles, type ArchiveMp3 } from "./archive.ts";
import { publishedBooks, type Book } from "./books.ts";

/** LibriVox's audiobooks feed. */
export const FEED_URL = "https://librivox.org/api/feed/audiobooks/";

/** Least time between the starts of two requests to LibriVox, in milliseconds. */
export const MIN_GAP_MS = 1_000;

/** How long an answer is reused, in milliseconds. */
export const CACHE_MS = 30 * 60 * 1000;

/** Longest a request waits for its start time, in milliseconds. */
export const MAX_WAIT_MS = 15_000;

/** Most answers kept for reuse. */
const CACHE_ENTRIES = 64;

/** How long one request may take, in milliseconds. */
const REQUEST_TIMEOUT_MS = 20_000;

/** Largest JSON answer read, in bytes: a full page of books is about 1 MiB. */
const MAX_ANSWER_BYTES = 16 * 1024 * 1024;

/** Longest `Retry-After` passed on, in seconds. */
const MAX_RETRY_AFTER_SECONDS = 24 * 60 * 60;

/** What to ask LibriVox for; at least one of the first four is set. */
export interface BookQuery {
  /** One book by its id. */
  id?: string;
  /** Books with this title: exact, or a prefix when it starts with `^`. */
  title?: string;
  /** Books by an author with this last name. */
  author?: string;
  /** Books cataloged since this time (Unix seconds). */
  since?: number;
  /** Most books to return, at most 500 (LibriVox's own limit). */
  limit: number;
}

/** A cached answer. */
interface Cached {
  /** When it stops being used (epoch milliseconds). */
  until: number;
  /** The books it held. */
  books: Book[];
}

/** Answers kept for reuse, oldest first, by URL. */
const cache = new Map<string, Cached>();

/** When the next request to LibriVox may start (epoch milliseconds). */
let nextStart = 0;

/** Until when LibriVox asked to be left alone (epoch milliseconds). */
let pausedUntil = 0;

/** Forgets cached answers, the pacing and any pause (for tests). */
export function resetClient(): void {
  cache.clear();
  nextStart = 0;
  pausedUntil = 0;
}

/**
 * The error for a service that asked to slow down.
 *
 * @param service - Its name.
 * @param retryAfterMs - How long it asked to wait, if it said.
 * @returns A `rate_limited` error, on which the host pauses the store.
 */
function rateLimited(service: string, retryAfterMs: number | undefined): PluginError {
  return new PluginError(
    "rate_limited",
    `${service} asks to slow down`,
    retryAfterMs === undefined ? undefined : { retryAfterMs },
  );
}

/**
 * The wait a `Retry-After` header asks for.
 *
 * @param header - The header: seconds, or an HTTP date.
 * @returns Milliseconds, at most a day, or `undefined` without a usable one.
 */
export function retryAfterMs(header: string | null): number | undefined {
  const raw = header?.trim() ?? "";
  if (raw === "") return undefined;
  const seconds = /^[0-9]{1,9}$/.test(raw) ? Number(raw) : (Date.parse(raw) - Date.now()) / 1000;
  if (Number.isNaN(seconds)) return undefined;
  return Math.ceil(Math.min(Math.max(seconds, 0), MAX_RETRY_AFTER_SECONDS) * 1000);
}

/**
 * Reads a body as text, up to {@link MAX_ANSWER_BYTES}.
 *
 * @param service - Whose answer it is, for the error.
 * @param response - The response.
 * @returns The text.
 * @throws `unavailable` when it is larger.
 */
async function boundedText(service: string, response: Response): Promise<string> {
  if (response.body === null) return "";
  const decoder = new TextDecoder();
  let read = 0;
  let out = "";
  for await (const chunk of response.body as unknown as AsyncIterable<Uint8Array>) {
    read += chunk.length;
    if (read > MAX_ANSWER_BYTES) {
      throw new PluginError("unavailable", `${service} sent too large an answer`);
    }
    out += decoder.decode(chunk, { stream: true });
  }
  return out + decoder.decode();
}

/**
 * One JSON request.
 *
 * @param service - The service, for errors.
 * @param url - The request.
 * @returns The parsed answer, whatever its status said beyond 404 (which
 *   LibriVox may send with its "could not be found" answer).
 * @throws `rate_limited` when the service asks to slow down; `unavailable`
 *   for any other failure or an answer that is not JSON.
 */
async function getJson(service: string, url: string): Promise<unknown> {
  let response: Response;
  let body: string;
  try {
    response = await fetch(url, {
      headers: { accept: "application/json" },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
    if (response.status === 429 || response.status === 503) {
      const wait = retryAfterMs(response.headers.get("retry-after"));
      if (response.status === 429 || wait !== undefined) throw rateLimited(service, wait);
    }
    if (!response.ok && response.status !== 404) {
      throw new PluginError("unavailable", `${service} answered ${response.status}`);
    }
    body = await boundedText(service, response);
  } catch (err) {
    if (err instanceof PluginError) throw err;
    throw new PluginError("unavailable", `${service} could not be reached: ${String(err)}`);
  }
  try {
    return JSON.parse(body) as unknown;
  } catch {
    throw new PluginError("unavailable", `${service} did not answer with JSON`);
  }
}

/**
 * Refuses a request while LibriVox has asked to be left alone.
 *
 * @throws `rate_limited` until that time is over.
 */
function refuseWhilePaused(): void {
  const left = pausedUntil - Date.now();
  if (left > 0) throw rateLimited("LibriVox", left);
}

/**
 * Waits for the next free start time for a request to LibriVox.
 *
 * @throws `rate_limited` while LibriVox has asked to be left alone;
 *   `unavailable` when too many requests are waiting already.
 */
async function takeTurn(): Promise<void> {
  const now = Date.now();
  refuseWhilePaused();
  const start = Math.max(nextStart, now);
  if (start - now > MAX_WAIT_MS) {
    throw new PluginError("unavailable", "too many requests are waiting for LibriVox");
  }
  nextStart = start + MIN_GAP_MS;
  if (start > now) {
    await new Promise((resolve) => setTimeout(resolve, start - now));
    // An earlier request may have been told to slow down meanwhile.
    refuseWhilePaused();
  }
}

/**
 * The feed request for a query: the extended answer (sections, readers and
 * genres) with cover art.
 *
 * @param query - What to ask for.
 * @returns The URL.
 */
export function feedUrl(query: BookQuery): string {
  const url = new URL(FEED_URL);
  const params = url.searchParams;
  if (query.id !== undefined) params.set("id", query.id);
  if (query.title !== undefined) params.set("title", query.title);
  if (query.author !== undefined) params.set("author", query.author);
  if (query.since !== undefined) params.set("since", String(query.since));
  params.set("limit", String(query.limit));
  params.set("extended", "1");
  params.set("coverart", "1");
  params.set("format", "json");
  return url.href;
}

/**
 * The finished recordings that answer a query, from the cache when the same
 * query was answered lately.
 *
 * @param query - What to ask for.
 * @returns The books, in LibriVox's order.
 * @throws `rate_limited` when LibriVox asks to slow down; `unavailable` when
 *   it fails or answers something else.
 */
export async function findBooks(query: BookQuery): Promise<Book[]> {
  const url = feedUrl(query);
  const held = (): Book[] | undefined => {
    const entry = cache.get(url);
    return entry !== undefined && entry.until > Date.now() ? entry.books : undefined;
  };
  const before = held();
  if (before !== undefined) return before;
  await takeTurn();
  // Another call may have asked the same while this one waited.
  const meanwhile = held();
  if (meanwhile !== undefined) return meanwhile;
  let answer: unknown;
  try {
    answer = await getJson("LibriVox", url);
  } catch (err) {
    const asked = err instanceof PluginError ? err.details?.["retryAfterMs"] : undefined;
    if (typeof asked === "number") pausedUntil = Date.now() + asked;
    throw err;
  }
  const books = publishedBooks(answer);
  cache.delete(url);
  cache.set(url, { until: Date.now() + CACHE_MS, books });
  for (const oldest of cache.keys()) {
    if (cache.size <= CACHE_ENTRIES) break;
    cache.delete(oldest);
  }
  return books;
}

/**
 * A finished recording held in the cache, without a request.
 *
 * @param id - A LibriVox book id.
 * @returns The book, or `undefined` when no kept answer names it.
 */
export function heldBook(id: string): Book | undefined {
  const now = Date.now();
  for (const entry of cache.values()) {
    if (entry.until <= now) continue;
    const book = entry.books.find((candidate) => candidate.id === id);
    if (book !== undefined) return book;
  }
  return undefined;
}

/**
 * One finished recording by its id.
 *
 * @param id - A valid LibriVox book id.
 * @returns The book, or `undefined` when LibriVox has no finished recording
 *   with that id. A kept answer that names it is used.
 * @throws As {@link findBooks}.
 */
export async function findBook(id: string): Promise<Book | undefined> {
  return heldBook(id) ?? (await findBooks({ id, limit: 1 })).find((book) => book.id === id);
}

/**
 * The MP3 files the Internet Archive holds for an item.
 *
 * @param item - The item's identifier.
 * @returns The files by name.
 * @throws `rate_limited` or `unavailable` when the archive does not answer.
 */
export async function archiveMp3s(item: string): Promise<Map<string, ArchiveMp3>> {
  return itemMp3s(
    await getJson(
      "The Internet Archive",
      `https://archive.org/metadata/${encodeURIComponent(item)}`,
    ),
  );
}

/**
 * Titles in the archive's LibriVox collection that hold every word of a
 * search, most downloaded first. LibriVox's own API only finds a title by
 * how it starts.
 *
 * @param words - The words, letters and digits only.
 * @param limit - Most results to ask for.
 * @returns The distinct titles.
 * @throws `rate_limited` or `unavailable` when the archive does not answer.
 */
export async function archiveTitles(words: readonly string[], limit: number): Promise<string[]> {
  const url = new URL("https://archive.org/advancedsearch.php");
  // Quoted, so a word is never read as a search operator (AND, NOT).
  const terms = words.map((word) => `"${word}"`).join(" AND ");
  url.searchParams.set("q", `collection:librivoxaudio AND title:(${terms})`);
  url.searchParams.set("fl[]", "title");
  url.searchParams.set("sort[]", "downloads desc");
  url.searchParams.set("rows", String(limit));
  url.searchParams.set("output", "json");
  return searchTitles(await getJson("The Internet Archive", url.href));
}
