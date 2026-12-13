/**
 * The American Booksellers Association's national Indie Bestseller lists,
 * read sans-IO from the IndieBound list page.
 *
 * The page holds every national list of the week as one table each: the
 * table's caption names the list, and each row a rank, a link whose path
 * ends in the book's ISBN, a line `Author, Publisher, $Price, ISBN` and
 * `Last week / Weeks on list` (`New` for a first week).
 */

import { clean, decodeEntities, isbn13, listDate, ranked, type ListEntry } from "./lists.ts";

/** The page's host. */
export const ABA_HOST = "www.indiebound.org";

/** The current national lists. */
export const ABA_URL = `https://${ABA_HOST}/bestseller-list-v2`;

/** Most bytes of page this plugin reads. */
export const MAX_PAGE_BYTES = 4 * 1024 * 1024;

/** Every national list the page held. */
export interface AbaLists {
  /** The lists' date, when the page gave a real one. */
  listDate?: string;
  /** Each list's entries, by the slug of its caption. */
  lists: Map<string, ListEntry[]>;
}

/**
 * The slug of a caption: lower case, every run of other characters one
 * hyphen (`Children's Interest` becomes `children-s-interest`).
 *
 * @param caption - The decoded caption.
 * @returns The slug.
 */
export function slug(caption: string): string {
  return caption
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/**
 * `html` with its tags removed, references decoded and space cleaned.
 *
 * @param html - A fragment of the page.
 * @returns Its text.
 */
function textOf(html: string): string {
  return clean(decodeEntities(html.replace(/<[^>]*>/g, " ")));
}

/**
 * The entry one table row is, or `undefined` when it lacks a rank, a title
 * or an ISBN-13.
 *
 * @param row - The row's HTML.
 * @returns The entry.
 */
function entryOf(row: string): ListEntry | undefined {
  const cells = row.split(/<td\b/i).slice(1);
  if (cells.length < 2) return undefined;
  const [rankCell, describe, stats] = cells as [string, string, string | undefined];
  const rankText = textOf(`<td${rankCell}`);
  if (!/^[1-9][0-9]{0,4}$/.test(rankText)) return undefined;
  const rank = Number(rankText);
  const link = /<a\b[^>]*href="[^"]*\/(97[89][0-9]{10})"[^>]*>([\s\S]*?)<\/a>/i.exec(describe);
  if (link === null) return undefined;
  const isbn = isbn13(link[1] ?? "");
  const title = textOf(link[2] ?? "");
  if (isbn === undefined || title === "") return undefined;
  // The line after the title: `Author, Publisher, $Price, ISBN`, then the
  // blurb after the next break.
  const afterTitle = describe.slice(link.index + link[0].length);
  const lines = afterTitle.split(/<br\s*\/?>/i).map(textOf);
  const byline = lines.find((line) => line !== "") ?? "";
  const parts = byline
    .split(",")
    .map((p) => p.trim())
    .filter((p) => p !== "");
  // Author names may hold commas of their own; the last three parts are the
  // publisher, the price and the ISBN when the line has them.
  const priced = parts.length >= 4 && /^\$/.test(parts[parts.length - 2] ?? "");
  const authors = priced ? parts.slice(0, -3).join(", ") : (parts[0] ?? "");
  const entry: ListEntry = { rank, isbn, title, authors };
  const publisher = priced ? parts[parts.length - 3] : undefined;
  if (publisher !== undefined && publisher !== "") entry.publisher = publisher;
  const blurbAt = lines.indexOf(byline);
  const blurb = clean(lines.slice(blurbAt + 1).join(" "));
  if (blurb !== "") entry.description = blurb;
  const stat = /^(New|[1-9][0-9]{0,4})\s*\/\s*([1-9][0-9]{0,4})$/i.exec(
    stats === undefined ? "" : textOf(`<td${stats}`),
  );
  if (stat !== null) {
    if (stat[1] !== undefined && !/^new$/i.test(stat[1])) entry.previousRank = Number(stat[1]);
    entry.weeksOnList = Number(stat[2]);
  }
  return entry;
}

/**
 * Every national list the IndieBound page holds.
 *
 * @param html - The page.
 * @returns The lists; empty when the page holds none.
 */
export function abaLists(html: string): AbaLists {
  const lists = new Map<string, ListEntry[]>();
  const page = html.length > MAX_PAGE_BYTES ? html.slice(0, MAX_PAGE_BYTES) : html;
  for (const table of page.split(/<table\b/i).slice(1)) {
    const end = table.search(/<\/table>/i);
    const body = end < 0 ? table : table.slice(0, end);
    const caption = /<caption[^>]*>([\s\S]*?)<\/caption>/i.exec(body);
    if (caption === null) continue;
    const name = slug(textOf(caption[1] ?? ""));
    if (name === "" || lists.has(name)) continue;
    const entries: ListEntry[] = [];
    for (const row of body.split(/<tr\b/i).slice(1)) {
      const entry = entryOf(row);
      if (entry !== undefined) entries.push(entry);
    }
    lists.set(name, ranked(entries));
  }
  const out: AbaLists = { lists };
  const time = /<time\b[^>]*datetime="([^"]{10,40})"/i.exec(page);
  const date = listDate(time?.[1]);
  if (date !== undefined) out.listDate = date;
  return out;
}
