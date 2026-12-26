// LibriVox's catalog feed to books
// (docs/adr/global-catalog.md#librivox-import).
//
// LibriVox publishes its finished recordings through a public JSON feed,
// read in pages (scripts/fetch-librivox.ts). The feed is untrusted input,
// so this parser is sans-IO (one page's text in, books out), caps every
// string and list, and keeps only the facts the catalog uses. The
// descriptions are left out: volunteers write them or copy them from
// elsewhere (often Wikipedia), and the feed states no licence for them.

import { normalizeNumber } from "./identifiers.ts";
import { text } from "./ol-dump.ts";

/** Books asked for in one request: the most LibriVox's feed answers. */
export const PAGE_BOOKS = 500;

/** The file that marks a folder of pages as the whole catalog. */
export const COMPLETE_FILE = "complete.json";

/** Longest page read, in UTF-16 code units. */
export const MAX_PAGE_TEXT = 128 * 1024 * 1024;

/** Most sections kept of a book; one with more is a fault, and is skipped. */
export const MAX_SECTIONS = 5_000;

/** Most readers kept of one section. */
export const MAX_SECTION_READERS = 64;

/** Most authors, translators or genres kept of a book. */
export const MAX_CREDITS = 64;

/** Longest a recording or a section may be, in seconds: 1,000 hours. */
export const MAX_SECONDS = 3_600_000;

/** A person LibriVox credits. */
export interface LibrivoxPerson {
  /**
   * LibriVox's number for them. Authors (translators included) and readers
   * are numbered separately, so the same number names two people.
   */
  readonly id: string;
  /** Their name as one text, first name first. */
  readonly name: string;
}

/** An author or translator. */
export interface LibrivoxAuthor extends LibrivoxPerson {
  /** Year of birth as written, when it is a year. */
  readonly born?: string;
  /** Year of death as written, when it is a year. */
  readonly died?: string;
}

/** One section (an MP3 file) of a recording, in order. */
export interface LibrivoxSection {
  /** Its title, possibly empty. */
  readonly title: string;
  /** Its length in seconds; 0 when LibriVox gives none. */
  readonly seconds: number;
  /** Its readers. */
  readonly readers: readonly LibrivoxPerson[];
}

/** A finished LibriVox recording. */
export interface LibrivoxBook {
  /** LibriVox's book number (the `librivox` identifier). */
  readonly id: string;
  /** The title, with the leading article the feed drops put back. */
  readonly title: string;
  /** Which recording of the text this is, when LibriVox has several. */
  readonly version?: number;
  /** Whether it is read by a cast. */
  readonly dramatic: boolean;
  /** The language's English name, such as `German`. */
  readonly language?: string;
  /** Year the text was published, not the recording. */
  readonly textYear?: string;
  /** Project Gutenberg's number for the text it was read from. */
  readonly gutenberg?: string;
  /** Authors. */
  readonly authors: readonly LibrivoxAuthor[];
  /** Translators. */
  readonly translators: readonly LibrivoxAuthor[];
  /** Genre names. */
  readonly genres: readonly string[];
  /** Length in seconds, always positive. */
  readonly seconds: number;
  /** Its sections, in order. */
  readonly sections: readonly LibrivoxSection[];
  /** The Internet Archive item that holds its files. */
  readonly archive?: string;
}

/** One page of the feed. */
export interface LibrivoxPage {
  /** Its finished recordings. */
  readonly books: readonly LibrivoxBook[];
  /** Entries left out: still being recorded, or malformed. */
  readonly skipped: number;
}

/**
 * Address of one page of the feed.
 *
 * @param offset - Books before it.
 * @returns The URL.
 */
export function librivoxPageUrl(offset: number): string {
  return `https://librivox.org/api/feed/audiobooks?format=json&extended=1&limit=${PAGE_BOOKS}&offset=${offset}`;
}

/**
 * Name of the file a page is kept in.
 *
 * @param offset - Books before it.
 * @returns `page-<offset>.json.gz`, padded so names sort in page order.
 */
export function pageFileName(offset: number): string {
  return `page-${String(offset).padStart(6, "0")}.json.gz`;
}

/**
 * Whether a value is a plain object.
 *
 * @param v - Untrusted value.
 * @returns True for an object that is not an array or null.
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * A list's items of one kind, up to a cap; the rest are left out.
 *
 * @param value - Untrusted value.
 * @param max - Most items kept.
 * @param map - Reads one item, undefined to drop it.
 * @returns The kept items, in order.
 */
function items<T>(value: unknown, max: number, map: (item: unknown) => T | undefined): T[] {
  const out: T[] = [];
  if (!Array.isArray(value)) return out;
  for (const item of value) {
    if (out.length >= max) break;
    const mapped = map(item);
    if (mapped !== undefined) out.push(mapped);
  }
  return out;
}

/**
 * People once each, by their number.
 *
 * @param people - The people.
 * @returns The first of each number, in order.
 */
function distinct<T extends LibrivoxPerson>(people: readonly T[]): T[] {
  const seen = new Set<string>();
  return people.filter((p) => !seen.has(p.id) && seen.add(p.id));
}

/** Names that stand for nobody in particular. */
const NOBODY = /^(various|unknown|anonymous|multiple authors)$/i;

/** A year of a life as LibriVox writes it: `1770`, `c. 620 BCE`. */
const LIFE_YEAR = /^(?:c\. ?)?\d{1,4}(?: BCE)?$/;

/**
 * An author or translator.
 *
 * @param value - Untrusted value.
 * @returns The person, or undefined when malformed or a stand-in such as
 *   `Various`.
 */
function author(value: unknown): LibrivoxAuthor | undefined {
  if (!isObject(value)) return undefined;
  const id = typeof value["id"] === "string" ? normalizeNumber(value["id"]) : undefined;
  const name = text(
    [text(value["first_name"]), text(value["last_name"])].filter((p) => p !== undefined).join(" "),
  );
  if (id === undefined || name === undefined || NOBODY.test(name)) return undefined;
  const year = (v: unknown): string | undefined => {
    const s = text(v);
    return s !== undefined && LIFE_YEAR.test(s) ? s : undefined;
  };
  const born = year(value["dob"]);
  const died = year(value["dod"]);
  return {
    id,
    name,
    ...(born === undefined ? {} : { born }),
    ...(died === undefined ? {} : { died }),
  };
}

/**
 * A section's reader.
 *
 * @param value - Untrusted value.
 * @returns The reader, or undefined when LibriVox names none.
 */
function reader(value: unknown): LibrivoxPerson | undefined {
  if (!isObject(value) || typeof value["reader_id"] !== "string") return undefined;
  const id = normalizeNumber(value["reader_id"]);
  const name = text(value["display_name"]);
  return id === undefined || name === undefined ? undefined : { id, name };
}

/**
 * A length in whole seconds, as a number or its digits.
 *
 * @param value - Untrusted value.
 * @returns The length, or 0 when there is none or it is not a length.
 */
function seconds(value: unknown): number {
  const n =
    typeof value === "string" && /^\d{1,7}$/.test(value.trim()) ? Number(value.trim()) : value;
  return typeof n === "number" && Number.isInteger(n) && n > 0 && n <= MAX_SECONDS ? n : 0;
}

/**
 * Project Gutenberg's number for the text at an address.
 *
 * @param url - The address, as a volunteer pasted it.
 * @returns The number, or undefined for any other address.
 */
export function gutenbergNumber(url: string): string | undefined {
  const m =
    /^\s*https?:\/\/(?:www\.)?gutenberg\.org\/(?:etext|ebooks?|files|cache\/epub)\/0*(\d{1,9})(?:[/#?.]|\s*$)/i.exec(
      url,
    );
  return m === null ? undefined : normalizeNumber(m[1] ?? "");
}

/** A mark at the end of a title: which recording this is, that a cast reads it, or both. */
const MARK =
  /\s*\((?:(?:version|ver\.?|v\.?) ?(\d{1,3})(?:(?:,| -)? (dramatic reading))?|(dramatic reading))\)$/i;

/** Leading articles LibriVox's feed drops from titles. */
const ARTICLES: ReadonlySet<string> = new Set(
  "the a an der die das ein eine le la les un une il lo i gli uno una el los las unos unas o os as um uma de het een en ett et".split(
    " ",
  ),
);

/**
 * Puts back the leading article the feed drops from a title, which the
 * address of the book's page keeps (`/the-count-of-monte-cristo-by-…`).
 *
 * @param title - The title as the feed gives it.
 * @param page - The address of the book's page.
 * @returns The title, with its article when the address shows one.
 */
export function restoreArticle(title: string, page: string): string {
  const slug = /^https?:\/\/(?:www\.)?librivox\.org\/([a-z0-9-]{1,300})\/?$/.exec(page)?.[1];
  const first = /^[A-Za-z0-9]+/.exec(title)?.[0]?.toLowerCase();
  if (slug === undefined || first === undefined) return title;
  const [article, second] = slug.split("-");
  // A title that starts with an article of its own has lost none.
  if (article === undefined || !ARTICLES.has(article) || article === first || second !== first)
    return title;
  return `${article.charAt(0).toUpperCase()}${article.slice(1)} ${title}`;
}

/**
 * One entry of the feed.
 *
 * @param value - Untrusted value.
 * @returns The recording, or undefined when it is malformed or not
 *   finished (LibriVox lists those with no length or no page).
 */
function book(value: unknown): LibrivoxBook | undefined {
  if (!isObject(value)) return undefined;
  const id = typeof value["id"] === "string" ? normalizeNumber(value["id"]) : undefined;
  const page = text(value["url_librivox"]);
  const length = seconds(value["totaltimesecs"]);
  let title = text(value["title"]);
  if (id === undefined || title === undefined || page === undefined || length === 0)
    return undefined;
  let version: number | undefined;
  let dramatic = false;
  for (let m = MARK.exec(title); m !== null && m.index > 0; m = MARK.exec(title)) {
    if (m[2] !== undefined || m[3] !== undefined) dramatic = true;
    if (m[1] !== undefined) version ??= Number(m[1]);
    title = title.slice(0, m.index);
  }
  if (Array.isArray(value["sections"]) && value["sections"].length > MAX_SECTIONS) return undefined;
  const sections = items(value["sections"], MAX_SECTIONS, (s): LibrivoxSection | undefined =>
    isObject(s)
      ? {
          title: text(s["title"]) ?? "",
          seconds: seconds(s["playtime"]),
          readers: distinct(items(s["readers"], MAX_SECTION_READERS, reader)),
        }
      : undefined,
  );
  const language = text(value["language"]);
  const year = text(value["copyright_year"]);
  const gutenberg = gutenbergNumber(text(value["url_text_source"]) ?? "");
  const archive = /^https?:\/\/(?:www\.)?archive\.org\/details\/([A-Za-z0-9._-]{1,100})\/?$/.exec(
    text(value["url_iarchive"]) ?? "",
  )?.[1];
  return {
    id,
    title: restoreArticle(title, page),
    ...(version === undefined ? {} : { version }),
    dramatic,
    ...(language === undefined ? {} : { language }),
    ...(year !== undefined && /^[1-9]\d{2,3}$/.test(year) ? { textYear: year } : {}),
    ...(gutenberg === undefined ? {} : { gutenberg }),
    authors: distinct(items(value["authors"], MAX_CREDITS, author)),
    translators: distinct(items(value["translators"], MAX_CREDITS, author)),
    genres: [
      ...new Set(
        items(value["genres"], MAX_CREDITS, (g) => (isObject(g) ? text(g["name"]) : undefined)),
      ),
    ],
    seconds: length,
    sections,
    ...(archive === undefined ? {} : { archive }),
  };
}

/**
 * Parses one page of the feed.
 *
 * @param raw - The page as LibriVox sent it.
 * @returns Its recordings and how many entries were left out, or undefined
 *   when the text is not a page of books.
 */
export function parseLibrivoxPage(raw: string): LibrivoxPage | undefined {
  if (raw.length > MAX_PAGE_TEXT) return undefined;
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return undefined;
  }
  if (!isObject(v) || !Array.isArray(v["books"]) || v["books"].length > PAGE_BOOKS)
    return undefined;
  const books: LibrivoxBook[] = [];
  for (const entry of v["books"]) {
    const parsed = book(entry);
    if (parsed !== undefined) books.push(parsed);
  }
  return { books, skipped: v["books"].length - books.length };
}
