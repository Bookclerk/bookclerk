/**
 * Finds books and people in the catalog and turns their records into the
 * answers `MetadataProvider` gives.
 *
 * A book is asked for by one identifier at a time, never by several of its
 * identifiers together: two identifiers of one book meet in the same record,
 * which would tell the catalog which book was meant. For the same reason
 * each step reads the links of a whole run of neighbours ({@link coverOf}),
 * and every call about a book goes through the same steps, so a later call
 * for its plot or its author sends what the lookup sent and adds nothing.
 */

import type {
  Identifier,
  MediaKind,
  MetadataEditionGroup,
  MetadataEditions,
  MetadataEditionsParams,
  MetadataLookupParams,
  MetadataPassages,
  MetadataPassagesParams,
  MetadataPerson,
  MetadataPersonParams,
  MetadataRecord,
  MetadataSearchParams,
} from "@bookclerk/plugin-sdk/workerd";
import type { CatalogClient } from "./client.ts";
import {
  ARTICLE_LICENCE,
  LAST_EDITION_SCHEME,
  LIBRIVOX,
  MAX_PREFIXES,
  ProviderFailure,
  SOURCE_SCHEMES,
  TITLE_SCHEME,
  catalogId,
  catalogIdHex,
  coverOf,
  foldLetters,
  indexKey,
  normalizeAsin,
  normalizeIsbn,
  normalizeOlid,
  normalizeSource,
  openLibraryCatalogId,
  prefixOf,
  schemeCode,
  titleKey,
  type Article,
  type AudioEdition,
  type CatalogRecord,
  type IdLetter,
  type IndexedId,
  type IndexRow,
} from "./protocol.ts";

/** Most identifiers of editions one call tries, each on its own. */
export const MAX_EDITION_TRIES = 2;

/** Edition identifiers in the order they are tried: the likeliest known first. */
const TRY_ORDER: readonly IndexedId["scheme"][] = ["olid", "isbn", "asin", "source"];

/** Label of Hardcover's numbers in the catalog; the host has schemes for them. */
const HARDCOVER = "hardcover:";

/** Most authors read of one book. */
export const MAX_AUTHORS = 6;

/**
 * Most works one search reads, over all the titles of its run: two
 * requests' worth, so a whole search takes at most five requests and ends
 * well before the host stops waiting.
 */
export const MAX_SEARCH_WORKS = 2 * MAX_PREFIXES;

/** Most authors one search reads, over all the works of its run. */
export const MAX_SEARCH_AUTHORS = 2 * MAX_PREFIXES;

/** Records a search returns when the host names no cap. */
const DEFAULT_SEARCH_LIMIT = 5;

/** Language of the catalog's plots and biographies. */
const ARTICLE_LANGUAGE = "en";

/** What a call asks the catalog for: an identifier in one of three forms. */
export type Ask =
  | {
      /** An identifier in the index, which leads to an edition or a work. */
      readonly kind: "index";
      /** The identifier. */
      readonly id: IndexedId;
    }
  | {
      /** An edition by its catalog id. */
      readonly kind: "edition";
      /** The id. */
      readonly id: string;
    }
  | {
      /** A work by its catalog id. */
      readonly kind: "work";
      /** The id. */
      readonly id: string;
      /** Its Open Library id, when it was asked by that. */
      readonly olid?: string;
    };

/** A book as the catalog knows it. */
export interface Book {
  /** The edition, when it was asked for by an edition's identifier. */
  readonly edition?: CatalogRecord;
  /** Its work. */
  readonly work?: CatalogRecord;
  /** Its authors in credit order, those the catalog has a record of. */
  readonly authors: readonly CatalogRecord[];
}

/**
 * What one identifier lets the plugin ask.
 *
 * @param identifier - An identifier from the host.
 * @returns The ask, or `undefined` when the catalog has no such scheme or
 *   the value is not valid for it.
 */
export async function askOf({ scheme, value }: Identifier): Promise<Ask | undefined> {
  switch (scheme) {
    case "isbn": {
      const isbn = normalizeIsbn(value);
      return isbn === undefined ? undefined : { kind: "index", id: { scheme, value: isbn } };
    }
    case "asin": {
      const asin = normalizeAsin(value);
      return asin === undefined ? undefined : { kind: "index", id: { scheme, value: asin } };
    }
    case "openLibraryEdition": {
      const olid = normalizeOlid(value, "M");
      return olid === undefined
        ? undefined
        : { kind: "index", id: { scheme: "olid", value: olid } };
    }
    case "openLibraryWork": {
      const olid = normalizeOlid(value, "W");
      return olid === undefined
        ? undefined
        : { kind: "work", id: await openLibraryCatalogId("W", olid), olid };
    }
    case "catalogEdition":
    case "catalogWork": {
      const id = value.trim().toUpperCase();
      const letter = scheme === "catalogWork" ? "W" : "E";
      if (catalogIdHex(id, letter) === undefined) return undefined;
      return { kind: scheme === "catalogWork" ? "work" : "edition", id };
    }
    case "hardcoverBook":
    case "hardcoverEdition":
    case "sourceEdition":
    case "sourceWork": {
      const hardcover = scheme === "hardcoverBook" || scheme === "hardcoverEdition";
      const id = normalizeSource(hardcover ? HARDCOVER + value : value);
      if (id === undefined) return undefined;
      const level = scheme === "hardcoverBook" || scheme === "sourceWork" ? "work" : "edition";
      return { kind: "index", id: { scheme: "source", level, value: id } };
    }
  }
}

/**
 * Whether an ask names a work rather than an edition.
 *
 * @param ask - The ask.
 * @returns True for a work.
 */
function namesWork(ask: Ask): boolean {
  if (ask.kind === "index") return ask.id.scheme === "source" && ask.id.level === "work";
  return ask.kind === "work";
}

/**
 * An ask's place in the order identifiers of editions are tried.
 *
 * @param ask - The ask.
 * @returns 0 for a catalog or Open Library work id, else 1 and up by
 *   {@link TRY_ORDER}.
 */
function tryRank(ask: Ask): number {
  return ask.kind === "index" ? 1 + TRY_ORDER.indexOf(ask.id.scheme) : 0;
}

/**
 * The asks a call's identifiers allow: at most {@link MAX_EDITION_TRIES}
 * identifiers of editions, since they say more, then one work.
 *
 * @param identifiers - Identifiers from the host.
 * @returns Distinct asks, in the host's order within each scheme.
 */
export async function asksOf(identifiers: readonly Identifier[]): Promise<Ask[]> {
  const asks = new Map<string, Ask>();
  for (const identifier of identifiers) {
    const ask = await askOf(identifier);
    if (ask !== undefined) asks.set(JSON.stringify([ask.kind, ask.id]), ask);
  }
  const all = [...asks.values()];
  const ranked = all.sort((a, b) => tryRank(a) - tryRank(b));
  return [
    ...ranked.filter((a) => !namesWork(a)).slice(0, MAX_EDITION_TRIES),
    ...ranked.filter(namesWork).slice(0, 1),
  ];
}

/**
 * The first authors of a book, by its edition and then its work.
 *
 * @param edition - The edition, if any.
 * @param work - The work, if any.
 * @returns Catalog ids, at most {@link MAX_AUTHORS}.
 */
function authorIds(
  edition: CatalogRecord | undefined,
  work: CatalogRecord | undefined,
): readonly string[] {
  const ids = edition !== undefined && edition.authors.length > 0 ? edition.authors : work?.authors;
  return (ids ?? []).slice(0, MAX_AUTHORS);
}

/**
 * Most rows of one identifier that are followed. A few editions share an
 * identifier; one with more than this many is a mistake in the data.
 */
const MAX_KEY_ROWS = 3;

/** The records an identifier leads to and those they are read with. */
interface IndexRun {
  /**
   * The editions' or works' catalog ids, in id order. One that was merged or
   * deleted since the catalog's last full import has no record, so the
   * answer is the first that has one.
   */
  readonly wanted: readonly string[];
  /** The whole run's ids, the wanted ones among them. */
  readonly ids: readonly string[];
}

/**
 * The editions or works an index key names, with their run of neighbours.
 * The run is one of keys, not of rows, so that a key's rows are always read
 * together and a second row costs no request that would tell it apart.
 *
 * @param rows - Every row under the key's prefix.
 * @param key - The key.
 * @param id - The identifier.
 * @returns The run, or `undefined` when no row has the key.
 */
function indexRun(rows: readonly IndexRow[], key: string, id: IndexedId): IndexRun | undefined {
  // Rows of editions, works and names share the prefixes; read as the other
  // kind, a row would be an id that does not exist and so no cover here.
  // Titles lead to works too, so their rows cover a work's.
  const work = id.scheme === "source" && id.level === "work";
  const alike = rows.filter((r) =>
    work
      ? r.scheme === SOURCE_SCHEMES.work || r.scheme === TITLE_SCHEME
      : r.scheme <= LAST_EDITION_SCHEME,
  );
  if (!alike.some((r) => r.key === key && r.scheme === schemeCode(id))) return undefined;
  const letter = work ? "W" : "E";
  const byKey = new Map<string, string[]>();
  for (const row of alike) {
    const ids = byKey.get(row.key) ?? [];
    if (ids.length < MAX_KEY_ROWS) ids.push(catalogId(letter, row.cid));
    byKey.set(row.key, ids);
  }
  const keys = [...byKey.keys()];
  const ids = coverOf(keys, keys.indexOf(key)).flatMap((k) => byKey.get(k) ?? []);
  return { wanted: byKey.get(key) ?? [], ids: [...new Set(ids)] };
}

/**
 * The run of neighbours of a record among those under its own prefix.
 *
 * @param records - The records read.
 * @param id - The wanted record's id.
 * @returns The run's ids, or `undefined` when the record is not there.
 */
function recordRun(
  records: ReadonlyMap<string, CatalogRecord>,
  id: string,
): readonly string[] | undefined {
  const letter = records.get(id)?.letter;
  if (letter === undefined) return undefined;
  const under = (other: string): string => prefixOf(catalogIdHex(other, letter) ?? "");
  const ids = [...records.values()]
    .filter((r) => r.letter === letter && under(r.id) === under(id))
    .map((r) => r.id);
  return coverOf(ids, ids.indexOf(id));
}

/**
 * Partition complete cover runs by the service's limit on distinct prefixes.
 * Keep every id in a prefix together so a boundary never requests it twice.
 *
 * @param ids - Candidates and their cover, without identifying the wanted ids.
 * @param letter - The kind of catalog record being read.
 * @returns Sorted batches for this operation only.
 */
export function recordBatches(ids: readonly string[], letter: IdLetter): string[][] {
  const batches: string[][] = [];
  let last = "",
    count = 0;
  for (const id of [...new Set(ids)].sort()) {
    const key = catalogIdHex(id, letter);
    if (key === undefined) continue;
    const prefix = prefixOf(key);
    if (prefix !== last) {
      if (count % MAX_PREFIXES === 0) batches.push([]);
      count++;
      last = prefix;
    }
    batches[batches.length - 1]!.push(id);
  }
  return batches;
}

/**
 * The record reads of one answer. A read the service cut short does not end
 * them: the reads after it go on, and only then does the answer fail. An
 * answer that failed at once would send fewer requests than its cover's, and
 * so tell which record of the run was wanted.
 */
class Steps {
  /** The catalog connection. */
  private readonly client: CatalogClient;
  /** Whether a record the answer depends on was in a part cut short. */
  private cut = false;

  /**
   * @param client - The catalog connection.
   */
  constructor(client: CatalogClient) {
    this.client = client;
  }

  /**
   * Reads the records of one request ({@link CatalogClient.records}).
   *
   * @param ids - Catalog ids of one kind.
   * @param letter - What the ids name.
   * @param needed - The ids the answer depends on.
   * @param rule - Whether it needs all of them, or the first that exists.
   * @returns The records by id.
   * @throws {ProviderFailure} When the request fails.
   */
  async records(
    ids: Iterable<string>,
    letter: IdLetter,
    needed: readonly string[],
    rule: "all" | "first" = "all",
  ): Promise<Map<string, CatalogRecord>> {
    const read = await this.client.records(ids, letter, needed, rule);
    if (read.cut) this.cut = true;
    return read.records;
  }

  /**
   * Reads any number of records, as many requests as that takes.
   *
   * @param ids - Catalog ids of one kind.
   * @param letter - What the ids name.
   * @param needed - The ids the answer depends on.
   * @returns The records by id.
   * @throws {ProviderFailure} When a request fails.
   */
  async all(
    ids: readonly string[],
    letter: IdLetter,
    needed: ReadonlySet<string>,
  ): Promise<Map<string, CatalogRecord>> {
    const all = new Map<string, CatalogRecord>();
    for (const part of recordBatches(ids, letter)) {
      const wanted = part.filter((id) => needed.has(id));
      for (const [id, record] of await this.records(part, letter, wanted)) all.set(id, record);
    }
    return all;
  }

  /**
   * Ends the reads.
   *
   * @throws {ProviderFailure} `unavailable` when a needed record was in a
   *   part cut short, which must not pass for a record that does not exist.
   */
  finish(): void {
    if (this.cut) throw new ProviderFailure("unavailable", "The catalog's answer was cut short");
  }
}

/**
 * Finds the book one ask names, with a lookup and up to three record reads.
 *
 * @param client - The catalog connection.
 * @param ask - What to ask for.
 * @param people - Whether to read the authors' records.
 * @returns The book, or `undefined` when the catalog does not have it.
 * @throws {ProviderFailure} When a request fails.
 */
export async function findBook(
  client: CatalogClient,
  ask: Ask,
  people: "authors" | "none",
): Promise<Book | undefined> {
  // Each pair is a book of the run: the wanted one and its cover.
  let run: { readonly edition?: CatalogRecord; readonly workId: string | undefined }[];
  let wanted: number;
  let works: Map<string, CatalogRecord>;
  const steps = new Steps(client);
  if (!namesWork(ask)) {
    let id: string | undefined;
    let ids: readonly string[];
    let editions: Map<string, CatalogRecord>;
    if (ask.kind === "index") {
      const key = await indexKey(ask.id);
      const found = indexRun(await client.rows(key), key, ask.id);
      if (found === undefined) return undefined;
      ids = found.ids;
      editions = await steps.records(ids, "E", found.wanted, "first");
      id = found.wanted.find((one) => editions.has(one));
    } else {
      id = ask.id;
      editions = await steps.records([id], "E", [id]);
      const cover = recordRun(editions, id);
      if (cover === undefined) {
        steps.finish();
        return undefined;
      }
      ids = cover;
    }
    wanted = id === undefined ? -1 : ids.indexOf(id);
    const workId = id === undefined ? undefined : editions.get(id)?.work;
    run = ids.map((id) => {
      const edition = editions.get(id);
      return edition === undefined ? { workId: undefined } : { edition, workId: edition.work };
    });
    works = await steps.records(
      run.flatMap((b) => b.workId ?? []),
      "W",
      workId === undefined ? [] : [workId],
    );
  } else if (ask.kind === "index") {
    const key = await indexKey(ask.id);
    const found = indexRun(await client.rows(key), key, ask.id);
    if (found === undefined) return undefined;
    works = await steps.records(found.ids, "W", found.wanted, "first");
    const id = found.wanted.find((one) => works.has(one));
    wanted = id === undefined ? -1 : found.ids.indexOf(id);
    run = found.ids.map((workId) => ({ workId }));
  } else {
    works = await steps.records([ask.id], "W", [ask.id]);
    const cover = recordRun(works, ask.id);
    if (cover === undefined) {
      steps.finish();
      return undefined;
    }
    wanted = cover.indexOf(ask.id);
    run = cover.map((workId) => ({ workId }));
  }
  const books = run.map(({ edition, workId }) => {
    const work = workId === undefined ? undefined : works.get(workId);
    return { edition, work, authorIds: authorIds(edition, work) };
  });
  const book = books[wanted];
  const records =
    people === "authors"
      ? // A run of many editions has more authors than one request takes.
        // All are read, so that the requests never tell which book it is.
        await steps.all(
          books.flatMap((b) => b.authorIds),
          "P",
          new Set(book?.authorIds),
        )
      : new Map<string, CatalogRecord>();
  steps.finish();
  if (book === undefined) return undefined;
  return {
    ...(book.edition === undefined ? {} : { edition: book.edition }),
    ...(book.work === undefined ? {} : { work: book.work }),
    authors: book.authorIds.flatMap((id) => records.get(id) ?? []),
  };
}

/**
 * Identifiers in the host's schemes.
 *
 * @param ids - Normalized identifiers.
 * @returns The same identifiers, without those of sources `plugin.toml`
 *   does not declare: the host would drop them.
 */
function hostIdentifiers(ids: readonly IndexedId[]): Identifier[] {
  return ids.flatMap((id): Identifier[] => {
    const { scheme, value } = id;
    if (scheme === "olid") return [{ scheme: "openLibraryEdition", value }];
    if (scheme !== "source") return [{ scheme, value }];
    if (value.startsWith(HARDCOVER))
      return [
        {
          scheme: id.level === "work" ? "hardcoverBook" : "hardcoverEdition",
          value: value.slice(HARDCOVER.length),
        },
      ];
    return id.level === "edition" && value.startsWith(`${LIBRIVOX}:`)
      ? [{ scheme: "sourceEdition", value }]
      : [];
  });
}

/**
 * A person's credit in their usual part.
 *
 * @param name - Their name.
 * @param role - What they did.
 * @returns The credit.
 */
function credit(name: string, role: "author" | "narrator"): MetadataRecord["credits"][number] {
  return { name, role, level: "roleDefault" };
}

/**
 * Maps a book to a metadata record. The edition's own statements come
 * first; the work stands in for a description, and leads for genres and
 * series, which describe the work.
 *
 * @param book - The book.
 * @param ask - The identifier it was asked by; none for a book found by its
 *   title. That is a likeness, so its record then names no identifier and
 *   its credits no person id: the host joins people who share one.
 * @returns The record, or `undefined` when the catalog has no title for it.
 */
export function recordOf(book: Book, ask?: Ask): MetadataRecord | undefined {
  const { edition, work } = book;
  const title = edition?.name ?? work?.name;
  if (title === undefined) return undefined;
  const media = edition?.media ?? "print";
  const identifiers = hostIdentifiers(edition?.identifiers ?? []);
  if (ask !== undefined) {
    const asked =
      ask.kind === "index"
        ? hostIdentifiers([ask.id])
        : ask.kind === "work" && ask.olid !== undefined
          ? [{ scheme: "openLibraryWork" as const, value: ask.olid }]
          : [];
    for (const id of asked)
      if (!identifiers.some((i) => i.scheme === id.scheme && i.value === id.value))
        identifiers.unshift(id);
    if (edition !== undefined) identifiers.push({ scheme: "catalogEdition", value: edition.id });
    const workId = work?.id ?? edition?.work;
    if (workId !== undefined) identifiers.push({ scheme: "catalogWork", value: workId });
    // The host puts works that share an id under one book, so a translation
    // names its original's id beside its own.
    if (work?.original !== undefined)
      identifiers.push({ scheme: "catalogWork", value: work.original });
  }
  const genres = work !== undefined && work.genres.length > 0 ? work.genres : edition?.genres;
  const series =
    work !== undefined && work.series.length > 0 && edition?.seriesStated !== true
      ? work.series
      : edition?.series;
  const known = book.authors.flatMap((a) =>
    a.name === undefined
      ? []
      : [
          {
            ...credit(a.name, "author"),
            ...(ask === undefined ? {} : { storeContributorId: a.id }),
          },
        ],
  );
  // The names libraries state lead. A name that is one of the catalog's
  // people keeps that person's id.
  const stated = (edition?.authorNames ?? []).slice(0, MAX_AUTHORS);
  const authors =
    stated.length === 0
      ? known
      : stated.map((name) => ({
          ...known.find((person) => sameName(person.name, name)),
          ...credit(name, "author"),
        }));
  const record: MetadataRecord = {
    title,
    abridgement:
      edition?.abridged === undefined ? "unknown" : edition.abridged ? "abridged" : "unabridged",
    workKind: "book",
    expressionKind: media === "audio" ? "narration" : "text",
    mediaKind: media,
    identifiers,
    credits: [...authors, ...(edition?.narrators ?? []).map((name) => credit(name, "narrator"))],
    seriesEntries: (series ?? []).map((s) =>
      s.place === undefined ? { name: s.name } : { name: s.name, position: s.place },
    ),
    genres: (genres ?? []).map((name) => ({ path: [{ name }] })),
  };
  if (edition?.subtitle !== undefined) record.subtitle = edition.subtitle;
  const description = edition?.description ?? work?.description;
  if (description !== undefined) record.description = description;
  const cover = edition?.covers[0];
  if (cover !== undefined) record.coverUrl = `https://covers.openlibrary.org/b/id/${cover}-L.jpg`;
  const publisher = edition?.publishers[0];
  if (publisher !== undefined) record.publisher = publisher;
  const published = edition === undefined ? work?.published : edition.published;
  if (published !== undefined) record.publishedAt = published;
  if (edition?.minutes !== undefined) record.lengthMinutes = edition.minutes;
  const language = edition?.languages[0];
  if (language !== undefined) record.language = language;
  return record;
}

/**
 * Whether two spellings are one name: `J.R.R. Tolkien` and `J. R. R. Tolkien`.
 *
 * @param a - One name.
 * @param b - The other.
 * @returns True when their letters and digits are the same.
 */
function sameName(a: string, b: string): boolean {
  const plain = (name: string): string =>
    name
      .normalize("NFKD")
      .replace(/[^\p{L}\p{N}]/gu, "")
      .toLowerCase();
  return plain(a) === plain(b) && plain(a) !== "";
}

/**
 * Whether an English text answers a call.
 *
 * @param languages - Wanted language tags; none means any.
 * @returns True when English was asked for or anything will do.
 */
function wantsEnglish(languages: readonly string[]): boolean {
  return (
    languages.length === 0 ||
    languages.some((l) => l.trim().split(/[-_]/)[0]?.toLowerCase() === ARTICLE_LANGUAGE)
  );
}

/**
 * The permanent address of the article revision a text was read from.
 *
 * @param article - The text and its credit.
 * @returns The address the credit links to.
 */
function articleUrl(article: Article): string {
  const query = new URLSearchParams([
    ["title", article.article.replaceAll(" ", "_")],
    ["oldid", article.revision],
  ]);
  return `https://en.wikipedia.org/w/index.php?${query.toString()}`;
}

/**
 * Answers `MetadataProvider.lookup`.
 *
 * @param client - The catalog connection.
 * @param params - Lookup params from the host.
 * @returns The record of the first identifier the catalog knows; empty when
 *   it knows none of those tried.
 * @throws {ProviderFailure} When a request fails.
 */
export async function lookup(
  client: CatalogClient,
  params: MetadataLookupParams,
): Promise<MetadataRecord[]> {
  for (const ask of await asksOf(params.identifiers)) {
    const book = await findBook(client, ask, "authors");
    if (book === undefined) continue;
    const record = recordOf(book, ask);
    return record === undefined ? [] : [record];
  }
  return [];
}

/**
 * One of a work's audio editions as the host takes it.
 *
 * @param edition - The edition.
 * @param title - The work's title.
 * @param workId - The work's catalog id.
 * @returns The record.
 */
function audioRecord(edition: AudioEdition, title: string, workId: string): MetadataRecord {
  return {
    title,
    abridgement: "unknown",
    workKind: "book",
    expressionKind: "narration",
    mediaKind: "audio",
    identifiers: [
      ...hostIdentifiers(edition.identifiers),
      { scheme: "catalogEdition", value: edition.id },
      { scheme: "catalogWork", value: workId },
    ],
    credits: [],
    seriesEntries: [],
    genres: [],
  };
}

/**
 * Whether a call's wanted carriers include one.
 *
 * @param wanted - The wanted carriers; none means any.
 * @param media - The carrier.
 * @returns True when it is wanted.
 */
function wantsMedia(wanted: readonly MediaKind[], media: MediaKind): boolean {
  return wanted.length === 0 || wanted.includes(media);
}

/** No id at all, for reads whose gaps are no failure. */
const NOTHING: ReadonlySet<string> = new Set();

/**
 * Answers `MetadataProvider.editions`: the work each asked identifier
 * belongs to and that work's audio editions.
 *
 * The host asks this of the books in a storefront's public lists, many at
 * once, so all of them share each step's requests: one lookup, then the
 * runs' editions, then their works, whose records list the audio editions.
 * Each book still brings its whole run ({@link coverOf}). Editions in other
 * carriers are not listed, because a work's record does not say what they
 * are.
 *
 * @param client - The catalog connection.
 * @param params - The asked identifiers and the wanted carriers.
 * @returns A group for each distinct identifier the catalog can place; none
 *   for a book whose record the service did not read as far as.
 * @throws {ProviderFailure} When a request fails.
 */
export async function editions(
  client: CatalogClient,
  params: MetadataEditionsParams,
): Promise<MetadataEditions> {
  const distinct = new Map(params.identifiers.map((id) => [JSON.stringify(id), id]));
  const asked: { readonly identifier: Identifier; readonly ask: Ask; readonly key?: string }[] = [];
  for (const identifier of distinct.values()) {
    const ask = await askOf(identifier);
    if (ask === undefined) continue;
    asked.push(
      ask.kind === "index" ? { identifier, ask, key: await indexKey(ask.id) } : { identifier, ask },
    );
  }
  const keys = [...new Set(asked.flatMap(({ key }) => key ?? []))];
  const rows = keys.length === 0 ? new Map<string, IndexRow[]>() : await client.rowsOfAll(keys);
  // Which edition or work each identifier leads to, and what is read for it.
  const wantedEditions = new Map<Identifier, readonly string[]>();
  const wantedWorks = new Map<Identifier, readonly string[]>();
  const editionIds: string[] = [];
  const workIds: string[] = [];
  for (const { identifier, ask, key } of asked) {
    if (ask.kind === "work") {
      wantedWorks.set(identifier, [ask.id]);
      workIds.push(ask.id);
    } else if (ask.kind === "edition") {
      wantedEditions.set(identifier, [ask.id]);
      editionIds.push(ask.id);
    } else if (key !== undefined) {
      const run = indexRun(rows.get(key) ?? [], key, ask.id);
      if (run === undefined) continue;
      const work = namesWork(ask);
      (work ? wantedWorks : wantedEditions).set(identifier, run.wanted);
      (work ? workIds : editionIds).push(...run.ids);
    }
  }
  // Nothing is needed here: the service cuts the same crowded prefixes short
  // each time, and one such book must not fail the whole batch again and
  // again. It is left out instead.
  const steps = new Steps(client);
  const records = await steps.all(editionIds, "E", NOTHING);
  for (const [identifier, ids] of wantedEditions) {
    const workId = ids.flatMap((id) => records.get(id) ?? [])[0]?.work;
    if (workId !== undefined) wantedWorks.set(identifier, [workId]);
  }
  // An edition asked by its catalog id has the neighbours its prefix answered.
  for (const { ask } of asked)
    if (ask.kind === "edition") editionIds.push(...(recordRun(records, ask.id) ?? []));
  workIds.push(...editionIds.flatMap((id) => records.get(id)?.work ?? []));
  const works = await steps.all(workIds, "W", NOTHING);
  const groups: MetadataEditionGroup[] = [];
  for (const [identifier, ids] of wantedWorks) {
    const [work] = ids.flatMap((one) => works.get(one) ?? []);
    if (work === undefined) continue;
    const { id, name, audio } = work;
    groups.push({
      identifier,
      workIdentifiers: [{ scheme: "catalogWork", value: id }],
      editions:
        name === undefined || !wantsMedia(params.mediaKinds, "audio")
          ? []
          : audio.map((edition) => audioRecord(edition, name, id)),
      otherIdentifiers: [],
    });
  }
  return { groups };
}

/**
 * How much a work's record tells, to put the fuller of two records of one
 * book first.
 *
 * @param work - The work.
 * @returns A count of the texts and lists it has.
 */
function fullness(work: CatalogRecord): number {
  return [
    work.description !== undefined,
    work.plot !== undefined,
    work.genres.length > 0,
    work.series.length > 0,
  ].filter(Boolean).length;
}

/**
 * How many works of each title a search reads, so that together they stay
 * within {@link MAX_SEARCH_WORKS}: what titles with few works leave unused
 * goes to those with many.
 *
 * @param counts - Works of each title of a run.
 * @returns The most works to read of one title.
 */
export function worksEach(counts: readonly number[]): number {
  let left = MAX_SEARCH_WORKS;
  const ascending = [...counts].sort((a, b) => a - b);
  for (const [i, count] of ascending.entries()) {
    const share = Math.floor(left / (ascending.length - i));
    if (count > share) return share;
    left -= count;
  }
  return MAX_SEARCH_WORKS;
}

/**
 * Answers `MetadataProvider.search`: the works that carry the title and
 * have an author of the name.
 *
 * The title is looked up by the hash of its normalized spelling, so the
 * catalog sees 20 bits of a hash and never the title or the name. The works
 * behind it are read together with those of at least three other titles, a
 * fixed run as in {@link findBook}, and the author is compared here.
 *
 * A title alone names no book, so nothing is asked without an author. What
 * is found is a likeness, not an identity: the records carry no identifier
 * and no person id. Each bears the asked title, since that is the title its
 * key says an edition of the work has; the work's own may lack a subtitle.
 *
 * @param client - The catalog connection.
 * @param params - Title, author and result cap.
 * @returns The matching works, the fullest record first.
 * @throws {ProviderFailure} When a request fails.
 */
export async function search(
  client: CatalogClient,
  params: MetadataSearchParams,
): Promise<MetadataRecord[]> {
  const name = foldName(params.author ?? "");
  const key = name === "" ? undefined : await titleKey(params.title);
  if (key === undefined) return [];
  const titles = new Map<string, string[]>();
  const page = await client.titles(key);
  for (const row of page.rows) {
    if (row.scheme !== TITLE_SCHEME) continue;
    const ids = titles.get(row.key) ?? [];
    ids.push(catalogId("W", row.cid));
    titles.set(row.key, ids);
  }
  const keys = [...titles.keys()];
  const at = keys.indexOf(key);
  if (at < 0) return [];
  const run = coverOf(keys, at);
  const each = worksEach(run.map((title) => titles.get(title)?.length ?? 0));
  const worksOf = (title: string): string[] => (titles.get(title) ?? []).slice(0, each);
  const wanted = new Set(worksOf(key));
  const steps = new Steps(client);
  const works = page.records ?? (await steps.all(run.flatMap(worksOf), "W", wanted));
  const candidates = [...wanted].flatMap((id) => works.get(id) ?? []);
  // Every work's first author before any second one, so a cut costs least.
  const read = run.flatMap(worksOf).flatMap((id) => works.get(id) ?? []);
  const authors: string[] = [];
  for (let place = 0; place < MAX_AUTHORS; place++)
    for (const work of read) authors.push(...work.authors.slice(place, place + 1));
  const selected = [...new Set(authors)].slice(0, MAX_SEARCH_AUTHORS);
  // Apply the same author budget even when the page contains more neighbours.
  const people = page.records
    ? new Map(
        selected.flatMap((id) => {
          const person = page.records?.get(id);
          return person ? [[id, person] as const] : [];
        }),
      )
    : await steps.all(
        selected,
        "P",
        new Set(candidates.flatMap((work) => authorIds(undefined, work))),
      );
  steps.finish();
  return candidates
    .map((work) => ({
      work,
      authors: authorIds(undefined, work).flatMap((id) => people.get(id) ?? []),
    }))
    .filter((book) => book.authors.some((author) => isCalled(author, name)))
    .sort((a, b) => fullness(b.work) - fullness(a.work))
    .flatMap((book) => recordOf(book) ?? [])
    .map((record) => ({ ...record, title: params.title.trim() }))
    .slice(0, params.limit ?? DEFAULT_SEARCH_LIMIT);
}

/**
 * Answers `MetadataProvider.passages` with the plot section the catalog
 * keeps of the work's English Wikipedia article.
 *
 * @param client - The catalog connection.
 * @param params - One work's identifiers and the wanted languages.
 * @returns At most one plot; none, without a request, when English is not wanted.
 * @throws {ProviderFailure} When a request fails.
 */
export async function passages(
  client: CatalogClient,
  params: MetadataPassagesParams,
): Promise<MetadataPassages> {
  if (!wantsEnglish(params.languages)) return { passages: [] };
  for (const ask of await asksOf(params.identifiers)) {
    const book = await findBook(client, ask, "none");
    if (book === undefined) continue;
    const plot = book.work?.plot ?? book.edition?.plot;
    if (plot === undefined) return { passages: [] };
    return {
      passages: [
        {
          kind: "plot",
          language: ARTICLE_LANGUAGE,
          text: plot.text,
          sourceUrl: articleUrl(plot),
          revision: plot.revision,
          licence: ARTICLE_LICENCE,
          title: plot.article,
        },
      ],
    };
  }
  return { passages: [] };
}

/**
 * A name reduced to its letters and digits, so `Tolkien, J. R. R.`,
 * `J.R.R. Tolkien` and `JRR Tolkien` compare equal.
 *
 * @param name - A person's name.
 * @returns The reduced name; empty when it has no letter or digit.
 */
export function foldName(name: string): string {
  const parts = name.split(",");
  const ordered = parts.length === 2 ? `${parts[1] ?? ""} ${parts[0] ?? ""}` : name;
  return foldLetters(ordered).replace(/[^\p{L}\p{N}]+/gu, "");
}

/**
 * Whether a person goes by a name.
 *
 * @param person - The person's record.
 * @param name - A name from {@link foldName}.
 * @returns True when one of their names folds to it.
 */
function isCalled(person: CatalogRecord, name: string): boolean {
  return [person.name, ...person.otherNames].some((n) => n !== undefined && foldName(n) === name);
}

/**
 * The answer for one person's record.
 *
 * @param person - The record, if the person was found.
 * @returns Their biography when the catalog keeps one.
 */
function personAnswer(person: CatalogRecord | undefined): MetadataPerson {
  const bio = person?.bio;
  if (bio === undefined) return { biographies: [], pictures: [] };
  return {
    biographies: [
      {
        language: ARTICLE_LANGUAGE,
        text: bio.text,
        sourceName: "Wikipedia",
        sourceUrl: articleUrl(bio),
        revision: bio.revision,
        licence: ARTICLE_LICENCE,
      },
    ],
    pictures: [],
  };
}

/**
 * Answers `MetadataProvider.person` with the introduction of the person's
 * English Wikipedia article.
 *
 * An author is found as one of the authors of a book of theirs, by the
 * catalog's own id (a lookup's credits carry it), their Open Library id or
 * their name. Reading the author's record alone would be cheaper, but
 * after a lookup it would tell the catalog which book of the run was meant.
 * It is the fallback for a person no known book leads to. A name alone
 * finds nobody.
 *
 * @param client - The catalog connection.
 * @param params - The person's name, roles, ids and books, and the wanted languages.
 * @returns At most one biography; no pictures.
 * @throws {ProviderFailure} When a request fails.
 */
export async function person(
  client: CatalogClient,
  params: MetadataPersonParams,
): Promise<MetadataPerson> {
  if (!wantsEnglish(params.languages)) return personAnswer(undefined);
  let id = params.ids.find(
    (i) => i.source === "catalog" && catalogIdHex(i.value, "P") !== undefined,
  )?.value;
  if (id === undefined) {
    for (const { source, value } of params.ids) {
      const olid = source === "openlibrary" ? normalizeOlid(value, "A") : undefined;
      if (olid === undefined) continue;
      id = await openLibraryCatalogId("P", olid);
      break;
    }
  }
  const name = foldName(params.name);
  if (params.roles.includes("author")) {
    for (const ask of await asksOf(params.workIdentifiers)) {
      const book = await findBook(client, ask, "authors");
      if (book === undefined) continue;
      const known = book.authors.find((a) => a.id === id);
      if (known !== undefined) return personAnswer(known);
      const same = name === "" ? [] : book.authors.filter((a) => isCalled(a, name));
      if (same.length === 1) return personAnswer(same[0]);
      break;
    }
  }
  if (id === undefined) return personAnswer(undefined);
  const steps = new Steps(client);
  const record = (await steps.records([id], "P", [id])).get(id);
  steps.finish();
  return personAnswer(record);
}
