/**
 * The New York Times Books API: the current edition of one bestseller list
 * (`lists/current/<list>.json`), read sans-IO.
 *
 * The API needs a key, sent as the `api-key` query parameter (the only way
 * it takes one). The key is a sealed secret setting, and this plugin never
 * puts it in an error or a log line.
 */

import {
  clean,
  decodeEntities,
  httpsUrl,
  isbn13,
  listDate,
  ranked,
  type ListEntry,
} from "./lists.ts";

/** The API host. */
export const NYT_HOST = "api.nytimes.com";

/**
 * The URL of the current edition of `list`.
 *
 * @param list - The list's API name (`hardcover-fiction`).
 * @param apiKey - The API key.
 * @returns The request URL.
 */
export function nytListUrl(list: string, apiKey: string): string {
  const url = new URL(`https://${NYT_HOST}/svc/books/v3/lists/current/${list}.json`);
  url.searchParams.set("api-key", apiKey);
  return url.href;
}

/** One list as the API answered it. */
export interface NytList {
  /** The list's date, when the answer had a real one. */
  listDate?: string;
  /** Its entries with an ISBN-13, by rank. */
  entries: ListEntry[];
}

/**
 * A positive whole number, or `undefined`.
 *
 * @param value - A JSON value.
 * @returns The number.
 */
function positive(value: unknown): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value > 0 && value <= 100_000
    ? value
    : undefined;
}

/**
 * A string field cleaned, or `undefined` when absent or blank.
 *
 * @param value - A JSON value.
 * @returns The text.
 */
function text(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const out = clean(decodeEntities(value));
  return out === "" ? undefined : out;
}

/**
 * The list a `lists/current/<list>.json` body holds.
 *
 * A book is kept when it has a rank, a title and an ISBN-13 (the primary
 * one, or else the first valid one it lists); the API's 0 for "not on last
 * week's list" is no previous rank.
 *
 * @param body - The parsed JSON body.
 * @returns The list, or `undefined` when the body is not a list answer.
 */
export function nytList(body: unknown): NytList | undefined {
  if (typeof body !== "object" || body === null) return undefined;
  const results = (body as Record<string, unknown>)["results"];
  if (typeof results !== "object" || results === null) return undefined;
  const r = results as Record<string, unknown>;
  const books = r["books"];
  if (!Array.isArray(books)) return undefined;
  const entries: ListEntry[] = [];
  for (const raw of books) {
    if (typeof raw !== "object" || raw === null) continue;
    const b = raw as Record<string, unknown>;
    const rank = positive(b["rank"]);
    const title = text(b["title"]);
    if (rank === undefined || title === undefined) continue;
    let isbn = typeof b["primary_isbn13"] === "string" ? isbn13(b["primary_isbn13"]) : undefined;
    if (isbn === undefined && Array.isArray(b["isbns"])) {
      for (const id of b["isbns"]) {
        const value =
          typeof id === "object" && id !== null ? (id as Record<string, unknown>)["isbn13"] : null;
        isbn = typeof value === "string" ? isbn13(value) : undefined;
        if (isbn !== undefined) break;
      }
    }
    if (isbn === undefined) continue;
    const entry: ListEntry = { rank, isbn, title, authors: text(b["author"]) ?? "" };
    const previous = positive(b["rank_last_week"]);
    if (previous !== undefined) entry.previousRank = previous;
    const weeks = positive(b["weeks_on_list"]);
    if (weeks !== undefined) entry.weeksOnList = weeks;
    const publisher = text(b["publisher"]);
    if (publisher !== undefined) entry.publisher = publisher;
    const description = text(b["description"]);
    if (description !== undefined) entry.description = description;
    const cover = httpsUrl(b["book_image"]);
    if (cover !== undefined) entry.coverUrl = cover;
    entries.push(entry);
  }
  const out: NytList = { entries: ranked(entries) };
  const date = listDate(r["published_date"]);
  if (date !== undefined) out.listDate = date;
  return out;
}
