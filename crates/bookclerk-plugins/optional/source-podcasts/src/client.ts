/**
 * Reads feeds from the sites that hold them.
 *
 * A feed's address can carry a member's key, so no error and no log line
 * here says more of it than the site's name.
 */

import { PluginError } from "@bookclerk/plugin-sdk/workerd";

import { looksPersonal, webAddress } from "./address.ts";
import { feedLink, parseFeed, type Feed } from "./feed.ts";
import { VERSION } from "./version.ts";

/** Longest a site may take for one feed. */
const REQUEST_TIMEOUT_MS = 60_000;

/** Largest feed read; the largest real ones are around 20 MiB. */
export const MAX_FEED_BYTES = 32 * 1024 * 1024;

/** Most redirects followed. */
const MAX_HOPS = 6;

/** Longest `Retry-After` passed on. */
const MAX_RETRY_AFTER_SECONDS = 86_400;

/** Longest `ETag` or `Last-Modified` kept for the next read. */
const MAX_VALIDATOR = 512;

/** How long a feed is kept to answer its next page or a download. */
const KEEP_MS = 10 * 60_000;

/** Most feeds kept at once: each can take tens of megabytes. */
const KEEP_FEEDS = 2;

/** What every request says of itself. */
export const USER_AGENT = `Bookclerk-Podcasts/${VERSION} (https://bookclerk.app)`;

/** What tells an unchanged feed from a changed one at the next read. */
export interface FeedToken {
  /** The site's `ETag`. */
  etag?: string;
  /** The site's `Last-Modified`. */
  modified?: string;
  /** SHA-256 of the document, for sites that send neither. */
  hash?: string;
}

/** A feed as it was read. */
export interface ReadFeed {
  /** The feed. */
  feed: Feed;
  /** Where it is for good: the address asked for, unless the site said it
   * has moved permanently or a web page named its feed. */
  address: URL;
  /** What to send at the next read. */
  token: FeedToken;
  /** The least wait before the next read the site asks for, in
   * milliseconds; 0 for none. */
  askedMs: number;
  /** Whether it is one member's own: it asks not to be listed, or an address
   * on the way to it looks like one member's. */
  personal: boolean;
}

/** A feed that has not changed since the last read. */
export interface UnchangedFeed {
  /** There is nothing new to read. */
  feed?: undefined;
  /** Whether an address on the way to it looks like one member's. */
  personal: boolean;
}

/** A feed kept for its next page. */
interface Kept {
  /** Until when it is used (epoch milliseconds). */
  until: number;
  /** The feed. */
  read: ReadFeed;
}

/** Feeds kept, oldest first, by the address they were asked by. */
const kept = new Map<string, Kept>();

/** Forgets the kept feeds (for tests). */
export function resetClient(): void {
  kept.clear();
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
 * How long a site says its answer stays fresh.
 *
 * @param headers - The answer's headers.
 * @returns Milliseconds; 0 when it does not say.
 */
function freshMs(headers: Headers): number {
  const age = /(?:^|[\s,])max-age\s*=\s*"?([0-9]{1,9})/i.exec(headers.get("cache-control") ?? "");
  return Number(age?.[1] ?? 0) * 1000;
}

/**
 * The error for an answer that is no feed.
 *
 * @param site - The site's name.
 * @param response - Its answer.
 * @returns The error, by what the status means.
 */
function refusal(site: string, response: Response): PluginError {
  const { status } = response;
  const wait = retryAfterMs(response.headers.get("retry-after"));
  if (status === 429 || (status === 503 && wait !== undefined)) {
    return new PluginError(
      "rate_limited",
      `${site} asks to slow down`,
      wait === undefined ? undefined : { retryAfterMs: wait },
    );
  }
  if (status === 401) return PluginError.fromWire("unauthorized", `${site} asks for a sign-in`);
  if (status === 404 || status === 410) {
    return PluginError.fromWire("not_found", `${site} has no feed there`);
  }
  return PluginError.fromWire("unavailable", `${site} answered ${status}`);
}

/** A document as a site sent it. */
interface Document {
  /** The last answer. */
  response: Response;
  /** Where it came from in the end, which its links are relative to. */
  from: URL;
  /** Where it is for good: past every permanent redirect before the first
   * temporary one. */
  settled: URL;
  /** Whether any address asked, a temporary one too, looks like one
   * member's. */
  personal: boolean;
}

/**
 * Asks for a document, following redirects one by one to tell permanent
 * ones from passing ones.
 *
 * @param address - Its address.
 * @param token - What the last read left, to be told "not modified".
 * @returns The answer: 304 or a success.
 * @throws As {@link refusal} says, or `unavailable` for a site that does not
 *   answer or redirects without end.
 */
async function ask(address: URL, token: FeedToken): Promise<Document> {
  let from = address;
  let settled = address;
  let permanent = true;
  let personal = looksPersonal(address);
  for (let hop = 0; hop <= MAX_HOPS; hop += 1) {
    const headers = new Headers({
      accept: "application/rss+xml, application/xml;q=0.9, text/xml;q=0.8, */*;q=0.5",
      "user-agent": USER_AGENT,
    });
    // A name and password in the address go in a header, as a browser sends
    // them, and only to the site they were given for.
    const sent = new URL(from);
    if (sent.username !== "" || sent.password !== "") {
      const user = `${decodeURIComponent(sent.username)}:${decodeURIComponent(sent.password)}`;
      const bytes = String.fromCharCode(...new TextEncoder().encode(user));
      headers.set("authorization", `Basic ${btoa(bytes)}`);
      sent.username = "";
      sent.password = "";
    }
    if (token.etag !== undefined) headers.set("if-none-match", token.etag);
    if (token.modified !== undefined) headers.set("if-modified-since", token.modified);
    let response: Response;
    try {
      response = await fetch(sent, {
        headers,
        redirect: "manual",
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
    } catch {
      // The reason can repeat the address.
      throw PluginError.fromWire("unavailable", `${from.hostname} could not be reached`);
    }
    if (response.status === 304) return { response, from, settled, personal };
    if (![301, 302, 303, 307, 308].includes(response.status)) {
      if (!response.ok) {
        await response.body?.cancel();
        throw refusal(from.hostname, response);
      }
      return { response, from, settled, personal };
    }
    await response.body?.cancel();
    const next = webAddress(response.headers.get("location") ?? undefined, from.href);
    if (next === undefined) {
      throw PluginError.fromWire("unavailable", `${from.hostname} redirects to no address`);
    }
    permanent &&= response.status === 301 || response.status === 308;
    from = next;
    personal ||= looksPersonal(next);
    if (permanent) settled = next;
  }
  throw PluginError.fromWire("unavailable", `${address.hostname} redirects without end`);
}

/**
 * Reads an answer's body, up to {@link MAX_FEED_BYTES}.
 *
 * @param site - The site's name, for the error.
 * @param response - The answer.
 * @returns The bytes.
 * @throws `unavailable` when it breaks off; `unsupported` when it is larger.
 */
async function boundedBody(site: string, response: Response): Promise<Uint8Array> {
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    for await (const chunk of (response.body ?? []) as AsyncIterable<Uint8Array>) {
      size += chunk.length;
      if (size > MAX_FEED_BYTES) break;
      chunks.push(chunk);
    }
  } catch {
    throw PluginError.fromWire("unavailable", `${site} broke off its answer`);
  }
  if (size > MAX_FEED_BYTES) {
    throw PluginError.fromWire("unsupported", `the feed at ${site} is too large to read`);
  }
  const out = new Uint8Array(size);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}

/**
 * A document's text, in the encoding its header or its XML declaration
 * names.
 *
 * @param bytes - The document.
 * @param contentType - The answer's `Content-Type`.
 * @returns The text; read as UTF-8 when no known encoding is named.
 */
export function documentText(bytes: Uint8Array, contentType: string | null): string {
  const head = String.fromCharCode(...bytes.subarray(0, 200));
  const label =
    /charset\s*=\s*"?([\w.:-]{1,40})/i.exec(contentType ?? "")?.[1] ??
    /^[^<]{0,4}<\?xml[^>]*\bencoding\s*=\s*["']([\w.:-]{1,40})["']/i.exec(head)?.[1] ??
    "utf-8";
  try {
    return new TextDecoder(label).decode(bytes);
  } catch {
    return new TextDecoder().decode(bytes);
  }
}

/**
 * The hash of a feed, leaving out the time its site last built it: some
 * sites build it anew for every request.
 *
 * @param xml - The document.
 * @returns SHA-256, in hex.
 */
async function hashOf(xml: string): Promise<string> {
  const steady = xml.replace(/<lastBuildDate>[^<]{0,100}<\/lastBuildDate>/i, "");
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(steady));
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * A validator worth sending back.
 *
 * @param raw - The header.
 * @returns It, when it is short and printable.
 */
function validator(raw: string | null): string | undefined {
  return raw !== null && raw !== "" && raw.length <= MAX_VALIDATOR && /^[\x20-\x7e]+$/.test(raw)
    ? raw
    : undefined;
}

/**
 * Reads the feed at an address, or the one its web page names.
 *
 * @param address - The address.
 * @param token - What the last read left; empty to read it whatever it says.
 * @returns The feed, or that it has not changed since `token`.
 * @throws `not_found` when there is no podcast feed, `unauthorized` when the
 *   site asks for a sign-in, `rate_limited` when it asks to slow down, and
 *   `unavailable` or `unsupported` for any other failure.
 */
export async function readFeed(address: URL, token: FeedToken): Promise<ReadFeed | UnchangedFeed> {
  let page: string | undefined;
  let personal = false;
  let at = address;
  for (;;) {
    const { response, from, settled, ...way } = await ask(at, page === undefined ? token : {});
    personal ||= way.personal;
    const site = from.hostname;
    if (response.status === 304) return { personal };
    const bytes = await boundedBody(site, response);
    const text = documentText(bytes, response.headers.get("content-type"));
    const feed = parseFeed(text, from.href);
    if (feed === undefined) {
      const linked = page === undefined ? feedLink(text, from.href) : undefined;
      if (linked === undefined) {
        throw PluginError.fromWire("not_found", `${site} has no podcast feed there`);
      }
      page = from.href;
      at = linked;
      continue;
    }
    const hash = await hashOf(text);
    if (token.hash === hash) return { personal };
    const next: FeedToken = { hash };
    const etag = validator(response.headers.get("etag"));
    const modified = validator(response.headers.get("last-modified"));
    if (etag !== undefined) next.etag = etag;
    if (modified !== undefined) next.modified = modified;
    const read: ReadFeed = {
      feed,
      address: settled,
      token: next,
      askedMs: freshMs(response.headers),
      personal: personal || feed.blocked,
    };
    keep(address.href, read);
    return read;
  }
}

/**
 * Keeps a feed for its next page.
 *
 * @param key - The address it was asked by.
 * @param read - The feed.
 */
function keep(key: string, read: ReadFeed): void {
  kept.delete(key);
  kept.set(key, { until: Date.now() + KEEP_MS, read });
  for (const oldest of kept.keys()) {
    if (kept.size <= KEEP_FEEDS) break;
    kept.delete(oldest);
  }
}

/**
 * The feed at an address as it was read within the last minutes, or read
 * now.
 *
 * @param address - The address.
 * @returns The feed.
 * @throws As {@link readFeed}.
 */
export async function recentFeed(address: URL): Promise<ReadFeed> {
  const held = kept.get(address.href);
  if (held !== undefined && held.until > Date.now()) return held.read;
  const read = await readFeed(address, {});
  if (read.feed === undefined) {
    throw PluginError.fromWire("unavailable", `${address.hostname} sent no feed`);
  }
  return read;
}
