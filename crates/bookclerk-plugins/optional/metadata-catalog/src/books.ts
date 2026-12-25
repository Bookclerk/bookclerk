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
  FIRST_NAME_SCHEME,
  MAX_PREFIXES,
  SCHEMES,
  TITLE_SCHEME,
  catalogId,
  catalogIdHex,
  coverOf,
  foldLetters,
  indexKey,
  normalizeAsin,
  normalizeIsbn,
  normalizeOlid,
  openLibraryCatalogId,
  titleKey,
  type Article,
  type CatalogRecord,
  type IdLetter,
  type IndexedId,
} from "./protocol.ts";

/** Most identifiers of editions one call tries, each on its own. */
export const MAX_EDITION_TRIES = 2;

/** Edition identifiers in the order they are tried: the likeliest known first. */
const TRY_ORDER: readonly IndexedId["scheme"][] = ["olid", "isbn", "asin"];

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

/** What a call asks the catalog for: an edition's identifier or a work. */
export type Ask =
  | {
      /** An identifier in the index. */
      readonly kind: "edition";
      /** The identifier. */
      readonly id: IndexedId;
    }
  | {
      /** An Open Library work. */
      readonly kind: "work";
      /** Its Open Library id. */
      readonly olid: string;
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
 * The asks a call's identifiers allow: at most {@link MAX_EDITION_TRIES}
 * identifiers of editions, since they say more, then one work.
 *
 * @param identifiers - Identifiers from the host.
 * @returns Distinct asks, in the host's order within each scheme.
 */
export function asksOf(identifiers: readonly Identifier[]): Ask[] {
  const editions = new Map<string, IndexedId>();
  const works: Ask[] = [];
  for (const { scheme, value } of identifiers) {
    let id: IndexedId | undefined;
    if (scheme === "isbn") {
      const isbn = normalizeIsbn(value);
      id = isbn === undefined ? undefined : { scheme: "isbn", value: isbn };
    } else if (scheme === "asin") {
      const asin = normalizeAsin(value);
      id = asin === undefined ? undefined : { scheme: "asin", value: asin };
    } else if (scheme === "openLibraryEdition") {
      const olid = normalizeOlid(value, "M");
      id = olid === undefined ? undefined : { scheme: "olid", value: olid };
    } else if (scheme === "openLibraryWork") {
      const olid = normalizeOlid(value, "W");
      if (olid !== undefined) works.push({ kind: "work", olid });
    }
    if (id !== undefined) editions.set(`${id.scheme}:${id.value}`, id);
  }
  const ordered = [...editions.values()].sort(
    (a, b) => TRY_ORDER.indexOf(a.scheme) - TRY_ORDER.indexOf(b.scheme),
  );
  return [
    ...ordered.slice(0, MAX_EDITION_TRIES).map((id): Ask => ({ kind: "edition", id })),
    ...works.slice(0, 1),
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
  if (ask.kind === "edition") {
    const key = await indexKey(ask.id);
    // Rows of names share the prefixes; one of them would be no cover here.
    const rows = (await client.rows(key)).filter((r) => r.scheme < FIRST_NAME_SCHEME);
    const at = rows.findIndex((r) => r.key === key && r.scheme === SCHEMES[ask.id.scheme]);
    const row = rows[at];
    if (row === undefined) return undefined;
    const ids = coverOf(rows, at).map((r) => catalogId("E", r.cid));
    const id = catalogId("E", row.cid);
    const editions = await client.records(ids, "E", [id]);
    wanted = ids.indexOf(id);
    const workId = editions.get(id)?.work;
    if (!editions.has(id)) return undefined;
    run = ids.map((id) => {
      const edition = editions.get(id);
      return edition === undefined ? { workId: undefined } : { edition, workId: edition.work };
    });
    works = await client.records(
      run.flatMap((b) => b.workId ?? []),
      "W",
      workId === undefined ? [] : [workId],
    );
  } else {
    const id = await openLibraryCatalogId("W", ask.olid);
    works = await client.records([id], "W", [id]);
    const ids = [...works.values()].filter((r) => r.letter === "W").map((r) => r.id);
    const at = ids.indexOf(id);
    if (at < 0) return undefined;
    const cover = coverOf(ids, at);
    wanted = cover.indexOf(id);
    run = cover.map((workId) => ({ workId }));
  }
  const books = run.map(({ edition, workId }) => {
    const work = workId === undefined ? undefined : works.get(workId);
    return { edition, work, authorIds: authorIds(edition, work) };
  });
  const book = books[wanted];
  if (book === undefined) return undefined;
  const records =
    people === "authors"
      ? await client.records(
          books.flatMap((b) => b.authorIds),
          "P",
          book.authorIds,
        )
      : new Map<string, CatalogRecord>();
  return {
    ...(book.edition === undefined ? {} : { edition: book.edition }),
    ...(book.work === undefined ? {} : { work: book.work }),
    authors: book.authorIds.flatMap((id) => records.get(id) ?? []),
  };
}

/**
 * The host's identifiers of an edition.
 *
 * @param ids - The edition's normalized identifiers.
 * @returns The same identifiers in the host's schemes.
 */
function hostIdentifiers(ids: readonly IndexedId[]): Identifier[] {
  return ids.map(({ scheme, value }) => ({
    scheme: scheme === "olid" ? "openLibraryEdition" : scheme,
    value,
  }));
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
  const [asked] =
    ask === undefined
      ? []
      : ask.kind === "work"
        ? [{ scheme: "openLibraryWork" as const, value: ask.olid }]
        : hostIdentifiers([ask.id]);
  if (
    asked !== undefined &&
    !identifiers.some((i) => i.scheme === asked.scheme && i.value === asked.value)
  )
    identifiers.unshift(asked);
  const genres = work !== undefined && work.genres.length > 0 ? work.genres : edition?.genres;
  const series = work !== undefined && work.series.length > 0 ? work.series : edition?.series;
  const record: MetadataRecord = {
    title,
    abridgement: "unknown",
    workKind: "book",
    expressionKind: media === "audio" ? "narration" : "text",
    mediaKind: media,
    identifiers,
    credits: book.authors.flatMap((a) =>
      a.name === undefined
        ? []
        : [
            {
              name: a.name,
              role: "author",
              level: "roleDefault",
              ...(ask === undefined ? {} : { storeContributorId: a.id }),
            },
          ],
    ),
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
  const language = edition?.languages[0];
  if (language !== undefined) record.language = language;
  return record;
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
  for (const ask of asksOf(params.identifiers)) {
    const book = await findBook(client, ask, "authors");
    if (book === undefined) continue;
    const record = recordOf(book, ask);
    return record === undefined ? [] : [record];
  }
  return [];
}

/**
 * Reads any number of records, as many requests as that takes.
 *
 * @param client - The catalog connection.
 * @param ids - Catalog ids of one kind.
 * @param letter - What the ids name.
 * @param needed - The ids the answer depends on.
 * @returns The records by id.
 * @throws {ProviderFailure} When a request fails.
 */
async function readAll(
  client: CatalogClient,
  ids: readonly string[],
  letter: IdLetter,
  needed: ReadonlySet<string>,
): Promise<Map<string, CatalogRecord>> {
  const all = new Map<string, CatalogRecord>();
  const sorted = [...new Set(ids)].sort();
  for (let at = 0; at < sorted.length; at += MAX_PREFIXES) {
    const part = sorted.slice(at, at + MAX_PREFIXES);
    const wanted = part.filter((id) => needed.has(id));
    for (const [id, record] of await client.records(part, letter, wanted)) all.set(id, record);
  }
  return all;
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
  for (const row of await client.rows(key)) {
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
  const works = await readAll(client, run.flatMap(worksOf), "W", wanted);
  const candidates = [...wanted].flatMap((id) => works.get(id) ?? []);
  // Every work's first author before any second one, so a cut costs least.
  const read = run.flatMap(worksOf).flatMap((id) => works.get(id) ?? []);
  const authors: string[] = [];
  for (let place = 0; place < MAX_AUTHORS; place++)
    for (const work of read) authors.push(...work.authors.slice(place, place + 1));
  const people = await readAll(
    client,
    [...new Set(authors)].slice(0, MAX_SEARCH_AUTHORS),
    "P",
    new Set(candidates.flatMap((work) => authorIds(undefined, work))),
  );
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
  for (const ask of asksOf(params.identifiers)) {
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
    for (const ask of asksOf(params.workIdentifiers)) {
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
  return personAnswer((await client.records([id], "P", [id])).get(id));
}
