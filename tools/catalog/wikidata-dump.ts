// Wikidata dump lines to catalog facts
// (docs/adr/global-catalog.md#wikidata-import).
//
// The JSON dump is one array with an entity per line: `[`, then lines of
// `{...},`, the last without its comma, then `]`. The dump is untrusted
// input, so this parser is sans-IO (one line in, one entity or a reason
// out), caps every string and list, and keeps only the statements the
// catalog uses. Deprecated statements are dropped.
//
// A full pass reads the dump twice. The first keeps book items: those with
// an ISBN (P212, P957), an Open Library edition or work id (P648) or a
// Project Gutenberg number (P2034).
// mayBeBook rejects every other line by a plain text check before any JSON
// is parsed. The second keeps the people, series, genres and awards they link to,
// found by entityIdHint without parsing either, and everyone with a
// LibriVox number (mayBeLibrivoxPerson).

import { normalize, type Identifier } from "./identifiers.ts";
import type { MediaKind } from "./ol-dump.ts";
import { list, MAX_ITEMS, text } from "./ol-dump.ts";

/** Longest line the parser reads, in UTF-16 code units. */
export const MAX_ENTITY_LINE = 2_000_000;

/** Properties that make an item a book. */
export const BOOK_PROPERTIES = ["P648", "P212", "P957", "P2034"] as const;

/** A link to a series, with the item's place in it. */
export interface SeriesLink {
  /** The series' Wikidata id (`Q8337`). */
  readonly qid: string;
  /** Its place as written (P1545 `series ordinal`), such as `3` or `2.5`. */
  readonly ordinal?: string;
}

/** The facts the catalog keeps from one Wikidata entity. */
export interface WikidataEntity {
  /** Its Wikidata id (`Q42`). */
  readonly qid: string;
  /** English label, else the multilingual one. */
  readonly label?: string;
  /** Title of its English Wikipedia article. */
  readonly wikipedia?: string;
  /** Classes it is an instance of (P31). */
  readonly instanceOf: readonly string[];
  /** Normalized identifiers: Open Library ids (P648) and ISBN-13s (P212, P957). */
  readonly identifiers: readonly Identifier[];
  /** Authors (P50). */
  readonly authors: readonly string[];
  /** Series it belongs to (P179), with its place in each. */
  readonly series: readonly SeriesLink[];
  /** Genres (P136). */
  readonly genres: readonly string[];
  /** Awards received (P166). */
  readonly awards: readonly string[];
  /** First publication date (P577), as precise as Wikidata knows it: `1954`, `1954-07` or `1954-07-29`. */
  readonly published?: string;
  /** VIAF ids (P214). */
  readonly viaf: readonly string[];
  /** ISNIs (P213), as 16 characters without spaces. */
  readonly isni: readonly string[];
  /** Names a person publishes under (P742 `pseudonym`), as written. */
  readonly pseudonyms: readonly string[];
  /**
   * How an edition is published (P437 `distribution format`), when every
   * format it names that FORMATS knows agrees.
   */
  readonly format?: MediaKind;
  /** Page count (P1104), when it has one positive count under 100,000. */
  readonly pages?: number;
  /** Languages it is written in (P407); a work's own is its original language. */
  readonly languages?: readonly string[];
  /** Translators (P655). */
  readonly translators?: readonly string[];
  /** The work an edition or translation is of (P629), when it names one. */
  readonly editionOf?: string;
  /** Set when P629 names several works, so none in particular. */
  readonly editionOfSeveral?: true;
  /** Its numbers on other book sites (EXTERNAL_IDS), when it has any. */
  readonly external?: readonly ExternalId[];
}

/**
 * Wikidata's properties for other sites' ids, by the name the catalog gives
 * each: books' first, then people's. A site's ids for editions, works and
 * people are numbered apart, so each has a name of its own.
 */
export const EXTERNAL_IDS = {
  gutenberg: "P2034",
  goodreads: "P2969",
  goodreadsWork: "P8383",
  librarything: "P1085",
  gutenbergAuthor: "P1938",
  goodreadsAuthor: "P2963",
  librarythingAuthor: "P7400",
  librivoxAuthor: "P1899",
  librivoxReader: "P14217",
} as const;

/** One kind of id on another site. */
export type ExternalScheme = keyof typeof EXTERNAL_IDS;

/** An id on another site, as [kind, value]. */
export type ExternalId = readonly [ExternalScheme, string];

/** Most ids kept of one kind: an entity with more says little about any. */
export const MAX_EXTERNAL = 8;

/**
 * The properties whose ids belong to one edition, not to every edition of
 * the work.
 */
export const EDITION_EXTERNAL: ReadonlySet<ExternalScheme> = new Set(["gutenberg", "goodreads"]);

/**
 * Wikidata's distribution formats (P437) that say how an edition is
 * published; the others (a DVD, "digital distribution") say nothing the
 * catalog uses.
 */
export const FORMATS: ReadonlyMap<string, MediaKind> = new Map([
  ["Q193934", "print"], // paperback
  ["Q193955", "print"], // hardcover
  ["Q11396303", "print"], // printed book
  ["Q990683", "print"], // softcover
  ["Q1261026", "print"], // printed matter
  ["Q1009641", "print"], // bunkobon
  ["Q241996", "print"], // tankobon
  ["Q11502500", "print"], // shinsho
  ["Q17994250", "print"], // pocket edition
  ["Q571", "print"], // book
  ["Q128093", "ebook"], // ebook
  ["Q139660346", "ebook"], // ebook download
  ["Q139660326", "ebook"], // ebook streaming
  ["Q42332", "ebook"], // PDF
  ["Q27996279", "ebook"], // MOBI
  ["Q5715270", "ebook"], // Kindle File Format
  ["Q81986407", "ebook"], // e-book file format
  ["Q106833", "audio"], // audiobook
  ["Q136785430", "audio"], // eAudiobook
  ["Q139660428", "audio"], // audiobook streaming
  ["Q139660410", "audio"], // audiobook download
  ["Q1121020", "audio"], // Compact Disc Digital Audio
  ["Q34467", "audio"], // compact disc
  ["Q11294186", "audio"], // cassette
]);

/** Why a line was skipped. */
export type WikidataSkip = "bracket" | "too_long" | "json" | "type" | "id";

/** Result of parsing one line. */
export type WikidataParse =
  | { readonly ok: true; readonly entity: WikidataEntity }
  | { readonly ok: false; readonly reason: WikidataSkip };

/** A Wikidata item id. */
const QID = /^Q[1-9]\d{0,11}$/;

/**
 * Whether a line can hold a book item: it names one of BOOK_PROPERTIES as
 * a key. A plain text check, so it may pass lines that are not books; it
 * never rejects one that is.
 *
 * @param line - A dump line.
 * @returns False when the line cannot be a book item.
 */
export function mayBeBook(line: string): boolean {
  return BOOK_PROPERTIES.some((p) => line.includes(`"${p}"`));
}

/**
 * Whether a line can hold a person LibriVox numbers as an author or a
 * reader: the second pass keeps them whether or not a book links to them,
 * since they tie LibriVox's people to the catalog's
 * (librivox-records.ts). A plain text check, like mayBeBook.
 *
 * @param line - A dump line.
 * @returns False when the line cannot be such a person.
 */
export function mayBeLibrivoxPerson(line: string): boolean {
  return (
    line.includes(`"${EXTERNAL_IDS.librivoxAuthor}"`) ||
    line.includes(`"${EXTERNAL_IDS.librivoxReader}"`)
  );
}

/**
 * The entity id of a dump line without parsing it, when the line starts
 * the way Wikidata writes items (`{"type":"item","id":"Q42",`).
 *
 * @param line - A dump line.
 * @returns The id, or undefined when the line does not start that way
 *   (then only parseEntityLine can tell).
 */
export function entityIdHint(line: string): string | undefined {
  const m = /^\{"type":"item","id":"(Q[1-9]\d{0,11})"/.exec(line);
  return m?.[1];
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
 * The statements of one property that are not deprecated and have a value.
 *
 * @param claims - The entity's claims.
 * @param property - The property.
 * @returns Each statement's data value and qualifiers.
 */
function statements(
  claims: Record<string, unknown>,
  property: string,
): { value: unknown; qualifiers: Record<string, unknown> }[] {
  const raw = Object.hasOwn(claims, property) ? claims[property] : undefined;
  if (!Array.isArray(raw)) return [];
  const out: { value: unknown; qualifiers: Record<string, unknown> }[] = [];
  for (const s of raw) {
    if (!isObject(s) || s["rank"] === "deprecated") continue;
    const snak = s["mainsnak"];
    if (!isObject(snak) || snak["snaktype"] !== "value") continue;
    const data = snak["datavalue"];
    if (!isObject(data)) continue;
    out.push({
      value: data["value"],
      qualifiers: isObject(s["qualifiers"]) ? s["qualifiers"] : {},
    });
    // Enough to fill any list; the rest are never kept.
    if (out.length >= MAX_ITEMS * 4) break;
  }
  return out;
}

/**
 * An item id from an item data value.
 *
 * @param value - Untrusted data value.
 * @returns The id, or undefined.
 */
function itemId(value: unknown): string | undefined {
  if (!isObject(value)) return undefined;
  const id = value["id"];
  return typeof id === "string" && QID.test(id) ? id : undefined;
}

/**
 * The date of a time data value, as precise as it says (year, month or
 * day), for years 1 to 9999 of the Gregorian calendar.
 *
 * @param value - Untrusted data value.
 * @returns `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, or undefined.
 */
function dateValue(value: unknown): string | undefined {
  if (!isObject(value)) return undefined;
  const { time, precision, calendarmodel } = value;
  if (typeof time !== "string" || typeof precision !== "number") return undefined;
  if (calendarmodel !== undefined && calendarmodel !== "http://www.wikidata.org/entity/Q1985727")
    return undefined;
  const m = /^\+0*(\d{1,4})-(\d{2})-(\d{2})T/.exec(time);
  if (m === null) return undefined;
  const year = Number(m[1]);
  if (year < 1) return undefined;
  const y = String(year).padStart(4, "0");
  const month = Number(m[2]);
  const day = Number(m[3]);
  if (precision === 9) return y;
  if (precision === 10 && month >= 1 && month <= 12) return `${y}-${m[2]}`;
  if (precision >= 11 && month >= 1 && month <= 12 && day >= 1 && day <= 31)
    return `${y}-${m[2]}-${m[3]}`;
  return precision > 9 ? y : undefined;
}

/**
 * A whole positive quantity under 100,000, as a page count is written
 * (`{"amount": "+612", "unit": "1"}`).
 *
 * @param value - Untrusted data value.
 * @returns The number, or undefined.
 */
function quantityValue(value: unknown): number | undefined {
  if (!isObject(value)) return undefined;
  const { amount } = value;
  if (typeof amount !== "string" || !/^\+?[1-9]\d{0,4}$/.test(amount)) return undefined;
  return Number(amount);
}

/**
 * A VIAF id: up to 22 digits.
 *
 * @param value - Untrusted data value.
 * @returns The id, or undefined.
 */
function viafValue(value: unknown): string | undefined {
  return typeof value === "string" && /^[1-9]\d{0,21}$/.test(value) ? value : undefined;
}

/**
 * An ISNI: 15 digits and a check character, spaces dropped.
 *
 * @param value - Untrusted data value.
 * @returns The 16 characters, or undefined.
 */
function isniValue(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 32) return undefined;
  const s = value.replaceAll(" ", "");
  return /^\d{15}[\dX]$/.test(s) ? s : undefined;
}

/**
 * An id on another site: a number of up to nine digits, or for a
 * LibraryThing author the name in their page's address (`tolkienjrr`).
 *
 * @param scheme - The kind of id.
 * @param value - Untrusted data value.
 * @returns The id, or undefined.
 */
function externalValue(scheme: ExternalScheme, value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  if (scheme === "librarythingAuthor")
    return /^[a-z0-9][a-z0-9-]{0,63}$/.test(value) ? value : undefined;
  return /^[1-9]\d{0,8}$/.test(value) ? value : undefined;
}

/**
 * A label in English, else the multilingual one.
 *
 * @param labels - Untrusted labels map.
 * @returns The label, or undefined.
 */
function label(labels: unknown): string | undefined {
  if (!isObject(labels)) return undefined;
  for (const lang of ["en", "mul"]) {
    const entry = Object.hasOwn(labels, lang) ? labels[lang] : undefined;
    if (isObject(entry)) {
      const value = text(entry["value"]);
      if (value !== undefined) return value;
    }
  }
  return undefined;
}

/**
 * Parses one dump line.
 *
 * @param line - The line, with or without its trailing comma.
 * @returns The entity's facts, or why the line was skipped: `bracket` for
 *   the array's own lines, `type` for anything but an item.
 */
export function parseEntityLine(line: string): WikidataParse {
  const trimmed = line.trim();
  if (trimmed === "[" || trimmed === "]" || trimmed === "") return { ok: false, reason: "bracket" };
  if (trimmed.length > MAX_ENTITY_LINE) return { ok: false, reason: "too_long" };
  const body = trimmed.endsWith(",") ? trimmed.slice(0, -1) : trimmed;
  let v: unknown;
  try {
    v = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (!isObject(v) || v["type"] !== "item") return { ok: false, reason: "type" };
  const qid = v["id"];
  if (typeof qid !== "string" || !QID.test(qid)) return { ok: false, reason: "id" };
  const claims = isObject(v["claims"]) ? v["claims"] : {};
  const values = (p: string): unknown[] => statements(claims, p).map((s) => s.value);

  // Normalized to strings first, so repeats collapse before the cap counts them.
  const identifiers: Identifier[] = [
    ...list(values("P648"), (x) =>
      typeof x === "string" ? normalize("olid", x)?.value : undefined,
    ).map((value): Identifier => ({ scheme: "olid", value })),
    ...list([...values("P212"), ...values("P957")], (x) =>
      typeof x === "string" ? normalize("isbn", x)?.value : undefined,
    ).map((value): Identifier => ({ scheme: "isbn", value })),
  ];

  const series: SeriesLink[] = [];
  for (const s of statements(claims, "P179")) {
    const id = itemId(s.value);
    if (id === undefined || series.some((x) => x.qid === id)) continue;
    const ordinals = statementsOf(s.qualifiers["P1545"]);
    const ordinal = ordinals.map((q) => text(q)).find((o) => o !== undefined && o.length <= 16);
    series.push(ordinal === undefined ? { qid: id } : { qid: id, ordinal });
    if (series.length >= MAX_ITEMS) break;
  }

  const sitelinks = v["sitelinks"];
  const enwiki =
    isObject(sitelinks) && Object.hasOwn(sitelinks, "enwiki") ? sitelinks["enwiki"] : undefined;
  const wikipedia = isObject(enwiki) ? text(enwiki["title"]) : undefined;
  const name = label(v["labels"]);
  const published = values("P577")
    .map(dateValue)
    .filter((d): d is string => d !== undefined)
    .sort()[0];

  const formats = new Set(
    list(values("P437"), itemId)
      .map((id) => FORMATS.get(id))
      .filter((f): f is MediaKind => f !== undefined),
  );
  const format = formats.size === 1 ? [...formats][0] : undefined;
  const pageCounts = new Set(
    values("P1104")
      .map(quantityValue)
      .filter((n) => n !== undefined),
  );
  const pages = pageCounts.size === 1 ? [...pageCounts][0] : undefined;

  const languages = list(values("P407"), itemId);
  const translators = list(values("P655"), itemId);
  // An item of several works (an omnibus) is an edition of none in particular.
  const works = list(values("P629"), itemId);
  const editionOf = works.length === 1 ? works[0] : undefined;
  const external: ExternalId[] = [];
  for (const [scheme, property] of Object.entries(EXTERNAL_IDS) as [ExternalScheme, string][])
    for (const id of list(values(property), (x) => externalValue(scheme, x)).slice(0, MAX_EXTERNAL))
      external.push([scheme, id]);

  const entity: WikidataEntity = {
    qid,
    ...(name === undefined ? {} : { label: name }),
    ...(wikipedia === undefined ? {} : { wikipedia }),
    instanceOf: list(values("P31"), itemId),
    identifiers,
    authors: list(values("P50"), itemId),
    series,
    genres: list(values("P136"), itemId),
    awards: list(values("P166"), itemId),
    ...(published === undefined ? {} : { published }),
    viaf: list(values("P214"), viafValue),
    isni: list(values("P213"), isniValue),
    pseudonyms: list(values("P742"), text),
    ...(format === undefined ? {} : { format }),
    ...(pages === undefined ? {} : { pages }),
    ...(languages.length === 0 ? {} : { languages }),
    ...(translators.length === 0 ? {} : { translators }),
    ...(editionOf === undefined ? {} : { editionOf }),
    ...(works.length > 1 ? { editionOfSeveral: true } : {}),
    ...(external.length === 0 ? {} : { external }),
  };
  return { ok: true, entity };
}

/**
 * The data values of a qualifier's snaks.
 *
 * @param snaks - Untrusted qualifier list.
 * @returns Each snak's value, at most four.
 */
function statementsOf(snaks: unknown): unknown[] {
  if (!Array.isArray(snaks)) return [];
  const out: unknown[] = [];
  for (const snak of snaks.slice(0, 4)) {
    if (!isObject(snak) || snak["snaktype"] !== "value") continue;
    const data = snak["datavalue"];
    if (isObject(data)) out.push(data["value"]);
  }
  return out;
}

/**
 * Parses a line of the first pass: a book item (see isBook). Lines mayBeBook rejects are skipped unparsed, so
 * an item whose property keys are spelled with JSON escapes (Wikidata
 * never writes them so) is not a book here.
 *
 * @param line - A dump line.
 * @returns The book, or undefined for any other line.
 */
export function parseBookLine(line: string): WikidataEntity | undefined {
  if (!mayBeBook(line)) return undefined;
  const parsed = parseEntityLine(line);
  return parsed.ok && isBook(parsed.entity) ? parsed.entity : undefined;
}

/**
 * Whether an entity is a book: it carries an ISBN, an Open Library
 * edition or work id (an author's id makes a person, not a book) or a
 * Project Gutenberg number.
 *
 * @param entity - A parsed entity.
 * @returns True for a book.
 */
export function isBook(entity: WikidataEntity): boolean {
  return (
    entity.identifiers.some((i) => i.scheme === "isbn" || !i.value.endsWith("A")) ||
    (entity.external ?? []).some(([scheme]) => scheme === "gutenberg")
  );
}

/**
 * The people, series, genres, awards and languages a book links to, and
 * the work it is an edition of, which the second pass keeps for their
 * labels (and people for their authority ids).
 *
 * @param entity - A book entity.
 * @returns Their ids, without duplicates.
 */
export function linkedIds(entity: WikidataEntity): string[] {
  return [
    ...new Set([
      ...entity.authors,
      ...entity.series.map((s) => s.qid),
      ...entity.genres,
      ...entity.awards,
      ...(entity.languages ?? []),
      ...(entity.translators ?? []),
      ...(entity.editionOf === undefined ? [] : [entity.editionOf]),
    ]),
  ];
}
