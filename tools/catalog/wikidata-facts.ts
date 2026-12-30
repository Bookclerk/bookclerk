// Wikidata facts keyed by the identifiers they belong to
// (docs/adr/global-catalog.md#wikidata-import).
//
// Each entity is filed twice. Where it names an Open Library id its facts
// join the catalog's records under the catalog id derived from that id
// (recordEntries), in record files of Wikidata's own. Each book is also filed under the index key of every identifier it carries (an
// ISBN, an Open Library edition or work id), and each person under their
// Open Library author id (factEntries), so the facts sit in the same 20-bit prefixes as
// the identifier index and a reader that already knows an identifier finds
// them with one more prefix read. A book's facts carry the labels of its
// authors, series, genres and awards from the second pass, so a reader
// needs no further lookup. Sans-IO: entities in, name-run entries out;
// files and manifest out of the import, answers out of read entries.
//
// The facts have their own manifest, wikidata/manifest.json, because the
// full Wikidata pass runs every four months, not with each Open Library
// generation. The manifest is written by a job outside the Worker, so the
// Worker validates it as untrusted (wikidata-manifest.fuzz.test.ts).

import { compareBytes, indexKey, type Identifier } from "./identifiers.ts";
import type { NameFile } from "./name-files.ts";
import type { NameEntry } from "./name-runs.ts";
import {
  derivedId,
  formatId,
  openLibraryEditionId,
  openLibraryPersonId,
  openLibraryWorkId,
  type CatalogId,
} from "./ids.ts";
import {
  LINK_NAME,
  RECORD_BYTES,
  RECORD_KINDS,
  recordKey,
  type EditionMediaData,
  type SeriesData,
} from "./records.ts";
import type { MediaKind } from "./ol-dump.ts";
import { EDITION_EXTERNAL, type ExternalId, type WikidataEntity } from "./wikidata-dump.ts";
import type { PlotFact } from "./wikipedia-plot.ts";

/** Object key of the facts manifest. */
export const FACTS_MANIFEST_KEY = "wikidata/manifest.json";

/** A generation name: lowercase letters, digits and dashes. */
export const FACTS_GENERATION_PATTERN = /^[a-z0-9-]{1,40}$/;

/** Most files a facts manifest may list. */
export const MAX_FACT_FILES = 100_000;

/** What the facts manifest says is live. */
export interface FactManifest {
  /** The live generation; its files sit under `wikidata/<generation>/`. */
  readonly generation: string;
  /** The facts files keyed by identifier, in key order. */
  readonly files: readonly NameFile[];
  /**
   * The record files keyed by catalog id, in key order, under
   * `wikidata/<generation>/records/`: Wikidata's own rows of the catalog's
   * records, which the records route reads beside Open Library's. Empty
   * for a generation packed before there were any.
   */
  readonly records: readonly NameFile[];
  /**
   * The catalog files the facts were joined to (storage.ts manifestVersion);
   * absent when they were joined to none or before this was written down.
   */
  readonly joined?: string;
}

/** What manifestVersion gives: a generation, or two with a plus sign between. */
const JOINED = /^[a-z0-9-]{1,40}(?:\+[a-z0-9-]{1,40})?$/;

/** One identifier's facts as the facts route answers them. */
export interface FactAnswer {
  /** The identifier's index key, 32 lowercase hex digits. */
  readonly key: string;
  /** What the identifier names. */
  readonly type: "edition" | "work" | "person";
  /** The facts. */
  readonly facts: BookFacts | PersonFacts;
}

/** A linked item as a book's facts name it. */
export interface LinkedFact {
  /** Its Wikidata id. */
  readonly qid: string;
  /** Its label, when the second pass found one. */
  readonly label?: string;
}

/** What the catalog keeps of a book from Wikidata. */
export interface BookFacts {
  /** The book's Wikidata id. */
  readonly qid: string;
  /** Its label. */
  readonly label?: string;
  /** Its English Wikipedia article title. */
  readonly wikipedia?: string;
  /** Authors, with their labels. */
  readonly authors: readonly LinkedFact[];
  /**
   * Series, with labels and the book's place in each, and in record
   * entries the series' catalog id (recordEntries).
   */
  readonly series: readonly (LinkedFact & { readonly ordinal?: string; readonly id?: string })[];
  /** Genres, with labels. */
  readonly genres: readonly LinkedFact[];
  /** Awards, with labels. */
  readonly awards: readonly LinkedFact[];
  /** First publication date. */
  readonly published?: string;
  /**
   * How the edition is published, for an edition item. Where it differs
   * from the Open Library edition's `media` for the same ISBN, readers
   * take this one (docs/adr/global-catalog.md#wikidata-import).
   */
  readonly format?: MediaKind;
  /** The edition's page count. */
  readonly pages?: number;
  /** Languages it is written in, with labels; a work's own is its original language. */
  readonly languages?: readonly LinkedFact[];
  /** Translators, with labels. */
  readonly translators?: readonly LinkedFact[];
  /** The work this edition or translation is of, with its label. */
  readonly editionOf?: LinkedFact;
  /** Its ids on other book sites (wikidata-dump.ts EXTERNAL_IDS). */
  readonly external?: readonly ExternalId[];
  /**
   * The plot section of its English Wikipedia article, with the article's
   * title and revision, under CC BY-SA 4.0 (wikipedia-plot.ts).
   */
  readonly plot?: PlotFact;
  /**
   * The catalog id of the edition these facts were stated about, when
   * they are filed under that edition's work (recordEntries); such facts
   * leave out what is the edition's own (carriedFacts).
   */
  readonly edition?: string;
}

/** What the catalog keeps of a person from Wikidata. */
export interface PersonFacts {
  /** The person's Wikidata id. */
  readonly qid: string;
  /** Their label. */
  readonly label?: string;
  /** Their English Wikipedia article title. */
  readonly wikipedia?: string;
  /** VIAF ids. */
  readonly viaf: readonly string[];
  /** ISNIs. */
  readonly isni: readonly string[];
  /** Pen names Wikidata lists for them; absent when it lists none. */
  readonly pseudonyms?: readonly string[];
  /** Their ids on other book sites; absent when Wikidata lists none. */
  readonly external?: readonly ExternalId[];
}

/** Zero catalog id: facts files are keyed by identifier, not by catalog id. */
const NO_CID = new Uint8Array(16);

/**
 * A linked item with its label, when the second pass kept it.
 *
 * @param qid - The item.
 * @param linked - Entities of the second pass, by id.
 * @returns The fact.
 */
function linkedFact(qid: string, linked: ReadonlyMap<string, WikidataEntity>): LinkedFact {
  const label = linked.get(qid)?.label;
  return label === undefined ? { qid } : { qid, label };
}

/**
 * A book's facts.
 *
 * @param book - The book.
 * @param linked - Entities of the second pass, by id.
 * @param plot - The plot of its Wikipedia article, when one was read.
 * @returns Its facts.
 */
export function bookFacts(
  book: WikidataEntity,
  linked: ReadonlyMap<string, WikidataEntity>,
  plot?: PlotFact,
): BookFacts {
  const at = (qid: string): LinkedFact => linkedFact(qid, linked);
  return {
    qid: book.qid,
    ...(book.label === undefined ? {} : { label: book.label }),
    ...(book.wikipedia === undefined ? {} : { wikipedia: book.wikipedia }),
    authors: book.authors.map(at),
    series: book.series.map((s) =>
      s.ordinal === undefined ? at(s.qid) : { ...at(s.qid), ordinal: s.ordinal },
    ),
    genres: book.genres.map(at),
    awards: book.awards.map(at),
    ...(book.published === undefined ? {} : { published: book.published }),
    ...(book.format === undefined ? {} : { format: book.format }),
    ...(book.pages === undefined ? {} : { pages: book.pages }),
    ...(book.languages === undefined ? {} : { languages: book.languages.map(at) }),
    ...(book.translators === undefined ? {} : { translators: book.translators.map(at) }),
    ...(book.editionOf === undefined ? {} : { editionOf: at(book.editionOf) }),
    ...(book.external === undefined ? {} : { external: book.external }),
    ...(plot === undefined ? {} : { plot }),
  };
}

/**
 * What an edition's facts say about its work: without the edition's own
 * date, format, page count, languages, translators and ids.
 *
 * @param facts - The facts stated about the edition.
 * @param edition - The edition's catalog id.
 * @returns The facts to file under the work.
 */
function carriedFacts(facts: BookFacts, edition: string): BookFacts {
  const {
    published: _published,
    format: _format,
    pages: _pages,
    languages: _languages,
    translators: _translators,
    editionOf: _editionOf,
    external,
    ...kept
  } = facts;
  const shared = external?.filter(([scheme]) => !EDITION_EXTERNAL.has(scheme)) ?? [];
  return { ...kept, ...(shared.length === 0 ? {} : { external: shared }), edition };
}

/**
 * A person's facts.
 *
 * @param person - The person.
 * @returns Their facts.
 */
export function personFacts(person: WikidataEntity): PersonFacts {
  return {
    qid: person.qid,
    ...(person.label === undefined ? {} : { label: person.label }),
    ...(person.wikipedia === undefined ? {} : { wikipedia: person.wikipedia }),
    viaf: person.viaf,
    isni: person.isni,
    ...(person.pseudonyms.length === 0 ? {} : { pseudonyms: person.pseudonyms }),
    ...(person.external === undefined ? {} : { external: person.external }),
  };
}

/**
 * JSON of a fact object, within the record size. A plot that does not fit
 * is dropped whole, never cut; then lists are halved and long strings
 * shortened until it fits.
 *
 * @param facts - The facts.
 * @returns The JSON, at most RECORD_BYTES bytes of UTF-8.
 */
export function factJson(facts: BookFacts | PersonFacts): string {
  let current: Record<string, unknown> = { ...facts };
  if ("plot" in current && new TextEncoder().encode(JSON.stringify(current)).length > RECORD_BYTES)
    delete current["plot"];
  for (;;) {
    const json = JSON.stringify(current);
    if (new TextEncoder().encode(json).length <= RECORD_BYTES) return json;
    const next: Record<string, unknown> = {};
    let shrunk = false;
    for (const [k, v] of Object.entries(current)) {
      if (Array.isArray(v) && v.length > 0) {
        next[k] = v.slice(0, Math.floor(v.length / 2));
        shrunk = true;
      } else if (typeof v === "string" && k !== "qid" && v.length > 64) {
        next[k] = v.slice(0, 64);
        shrunk = true;
      } else next[k] = v;
    }
    // Only the id is left: it always fits.
    if (!shrunk) return JSON.stringify({ qid: facts.qid });
    current = next;
  }
}

/**
 * The record kind an identifier's facts are filed as.
 *
 * @param id - The identifier.
 * @returns Edition for an ISBN or an Open Library edition id, work or
 *   person for Open Library work and author ids.
 */
function kindOf(id: Identifier): (typeof RECORD_KINDS)["edition" | "work" | "person"] {
  if (id.scheme === "olid" && id.value.endsWith("W")) return RECORD_KINDS.work;
  if (id.scheme === "olid" && id.value.endsWith("A")) return RECORD_KINDS.person;
  return RECORD_KINDS.edition;
}

/**
 * The facts entries of one entity: one per identifier it is filed under.
 *
 * @param entity - A book of the first pass or a person of the second.
 * @param role - Whether the entity is filed as a book or as a person.
 * @param linked - Entities of the second pass, by id; a book's links take
 *   their labels from it.
 * @param plots - Plots of Wikipedia articles, by the article title a
 *   book's sitelink names.
 * @returns Entries keyed by each identifier's index key in hex: a book is
 *   filed under its ISBNs and Open Library edition and work ids, a person
 *   under their Open Library author ids; other identifiers are skipped.
 */
export async function factEntries(
  entity: WikidataEntity,
  role: "book" | "person",
  linked: ReadonlyMap<string, WikidataEntity>,
  plots: ReadonlyMap<string, PlotFact> = new Map(),
): Promise<NameEntry[]> {
  const out: NameEntry[] = [];
  let json: string | undefined;
  for (const id of entity.identifiers) {
    const kind = kindOf(id);
    if ((kind === RECORD_KINDS.person) !== (role === "person")) continue;
    json ??= factJson(
      role === "person"
        ? personFacts(entity)
        : bookFacts(
            entity,
            linked,
            entity.wikipedia === undefined ? undefined : plots.get(entity.wikipedia),
          ),
    );
    out.push({ key: recordKey(await indexKey(id)), name: json, kind, cid: NO_CID });
  }
  return out;
}

/**
 * Id of a series Wikidata names, derived from its Wikidata id as imported
 * records derive theirs from Open Library keys, so a rebuild gives every
 * series the id it had.
 *
 * @param qid - The series' Wikidata id, such as `Q8337`.
 * @returns The id.
 */
export function wikidataSeriesId(qid: string): Promise<CatalogId> {
  return derivedId("series", `wd:${qid}`);
}

/** What recordEntries may look up in the catalog a Wikidata pack joins. */
export interface CatalogJoins {
  /**
   * The catalog ids of the editions an ISBN belongs to, from the
   * identifier index; none when the catalog does not know the ISBN.
   */
  readonly editionsOf?: (isbn: string) => readonly Uint8Array[];
  /**
   * The id of an edition's work, from its record.
   *
   * @param edition - The edition's record key (recordKey).
   */
  readonly workOf?: (edition: string) => Uint8Array | undefined;
}

/** The catalog's works and editions a book entity stands for, by record key. */
export interface CatalogIds {
  /** Ids of the works it names. */
  readonly works: Map<string, Uint8Array>;
  /** Ids of the editions it names or its ISBNs belong to. */
  readonly editions: Map<string, Uint8Array>;
  /** The identifiers that lead to each edition, as [scheme, value]. */
  readonly names: Map<string, [string, string][]>;
}

/**
 * The catalog's works and editions a book entity stands for: the works it
 * names, and the editions it names or its ISBNs belong to.
 *
 * @param entity - A book.
 * @param joins - Lookups in the catalog.
 * @returns Their ids.
 */
export async function catalogIdsOf(
  entity: WikidataEntity,
  joins: CatalogJoins,
): Promise<CatalogIds> {
  const works = new Map<string, Uint8Array>();
  const editions = new Map<string, Uint8Array>();
  // The identifiers that lead to each edition, for the audio ones.
  const names = new Map<string, [string, string][]>();
  const addEdition = (cid: Uint8Array, scheme: string, value: string): void => {
    const key = recordKey(cid);
    editions.set(key, cid);
    names.set(key, [...(names.get(key) ?? []), [scheme, value]]);
  };
  for (const id of entity.identifiers) {
    if (id.scheme === "isbn") {
      for (const cid of joins.editionsOf?.(id.value) ?? []) addEdition(cid, id.scheme, id.value);
    } else if (id.scheme === "olid" && id.value.endsWith("W")) {
      const cid = (await openLibraryWorkId(id.value)).bytes;
      works.set(recordKey(cid), cid);
    } else if (id.scheme === "olid" && id.value.endsWith("M")) {
      addEdition((await openLibraryEditionId(id.value)).bytes, id.scheme, id.value);
    }
  }
  return { works, editions, names };
}

/**
 * The record entries of one entity: Wikidata's own rows of the catalog's
 * records, keyed by catalog id.
 *
 * Catalog ids of imported records are derived from Open Library keys, so
 * an entity that names an Open Library id is filed without a lookup: a
 * book under each Open Library work and edition id, a person under each
 * author id. A book's ISBNs are filed under the editions the catalog
 * holds for them when `joins` can say which; without it a book known
 * only by ISBN is not filed here, and its facts stay in the
 * identifier-keyed files (factEntries).
 *
 * Wikidata often describes a book on an item with an ISBN or an edition
 * id, while what it says (genres, series, authors, awards) holds for the
 * work. So each edition's work, when `joins` knows it and the entity does
 * not name that work itself, gets the facts as an entry of its own kind,
 * without what is the edition's own (carriedFacts) and with the
 * edition's id; a reader takes them only when the work has no facts
 * stated about itself (records.ts, recordAnswers).
 *
 * A book's plot is an entry of its own, so it keeps its own licence. Each
 * series a book names and the second pass labelled gets a record under an
 * id derived from its Wikidata id, and a link to each work of the book.
 *
 * @param entity - A book of the first pass or a person of the second.
 * @param role - Whether the entity is filed as a book or as a person.
 * @param linked - Entities of the second pass, by id.
 * @param plots - Plots of Wikipedia articles, by article title.
 * @param joins - Lookups in the catalog the pack joins; none by default.
 * @param bios - Introductions of people's Wikipedia articles, by article
 *   title; a person's is an entry of its own under each of their ids.
 * @returns The entries; duplicates across entities fold when runs merge.
 */
export async function recordEntries(
  entity: WikidataEntity,
  role: "book" | "person",
  linked: ReadonlyMap<string, WikidataEntity>,
  plots: ReadonlyMap<string, PlotFact> = new Map(),
  joins: CatalogJoins = {},
  bios: ReadonlyMap<string, PlotFact> = new Map(),
): Promise<NameEntry[]> {
  const out: NameEntry[] = [];
  const olids = entity.identifiers.filter((id) => id.scheme === "olid");
  if (role === "person") {
    const json = factJson(personFacts(entity));
    const bio = entity.wikipedia === undefined ? undefined : bios.get(entity.wikipedia);
    for (const id of olids) {
      if (!id.value.endsWith("A")) continue;
      const cid = (await openLibraryPersonId(id.value)).bytes;
      const key = recordKey(cid);
      out.push({ key, name: json, kind: RECORD_KINDS.personFacts, cid });
      if (bio !== undefined)
        out.push({ key, name: JSON.stringify(bio), kind: RECORD_KINDS.personBio, cid });
    }
    return out;
  }
  const { works, editions, names } = await catalogIdsOf(entity, joins);
  if (works.size === 0 && editions.size === 0) return out;
  const series: { id: CatalogId; qid: string; name: string }[] = [];
  for (const s of entity.series) {
    const name = linked.get(s.qid)?.label;
    if (name !== undefined) series.push({ id: await wikidataSeriesId(s.qid), qid: s.qid, name });
  }
  const ids = new Map(series.map((s) => [s.qid, formatId(s.id)]));
  const plain = bookFacts(entity, linked);
  const facts: BookFacts = {
    ...plain,
    series: plain.series.map((s) => {
      const id = ids.get(s.qid);
      return id === undefined ? s : { ...s, id };
    }),
  };
  const json = factJson(facts);
  const plot = entity.wikipedia === undefined ? undefined : plots.get(entity.wikipedia);
  const plotText = plot === undefined ? undefined : JSON.stringify(plot);
  const plotJson =
    plotText !== undefined && new TextEncoder().encode(plotText).length <= RECORD_BYTES
      ? plotText
      : undefined;
  // The same plot carried to a work from one of its editions is marked, so
  // a reader prefers the plot of the work's own article.
  const viaText = plot === undefined ? undefined : JSON.stringify({ ...plot, via: "edition" });
  const viaJson =
    viaText !== undefined && new TextEncoder().encode(viaText).length <= RECORD_BYTES
      ? viaText
      : undefined;
  for (const [key, cid] of works) {
    out.push({ key, name: json, kind: RECORD_KINDS.workFacts, cid });
    if (plotJson !== undefined) out.push({ key, name: plotJson, kind: RECORD_KINDS.workPlot, cid });
  }
  // Works reached only through an edition, with the edition that led there.
  const reached = new Map<string, { cid: Uint8Array; edition: Uint8Array }>();
  for (const [key, cid] of editions) {
    out.push({ key, name: json, kind: RECORD_KINDS.editionFacts, cid });
    if (plotJson !== undefined)
      out.push({ key, name: plotJson, kind: RECORD_KINDS.editionPlot, cid });
    const work = joins.workOf?.(key);
    if (work === undefined || work.length !== 16) continue;
    const workKey = recordKey(work);
    // The work lists its audio editions; the edition's carrier corrects it.
    if (facts.format !== undefined) {
      const media: EditionMediaData =
        facts.format === "audio"
          ? { audio: names.get(key) ?? [], media: facts.format }
          : { media: facts.format };
      out.push({
        key: workKey,
        name: JSON.stringify(media),
        kind: RECORD_KINDS.workEditionMedia,
        cid,
      });
    }
    if (!works.has(workKey) && !reached.has(workKey))
      reached.set(workKey, { cid: work, edition: cid });
  }
  for (const [key, { cid, edition }] of reached) {
    out.push({
      key,
      name: factJson(carriedFacts(facts, formatId({ kind: "edition", bytes: edition }))),
      kind: RECORD_KINDS.workEditionFacts,
      cid,
    });
    if (viaJson !== undefined) out.push({ key, name: viaJson, kind: RECORD_KINDS.workPlot, cid });
  }
  for (const s of series) {
    for (const cid of [...works.values(), ...[...reached.values()].map((w) => w.cid)])
      out.push({ key: recordKey(s.id.bytes), name: LINK_NAME, kind: RECORD_KINDS.seriesWork, cid });
    const data: SeriesData = { name: s.name.slice(0, 500), qid: s.qid };
    out.push({
      key: recordKey(s.id.bytes),
      name: JSON.stringify(data),
      kind: RECORD_KINDS.series,
      cid: s.id.bytes,
    });
  }
  return out;
}

/**
 * Path of one facts file.
 *
 * @param generation - The facts generation.
 * @param index - The file's position, 0 to 999,999.
 * @returns `wikidata/<generation>/ppp-fff.parquet`.
 */
export function factFilePath(generation: string, index: number): string {
  const part = Math.floor(index / 1000);
  const n = index % 1000;
  return `wikidata/${generation}/${String(part).padStart(3, "0")}-${String(n).padStart(3, "0")}.parquet`;
}

/**
 * Path of one of the Wikidata record files, keyed by catalog id.
 *
 * @param generation - The facts generation.
 * @param index - The file's position, 0 to 999,999.
 * @returns `wikidata/<generation>/records/ppp-fff.parquet`.
 */
export function factRecordPath(generation: string, index: number): string {
  const part = Math.floor(index / 1000);
  const n = index % 1000;
  return `wikidata/${generation}/records/${String(part).padStart(3, "0")}-${String(n).padStart(3, "0")}.parquet`;
}

/** UTF-8 encoder: facts files sort by the UTF-8 bytes of their keys. */
const utf8 = new TextEncoder();

/**
 * Validates a facts manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed: version 1, a
 *   generation FACTS_GENERATION_PATTERN accepts, and at most MAX_FACT_FILES
 *   files under `wikidata/<generation>/` named `ppp-fff.parquet`, with
 *   string first keys of at most 64 characters that do not fall and
 *   positive whole sizes; `records`, when present, is such a list under
 *   `wikidata/<generation>/records/`, and `joined`, when present, names one
 *   or two generations.
 */
export function parseFactManifest(value: unknown): FactManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, generation, files, records, joined } = value as Record<string, unknown>;
  if (version !== 1 || typeof generation !== "string" || !FACTS_GENERATION_PATTERN.test(generation))
    return undefined;
  const byIdentifier = parseFactFiles(files, `wikidata/${generation}/`);
  const byId = parseFactFiles(records ?? [], `wikidata/${generation}/records/`);
  if (byIdentifier === undefined || byId === undefined) return undefined;
  if (joined !== undefined && (typeof joined !== "string" || !JOINED.test(joined)))
    return undefined;
  return {
    generation,
    files: byIdentifier,
    records: byId,
    ...(joined === undefined ? {} : { joined }),
  };
}

/**
 * Validates one list of files of a facts or LibriVox manifest.
 *
 * @param files - Untrusted value.
 * @param folder - The folder every file must sit in.
 * @returns The files, or undefined when malformed.
 */
export function parseFactFiles(files: unknown, folder: string): NameFile[] | undefined {
  if (!Array.isArray(files) || files.length > MAX_FACT_FILES) return undefined;
  const list: NameFile[] = [];
  for (const item of files) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, first, size } = item as Record<string, unknown>;
    if (
      typeof path !== "string" ||
      !path.startsWith(folder) ||
      !/^\d{3}-\d{3}\.parquet$/.test(path.slice(folder.length))
    )
      return undefined;
    if (typeof first !== "string" || first.length > 64) return undefined;
    if (typeof size !== "number" || !Number.isSafeInteger(size) || size <= 0) return undefined;
    const previous = list[list.length - 1];
    if (previous !== undefined && compareBytes(utf8.encode(previous.first), utf8.encode(first)) > 0)
      return undefined;
    list.push({ path, first, size });
  }
  return list;
}

/** The answer type of each kind code facts are filed as. */
const FACT_TYPES: ReadonlyMap<number, FactAnswer["type"]> = new Map([
  [RECORD_KINDS.edition, "edition"],
  [RECORD_KINDS.work, "work"],
  [RECORD_KINDS.person, "person"],
]);

/** An index key in hex. */
const KEY_PATTERN = /^[0-9a-f]{32}$/;

/**
 * Turns facts entries read from the files into answers.
 *
 * @param entries - Entries in key order: hex index key, kind code and facts JSON.
 * @returns One answer per entry, in key order; entries with a malformed
 *   key, a kind facts are not filed as, or a payload that is not a JSON
 *   object with a string `qid` are left out.
 */
export function factAnswers(
  entries: readonly { key: string; kind: number; name: string }[],
): FactAnswer[] {
  const out: FactAnswer[] = [];
  for (const e of entries) {
    const type = FACT_TYPES.get(e.kind);
    if (type === undefined || !KEY_PATTERN.test(e.key)) continue;
    let facts: unknown;
    try {
      facts = JSON.parse(e.name);
    } catch {
      continue;
    }
    if (typeof facts !== "object" || facts === null || Array.isArray(facts)) continue;
    if (typeof (facts as Record<string, unknown>)["qid"] !== "string") continue;
    out.push({ key: e.key, type, facts: facts as BookFacts | PersonFacts });
  }
  return out;
}

/** A facts or record file's object key: `wikidata/<generation>/[records/]ppp-fff.parquet`. */
const FACT_FILE_KEY = /^wikidata\/[a-z0-9-]{1,40}\/(?:records\/)?\d{3}-\d{3}\.parquet$/;

/**
 * Whether a key names an object the Wikidata import publishes: the facts
 * manifest, a facts file or a record file.
 *
 * @param key - Untrusted object key.
 * @returns True for FACTS_MANIFEST_KEY, `wikidata/<generation>/ppp-fff.parquet`
 *   or `wikidata/<generation>/records/ppp-fff.parquet`.
 */
export function isFactObjectKey(key: string): boolean {
  return key === FACTS_MANIFEST_KEY || FACT_FILE_KEY.test(key);
}
