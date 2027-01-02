// What Bookclerk's own Workers read from the catalog through a service
// binding (docs/adr/global-catalog.md#reads-by-our-own-workers): books as
// one person would name them, by typed title, by a pasted identifier or by
// catalog id. The Discord bot is the first caller.
//
// The text comes from whoever typed it, so it goes through the same sans-IO
// parsers as the public routes (name-request.ts, identifiers.ts, ids.ts).
// It is used for the one call and never logged.

import {
  compareBytes,
  indexKey,
  levelOf,
  normalize,
  normalizeIsbn,
  rowCode,
  type Identifier,
} from "./identifiers.ts";
import { WORK_SAMPLE as PER_WORK } from "./work-editions.ts";
import { lookupIdentifiers } from "./claim-files.ts";
import { bookDisplay, type BookDisplay } from "./book-display.ts";
import { formatId, parseId, type CatalogId } from "./ids.ts";
import { comparedLanguage, fieldLanguage } from "./languages.ts";
import { workTitleKey } from "./librivox-records.ts";
import { MAX_PREFIX, parseNameRequest } from "./name-request.ts";
import type { NameFile } from "./name-files.ts";
import { seriesPart } from "./names.ts";
import { keyPrefix } from "./parquet-index.ts";
import {
  recordKey,
  type EditionData,
  type PersonData,
  type RecordAnswer,
  type WorkData,
} from "./records.ts";
import {
  lookupNames,
  readRecord,
  type BlockReader,
  type FooterCache,
  type Manifest,
} from "./storage.ts";

/** Most suggestions one call returns: what Discord shows under a command option. */
export const MAX_SUGGESTIONS = 25;

/** Suggestions returned when the call does not say. */
export const DEFAULT_SUGGESTIONS = 10;

/** Most books one call reads by id. */
export const MAX_BOOKS = 25;

/** Most authors named for one book. */
export const MAX_AUTHORS = 4;

/** Editions read side by side when an identifier has many. */
const EDITIONS_AT_ONCE = 25;

/** Share this many edition reads across all the works in a reply. */
const EDITION_BUDGET = 30;
/** Part of the single-work window set aside for an optional edition page. */
const PRIORITY_MS = 950;
/** A cold page can borrow time from edition reads while the first choice is in flight. */
const COLD_PRIORITY_MS = 2000;
/** Maximum distinct print ISBNs sent for comparison, including the representative. */
const PRINT_ISBNS = 6;
/** Maximum distinct ISBNs per digital format for a store lookup, including the representative. */
const DIGITAL_ISBNS = 3;

/** Titles read for each suggestion asked for, since copies of one book fold together. */
const TITLES_PER_SUGGESTION = 2;

/**
 * Longest suggestions wait for optional printed titles and authors, in
 * milliseconds. Leave most of the typing budget for the title index.
 */
export const AUTHORS_MS = 100;

/** A book as a list shows it. */
export interface BookLine {
  /** The work's catalog id. */
  readonly id: string;
  /** Its title. */
  readonly title: string;
  /** Its authors' names, at most MAX_AUTHORS; empty when none is known. */
  readonly authors: readonly string[];
}

/** A book with what the catalog knows to say about it. */
export interface Book extends BookLine {
  /** Public Open Library cover of a confirmed edition. */
  readonly coverId?: number;
  /** At most one representative per confirmed format, keeping its identifiers together. */
  readonly editions?: readonly {
    readonly format: "audio" | "ebook" | "print";
    /** Publisher, publication date, length and language of this specific edition. */
    readonly imprint?: string;
    readonly asin?: string;
    readonly isbn?: string;
  }[];
  /** When there are alternatives, up to six print ISBNs in preference order. */
  readonly printIsbns?: readonly string[];
  /** Up to three audiobook ISBNs for store searches, never aliases for the selected ASIN. */
  readonly audioIsbns?: readonly string[];
  /** Up to three compatible electronic editions of this work. */
  readonly ebookIsbns?: readonly string[];
  /** A confirmed edition without a media type. Its ISBN is for search alone. */
  readonly unspecified?: { readonly isbn: string; readonly imprint: string };
  /** Narrators credited on the chosen audio edition. */
  readonly narrators?: readonly string[];
  /** Duration of that recording. */
  readonly minutes?: number;
  /** Its description as plain text, when one is known. */
  readonly description?: string;
  /** Its genres and subjects, the best source's first. */
  readonly genres: readonly string[];
  /** The same record's labels and series for readers. */
  readonly display: BookDisplay;
  /** The series it is in, with its place as written. */
  readonly series: readonly { readonly name: string; readonly place?: string }[];
  /** When it was first published, as written, when known. */
  readonly published?: string;
  /**
   * Whether the catalog knows an audio edition. False says none is known,
   * never that none exists.
   */
  readonly audio: boolean;
  /**
   * An ASIN of one of its audio editions, when one is known: of the same
   * edition as `isbn` where one has both. An edition's language is not known
   * here, so it can be a translation's.
   */
  readonly asin?: string;
  /** An ISBN of one of its audio editions, likewise. */
  readonly isbn?: string;
}

/**
 * What a call answers: its value; `not_loaded` while no generation is
 * published; or `invalid` for text or ids that could name nothing.
 */
export type BookReply<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly reason: "not_loaded" | "invalid" };

/** The live files a read uses. */
export interface BookFiles {
  /** The live manifest. */
  readonly manifest: Manifest;
  /** Other sources' record files (storage.ts lookupRecords). */
  readonly layers: readonly (readonly NameFile[])[];
  /** The contributed identifier index files (claim-files.ts); none when omitted. */
  readonly contributed?: readonly NameFile[];
  /** Reads file blocks. */
  readonly readBlock: BlockReader;
  /** A bounded sample selected across all editions of a large work. */
  readonly priority?: (work: CatalogId) => Promise<readonly string[]>;
  /** Optional public work jackets for the live snapshot. */
  readonly cover?: (id: CatalogId) => Promise<number | undefined>;
  /** Footer cache. */
  readonly footers: FooterCache;
}

/** Look up one record across the same layers for early and batched reads. */
function catalogRecord(id: CatalogId, files: BookFiles): Promise<RecordAnswer | undefined> {
  return readRecord(
    recordKey(id.bytes),
    files.manifest,
    files.readBlock,
    files.footers,
    files.layers,
  );
}

/**
 * The records with the given ids, each read by its whole id. They are read
 * side by side, so a list of books waits for its slowest read and not for
 * their sum.
 *
 * @param ids - Catalog ids.
 * @param files - The live files.
 * @param options - Optional notification and deadline for partial results.
 * @returns The records found, by the id's text form.
 */
async function recordsById(
  ids: readonly CatalogId[],
  files: BookFiles,
  options: {
    /** Called as each record arrives. */
    onRecord?: (id: string, record: RecordAnswer, key: CatalogId) => void;
    /** Reuse reads launched during work selection, including failures. */
    started?: ReadonlyMap<string, Promise<RecordAnswer | undefined>>;
    /** Allow partial answers after this many milliseconds or individual read failures. */
    wait?: number;
  } = {},
): Promise<Map<string, RecordAnswer>> {
  const wanted = new Map(ids.map((id) => [formatId(id), id]));
  const found = new Map<string, RecordAnswer>();
  let closed = false;
  const reads = [...wanted].map(async ([text, id]) => {
    const record = await (options.started?.get(text) ?? catalogRecord(id, files));
    // The key does not say what kind of record it is; the id does.
    if (closed || record?.id !== text) return;
    found.set(text, record);
    options.onRecord?.(text, record, id);
  });
  if (options.wait !== undefined) {
    await inTime(Promise.allSettled(reads), options.wait);
    // Late reads cannot change this snapshot or launch more work through onRecord.
    closed = true;
    return found;
  }
  await Promise.all(reads);
  return found;
}

/**
 * A work record's own data.
 *
 * @param record - A record, if one was found.
 * @returns The data of a work with a title, else undefined.
 */
function workData(record: RecordAnswer | undefined): WorkData | undefined {
  if (record?.type !== "work" || record.data === undefined) return undefined;
  const data = record.data as WorkData;
  return data.title === "" ? undefined : data;
}

/**
 * Names the authors of some works.
 *
 * @param works - The works' data.
 * @param files - The live files.
 * @returns Each author's name by catalog id; an author without a name is
 *   left out.
 */
async function authorNames(
  works: readonly WorkData[],
  files: BookFiles,
): Promise<Map<string, string>> {
  const ids = new Set(works.flatMap((w) => w.authors.slice(0, MAX_AUTHORS)));
  const people = await recordsById(
    [...ids].flatMap((id) => parseId(id) ?? []),
    files,
  );
  const names = new Map<string, string>();
  for (const [id, record] of people) {
    if (record.type !== "person" || record.data === undefined) continue;
    const { name } = record.data as PersonData;
    if (name !== "") names.set(id, name);
  }
  return names;
}

/**
 * A work as a list shows it.
 *
 * @param id - The work's catalog id.
 * @param data - The work's data.
 * @param names - Author names by id.
 * @returns The line.
 */
function bookLine(id: string, data: WorkData, names: ReadonlyMap<string, string>): BookLine {
  return {
    id,
    title: data.title,
    authors: data.authors.slice(0, MAX_AUTHORS).flatMap((a) => names.get(a) ?? []),
  };
}

/**
 * Titles that start with the typed text, with their authors. Works that
 * read the same (title and authors) are offered once. When the authors
 * take longer than `patience` to read or cannot be read, return titles alone.
 *
 * @param text - The text typed so far.
 * @param limit - Most suggestions wanted, held within 1 to MAX_SUGGESTIONS.
 * @param files - The live files.
 * @param patience - Longest wait for authors, in milliseconds.
 * @returns The suggestions in title order, or `invalid` when the text has
 *   nothing to match by.
 */
export async function suggestBooks(
  text: string,
  limit: number,
  files: BookFiles,
  patience: number = AUTHORS_MS,
): Promise<BookReply<BookLine[]>> {
  const most = Number.isInteger(limit)
    ? Math.min(Math.max(limit, 1), MAX_SUGGESTIONS)
    : DEFAULT_SUGGESTIONS;
  const parsed = parseNameRequest(
    JSON.stringify({
      prefix: text,
      kind: "title",
      limit: Math.min(most * TITLES_PER_SUGGESTION, MAX_SUGGESTIONS),
    }),
  );
  if (!parsed.ok) return { ok: false, reason: "invalid" };
  const entries = await lookupNames(parsed.request, files.manifest, files.readBlock, files.footers);
  const titles = new Map<string, { cid: CatalogId; title: string }>();
  for (const { cid, name, key } of entries) {
    const id: CatalogId = { kind: "work", bytes: cid };
    // A name that is its own key is stored once, as the key.
    titles.set(formatId(id), { cid: id, title: name === "" ? key : name });
  }
  const cids = [...titles.values()].map((t) => t.cid);
  // The index has a title in lower case; its record has it as printed.
  const printed = new Map<string, string>();
  const lines =
    (await inTime(
      withAuthors(cids, files, Date.now() + patience, (id, title) => printed.set(id, title)).catch(
        () => undefined,
      ),
      patience,
    )) ??
    [...titles].map(([id, { title }]): BookLine => {
      return { id, title: printed.get(id) ?? title, authors: [] };
    });
  const distinct = new Map<string, BookLine>();
  for (const line of lines) {
    const reads = JSON.stringify([line.title.toLowerCase(), line.authors]);
    if (!distinct.has(reads)) distinct.set(reads, line);
  }
  return { ok: true, value: [...distinct.values()].slice(0, most) };
}

/**
 * A promise's value, unless it takes too long.
 *
 * @param work - The promise.
 * @param patience - Longest wait, in milliseconds.
 * @returns The value, or undefined past that; a failure that comes first
 *   is thrown.
 */
export function inTime<T>(work: Promise<T>, patience: number): Promise<T | undefined> {
  return new Promise<T | undefined>((resolve, reject) => {
    const timer = setTimeout(() => resolve(undefined), patience);
    // Both outcomes are handled, so a failure past the time is dropped.
    work.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

/**
 * Works as a list shows them, with their authors.
 *
 * @param ids - The works' ids.
 * @param files - The live files.
 * @param deadline - Time in milliseconds past which no new author reads may start.
 * @param onTitle - Told each title as its record is read, before the
 *   other records and the authors are.
 * @returns A line for each work with a titled record, or undefined past the deadline.
 */
async function withAuthors(
  ids: readonly CatalogId[],
  files: BookFiles,
  deadline: number,
  onTitle: (id: string, title: string) => void,
): Promise<BookLine[] | undefined> {
  const records = await recordsById(ids, files, {
    onRecord: (id, record) => {
      const data = workData(record);
      if (data !== undefined) onTitle(id, data.title);
    },
  });
  if (Date.now() >= deadline) return undefined;
  const works = ids.map(formatId).flatMap((id) => {
    const data = workData(records.get(id));
    return data === undefined ? [] : [{ id, data }];
  });
  const names = await authorNames(
    works.map((w) => w.data),
    files,
  );
  return works.map(({ id, data }) => bookLine(id, data, names));
}

/**
 * The works an identifier's editions are of.
 *
 * @param identifier - A normalized identifier.
 * @param files - The live files.
 * @returns The works' ids, without repeats.
 */
async function worksOf(identifier: Identifier, files: BookFiles): Promise<CatalogId[]> {
  const key = await indexKey(identifier);
  const kind = levelOf(identifier);
  const code = rowCode(identifier);
  const rows = await lookupIdentifiers(
    [keyPrefix(key)],
    files.manifest,
    [files.contributed ?? []],
    files.readBlock,
    files.footers,
  );
  const ids = [...rows.values()]
    .flat()
    .filter((r) => compareBytes(r.key, key) === 0 && r.scheme === code)
    .map((r): CatalogId => ({ kind, bytes: r.cid }));
  return kind === "work" ? ids : editionWorks(ids, files);
}

/**
 * The works some editions are of.
 *
 * @param editions - The editions' ids.
 * @param files - The live files.
 * @returns The works' ids, without repeats.
 */
async function editionWorks(
  editions: readonly CatalogId[],
  files: BookFiles,
): Promise<CatalogId[]> {
  const works = new Map<string, CatalogId>();
  // Publishers reuse ISBNs, and nothing caps how many editions share one.
  for (let at = 0; at < editions.length; at += EDITIONS_AT_ONCE) {
    const records = await recordsById(editions.slice(at, at + EDITIONS_AT_ONCE), files);
    for (const record of records.values()) {
      if (record.type !== "edition" || record.data === undefined) continue;
      const { work } = record.data as EditionData;
      const id = work === undefined ? undefined : parseId(work);
      if (id !== undefined) works.set(formatId(id), id);
    }
  }
  return [...works.values()];
}

/**
 * The books a pasted ISBN, ASIN or catalog id names.
 *
 * @param text - What was pasted.
 * @param files - The live files.
 * @param purpose - A series probe needs only one work and already has its author names.
 * @param until - Series probe deadline after loading manifests.
 * @returns The books, usually one and empty when the catalog has none, or
 *   `invalid` when the text is no such identifier.
 */
export async function findBooks(
  text: string,
  files: BookFiles,
  purpose?: "series",
  until?: number,
): Promise<BookReply<Book[]>> {
  const trimmed = text.trim();
  if (trimmed.length > MAX_PREFIX) return { ok: false, reason: "invalid" };
  const id = parseId(trimmed);
  if (purpose === "series") {
    if (id?.kind !== "work") return { ok: false, reason: "invalid" };
    return { ok: true, value: await readBooks([id], files, false, true, 0, until) };
  }
  let works: CatalogId[];
  if (id?.kind === "work") works = [id];
  else if (id?.kind === "edition") works = await editionWorks([id], files);
  else {
    // An ISBN-10 is also shaped like an ASIN; its check digit says which it is.
    const identifier = normalize("isbn", trimmed) ?? normalize("asin", trimmed);
    if (identifier === undefined) return { ok: false, reason: "invalid" };
    works = await worksOf(identifier, files);
  }
  return { ok: true, value: await readBooks(works.slice(0, MAX_BOOKS), files) };
}

/**
 * Books by catalog id.
 *
 * @param ids - Work ids in text form, at most MAX_BOOKS.
 * @param files - The live files.
 * @param list - Only supply display facts, skipping names for ranked lists.
 * @param purpose - A recommendation or a confirmed series can allow longer for the same edition sample.
 * @param until - An earlier read deadline in Unix milliseconds, when needed.
 * @returns The books found, in the order asked for, or `invalid` when an
 *   id is not a work's or there are too many.
 */
export async function getBooks(
  ids: readonly string[],
  files: BookFiles,
  list = false,
  purpose?: "recommend" | "series",
  until?: number,
): Promise<BookReply<Book[]>> {
  if (ids.length > MAX_BOOKS) return { ok: false, reason: "invalid" };
  const works: CatalogId[] = [];
  for (const text of ids) {
    const id = parseId(text);
    if (id?.kind !== "work") return { ok: false, reason: "invalid" };
    works.push(id);
  }
  // Up to 3 s for works and 7 s for editions. A late batch
  // shares its remaining time across both phases, including jackets.
  const extended = list && (purpose === "recommend" || purpose === "series");
  const editionWait = !list ? 4500 : extended ? 7000 : 3200;
  const deadline = extended ? until : undefined;
  return { ok: true, value: await readBooks(works, files, true, list, editionWait, deadline) };
}

/**
 * An ASIN and an ISBN of a work's audio editions: those of the first edition
 * that has both, since two editions can be two recordings, else the first of
 * each.
 *
 * @param record - The work's record.
 * @returns Those that are known.
 */
function audioIdentifiers(record: RecordAnswer): Pick<Book, "asin" | "isbn"> {
  const editions = (record.audio ?? []).map(({ identifiers }) => {
    const first = (scheme: string) => identifiers.find(([kind]) => kind === scheme)?.[1];
    return { asin: first("asin"), isbn: first("isbn") };
  });
  const whole = editions.find(({ asin, isbn }) => asin !== undefined && isbn !== undefined);
  const { asin, isbn } = whole ?? {
    asin: editions.find((edition) => edition.asin !== undefined)?.asin,
    isbn: editions.find((edition) => edition.isbn !== undefined)?.isbn,
  };
  return { ...(asin === undefined ? {} : { asin }), ...(isbn === undefined ? {} : { isbn }) };
}

/**
 * Read a bounded sample of editions, including the most useful audio link.
 * A single detail may spend more reads. A list spends at most 30 in total.
 */
function editionKeys(
  work: RecordAnswer,
  limit: number,
  hints: readonly string[] = [],
): CatalogId[] {
  const audio = work.audio ?? [];
  const preferred = audio.find((a) => a.identifiers.some(([k]) => k === "asin")) ?? audio[0];
  const linked = work.editions ?? [];
  const first = preferred ? [preferred.id] : linked.slice(0, 1);
  const ids = [
    ...new Set([
      ...first,
      ...hints.slice(0, limit - 1).filter((k) => linked.includes(k)),
      ...linked,
    ]),
  ];
  return ids.slice(0, limit).flatMap((value) => {
    const id = parseId(value);
    return id?.kind === "edition" ? [id] : [];
  });
}

/** Readable language names for the bot's English interface. */
const LANGUAGES = new Intl.DisplayNames("en", { type: "language", fallback: "none" });

/**
 * Prefer a work's original language, or use the languages of editions
 * bearing its title. No reader language or locale is implied by this choice.
 *
 * @param record - Work whose confirmed links are being read.
 * @param title - Work title as displayed.
 * @param keys - Sample of the work's edition IDs.
 * @param records - Editions whose reads completed in time.
 * @returns Editions in preference order, with conflicting translations last.
 */
function orderedEditions(
  record: RecordAnswer,
  title: string,
  keys: readonly CatalogId[],
  records: ReadonlyMap<string, RecordAnswer>,
) {
  const wanted = workTitleKey(title);
  const editions = keys.flatMap((key) => {
    const entry = records.get(formatId(key));
    if (entry?.type !== "edition" || !entry.data) return [];
    const ed = entry.data as EditionData;
    if (ed.work !== record.id) return [];
    const tag = (entry.resolved?.language?.value ?? ed.languages?.[0])
      ?.split("-")[0]
      ?.toLowerCase();
    const language =
      tag && /^[a-z]{2,3}$/.test(tag) && comparedLanguage(tag) ? LANGUAGES.of(tag) : undefined;
    const code = language ? fieldLanguage(language) : undefined;
    const same =
      wanted !== undefined &&
      workTitleKey(entry.resolved?.title?.value ?? ed.title ?? "") === wanted;
    const translated = !!(ed.translatedFrom?.length || ed.translators?.length);
    return [{ entry, ed, language, code, same, translated }];
  });
  const labels =
    record.wikidata && "languages" in record.wikidata ? record.wikidata.languages : undefined;
  const original = new Set(labels?.flatMap(({ label }) => fieldLanguage(label ?? "") ?? []));
  const matching = editions.filter((e) => e.same && !e.translated);
  if (!original.size) {
    for (const edition of matching) if (edition.code) original.add(edition.code);
  }
  return editions
    .map((e) => {
      const sameLanguage = e.code !== undefined && original.has(e.code);
      // A translation may still establish a format. Its cover, store ID and
      // series number should not stand in for those of the displayed edition.
      const conflict =
        (e.code !== undefined && original.size > 0 && !sameLanguage) ||
        (e.translated && !e.same) ||
        (matching.length > 0 && !sameLanguage && (!e.same || e.translated));
      const priority = conflict ? 0 : e.same ? 2 : 1;
      return { ...e, priority };
    })
    .sort((a, b) => b.priority - a.priority);
}

/**
 * Keep publication facts on their own format.
 *
 * @param entry - One edition record.
 * @param data - Its validated edition metadata.
 * @param language - Display name of the edition's language.
 * @param audio - Audio catalog rows often use a placeholder page count.
 * @returns A short imprint for the selected format, when available.
 */
function imprintOf(
  entry: RecordAnswer,
  data: EditionData,
  language: string | undefined,
  audio: boolean,
): string {
  const facts = entry.resolved;
  const pages = audio ? undefined : (facts?.pages?.value ?? data.pages);
  return [
    facts?.publisher?.value ?? data.publishers?.[0],
    facts?.published?.value ?? data.published,
    pages && pages > 0 ? String(pages) + (pages === 1 ? " page" : " pages") : undefined,
    language,
    facts?.abridged === undefined ? undefined : facts.abridged.value ? "Abridged" : "Unabridged",
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Only accept an explicit number and series name together in a publisher subtitle. */
function subtitleNumber(text: string) {
  const match =
    /^(?:book|volume) ([1-9][0-9]{0,2}|i{1,3}|iv|vi{0,3}|ix|x) of (?:the )?(.{1,90} (?:saga|series|trilogy|quartet|cycle))$/i.exec(
      text.trim(),
    );
  if (!match) return undefined;
  const digits = match[1]!.toUpperCase();
  const numeral = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"].indexOf(digits);
  return { name: match[2]!, place: numeral < 0 ? digits : String(numeral + 1) };
}

/**
 * A series statement can include two numbered lines in one field, such
 * as "Imprint -- 46; Series #3". Only the second name owns the final number.
 *
 * @param entry - The edition stating the series.
 * @returns Series names with their own positions.
 */
function editionSeries(entry: RecordAnswer): Book["series"] {
  return (
    entry.resolved?.series?.map(({ value: { name, place } }) => {
      const split = name.lastIndexOf(";");
      if (place && split >= 0 && seriesPart(name.slice(0, split))?.position)
        name = name.slice(split + 1).trim() || name;
      return { name, ...(place ? { place } : {}) };
    }) ?? []
  );
}

/** Match the same series name without merging a trilogy with its publisher or a wider saga. */
function seriesKey(name: string) {
  return name.normalize("NFKC").trim().toLowerCase().replaceAll(/\s+/gu, " ");
}

/** Preserve the work's spelling, order and any positions already supplied. */
function workSeries(record: RecordAnswer): Book["series"] {
  return (
    record.resolved?.series?.map(({ value }) => ({
      name: value.name,
      ...(value.place === undefined ? {} : { place: value.place }),
    })) ?? []
  );
}

/** Distinct, checked ISBN-13s belonging to one edition, in source order. */
function editionIsbns(identifiers: readonly [string, string][]): string[] {
  const isbns = new Set<string>();
  for (const [scheme, value] of identifiers) {
    if (scheme !== "isbn" && scheme !== "isbn13") continue;
    const isbn = normalizeIsbn(value);
    if (isbn) isbns.add(isbn);
  }
  return [...isbns];
}

/**
 * Compare digital editions only when the selected edition itself has an ISBN.
 * A missing language can coexist with one known language, as when a CD and
 * a download share a title. Never assume which translation the reader wants.
 *
 * @param primary - The selected edition's ISBN, if known.
 * @param candidates - Distinct ISBNs of confirmed editions in one format with the full title and their language codes.
 * @param excluded - Identifiers also seen on a conflicting translation.
 * @returns The primary and compatible alternatives, or no list.
 */
function digitalChoices(
  primary: string | undefined,
  candidates: ReadonlyMap<string, string | undefined>,
  excluded: ReadonlySet<string>,
): string[] {
  if (!primary || !candidates.has(primary) || excluded.has(primary)) return [];
  const language = candidates.get(primary);
  if (!language && new Set([...candidates.values()].filter(Boolean)).size > 1) return [];
  const choices = [primary];
  for (const [isbn, other] of candidates) {
    if (isbn === primary || excluded.has(isbn) || (language && other && language !== other))
      continue;
    choices.push(isbn);
    if (choices.length === DIGITAL_ISBNS) break;
  }
  return choices;
}

/** A print ISBN and the evidence from its own edition. */
interface PrintChoice {
  /** Normalized ISBN-13, including its check digit. */
  readonly isbn: string;
  /** Language of this ISBN when the catalog establishes it. */
  readonly code: string | undefined;
  /** Source edition supplying the publication details. */
  readonly edition: EditionData;
  /** Display imprint for that edition alone. */
  readonly imprint: string;
  /** Existing title and language match rank. */
  readonly priority: number;
}

/**
 * Keep ambiguous ISBNs behind confirmed paperbacks. Older catalog imports
 * kept the publisher but omitted the binding, so deprioritize specialist
 * library binders without asserting that a particular copy is library bound.
 *
 * @param choices - Eligible print ISBNs from the existing edition sample.
 * @returns The representative first, then distinct store lookup candidates.
 */
function printChoices(choices: PrintChoice[]): PrintChoice[] {
  const other = new Set(
    choices
      .filter(({ edition }) => edition.binding && edition.binding !== "paperback")
      .map(({ isbn }) => isbn),
  );
  const rank = ({ edition, isbn }: PrintChoice) => {
    if (edition.binding === "paperback" && !other.has(isbn)) return 1;
    if (edition.binding === "library") return -1;
    if (
      !edition.binding &&
      edition.publishers?.some((publisher) =>
        /^(?:turtleback|perma[ -]?bound|bound to stay bound)\b/i.test(publisher),
      )
    )
      return -1;
    return 0;
  };
  choices.sort((a, b) => b.priority - a.priority || rank(b) - rank(a));
  const unique = new Map<string, PrintChoice>();
  // Binding comparisons are meaningful only within a language. If the
  // preferred edition is undetermined, avoid mixing multiple translations.
  const codes = new Set(choices.map((choice) => choice.code).filter(Boolean));
  const language = choices[0]?.code;
  for (const choice of choices) {
    if (choice.code && (language ? choice.code !== language : codes.size > 1)) continue;
    if (!unique.has(choice.isbn)) unique.set(choice.isbn, choice);
    if (unique.size === PRINT_ISBNS) break;
  }
  return [...unique.values()];
}

/**
 * Use only confirmed edition links, never a title match or a possible edition.
 * The legacy ASIN and ISBN can describe two different audio editions. Keep
 * separate representatives so clients never send that pair as a single offer.
 */
function presentation(
  record: RecordAnswer,
  title: string,
  keys: readonly CatalogId[],
  data: ReadonlyMap<string, RecordAnswer>,
) {
  type Edition = NonNullable<Book["editions"]>[number];
  const formats = new Map<Edition["format"], Edition>();
  const put = (format: Edition["format"], pairs: readonly [string, string][], imprint?: string) => {
    const asin = pairs.find(([scheme]) => scheme === "asin")?.[1];
    const isbn = pairs.find(([scheme]) => scheme === "isbn13" || scheme === "isbn")?.[1];
    const old = formats.get(format);
    if (old && (old.isbn || old.asin || (!asin && !isbn))) return false;
    formats.set(format, {
      format,
      ...(imprint ? { imprint } : {}),
      ...(asin ? { asin } : {}),
      ...(isbn ? { isbn } : {}),
    });
    return true;
  };
  let coverId: number | undefined;
  let coverRank = 0;
  let series: Book["series"] = [];
  const positions = new Map<string, string>();
  let blurb: string | undefined;
  let subtitle: string | undefined;
  let numbered: ReturnType<typeof subtitleNumber>;
  let unspecified: Book["unspecified"];
  const print: PrintChoice[] = [];
  const ebooks = new Map<string, string | undefined>();
  const recordings = new Map<string, string | undefined>();
  const fullTitle = title.trim().toLowerCase();
  // A translated edition can reappear under the same ISBN without a language.
  const excluded = new Set<string>();
  let minutes: number | undefined;
  let narrators: string[] | undefined;
  for (const { entry, ed, language, code, translated, priority } of orderedEditions(
    record,
    title,
    keys,
    data,
  )) {
    const link = record.audio?.find((a) => a.id === entry.id);
    const format = entry.resolved?.media?.value ?? ed.media ?? (link ? "audio" : undefined);
    if (!priority) {
      for (const isbn of editionIsbns([...(ed.identifiers ?? []), ...(link?.identifiers ?? [])]))
        excluded.add(isbn);
      if (format && !formats.has(format)) formats.set(format, { format });
      continue;
    }
    const parts = editionSeries(entry);
    for (const part of parts) {
      const key = seriesKey(part.name);
      if (part.place && !positions.has(key)) positions.set(key, part.place);
    }
    if (!series.length || (!series.some((s) => s.place) && parts.some((s) => s.place)))
      series = parts;
    blurb ||= entry.description?.text;
    const label = entry.resolved?.subtitle?.value ?? ed.subtitle;
    if (label) {
      numbered ??= subtitleNumber(label);
      subtitle ||= label;
    }
    if (!format && !unspecified) {
      const isbn = ed.identifiers?.find(
        ([scheme]) => scheme === "isbn" || scheme === "isbn13",
      )?.[1];
      if (isbn && /^97[89][0-9]{10}$/.test(isbn))
        unspecified = { isbn, imprint: imprintOf(entry, ed, language, false) };
    }
    // The first audio listing can be a box photo or a placeholder.
    // Prefer a well-catalogued edition of the same title and language.
    // Multiple identifiers from one source count only once. These
    // references select artwork only, never a different recording.
    const art = ed.covers?.find((id) => Number.isSafeInteger(id) && id > 0);
    if (art) {
      const sources = new Set((ed.identifiers ?? []).map(([key]) => key));
      const corroboration = ["oclc", "lccn", "goodreads", "librarything"].filter((key) =>
        sources.has(key),
      ).length;
      // A paginated ISBN edition is more likely to show the jacket
      // than the retail packaging of a CD set.
      const jacket = (ed.pages ?? 0) > 1 && (sources.has("isbn") || sources.has("isbn13"));
      const rank = priority * 10 + corroboration * 2 + Number(jacket);
      if (rank > coverRank) {
        coverRank = rank;
        coverId = art;
      }
    }
    if (!format) continue;
    const imprint = imprintOf(entry, ed, language, format === "audio");
    if (format === "print") {
      const isbns = editionIsbns(ed.identifiers ?? []);
      for (const isbn of isbns) print.push({ isbn, edition: ed, imprint, priority, code });
      // Preserve the format order and an ASIN-only fallback. Choose the
      // actual print representative after seeing all the binding evidence.
      put(
        "print",
        isbns.length ? [] : (ed.identifiers ?? []).filter(([k]) => k === "asin"),
        imprint,
      );
      continue;
    }
    const identifiers = [...(ed.identifiers ?? []), ...(link?.identifiers ?? [])];
    if (
      !translated &&
      fullTitle &&
      (entry.resolved?.title?.value ?? ed.title ?? "").trim().toLowerCase() === fullTitle
    ) {
      const digital = format === "audio" ? recordings : ebooks;
      for (const isbn of editionIsbns(identifiers)) {
        const seen = digital.get(isbn);
        if (seen && code && seen !== code) excluded.add(isbn);
        digital.set(isbn, seen ?? code);
      }
    }
    if (!put(format, identifiers, imprint) || format !== "audio") continue;
    const seconds = entry.resolved?.seconds?.value ?? ed.recording?.seconds;
    minutes = seconds ? Math.ceil(seconds / 60) : undefined;
    narrators =
      entry.resolved?.narrators?.map((n) => n.value) ?? ed.recording?.narrators.map((n) => n.name);
  }
  const ranked = printChoices(print.filter(({ isbn }) => !excluded.has(isbn)));
  const first = ranked[0];
  if (first) {
    const asin =
      editionIsbns(first.edition.identifiers).length === 1
        ? first.edition.identifiers.find(([scheme]) => scheme === "asin")?.[1]
        : undefined;
    formats.set("print", {
      format: "print",
      isbn: first.isbn,
      ...(asin ? { asin } : {}),
      ...(first.imprint ? { imprint: first.imprint } : {}),
    });
  }
  if (!formats.has("audio") && record.audio?.length) {
    const audio =
      record.audio.find((a) => a.identifiers.some(([k]) => k === "asin")) ?? record.audio[0]!;
    put("audio", audio.identifiers);
  }
  const ebookIsbns = digitalChoices(formats.get("ebook")?.isbn, ebooks, excluded);
  const audioIsbns = digitalChoices(formats.get("audio")?.isbn, recordings, excluded);
  if (numbered) {
    const key = seriesKey(numbered.name);
    const matching = positions.get(key);
    const first = matching ? { name: numbered.name, place: matching } : numbered;
    if (!matching) positions.set(key, numbered.place);
    series = [first, ...series.filter((part) => part.place && seriesKey(part.name) !== key)];
  }
  const original = workSeries(record);
  if (original.length) {
    series = original.map((part) => {
      const place = positions.get(seriesKey(part.name));
      return !part.place && place ? { ...part, place } : part;
    });
  }
  const description = blurb || (subtitle && !subtitleNumber(subtitle) ? subtitle : undefined);
  return {
    ...(!record.description?.text && description ? { description } : {}),
    ...(series.length ? { series } : {}),
    ...(formats.size ? { editions: [...formats.values()] } : unspecified ? { unspecified } : {}),
    ...(ranked.length > 1 ? { printIsbns: ranked.map(({ isbn }) => isbn) } : {}),
    ...(ebookIsbns.length > 1 ? { ebookIsbns } : {}),
    ...(audioIsbns.length > 1 ? { audioIsbns } : {}),
    ...(coverId ? { coverId } : {}),
    ...(minutes ? { minutes } : {}),
    ...(narrators?.length ? { narrators: narrators.slice(0, 6) } : {}),
  };
}

/**
 * Reads works as books.
 *
 * @param ids - The works' ids.
 * @param files - The live files.
 * @param details - Include a bounded selection of confirmed editions.
 * @param list - Omit author reads for enrichment of an already named list.
 * @param editionWait - Maximum time for the selected editions after work selection, in milliseconds.
 * @returns The books with a title, in order.
 */
async function readBooks(
  ids: readonly CatalogId[],
  files: BookFiles,
  details = false,
  list = false,
  editionWait = 4500,
  deadline?: number,
): Promise<Book[]> {
  const remaining = (cap: number) =>
    deadline === undefined ? cap : Math.min(cap, Math.max(0, deadline - Date.now()));
  // The single-work probe never loads editions. It uses its own four-second
  // cap, independent of the three-second work phase on a list with editions.
  const workWait = details ? 3000 : 4000;
  if (remaining(workWait) <= 0) return [];
  // Search already supplied the names. Keep partial facts when one remote
  // block stalls instead of stripping metadata from every visible book.
  const jackets = new Map<string, Promise<number | undefined>>();
  let priority: Promise<readonly string[] | undefined> | undefined;
  let editionDeadline = deadline;
  const choices = new Map<string, CatalogId[]>();
  const started = new Map<string, Promise<RecordAnswer | undefined>>();
  const prefetched = new Map<string, RecordAnswer>();
  const records = await recordsById(ids, files, {
    ...(list ? { wait: remaining(workWait) } : {}),
    onRecord: (id, record, work) => {
      if (!details || !workData(record) || remaining(editionWait) <= 0) return;
      // Overlap this single 4 KiB read with edition discovery. A stalled
      // page can never extend the edition deadline or invalidate a result.
      if (files.cover)
        jackets.set(
          id,
          inTime(files.cover(work), remaining(1250)).catch(() => undefined),
        );
      if (files.priority && ids.length === 1 && (record.editions?.length ?? 0) > PER_WORK) {
        // Keep at least half the remaining budget for catalog-order reads.
        // Any time beyond the normal hint allowance comes out of the edition
        // window, with the caller's earlier deadline still taking precedence.
        const wait = Math.min(COLD_PRIORITY_MS, Math.floor(remaining(editionWait) / 2));
        if (wait > 0) {
          editionDeadline = Math.min(deadline ?? Infinity, Date.now() + PRIORITY_MS + editionWait);
          priority = inTime(files.priority(work), wait).catch(() => undefined);
        }
      }
      const keys = editionKeys(record, PER_WORK);
      choices.set(id, keys);
      // The first choice survives any hints, even on a single full detail.
      // A list has at most 25 works and 30 slots, so every first choice fits.
      const first = keys[0];
      if ((!list && !priority) || !first || ids.length > EDITION_BUDGET) return;
      const key = formatId(first);
      if (!started.has(key))
        started.set(
          key,
          catalogRecord(first, files).then(
            (record) => {
              // A late timer may leave no time to collect the remaining editions.
              if (record?.id === key) prefetched.set(key, record);
              return record;
            },
            () => undefined,
          ),
        );
    },
  });
  const works = [...new Set(ids.map(formatId))].flatMap((id) => {
    const record = records.get(id);
    const data = workData(record);
    return record === undefined || data === undefined ? [] : [{ id, record, data }];
  });
  const samples = works.map((): CatalogId[] => []);
  // Fetch authors concurrently with the priority page. The moment it
  // resolves, issue the hinted reads in format order without waiting for
  // either the authors or the guaranteed first edition.
  const readEditions = async () => {
    if (!details) return new Map<string, RecordAnswer>();
    // Hints change only the tail. The first edition may already be in flight.
    if (priority && works[0]) {
      const hints = await priority;
      if (hints?.length) choices.set(works[0].id, editionKeys(works[0].record, PER_WORK, hints));
    }
    // Share the same 30 reads. Reassign unused slots from small works to
    // earlier results with more editions, taking one from each work per round.
    const options = works.map(({ id }) => choices.get(id) ?? []);
    const batch: CatalogId[] = [];
    for (let i = 0; i < PER_WORK && batch.length < EDITION_BUDGET; i++) {
      for (const [index, keys] of options.entries()) {
        const key = keys[i];
        if (key) {
          samples[index]!.push(key);
          batch.push(key);
          if (batch.length === EDITION_BUDGET) break;
        }
      }
    }
    const wait =
      editionDeadline === undefined
        ? editionWait
        : Math.min(editionWait, editionDeadline - Date.now());
    return wait > 0 ? recordsById(batch, files, { wait, started }) : new Map(prefetched);
  };
  const [names, editions] = await Promise.all([
    list
      ? new Map<string, string>()
      : authorNames(
          works.map((w) => w.data),
          files,
        ),
    readEditions(),
  ]);
  return Promise.all(
    works.map(async ({ id, record, data }, index) => {
      const { resolved } = record;
      const facts = details ? presentation(record, data.title, samples[index]!, editions) : {};
      const jacket = facts.coverId ?? (await jackets.get(id));
      const genres = resolved?.genres?.map((g) => g.value) ?? data.subjects;
      const series = facts.series ?? workSeries(record);
      return {
        ...bookLine(id, data, names),
        ...(record.description === undefined ? {} : { description: record.description.text }),
        genres,
        series,
        display: bookDisplay(genres, series),
        ...(resolved?.published === undefined ? {} : { published: resolved.published.value }),
        audio: (record.audio?.length ?? 0) > 0,
        ...audioIdentifiers(record),
        ...facts,
        ...(jacket ? { coverId: jacket } : {}),
      };
    }),
  );
}
