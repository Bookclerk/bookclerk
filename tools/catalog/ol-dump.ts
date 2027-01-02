// Open Library dump lines to catalog records
// (docs/adr/global-catalog.md#open-library-import).
//
// A dump line is five tab-separated fields: type, key, revision,
// last_modified and the record's JSON. The dump is untrusted input, so this
// parser is sans-IO (one line in, one record or a reason out), caps every
// string and list, and keeps only the fields the catalog uses.

import { normalize, type Identifier, type Scheme } from "./identifiers.ts";

/** Longest line the parser reads, in UTF-16 code units. */
export const MAX_LINE = 1_000_000;

/** Longest kept string, in code units; longer strings are cut at a code point. */
export const MAX_TEXT = 2_000;

/** Most items kept from any list. */
export const MAX_ITEMS = 64;

/**
 * Longest description kept, in code units. A longer one is dropped, never
 * cut: a cut description reads as the publisher's copy but is not.
 */
export const MAX_DESCRIPTION = 8_000;

/** How an edition is published. */
export type MediaKind = "print" | "ebook" | "audio";

/** A binding explicitly named by the source on a print edition. */
export type PrintBinding = "paperback" | "hardcover" | "library";

/** An Open Library edition. */
export interface EditionRecord {
  /** Record type. */
  readonly type: "edition";
  /** Open Library id, such as `OL1M`. */
  readonly olid: string;
  /** Open Library revision. */
  readonly revision: number;
  /** Title, possibly empty. */
  readonly title: string;
  /** Subtitle, when present. */
  readonly subtitle?: string;
  /** Publisher names. */
  readonly publishers: readonly string[];
  /** Publication date as written. */
  readonly publishDate?: string;
  /** Physical format as written. */
  readonly physicalFormat?: string;
  /** Media kind, when the physical format says. */
  readonly media?: MediaKind;
  /** Page count. */
  readonly pages?: number;
  /** Work ids (`OL1W`). */
  readonly works: readonly string[];
  /** Author ids (`OL1A`). */
  readonly authors: readonly string[];
  /** Series statements as written, numbering included (`Discworld ; 12`). */
  readonly series: readonly string[];
  /** Language codes (`eng`). */
  readonly languages: readonly string[];
  /** Open Library cover ids. */
  readonly covers: readonly number[];
  /** Normalized identifiers, its own Open Library id included. */
  readonly identifiers: readonly Identifier[];
  /** Codes of the languages it was translated from, when it is a translation. */
  readonly translatedFrom?: readonly string[];
  /** Description (description()), when it has one. */
  readonly description?: string;
}

/** An Open Library work. */
export interface WorkRecord {
  /** Record type. */
  readonly type: "work";
  /** Open Library id, such as `OL1W`. */
  readonly olid: string;
  /** Open Library revision. */
  readonly revision: number;
  /** Title, possibly empty. */
  readonly title: string;
  /** Author ids (`OL1A`). */
  readonly authors: readonly string[];
  /** Subject headings. */
  readonly subjects: readonly string[];
  /** First public jacket on the work, independent of its editions. */
  readonly coverId?: number;
  /** Description (description()), when it has one. */
  readonly description?: string;
}

/** An Open Library author. */
export interface AuthorRecord {
  /** Record type. */
  readonly type: "author";
  /** Open Library id, such as `OL1A`. */
  readonly olid: string;
  /** Open Library revision. */
  readonly revision: number;
  /** Name, possibly empty. */
  readonly name: string;
  /** Other names the author is known by (pen names, other spellings). */
  readonly alternateNames: readonly string[];
}

/** A merged record pointing at its survivor. */
export interface RedirectRecord {
  /** Record type. */
  readonly type: "redirect";
  /** The retired id. */
  readonly olid: string;
  /** The id it now points at. */
  readonly target: string;
}

/** A deleted record. */
export interface DeleteRecord {
  /** Record type. */
  readonly type: "delete";
  /** The deleted id. */
  readonly olid: string;
}

/** Any record the parser yields. */
export type DumpRecord = EditionRecord | WorkRecord | AuthorRecord | RedirectRecord | DeleteRecord;

/** Why a line was skipped. */
export type SkipReason = "too_long" | "fields" | "type" | "key" | "revision" | "json";

/** Result of parsing one line. */
export type ParseResult =
  | { readonly ok: true; readonly record: DumpRecord }
  | { readonly ok: false; readonly reason: SkipReason };

/** Id letter each key path carries. */
const PATH_LETTER: Readonly<Record<string, string>> = { books: "M", works: "W", authors: "A" };

/** Dump types the catalog reads, by the key prefix each must carry. */
const TYPE_PREFIX: ReadonlyMap<string, string> = new Map([
  ["/type/edition", "/books/"],
  ["/type/work", "/works/"],
  ["/type/author", "/authors/"],
  ["/type/redirect", ""],
  ["/type/delete", ""],
]);

/**
 * Cuts a string to MAX_TEXT code units without splitting a surrogate pair,
 * and trims it.
 *
 * @param value - Untrusted value.
 * @returns The text, or undefined when the value is not a non-empty string.
 */
export function text(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  let s = value.trim();
  if (s.length > MAX_TEXT) {
    let end = MAX_TEXT;
    const last = s.charCodeAt(end - 1);
    if (last >= 0xd800 && last <= 0xdbff) end -= 1;
    s = s.slice(0, end).trimEnd();
  }
  return s === "" ? undefined : s;
}

/**
 * A description as plain text: Open Library stores either a string or a
 * `{"type": "/type/text", "value": ...}` object. Line breaks become `\n`,
 * other control characters are dropped, and runs of blank lines fold to
 * one.
 *
 * @param value - Untrusted value.
 * @returns The text, or undefined when there is none or it is longer than
 *   MAX_DESCRIPTION.
 */
export function description(value: unknown): string | undefined {
  const raw =
    typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as { value?: unknown }).value
      : value;
  if (typeof raw !== "string" || raw.length > MAX_DESCRIPTION * 2) return undefined;
  const s = raw
    .replace(/\r\n?/g, "\n")
    .replace(CONTROL, "")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return s === "" || s.length > MAX_DESCRIPTION ? undefined : s;
}

/** Control characters a description drops: all but tab and line feed. */
const CONTROL = new RegExp("[\\u0000-\\u0008\\u000b-\\u001f\\u007f]", "g");

/**
 * Up to MAX_ITEMS items of a list, each mapped and the failures dropped.
 *
 * @param value - Untrusted value.
 * @param map - Maps one item, undefined to drop it.
 * @returns The kept items, without duplicates.
 */
export function list<T>(value: unknown, map: (item: unknown) => T | undefined): T[] {
  if (!Array.isArray(value)) return [];
  const out: T[] = [];
  for (const item of value) {
    const mapped = map(item);
    if (mapped !== undefined && !out.includes(mapped)) out.push(mapped);
    if (out.length >= MAX_ITEMS) break;
  }
  return out;
}

/** Open Library id pattern for each id letter. */
const OLID_PATTERN: Readonly<Record<"M" | "W" | "A", RegExp>> = {
  M: /^OL[1-9]\d{0,9}M$/,
  W: /^OL[1-9]\d{0,9}W$/,
  A: /^OL[1-9]\d{0,9}A$/,
};

/**
 * An Open Library id from a `{"key": "/authors/OL1A"}` reference or a bare key.
 *
 * @param value - Untrusted value.
 * @param prefix - Path prefix the key must carry.
 * @param suffix - Id letter the key must end with.
 * @returns The bare id, or undefined.
 */
function ref(value: unknown, prefix: string, suffix: "M" | "W" | "A"): string | undefined {
  const key =
    typeof value === "object" && value !== null && "key" in value
      ? (value as { key: unknown }).key
      : value;
  if (typeof key !== "string") return undefined;
  const m = /^\/(books|works|authors|languages)\/([A-Za-z0-9]{1,16})$/.exec(key);
  if (m === null || `/${m[1]}/` !== prefix) return undefined;
  const id = m[2] ?? "";
  if (prefix === "/languages/") return /^[a-z]{3}$/.test(id) ? id : undefined;
  return OLID_PATTERN[suffix].test(id) ? id : undefined;
}

/**
 * Recognize one binding at a time. A mixed label such as "Hardcover /
 * paperback" does not establish a binding for any of the edition's ISBNs.
 *
 * @param format - Open Library's physical format.
 * @returns The single binding the label names, when clear.
 */
export function printBinding(format: string | undefined): PrintBinding | undefined {
  if (!format) return undefined;
  const label = format
    .trim()
    .toLowerCase()
    .replace(/[\s-]+/g, " ");
  if (/^(?:(?:mass market|trade|perfect) )?paperback$|^soft ?(?:cover|back)$/.test(label))
    return "paperback";
  if (/^hard ?(?:cover|back)$/.test(label)) return "hardcover";
  if (/^(?:school (?:&|and) )?library (?:binding|bound)$|^pre ?bound$/.test(label))
    return "library";
  return undefined;
}

/**
 * Media kind from Open Library's free-text physical format.
 *
 * @param format - The physical format.
 * @returns The kind, or undefined when the format does not say.
 */
export function mediaKind(format: string | undefined): MediaKind | undefined {
  if (format === undefined) return undefined;
  // A CD-ROM is software or an ebook, not audio; it says nothing certain.
  if (/cd-?rom/i.test(format)) return undefined;
  if (/audio|\bcd\b|cassette|mp3|audible|sound ?recording/i.test(format)) return "audio";
  if (/e-?book|electronic|kindle|epub|pdf|online|digital/i.test(format)) return "ebook";
  if (
    printBinding(format) ||
    /paperback|hardcover|hardback|book|mass market|board|library binding|spiral|leather|print|pamphlet/i.test(
      format,
    )
  ) {
    return "print";
  }
  return undefined;
}

/**
 * Identifiers of an edition, normalized: its own Open Library id, then its
 * isbn_13, isbn_10, oclc_numbers and lccn fields, then the other sites' ids
 * OTHER_IDENTIFIERS reads from its identifiers field.
 *
 * @param json - The edition's JSON object.
 * @param olid - Its Open Library id.
 * @returns The identifiers, without duplicates.
 */
function editionIdentifiers(json: Record<string, unknown>, olid: string): Identifier[] {
  const out: Identifier[] = [{ scheme: "olid", value: olid }];
  const add = (scheme: Scheme, values: unknown): void => {
    for (const raw of list(values, text)) {
      if (out.length >= MAX_ITEMS) return;
      const id = normalize(scheme, raw);
      if (id !== undefined && !out.some((o) => o.scheme === id.scheme && o.value === id.value))
        out.push(id);
    }
  };
  add("isbn", json["isbn_13"]);
  add("isbn", json["isbn_10"]);
  add("oclc", json["oclc_numbers"]);
  add("lccn", json["lccn"]);
  const ids = json["identifiers"];
  if (typeof ids === "object" && ids !== null) {
    for (const [scheme, field] of OTHER_IDENTIFIERS)
      if (Object.hasOwn(ids, field)) add(scheme, (ids as Record<string, unknown>)[field]);
  }
  return out;
}

/** Schemes read from an edition's identifiers field, with Open Library's name for each. */
const OTHER_IDENTIFIERS: readonly (readonly [Scheme, string])[] = [
  ["asin", "amazon"],
  ["librivox", "librivox"],
  ["gutenberg", "project_gutenberg"],
  ["goodreads", "goodreads"],
  ["librarything", "librarything"],
];

/**
 * A record's description field, for spreading into the record.
 *
 * @param json - The record's JSON.
 * @returns `{description}` when it has one, else nothing.
 */
function withDescription(json: Record<string, unknown>): { description?: string } {
  const d = description(json["description"]);
  return d === undefined ? {} : { description: d };
}

/**
 * Whether a text is a real day written `YYYY-MM-DD`.
 *
 * @param text - The text.
 * @returns True when it is.
 */
export function isDay(text: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(text)) return false;
  const time = Date.parse(`${text}T00:00:00Z`);
  return !Number.isNaN(time) && new Date(time).toISOString().startsWith(text);
}

/** A dump's last_modified field: a day and mostly a UTC time without a zone. */
const MODIFIED = /^(\d{4}-\d{2}-\d{2})(?:T(?:[01]\d|2[0-3]):[0-5]\d(?::[0-5]\d(?:\.\d+)?)?)?$/;

/**
 * Whether a dump line's record changed on or after a day, told from its
 * last_modified field alone, so an unchanged record's JSON is never parsed.
 *
 * @param line - One line without its newline.
 * @param since - The day, as `YYYY-MM-DD` in UTC.
 * @returns False only for a line whose field is a time before that day; a
 *   line whose field cannot be read counts as changed.
 */
export function changedSince(line: string, since: string): boolean {
  let start = 0;
  for (let tab = 0; tab < 3; tab++) {
    start = line.indexOf("\t", start) + 1;
    if (start === 0) return true;
  }
  const end = line.indexOf("\t", start);
  const modified = line.slice(start, end < 0 ? undefined : end);
  // Both start with a date written alike, so text order is time order.
  if (modified >= since) return true;
  const day = MODIFIED.exec(modified)?.[1];
  return day === undefined || !isDay(day);
}

/**
 * Parses one dump line.
 *
 * @param line - One line without its newline.
 * @returns The record, or why the line was skipped.
 */
export function parseDumpLine(line: string): ParseResult {
  if (line.length > MAX_LINE) return { ok: false, reason: "too_long" };
  const fields = line.split("\t");
  if (fields.length !== 5) return { ok: false, reason: "fields" };
  const [type = "", key = "", revisionText = "", , body = ""] = fields;
  const prefix = TYPE_PREFIX.get(type);
  if (prefix === undefined) return { ok: false, reason: "type" };
  const keyMatch = /^\/(books|works|authors)\/(OL[1-9]\d{0,9}([MWA]))$/.exec(key);
  if (keyMatch === null || (prefix !== "" && `/${keyMatch[1]}/` !== prefix))
    return { ok: false, reason: "key" };
  // The id's letter must match its path: books are M, works W, authors A.
  if (PATH_LETTER[keyMatch[1] ?? ""] !== keyMatch[3]) return { ok: false, reason: "key" };
  const olid = keyMatch[2] ?? "";
  if (!/^[1-9]\d{0,8}$/.test(revisionText)) return { ok: false, reason: "revision" };
  const revision = Number(revisionText);
  let parsed: unknown;
  try {
    parsed = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed))
    return { ok: false, reason: "json" };
  const json = parsed as Record<string, unknown>;
  switch (type) {
    case "/type/delete":
      return { ok: true, record: { type: "delete", olid } };
    case "/type/redirect": {
      const target = ref(json["location"], `/${keyMatch[1]}/`, olid.slice(-1) as "M" | "W" | "A");
      if (target === undefined || target === olid) return { ok: false, reason: "json" };
      return { ok: true, record: { type: "redirect", olid, target } };
    }
    case "/type/author":
      return {
        ok: true,
        record: {
          type: "author",
          olid,
          revision,
          name: text(json["name"]) ?? "",
          alternateNames: list(json["alternate_names"], text),
        },
      };
    case "/type/work": {
      const coverId = list(json["covers"], (value) =>
        typeof value === "number" && Number.isInteger(value) && value > 0 && value <= 2147483647
          ? value
          : undefined,
      )[0];
      return {
        ok: true,
        record: {
          type: "work",
          olid,
          revision,
          title: text(json["title"]) ?? "",
          authors: list(json["authors"], (a) =>
            typeof a === "object" && a !== null
              ? ref((a as { author?: unknown }).author, "/authors/", "A")
              : undefined,
          ),
          subjects: list(json["subjects"], text),
          ...(coverId === undefined ? {} : { coverId }),
          ...withDescription(json),
        },
      };
    }
    default: {
      const subtitle = text(json["subtitle"]);
      const publishDate = text(json["publish_date"]);
      const physicalFormat = text(json["physical_format"]);
      const media = mediaKind(physicalFormat);
      const translatedFrom = list(json["translated_from"], (l) => ref(l, "/languages/", "M"));
      const pagesValue = json["number_of_pages"];
      const pages =
        Number.isInteger(pagesValue) &&
        (pagesValue as number) > 0 &&
        (pagesValue as number) < 100_000
          ? (pagesValue as number)
          : undefined;
      return {
        ok: true,
        record: {
          type: "edition",
          olid,
          revision,
          title: text(json["title"]) ?? "",
          ...(subtitle === undefined ? {} : { subtitle }),
          publishers: list(json["publishers"], text),
          ...(publishDate === undefined ? {} : { publishDate }),
          ...(physicalFormat === undefined ? {} : { physicalFormat }),
          ...(media === undefined ? {} : { media }),
          ...(pages === undefined ? {} : { pages }),
          works: list(json["works"], (w) => ref(w, "/works/", "W")),
          authors: list(json["authors"], (a) => ref(a, "/authors/", "A")),
          series: list(json["series"], text),
          languages: list(json["languages"], (l) => ref(l, "/languages/", "M")),
          covers: list(json["covers"], (c) =>
            Number.isInteger(c) && (c as number) > 0 ? (c as number) : undefined,
          ),
          identifiers: editionIdentifiers(json, olid),
          ...(translatedFrom.length === 0 ? {} : { translatedFrom }),
          ...withDescription(json),
        },
      };
    }
  }
}
