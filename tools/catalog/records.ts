// Catalog records: the data behind each id
// (docs/adr/global-catalog.md#records).
//
// The import writes one entry per record into a third sorted set beside
// the autocomplete sets, keyed by the record's id as 32 lowercase hex
// digits, so the set's files sort by id and a reader finds every record
// under a 20-bit id prefix the same way the identifier index answers a
// 20-bit key prefix. An entry's name column holds the record as JSON; its
// kind is a RECORD_KINDS code.
//
// A work lists its editions with one link entry per edition (keyed by the
// work's id, the edition's id in the entry's id column), because imported
// editions have ids of their own rather than ids in their work's bucket.
//
// Link entries carry LINK_NAME, which sorts after any JSON object, so a
// work's own record comes before its links, and the import keeps at most
// RECORD_LINKS links per work (capLinks), so one work with thousands of
// editions cannot crowd the other records of its prefix out of a bounded
// read.
//
// Fields are capped, and recordJson then holds the whole JSON under
// RECORD_BYTES by shortening its lists, so an entry stays far under
// MAX_ENTRY_TEXT whatever the dump holds. Sans-IO.

import { formatId, type CatalogId, type CatalogKind } from "./ids.ts";
import { kindName, seriesPart, type SeriesPart } from "./names.ts";
import type { AuthorRecord, EditionRecord, MediaKind, WorkRecord } from "./ol-dump.ts";

/** Kind codes of record entries; disjoint from the name kinds' scheme codes. */
export const RECORD_KINDS = {
  edition: 1,
  work: 2,
  person: 3,
  /** A work's link to one of its editions. */
  editionOf: 4,
  /** A work's description, keyed by the work. */
  workDescription: 5,
  /** An edition's description, keyed by the edition. */
  editionDescription: 6,
  /** A work's link to the work it duplicates and was merged into. */
  mergedInto: 7,
  /** A work's link to a duplicate merged into it. */
  merged: 8,
} as const;

/** A record entry's kind code. */
export type RecordKindCode = (typeof RECORD_KINDS)[keyof typeof RECORD_KINDS];

/**
 * Name column of a link entry: "~" sorts after the "{" every record's JSON
 * starts with, so a work's record precedes its links.
 */
export const LINK_NAME = "~";

/** Most link entries (editions) the import keeps for one work. */
export const RECORD_LINKS = 64;

/** Most UTF-8 bytes of one record's JSON. */
export const RECORD_BYTES = 32 * 1024;

/** Longest title, subtitle, name or other text kept in a record, in characters. */
export const RECORD_TEXT = 500;

/** Most items of any list kept in a record. */
export const RECORD_ITEMS = 16;

/** Most works merged into one: a larger group of look-alikes is left alone. */
export const MAX_MERGE = 4;

/** Most authors in a work's duplicate key; a work with more has no key. */
export const SAME_KEY_AUTHORS = 8;

/**
 * The key under which duplicate works meet in the works set: the work's
 * author ids sorted, then its normalized title, so two works by the same
 * people with the same title (as Open Library sometimes splits one book)
 * share it.
 *
 * @param record - The parsed work.
 * @returns The key, or undefined for a work with no author, more than
 *   SAME_KEY_AUTHORS of them, or no title left once normalized.
 */
export function workSameKey(record: WorkRecord): string | undefined {
  if (record.authors.length === 0 || record.authors.length > SAME_KEY_AUTHORS) return undefined;
  const title = kindName("title", record.title);
  if (title === undefined) return undefined;
  return `${[...record.authors].sort().join(",")}\t${title}`;
}

/** Most identifiers kept in an edition record. */
export const RECORD_IDENTIFIERS = 32;

/** What an edition record holds. */
export interface EditionData {
  /** Title, possibly empty. */
  readonly title: string;
  /** Subtitle, when present. */
  readonly subtitle?: string;
  /** Publisher names. */
  readonly publishers: string[];
  /** Publication date as written. */
  readonly published?: string;
  /** Print, ebook or audio, when known. */
  readonly media?: MediaKind;
  /** Page count. */
  readonly pages?: number;
  /** The work's catalog id. */
  readonly work?: string;
  /** Authors' catalog ids. */
  readonly authors: string[];
  /** Series statements as written. */
  readonly series: string[];
  /** The same statements split into series name and place (seriesPart). */
  readonly inSeries: SeriesPart[];
  /** Language codes. */
  readonly languages: string[];
  /** Open Library cover ids. */
  readonly covers: number[];
  /** Normalized identifiers as [scheme, value]. */
  readonly identifiers: [string, string][];
}

/** What a work record holds. */
export interface WorkData {
  /** Title, possibly empty. */
  readonly title: string;
  /** Authors' catalog ids. */
  readonly authors: string[];
  /** Subject headings. */
  readonly subjects: string[];
}

/** Where a description came from; the description rules choose among sources. */
export type DescriptionSource = "openlibrary";

/** What a description entry holds. */
export interface DescriptionData {
  /** Plain text, never cut (ol-dump.ts description()). */
  readonly text: string;
  /** Where it came from. */
  readonly source: DescriptionSource;
}

/**
 * The description entry of a work or edition, kept apart from the record
 * so descriptions can follow their own terms and selection rules
 * (docs/adr/global-catalog.md#data-and-licensing).
 *
 * @param text - The description.
 * @returns Its JSON, or undefined when it does not fit in RECORD_BYTES.
 */
export function descriptionJson(text: string): string | undefined {
  const json = JSON.stringify({ text, source: "openlibrary" } satisfies DescriptionData);
  return encoder.encode(json).length <= RECORD_BYTES ? json : undefined;
}

/** What a person record holds. */
export interface PersonData {
  /** Name, possibly empty. */
  readonly name: string;
  /** Other names the person is known by. */
  readonly alternateNames: string[];
}

/**
 * A text cut to RECORD_TEXT characters, never inside a surrogate pair.
 *
 * @param text - The text.
 * @returns The capped text.
 */
function capText(text: string): string {
  if (text.length <= RECORD_TEXT) return text;
  const cut = text.slice(0, RECORD_TEXT);
  return /[\ud800-\udbff]$/.test(cut) ? cut.slice(0, -1) : cut;
}

/**
 * A list's first items, each text capped.
 *
 * @param items - The list.
 * @param max - Most items kept.
 * @returns The capped list.
 */
function capList(items: readonly string[], max: number = RECORD_ITEMS): string[] {
  return items.slice(0, max).map(capText);
}

/**
 * An edition's record.
 *
 * @param record - The parsed edition.
 * @param work - Its work's id, when it names one.
 * @param authors - Its authors' ids, in order.
 * @returns The record.
 */
export function editionData(
  record: EditionRecord,
  work: CatalogId | undefined,
  authors: readonly CatalogId[],
): EditionData {
  return {
    title: capText(record.title),
    ...(record.subtitle === undefined ? {} : { subtitle: capText(record.subtitle) }),
    publishers: capList(record.publishers),
    ...(record.publishDate === undefined ? {} : { published: capText(record.publishDate) }),
    ...(record.media === undefined ? {} : { media: record.media }),
    ...(record.pages === undefined ? {} : { pages: record.pages }),
    ...(work === undefined ? {} : { work: formatId(work) }),
    authors: authors.slice(0, RECORD_ITEMS).map(formatId),
    series: capList(record.series),
    inSeries: record.series
      .slice(0, RECORD_ITEMS)
      .map(seriesPart)
      .filter((p): p is SeriesPart => p !== undefined)
      .map((p) =>
        p.position === undefined ? { name: capText(p.name) } : { ...p, name: capText(p.name) },
      ),
    languages: capList(record.languages),
    covers: record.covers.slice(0, RECORD_ITEMS),
    identifiers: record.identifiers
      .slice(0, RECORD_IDENTIFIERS)
      .map((id): [string, string] => [id.scheme, capText(id.value)]),
  };
}

/**
 * A work's record.
 *
 * @param record - The parsed work.
 * @param authors - Its authors' ids, in order.
 * @returns The record.
 */
export function workData(record: WorkRecord, authors: readonly CatalogId[]): WorkData {
  return {
    title: capText(record.title),
    authors: authors.slice(0, RECORD_ITEMS).map(formatId),
    subjects: capList(record.subjects),
  };
}

/**
 * A person's record.
 *
 * @param record - The parsed author.
 * @returns The record.
 */
export function personData(record: AuthorRecord): PersonData {
  return { name: capText(record.name), alternateNames: capList(record.alternateNames) };
}

/** UTF-8 encoder for measuring records. */
const encoder = new TextEncoder();

/**
 * A record as JSON of at most RECORD_BYTES UTF-8 bytes: when the capped
 * fields still encode longer (escaped control characters, or text that
 * takes three bytes a character), every list is halved until it fits.
 *
 * @param data - The record.
 * @returns Its JSON, or undefined when it does not fit even with every
 *   list emptied.
 */
export function recordJson(data: EditionData | WorkData | PersonData): string | undefined {
  let current: Record<string, unknown> = { ...data };
  for (;;) {
    const text = JSON.stringify(current);
    if (encoder.encode(text).length <= RECORD_BYTES) return text;
    let shortened = false;
    const next: Record<string, unknown> = {};
    for (const [field, value] of Object.entries(current)) {
      if (Array.isArray(value) && value.length > 0) {
        next[field] = value.slice(0, value.length >> 1);
        shortened = true;
      } else next[field] = value;
    }
    if (!shortened) return undefined;
    current = next;
  }
}

/**
 * Drops a work's link entries past the RECORD_LINKS-th from a stream of
 * record entries in key order; every other entry passes.
 *
 * @param entries - Record entries sorted as name-runs.ts sorts them.
 * @param max - Most links kept per work; RECORD_LINKS unless a test needs fewer.
 * @yields The entries kept, in order.
 */
export async function* capLinks<T extends { readonly key: string; readonly kind: number }>(
  entries: AsyncIterable<T>,
  max: number = RECORD_LINKS,
): AsyncGenerator<T> {
  let key = "";
  let links = 0;
  for await (const entry of entries) {
    if (entry.kind === RECORD_KINDS.editionOf) {
      if (entry.key !== key) {
        key = entry.key;
        links = 0;
      }
      links += 1;
      if (links > max) continue;
    }
    yield entry;
  }
}

/**
 * An id's sort key in the record set: its bytes as lowercase hex.
 *
 * @param bytes - The 16 id bytes.
 * @returns 32 hex digits.
 */
export function recordKey(bytes: Uint8Array): string {
  let out = "";
  for (const b of bytes) out += b.toString(16).padStart(2, "0");
  return out;
}

/** The kind a record kind code names, and the kind of id its key is. */
export const RECORD_KIND_OF: Readonly<Record<RecordKindCode, CatalogKind>> = {
  1: "edition",
  2: "work",
  3: "person",
  4: "work",
  5: "work",
  6: "edition",
  7: "work",
  8: "work",
};

/** One record as the records route answers it. */
export interface RecordAnswer {
  /** The record's catalog id. */
  readonly id: string;
  /** What it is. */
  readonly type: "edition" | "work" | "person";
  /** Its data; absent for a work known only from its editions. */
  readonly data?: EditionData | WorkData | PersonData;
  /** A work's editions' ids, when it has any. */
  readonly editions?: string[];
  /** Its description, when the import kept one. */
  readonly description?: DescriptionData;
  /**
   * The work this one duplicates: a reader shows that work instead and
   * finds this one's editions under `merged` there.
   */
  readonly mergedInto?: string;
  /** Duplicate works merged into this one, whose editions are its too. */
  readonly merged?: string[];
}

/**
 * Turns record entries read from the files into answers: each record
 * entry becomes one answer, and the link and description entries under a
 * key join the answer for that key, or one made for it when the import
 * had no record there (a work known only from its editions):
 *
 * - a work's link entries become its `editions`;
 * - a description entry becomes `description`;
 * - merge links become `mergedInto` and `merged`.
 *
 * @param entries - Entries in key order: id bytes, kind code and payload.
 * @returns The answers, in id order; entries whose payload is not valid
 *   JSON or whose kind is not a record kind are left out.
 */
export function recordAnswers(
  entries: readonly { kind: number; name: string; key: string; cid: Uint8Array }[],
): RecordAnswer[] {
  /** An answer being built, by its key and type. */
  interface Draft {
    id: string;
    type: RecordAnswer["type"];
    data?: EditionData | WorkData | PersonData;
    editions: string[];
    description?: DescriptionData;
    mergedInto?: string;
    merged: string[];
  }
  const drafts = new Map<string, Draft>();
  const draft = (key: string, type: RecordAnswer["type"]): Draft => {
    const slot = `${type}:${key}`;
    let d = drafts.get(slot);
    if (d === undefined) {
      d = { id: formatId({ kind: type, bytes: keyBytes(key) }), type, editions: [], merged: [] };
      drafts.set(slot, d);
    }
    return d;
  };
  for (const e of entries) {
    if (!isRecordKind(e.kind)) continue;
    const type = RECORD_KIND_OF[e.kind] as RecordAnswer["type"];
    switch (e.kind) {
      case RECORD_KINDS.editionOf:
        draft(e.key, type).editions.push(formatId({ kind: "edition", bytes: e.cid }));
        continue;
      case RECORD_KINDS.merged:
        draft(e.key, type).merged.push(formatId({ kind: "work", bytes: e.cid }));
        continue;
      case RECORD_KINDS.mergedInto:
        draft(e.key, type).mergedInto = formatId({ kind: "work", bytes: e.cid });
        continue;
      case RECORD_KINDS.edition:
      case RECORD_KINDS.work:
      case RECORD_KINDS.person:
      case RECORD_KINDS.workDescription:
      case RECORD_KINDS.editionDescription:
        break;
    }
    let data: unknown;
    try {
      data = JSON.parse(e.name);
    } catch {
      continue;
    }
    if (typeof data !== "object" || data === null || Array.isArray(data)) continue;
    if (e.kind === RECORD_KINDS.workDescription || e.kind === RECORD_KINDS.editionDescription) {
      const { text, source } = data as Partial<DescriptionData>;
      if (typeof text === "string" && source === "openlibrary")
        draft(e.key, type).description = { text, source };
      continue;
    }
    const d = draft(e.key, type);
    d.id = formatId({ kind: type, bytes: e.cid });
    d.data = data as EditionData | WorkData | PersonData;
  }
  const out: RecordAnswer[] = [];
  for (const d of drafts.values())
    out.push({
      id: d.id,
      type: d.type,
      ...(d.data === undefined ? {} : { data: d.data }),
      ...(d.editions.length === 0 ? {} : { editions: d.editions }),
      ...(d.description === undefined ? {} : { description: d.description }),
      ...(d.mergedInto === undefined ? {} : { mergedInto: d.mergedInto }),
      ...(d.merged.length === 0 ? {} : { merged: d.merged }),
    });
  return out.sort((a, b) =>
    a.id.slice(1) < b.id.slice(1) ? -1 : a.id.slice(1) > b.id.slice(1) ? 1 : 0,
  );
}

/**
 * Whether a kind code is a record kind.
 *
 * @param kind - The code.
 * @returns True for a RECORD_KINDS code.
 */
export function isRecordKind(kind: number): kind is RecordKindCode {
  return kind >= RECORD_KINDS.edition && kind <= RECORD_KINDS.merged && Number.isInteger(kind);
}

/**
 * A record key back to id bytes.
 *
 * @param key - 32 lowercase hex digits.
 * @returns The 16 bytes; zero bytes where the key is not hex.
 */
export function keyBytes(key: string): Uint8Array {
  const out = new Uint8Array(16);
  for (let i = 0; i < 16; i++) out[i] = parseInt(key.slice(2 * i, 2 * i + 2), 16) || 0;
  return out;
}
