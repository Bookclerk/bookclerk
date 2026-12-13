/**
 * Apple Books top charts, read sans-IO from Apple's published RSS feeds
 * (`itunes.apple.com/<country>/rss/<chart>/limit=100/json`), and the
 * Search API lookups that confirm an ebook's ISBN.
 *
 * A chart entry names a book by its Apple id only: no ISBN, narrator or
 * length. The cover file name is usually the edition's ISBN-13 (a
 * publisher convention, not a promise), so:
 *
 * - an **ebook** keeps that ISBN only when Apple's own lookup by the ISBN
 *   answers the same Apple id (a round trip, one request for the whole
 *   chart);
 * - an **audiobook** keeps it as the cover names it: the lookup answers
 *   ebooks only, and the host's edition lookups place the ISBN under its
 *   work and find the audiobooks other stores sell, or nothing when the
 *   name was no ISBN of that book.
 *
 * Entries left without an ISBN are dropped: nothing places them.
 */

import {
  MAX_ENTRIES,
  clean,
  decodeEntities,
  httpsUrl,
  isbn13,
  listDate,
  ranked,
  type ListEntry,
} from "./lists.ts";

/** The charts' host, which also answers the lookups. */
export const APPLE_HOST = "itunes.apple.com";

/** A chart this plugin reads, by its RSS name. */
export type AppleChart = "topaudiobooks" | "toppaidebooks" | "topfreeebooks";

/**
 * The storefront countries a chart can be read for, with the language most
 * of their books are in.
 */
export const APPLE_COUNTRIES: Readonly<Record<string, string>> = {
  us: "en",
  gb: "en",
  ca: "en",
  au: "en",
  nz: "en",
  ie: "en",
  de: "de",
  fr: "fr",
  es: "es",
  it: "it",
};

/**
 * The URL of the current top 100 of `chart` in `country`.
 *
 * @param country - A key of {@link APPLE_COUNTRIES}.
 * @param chart - The chart.
 * @returns The request URL.
 */
export function appleChartUrl(country: string, chart: AppleChart): string {
  return `https://${APPLE_HOST}/${country}/rss/${chart}/limit=${MAX_ENTRIES}/json`;
}

/**
 * The URL of one lookup of every ISBN in `isbns` in `country`.
 *
 * @param country - A key of {@link APPLE_COUNTRIES}.
 * @param isbns - ISBN-13s, at most {@link MAX_ENTRIES}.
 * @returns The request URL.
 */
export function appleLookupUrl(country: string, isbns: readonly string[]): string {
  const url = new URL(`https://${APPLE_HOST}/lookup`);
  url.searchParams.set("isbn", isbns.slice(0, MAX_ENTRIES).join(","));
  url.searchParams.set("country", country);
  return url.href;
}

/** One chart entry as the feed gave it. */
export interface AppleEntry {
  /** Position on the chart, from 1. */
  rank: number;
  /** Apple's id of the book (digits). */
  appleId: string;
  /** The ISBN-13 the cover file names, when it names a valid one. */
  coverIsbn?: string;
  /** Title. */
  title: string;
  /** The author line. */
  authors: string;
  /** Publisher, when given. */
  publisher?: string;
  /** The blurb, when given. */
  description?: string;
  /** The largest cover (`https://` only), when given. */
  coverUrl?: string;
}

/** One chart as the feed answered it. */
export interface AppleChartPage {
  /** The day the chart was last updated, when the feed had a real one. */
  listDate?: string;
  /** Its entries with a title and an Apple id, by rank. */
  entries: AppleEntry[];
}

/**
 * `value[key]` when `value` is an object.
 *
 * @param value - A JSON value.
 * @param key - The key.
 * @returns The field, or `undefined`.
 */
function field(value: unknown, key: string): unknown {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)[key]
    : undefined;
}

/**
 * The cleaned `label` of a feed field (`{ "label": "..." }`), or
 * `undefined` when absent or blank.
 *
 * @param value - The field.
 * @returns The text.
 */
function label(value: unknown): string | undefined {
  const text = field(value, "label");
  if (typeof text !== "string") return undefined;
  const out = clean(decodeEntities(text));
  return out === "" ? undefined : out;
}

/**
 * The ISBN-13 a cover URL's file name starts with, when it is a valid one:
 * `.../9780759554375.jpg/170x170bb.png`, or with a suffix after it
 * (`9780385550550.d.jpg`, `9780226843070-frontcover.jpg`).
 *
 * @param url - The cover URL.
 * @returns The ISBN-13, or `undefined`.
 */
export function coverIsbn(url: string): string | undefined {
  const match = /\/(97[89][0-9]{10})(?:[^0-9/][^/]*)?\.(?:jpe?g|png|tiff?)(?:\/|$)/i.exec(url);
  return match === null ? undefined : isbn13(match[1] ?? "");
}

/**
 * The entry one feed item is, or `undefined` without an Apple id or title.
 *
 * @param item - One item of `feed.entry`.
 * @param rank - Its position on the chart.
 * @returns The entry.
 */
function entryOf(item: unknown, rank: number): AppleEntry | undefined {
  const id = field(field(field(item, "id"), "attributes"), "im:id");
  if (typeof id !== "string" || !/^[1-9][0-9]{0,14}$/.test(id)) return undefined;
  const title = label(field(item, "im:name"));
  if (title === undefined) return undefined;
  const entry: AppleEntry = {
    rank,
    appleId: id,
    title,
    authors: label(field(item, "im:artist")) ?? "",
  };
  const publisher = label(field(item, "im:publisher"));
  if (publisher !== undefined) entry.publisher = publisher;
  const summary = label(field(item, "summary"));
  if (summary !== undefined) entry.description = summary;
  const images = field(item, "im:image");
  if (Array.isArray(images)) {
    // The last image is the largest; any of them names the same file.
    for (const image of [...images].reverse()) {
      const url = httpsUrl(field(image, "label"));
      if (url === undefined) continue;
      entry.coverUrl = url;
      const isbn = coverIsbn(url);
      if (isbn !== undefined) entry.coverIsbn = isbn;
      break;
    }
  }
  return entry;
}

/**
 * The chart a `rss/<chart>/limit=100/json` body holds.
 *
 * @param body - The parsed JSON body.
 * @returns The chart, or `undefined` when the body is not a chart answer.
 */
export function appleChart(body: unknown): AppleChartPage | undefined {
  const feed = field(body, "feed");
  if (typeof feed !== "object" || feed === null || Array.isArray(feed)) return undefined;
  // One entry comes as an object, none as no field at all.
  const raw = field(feed, "entry");
  const items = Array.isArray(raw) ? raw : raw === undefined ? [] : [raw];
  const entries: AppleEntry[] = [];
  const seen = new Set<string>();
  for (const [i, item] of items.slice(0, MAX_ENTRIES).entries()) {
    const entry = entryOf(item, i + 1);
    if (entry === undefined || seen.has(entry.appleId)) continue;
    seen.add(entry.appleId);
    entries.push(entry);
  }
  const out: AppleChartPage = { entries };
  const date = listDate(field(field(feed, "updated"), "label"));
  if (date !== undefined) out.listDate = date;
  return out;
}

/**
 * The Apple ids of the ebooks a lookup body answered.
 *
 * @param body - The parsed JSON body of a lookup.
 * @returns The ids (empty for an answer with no results), or `undefined`
 *   when the body is no lookup answer, such as Apple's `errorMessage`
 *   reply, which is a failure rather than an answer that confirms nothing.
 */
export function lookedUpEbooks(body: unknown): Set<string> | undefined {
  const results = field(body, "results");
  if (!Array.isArray(results)) return undefined;
  const out = new Set<string>();
  for (const result of results.slice(0, MAX_ENTRIES * 2)) {
    if (field(result, "kind") !== "ebook") continue;
    const id = field(result, "trackId");
    if (typeof id === "number" && Number.isSafeInteger(id) && id > 0) out.add(String(id));
  }
  return out;
}

/**
 * The list entries a chart's entries are: each keeps its rank, its Apple
 * id as the product id and its cover's ISBN, when `confirmed` has its id
 * (or `confirmed` is absent, for audiobooks).
 *
 * @param entries - The chart's entries.
 * @param confirmed - Apple ids whose cover ISBN the lookup confirmed;
 *   absent to keep every cover ISBN.
 * @returns The entries with an ISBN, as a list keeps them.
 */
export function appleListEntries(
  entries: readonly AppleEntry[],
  confirmed?: ReadonlySet<string>,
): ListEntry[] {
  const out: ListEntry[] = [];
  for (const e of entries) {
    if (e.coverIsbn === undefined) continue;
    if (confirmed !== undefined && !confirmed.has(e.appleId)) continue;
    const entry: ListEntry = {
      rank: e.rank,
      isbn: e.coverIsbn,
      productId: e.appleId,
      title: e.title,
      authors: e.authors,
    };
    if (e.publisher !== undefined) entry.publisher = e.publisher;
    if (e.description !== undefined) entry.description = e.description;
    if (e.coverUrl !== undefined) entry.coverUrl = e.coverUrl;
    out.push(entry);
  }
  return ranked(out);
}
