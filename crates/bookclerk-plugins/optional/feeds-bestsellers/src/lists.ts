/**
 * What the two list sources share: the feed descriptors, the shape of an
 * entry, and the text rules every entry keeps.
 *
 * Every entry is a print edition named by its ISBN-13. The host records it
 * as a work recommendation and places it under its work through the
 * metadata providers (see `docs/adr/storefront-feeds.md`); this plugin
 * never matches titles.
 */

import type { CatalogHit, Credit, FeedDescriptor, FeedEntry } from "@bookclerk/plugin-sdk/workerd";

/** Most entries one list keeps: the host reads at most 100 per feed. */
export const MAX_ENTRIES = 100;

/** Most bytes kept of a title, an author line or a description. */
export const MAX_TEXT = 1024;

/** Most authors kept for one entry. */
export const MAX_AUTHORS = 8;

/** A source's lists change weekly. */
export const WEEKLY_HOURS = 168;

/** A list source the plugin reads. */
export type SourceId = "nyt" | "aba";

/** One list a source publishes. */
export interface ListSpec {
  /** The source's own name for the list (`hardcover-fiction`). */
  readonly name: string;
  /** The shelf title. */
  readonly title: string;
}

/** The New York Times lists read, by their API names. */
export const NYT_LISTS: readonly ListSpec[] = [
  { name: "hardcover-fiction", title: "Hardcover Fiction" },
  { name: "hardcover-nonfiction", title: "Hardcover Nonfiction" },
  { name: "trade-fiction-paperback", title: "Paperback Trade Fiction" },
  { name: "paperback-nonfiction", title: "Paperback Nonfiction" },
  { name: "young-adult-hardcover", title: "Young Adult Hardcover" },
];

/**
 * The American Booksellers Association's national Indie Bestseller lists,
 * by the slug of the caption each table carries.
 */
export const ABA_LISTS: readonly ListSpec[] = [
  { name: "hardcover-fiction", title: "Hardcover Fiction" },
  { name: "hardcover-nonfiction", title: "Hardcover Nonfiction" },
  { name: "paperback-fiction", title: "Paperback Fiction" },
  { name: "paperback-nonfiction", title: "Paperback Nonfiction" },
  { name: "mass-market-paperback", title: "Mass Market Paperback" },
  { name: "early-middle-grade", title: "Early & Middle Grade" },
  { name: "young-adult", title: "Young Adult" },
  { name: "children-s-illustrated", title: "Children's Illustrated" },
  { name: "children-s-interest", title: "Children's Interest" },
];

/** How each source is credited on its shelves. */
const SOURCES: Record<
  SourceId,
  { lists: readonly ListSpec[]; label: string; url: string; prefix: string }
> = {
  nyt: {
    lists: NYT_LISTS,
    label: "The New York Times",
    url: "https://www.nytimes.com/books/best-sellers/",
    prefix: "NYT",
  },
  aba: {
    lists: ABA_LISTS,
    label: "American Booksellers Association",
    url: "https://www.indiebound.org/indie-bestsellers",
    prefix: "Indie",
  },
};

/**
 * The feed id of `list` of `source`: `<source>-<list name>`, a slug the
 * host accepts.
 *
 * @param source - The source.
 * @param list - The list's own name.
 * @returns The feed id.
 */
export function feedId(source: SourceId, list: string): string {
  return `${source}-${list}`;
}

/**
 * The source and list a feed id names, when it is one of this plugin's.
 *
 * @param id - The feed id.
 * @returns The source and list, or `undefined`.
 */
export function parseFeedId(id: string): { source: SourceId; list: ListSpec } | undefined {
  for (const source of ["nyt", "aba"] as const) {
    const list = SOURCES[source].lists.find((l) => feedId(source, l.name) === id);
    if (list !== undefined) return { source, list };
  }
  return undefined;
}

/**
 * The feeds of the sources turned on, in source order.
 *
 * @param enabled - The sources the instance's settings turn on.
 * @returns One weekly bestseller feed per list.
 */
export function feedsOf(enabled: readonly SourceId[]): FeedDescriptor[] {
  const out: FeedDescriptor[] = [];
  for (const source of ["nyt", "aba"] as const) {
    if (!enabled.includes(source)) continue;
    const { lists, label, url, prefix } = SOURCES[source];
    for (const list of lists) {
      out.push({
        feedId: feedId(source, list.name),
        title: `${prefix} ${list.title}`,
        kind: "bestseller",
        regions: ["us"],
        languages: ["en"],
        refreshEveryHours: WEEKLY_HOURS,
        attribution: { label, url },
        mediaKinds: ["print"],
      });
    }
  }
  return out;
}

/** Named HTML character references the list pages use. */
const NAMED: Record<string, string> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: " ",
  rsquo: "’",
  lsquo: "‘",
  rdquo: "”",
  ldquo: "“",
  mdash: "—",
  ndash: "–",
  hellip: "…",
  bull: "•",
};

/**
 * `text` with its HTML character references decoded. An unknown named
 * reference, or a numeric one outside Unicode, stays as written.
 *
 * @param text - Text from an HTML page.
 * @returns The decoded text.
 */
export function decodeEntities(text: string): string {
  return text.replace(/&(#x[0-9a-fA-F]{1,6}|#[0-9]{1,7}|[a-zA-Z]{2,8});/g, (whole, ref: string) => {
    if (ref.startsWith("#")) {
      const code = ref[1] === "x" ? parseInt(ref.slice(2), 16) : parseInt(ref.slice(1), 10);
      if (code < 0x20 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) return whole;
      return String.fromCodePoint(code);
    }
    return NAMED[ref] ?? whole;
  });
}

/**
 * `text` with control characters gone, runs of space made one, trimmed,
 * and cut to {@link MAX_TEXT} bytes at a character boundary.
 *
 * @param text - Any text.
 * @returns The clean text; empty when nothing is left.
 */
export function clean(text: string): string {
  const out = text
    .replace(/[\u0000-\u001f\u007f]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  const bytes = new TextEncoder();
  if (bytes.encode(out).length <= MAX_TEXT) return out;
  // Whole characters, so a cut never splits one.
  const chars = Array.from(out.slice(0, MAX_TEXT));
  while (bytes.encode(chars.join("")).length > MAX_TEXT) chars.pop();
  return chars.join("").trim();
}

/**
 * The ISBN-13 `raw` is, without separators, when its check digit holds.
 *
 * @param raw - An ISBN as a source printed it.
 * @returns The ISBN-13, or `undefined`.
 */
export function isbn13(raw: string): string | undefined {
  const digits = raw.replace(/[-\s]/g, "");
  if (!/^97[89][0-9]{10}$/.test(digits)) return undefined;
  let sum = 0;
  for (let i = 0; i < 12; i += 1) sum += Number(digits[i]) * (i % 2 === 0 ? 1 : 3);
  return (10 - (sum % 10)) % 10 === Number(digits[12]) ? digits : undefined;
}

/**
 * Author credits from a byline: names split on commas, `and` and `&`,
 * blanks and repeats dropped, at most {@link MAX_AUTHORS}.
 *
 * @param byline - The byline (`Andy Weir`, `A and B`).
 * @returns The credits, in byline order.
 */
export function authorCredits(byline: string): Credit[] {
  const out: Credit[] = [];
  for (const part of byline.split(/,|\s+and\s+|\s*&\s*/i)) {
    const name = clean(part.trim().replace(/^with\s+/i, ""));
    if (name === "" || out.some((c) => c.name === name)) continue;
    out.push({ name, role: "author", level: "roleDefault" });
    if (out.length >= MAX_AUTHORS) break;
  }
  return out;
}

/** One list entry before it becomes a feed entry. */
export interface ListEntry {
  /** Rank on the list, from 1. */
  rank: number;
  /** Rank last week, when the list had it. */
  previousRank?: number;
  /** Weeks on the list, this one included, when given. */
  weeksOnList?: number;
  /** The print edition's ISBN-13. */
  isbn: string;
  /** Title as the list gives it. */
  title: string;
  /** The byline. */
  authors: string;
  /** Publisher, when given. */
  publisher?: string;
  /** The list's blurb, when given. */
  description?: string;
  /** A cover image (`https://` only), when given. */
  coverUrl?: string;
}

/**
 * The feed entry a list entry is: a print book named by its ISBN-13, with
 * its author credits.
 *
 * @param entry - The entry.
 * @param origin - Where it was found (the list's title).
 * @returns The feed entry.
 */
export function feedEntry(entry: ListEntry, origin: string): FeedEntry {
  const hit: CatalogHit = {
    productId: entry.isbn,
    title: entry.title,
    origin,
    genres: [],
    abridgement: "unknown",
    workKind: "book",
    expressionKind: "text",
    mediaKind: "print",
    identifiers: [{ scheme: "isbn", value: entry.isbn }],
    credits: authorCredits(entry.authors),
    seriesEntries: [],
    explicitness: "unknown",
  };
  if (entry.publisher !== undefined) hit.publisher = entry.publisher;
  if (entry.description !== undefined) hit.description = entry.description;
  if (entry.coverUrl !== undefined) hit.coverUrl = entry.coverUrl;
  const out: FeedEntry = { rank: entry.rank, hit };
  if (entry.previousRank !== undefined) out.previousRank = entry.previousRank;
  if (entry.weeksOnList !== undefined) out.weeksOnList = entry.weeksOnList;
  return out;
}

/**
 * `entries` as a list keeps them: ranks that never go down, each ISBN once
 * (its best rank), at most {@link MAX_ENTRIES}.
 *
 * @param entries - Entries in page order.
 * @returns The kept entries, by rank.
 */
export function ranked(entries: readonly ListEntry[]): ListEntry[] {
  const seen = new Set<string>();
  const out: ListEntry[] = [];
  for (const entry of [...entries].sort((a, b) => a.rank - b.rank)) {
    if (seen.has(entry.isbn)) continue;
    seen.add(entry.isbn);
    out.push(entry);
    if (out.length >= MAX_ENTRIES) break;
  }
  return out;
}

/**
 * `value` as a list date (`YYYY-MM-DD`) when it starts with a real one.
 *
 * @param value - A date or timestamp.
 * @returns The date, or `undefined`.
 */
export function listDate(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(value);
  if (match === null) return undefined;
  const [, y, m, d] = match.map(Number) as [number, number, number, number];
  const date = new Date(Date.UTC(y, m - 1, d));
  return date.getUTCFullYear() === y && date.getUTCMonth() === m - 1 && date.getUTCDate() === d
    ? match[0].slice(0, 10)
    : undefined;
}

/**
 * `value` when it is an `https://` URL of at most 2048 bytes.
 *
 * @param value - A URL from a list.
 * @returns The URL, or `undefined`.
 */
export function httpsUrl(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 2048) return undefined;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && url.hostname !== "" ? url.href : undefined;
  } catch {
    return undefined;
  }
}
