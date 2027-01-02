// Search over the catalog's described works, by words and by meaning
// (docs/adr/global-catalog.md#search).
//
// A work's score is half what the search's words count for in its text and
// half how close the text's vector is to the search's. The files are
// search-files.ts's; which bytes to read is decided here and the reads are
// passed in, so this module is sans-IO. The words searched for are used for
// the one call and never logged.

import {
  addPostings,
  closenessTo,
  copyKey,
  findTerm,
  postingRows,
  readCenters,
  rowBytes,
  searchFilePath,
  SearchRows,
  TERM_PAGE,
  termPage,
  type Centers,
  type SearchFile,
  type SearchManifest,
  type TermEntry,
} from "./search-files.ts";
import { votedLanguage } from "./search-languages.ts";
import {
  askedTitleTerms,
  foldedWords,
  searchTerms,
  termHash,
  titleLevel,
  titleTerm,
} from "./search-terms.ts";

/** Longest search read, in characters; the rest of a longer one is ignored. */
export const MAX_SEARCH = 1600;

/** Most works one search answers. */
export const MAX_FOUND = 50;

/** Works answered when the search does not say. */
export const DEFAULT_FOUND = 10;

/** Most different words of a search that are looked up, the first ones. */
const MAX_LOOKUPS = 64;

/** Most words of a search that count, the rarest ones. */
const MAX_TERMS = 32;

/** How much one search reads. */
export interface SearchReads {
  /** Most bytes of posting lists; the most common words go first. */
  readonly postingBytes: number;
  /** Score at most this many works by meaning before considering word-only hits. */
  readonly nearWorks: number;
  /** Most clusters. */
  readonly nearClusters: number;
  /** Works outside those clusters, for their words alone. */
  readonly wordWorks: number;
}

/** What a search for books reads. */
export const BOOK_READS: SearchReads = {
  postingBytes: 4 * 1024 * 1024,
  nearWorks: 8192,
  nearClusters: 24,
  wordWorks: 32,
};

/** How a search weighs what it compares. */
export interface Weighing {
  /** Cuts the search into the terms the sets were built with. */
  readonly terms: (text: string) => string[];
  /** The search's pairs of words (wordPairs), where the sets have them. */
  readonly pairs?: (text: string) => string[];
  /** Share of a score its words are, by how many terms the search has; meaning is the rest. */
  readonly wordShare: (terms: number) => number;
  /** Languages the search may be in (guessLanguages); works in one of them come a little ahead. */
  readonly languages?: (text: string) => number[];
  /** What a work that is recommended most is ahead by. */
  readonly recommended?: number;
}

/** How books are weighed: half by words and half by meaning. */
export const BOOK_WEIGHING: Weighing = { terms: searchTerms, wordShare: () => 0.5 };

/** Most different pairs of a search that are looked up, the first ones. */
const MAX_PAIRS = 16;

/** What all the pairs of a search add to the share of its words. */
const PAIR_SHARE = 0.4;

/** What a work in the search's language is ahead by. */
const LANGUAGE_BOOST = 0.1;

/** Least fit by words at which a work says what language the search is in. */
const VOTING_FIT = 0.3;

/** Works weighed for each one asked for, since copies of one book fold together. */
const WEIGHED_PER_FOUND = 4;

/** Standard deviations above an unrelated work at which meaning counts in full. */
const FULL_DEVIATIONS = 8;

/** Standard deviations below which a work is no nearer than chance. */
const LEAST_DEVIATIONS = 1;

/**
 * Reads bytes of one file under `search/`. A generation's files never
 * change, and a range is always the same few: a cluster, a page, a list.
 */
export type RangeReader = (
  path: string,
  offset: number,
  length: number,
  objectSize?: number,
) => Promise<Uint8Array>;

/** A search's vector and what made it. */
export interface SearchVector {
  /** The model's revision. */
  readonly revision: string;
  /** The vector, of length one. */
  readonly vector: Float32Array;
}

/** A work a search found. */
export interface FoundBook {
  /** The work's catalog id. */
  readonly id: string;
  /** Its title; a very long one is cut. */
  readonly title: string;
  /** Its authors' names, as many as the search files hold. */
  readonly authors: readonly string[];
  /** How well it fits, from 0 to 1. */
  readonly score: number;
}

// A row can have a truncated display title. Carry its full copy key through
// ranking without exposing a bigint in the JSON or Worker RPC response.
const rowKeys = new WeakMap<FoundBook, bigint>();

/** Associate a ranked work with the identity stored by its index builder. */
export function keyedBook(book: FoundBook, key: bigint): FoundBook {
  rowKeys.set(book, key);
  return book;
}

/** Evidence-only results lack a packed row and use their visible metadata. */
export function bookKey(book: FoundBook): bigint {
  return rowKeys.get(book) ?? copyKey(book.title, book.authors[0] ?? "");
}

/** What a search answers. */
export interface Found {
  /** The works, best first. */
  readonly books: readonly FoundBook[];
  /** False when only words were compared, since the search had no vector. */
  readonly meaning: boolean;
}

/** The centers last read, and whose they are. */
export class CenterCache {
  /** The set they belong to. */
  private generation = "";
  /** Cache completed data only. Cloudflare scopes in-flight I/O to one request. */
  private centers: Centers | undefined;

  /**
   * A set's centers, read once.
   *
   * @param manifest - The set.
   * @param readRange - Reads file ranges.
   * @returns The centers, or undefined when the file is damaged.
   */
  async get(manifest: SearchManifest, readRange: RangeReader): Promise<Centers | undefined> {
    if (this.centers !== undefined && this.generation === manifest.generation) return this.centers;
    const path = searchFilePath(manifest.generation, "centers");
    const size = manifest.sizes.centers;
    const centers = readCenters(await readRange(path, 0, size, size), manifest);
    this.generation = manifest.generation;
    this.centers = centers;
    return centers;
  }
}

/** The live search set and how to read it. */
export interface SearchSet {
  /** Fetch a bounded whole final cluster for reuse across queries. */
  readonly alignClusters?: boolean;
  /** Its manifest. */
  readonly manifest: SearchManifest;
  /** Reads file ranges. */
  readonly readRange: RangeReader;
  /** The centers kept by this isolate. */
  readonly centers: CenterCache;
}

/**
 * What a word counts at most: more the fewer works hold it (BM25's idf).
 *
 * @param works - How many works there are.
 * @param holding - How many hold the word.
 * @returns Its worth, above 0.
 */
function wordWorth(works: number, holding: number): number {
  return Math.log(1 + (works - holding + 0.5) / (holding + 0.5));
}

/** One of the sets a search goes over, and how to read it. */
export interface ReadSet {
  /** Its manifest. */
  readonly manifest: SearchManifest;
  /** Reads bytes of one of its files. */
  readonly read: (file: SearchFile, offset: number, length: number) => Promise<Uint8Array>;
  /** Let a partial last cluster share the complete cluster cache entry. */
  readonly alignClusters?: boolean;
  /** Its centers; undefined when the file is damaged. */
  readonly centers: () => Promise<Centers | undefined>;
  /** Tells by its key whether a work is gone; without it none is. */
  readonly gone?: () => Promise<(key: string) => boolean>;
  /**
   * Set when works whose title is the search lead. `indexed`: the whole
   * titles are terms of the set too (titleTerm), so every one is found.
   * `ranked`: they are, with an author's name too, and the best known works
   * lead (titleLevel), but not the unknown ones of a title many share.
   * `read`: only the titles of the best works are compared (TITLES_READ).
   */
  readonly titles?: "indexed" | "ranked" | "read";
}

/**
 * Most works read for their words in place of ones that turn out to be gone.
 * That a work is gone shows only once its row is read.
 */
const MAX_REPLACED = 512;

/**
 * What a title that is the search adds to a work's share of the words, for
 * each level of how well known the work is: 1 where that is not told. The
 * share alone is at most 1, or 1 and PAIR_SHARE with pairs, so the sum tells
 * the two apart.
 */
const TITLE_SHARE = 8;

/** The highest level, a posting's full weight. */
const MOST_LEVELS = 255;

/** The level of a work that leads however many share its title: that of five editions. */
const KNOWN_LEVEL = titleLevel(5);

/** Works of one title that are few enough for any of them to lead; no more are read. */
const FEW_TITLED = 8;

/**
 * Parts a work's sum of shares.
 *
 * @param total - The sum.
 * @returns The level of its title, 0 when that is not the search, and the
 *   share of its words. A posting's weight is not exact, so the level is
 *   rounded.
 */
function partShare(total: number): { level: number; words: number } {
  const level = Math.floor((total + 0.5) / TITLE_SHARE);
  return { level, words: Math.max(0, total - level * TITLE_SHARE) };
}

/** Most works whose title is the search that lead; dozens can share one such as "True Crime". */
const MAX_TITLED = 3;

/** Most works read because their indexed title is the search, to choose those that lead. */
const TITLED_READ = 64;

/** Best works whose titles are compared with the search where they are no terms. */
const TITLES_READ = 256;

/** The posting lists of a search's words in one set. */
export type WordLists = readonly {
  /** The list. */
  readonly list: Uint8Array;
  /** What a full weight in it adds. */
  readonly share: number;
  /** The least weight in it that counts. */
  readonly least: number;
  /** Fraction of a word's worth granted for presence alone. */
  readonly coverage: number;
}[];

/**
 * Finds a word in a set.
 *
 * @param set - The set.
 * @param terms - The words' stems.
 * @returns Each one's entry, in order; one no work holds has no works.
 */
async function lookUp(
  { manifest, read }: Pick<ReadSet, "manifest" | "read">,
  terms: readonly string[],
): Promise<TermEntry[]> {
  const { terms: size, postings } = manifest.sizes;
  const reads = new Map<number, Promise<Uint8Array>>();
  return Promise.all(
    terms.map(async (term) => {
      const hash = termHash(term);
      const page = termPage(hash, size / TERM_PAGE);
      let bytes = reads.get(page);
      if (bytes === undefined) {
        bytes = read("terms", page * TERM_PAGE, TERM_PAGE);
        reads.set(page, bytes);
      }
      return findTerm(await bytes, hash, postings) ?? { works: 0, offset: 0, length: 0 };
    }),
  );
}

/**
 * Finds the works that hold a term.
 *
 * @param set - The set.
 * @param term - The term.
 * @returns Their rows, rising; none when no list is kept of it.
 */
export async function readTerm(
  set: Pick<ReadSet, "manifest" | "read">,
  term: string,
): Promise<number[]> {
  const [entry] = await lookUp(set, [term]);
  if (entry === undefined || entry.length === 0) return [];
  return postingRows(await set.read("postings", entry.offset, entry.length));
}

/** One global or single-set term directory and its bounded list reader. */
export interface WordDirectory {
  /** Number of works sharing this dictionary. */
  readonly works: number;
  /** Title conventions of this dictionary. */
  readonly titles: ReadSet["titles"];
  /** Read all requested term pages together. */
  readonly lookup: (terms: readonly string[]) => Promise<TermEntry[]>;
  /** Fetch one selected posting. */
  readonly posting: (entry: TermEntry) => Promise<Uint8Array>;
}

/**
 * Reads the posting lists of a search's words. A word counts the same in
 * every set: by how many works of all sets hold it. One that no work holds
 * counts toward the most a text could hold.
 *
 * @param text - The search.
 * @param sets - The sets.
 * @param most - Most bytes read.
 * @param how - How the search is cut into terms.
 * @param routing - Favor distinct words in longer routed queries.
 * @returns Each set's lists, that of a title that is the search among them
 *   (TITLE_SHARE); undefined when neither it nor a word of the search tells
 *   works apart.
 */
export async function wordLists(
  text: string,
  sets: readonly WordDirectory[],
  most: number,
  how: Weighing,
  routing?: {
    /** Fewest distinct stems for a descriptive search. */
    distinct: number;
    /** Share of each matching stem's worth independent of repeats and text length. */
    coverage: number;
    /** Report the directory selection before reading any posting bodies. */
    selected?: (hasTitle: boolean, matched: number, words: number) => void;
  },
): Promise<WordLists[] | undefined> {
  const words = [...new Set(how.terms(text))].slice(0, MAX_LOOKUPS);
  const pairs = [...new Set(how.pairs?.(text))].slice(0, MAX_PAIRS);
  const terms = [...words, ...pairs];
  // Share directory reads across words, pairs, title variants and author forms.
  const found = await Promise.all(
    sets.map((set) => {
      const title = set.titles === "indexed" ? titleTerm(text) : undefined;
      const extra = set.titles === "ranked" ? askedTitleTerms(text) : title ? [title] : [];
      return set.lookup([...terms, ...extra]);
    }),
  );
  // Reserve exact matches first. Never fetch a partial posting or spend a
  // separate allowance for each of the queried title and series variants.
  let bytes = 0;
  const titled = found.map((entries) =>
    entries.slice(terms.length).filter((entry) => {
      if (entry.length > most - bytes) return false;
      bytes += entry.length;
      return true;
    }),
  );
  const works = sets.reduce((sum, set) => sum + set.works, 0);
  const counted = terms
    .map((_, i) => {
      const entries = found.map((entries) => entries[i] as TermEntry);
      return {
        entries,
        pair: i >= words.length,
        works: entries.reduce((sum, entry) => sum + entry.works, 0),
        length: entries.reduce((sum, entry) => sum + entry.length, 0),
      };
    })
    .filter((term) => term.works === 0 || term.length > 0)
    .sort((a, b) => a.works - b.works);
  const rarest = counted.filter(({ pair }) => !pair).slice(0, MAX_TERMS);
  const kept = counted
    .filter((term) => term.pair || rarest.includes(term))
    // Rarest first, so one list too many ends it.
    .filter((term) => (bytes += term.length) <= most)
    .map((term) => ({ ...term, worth: wordWorth(works, Math.min(term.works, works)) }));
  const hasTitle = titled.some((list) => list.some((entry) => entry.length));
  routing?.selected?.(
    hasTitle,
    kept.filter(({ length, pair }) => length && !pair).length,
    words.length,
  );
  if (!hasTitle && !kept.some(({ length }) => length > 0)) return undefined;
  // An indexed name (including a title with its author) keeps the usual ranking.
  // Otherwise a synopsis covering many different words can beat a short title
  // that repeats just one. Each list contains a work at most once per stem.
  const coverage = routing && words.length >= routing.distinct && !hasTitle ? routing.coverage : 0;
  const totalOf = (pair: boolean): number =>
    kept.reduce((sum, term) => sum + (term.pair === pair ? term.worth : 0), 0);
  const [total, paired] = [totalOf(false), totalOf(true)];
  return Promise.all(
    sets.map(({ posting, titles }, set) =>
      Promise.all(
        [
          ...(titled[set] ?? []).map((entry) => ({
            entry,
            share: titles === "ranked" ? TITLE_SHARE * MOST_LEVELS : TITLE_SHARE,
            least: titles === "ranked" && entry.works > FEW_TITLED ? KNOWN_LEVEL : 0,
            coverage: 0,
          })),
          ...kept.map(({ entries, worth, pair }) => ({
            entry: entries[set],
            share: pair ? (PAIR_SHARE * worth) / paired : worth / total,
            least: 0,
            coverage: pair ? 0 : coverage,
          })),
        ].flatMap(({ entry, ...rest }) =>
          entry === undefined || entry.length === 0
            ? []
            : [posting(entry).then((list) => ({ list, ...rest }))],
        ),
      ),
    ),
  );
}

/** Rows of one set. */
interface RowRange {
  /** The set's number. */
  readonly set: number;
  /** The first row. */
  readonly first: number;
  /** Rows to score. */
  readonly count: number;
  /** Entire cluster when scoring only its prefix. */
  readonly clusterRows?: number;
}

/**
 * The clusters a search reads: the nearest ones of all sets, until they
 * hold enough works.
 *
 * @param query - The search's vector.
 * @param centers - Each set's centers; undefined for a set to leave out.
 * @param reads - How much may be read.
 * @returns Their rows.
 */
function nearClusters(
  query: Float32Array,
  centers: readonly (Centers | undefined)[],
  reads: SearchReads,
): RowRange[] {
  // The nearest few of each set are enough to find the nearest of all.
  const byNearness = centers
    .flatMap((own, set) => {
      if (own === undefined) return [];
      const near = closenessTo(query, own.centers, own.centerUnits);
      const filled = Array.from(near, (_, cluster) => cluster).filter(
        (cluster) => own.starts[cluster] !== (own.ends?.[cluster] ?? own.starts[cluster + 1]),
      );
      return filled
        .sort((a, b) => (near[b] as number) - (near[a] as number))
        .slice(0, reads.nearClusters)
        .map((cluster) => ({
          set,
          first: own.starts[cluster] as number,
          count:
            ((own.ends?.[cluster] ?? own.starts[cluster + 1]) as number) -
            (own.starts[cluster] as number),
          near: near[cluster] as number,
        }));
    })
    .sort((a, b) => b.near - a.near)
    .slice(0, reads.nearClusters);
  const out: RowRange[] = [];
  let rows = 0;
  for (const { set, first, count } of byNearness) {
    if (rows >= reads.nearWorks) break;
    // One huge cluster is read only as far as a search may read at all.
    const part = Math.min(count, reads.nearWorks - rows);
    rows += part;
    out.push({ set, first, count: part, clusterRows: count });
  }
  return out;
}

/**
 * How much a closeness counts, measured against how close the sample's
 * works are: nothing within a standard deviation of their mean, in full
 * from eight.
 *
 * @param query - The search's vector.
 * @param centers - The samples of the sets searched.
 * @returns A function from a cosine to 0 up to 1.
 */
function meaningScale(
  query: Float32Array,
  centers: readonly Centers[],
): (cosine: number) => number {
  const sample = centers.flatMap((own) => [...closenessTo(query, own.sample, own.sampleUnits)]);
  const mean = sample.reduce((sum, c) => sum + c, 0) / sample.length;
  const spread = Math.sqrt(sample.reduce((sum, c) => sum + (c - mean) ** 2, 0) / sample.length);
  return (cosine) => {
    const deviations = spread > 0 ? (cosine - mean) / spread : 0;
    return deviations < LEAST_DEVIATIONS ? 0 : Math.min(deviations / FULL_DEVIATIONS, 1);
  };
}

/** A work under consideration. */
export interface Candidate {
  /** A credited author matches the complete query during lexical fallback. */
  readonly credited?: boolean;
  /** The number of the set it is in. */
  readonly set: number;
  /** The rows it was read with. */
  readonly rows: SearchRows;
  /** Its place among them. */
  readonly at: number;
  /** Its score, which may pass 1 until it is answered. */
  readonly score: number;
  /** How well its words fit, from 0 to 1. */
  readonly fit: number;
  /** How close in meaning it is, a cosine; 0 when meaning was not compared. */
  readonly cosine: number;
}

/**
 * The best of some numbered values.
 *
 * @param values - The values.
 * @param most - How many to keep separately for titles and ordinary words.
 * @param touched - Nonzero ordinals encountered while accumulating sparse postings.
 * @returns Numbers of the highest values above 0, best first; of equals,
 *   the lower number.
 */
function best(values: Float32Array, most: number, touched?: number[]): number[] {
  // A heap would do; a rising floor does too, and stays short.
  // Titles must not raise the floor for ordinary words. Their extra points
  // are only for the reserved slots, even when every title is a copy.
  const words = { kept: [] as number[], floor: 0 };
  const titles = { kept: [] as number[], floor: 0 };
  const settle = (group: typeof words): number[] => {
    group.kept = group.kept
      .sort((a, b) => (values[b] as number) - (values[a] as number) || a - b)
      .slice(0, most);
    if (group.kept.length === most) group.floor = values[group.kept[most - 1] as number] as number;
    return group.kept;
  };
  const sparse =
    touched && touched.length < values.length / 8 ? touched.sort((a, b) => a - b) : undefined;
  for (let j = 0; j < (sparse?.length ?? values.length); j++) {
    const i = sparse?.[j] ?? j;
    const value = values[i] as number;
    if (value <= 0) continue;
    const group = value >= TITLE_SHARE - 0.5 ? titles : words;
    if (value <= group.floor) continue;
    group.kept.push(i);
    if (group.kept.length >= 4 * most) settle(group);
  }
  return [...settle(titles), ...settle(words)];
}

/**
 * How many results a search answers.
 *
 * @param limit - What was asked for.
 * @returns It, held within 1 to MAX_FOUND; DEFAULT_FOUND for no whole number.
 */
export function wantedOf(limit: number): number {
  return Number.isInteger(limit) ? Math.min(Math.max(limit, 1), MAX_FOUND) : DEFAULT_FOUND;
}

/**
 * Weighs works of one or more sets by words and meaning.
 *
 * The reads of all sets go side by side, but one set's totals are held at a
 * time: they take four bytes a work, and an isolate has 128 MB for all it does.
 *
 * @param text - The search.
 * @param wanted - Works wanted.
 * @param vector - The search's vector; a set another revision made is
 *   compared by words only.
 * @param sets - The sets.
 * @param reads - How much may be read, in all.
 * @param how - What counts how much; as for books unless told otherwise.
 * @returns The works that fit at all, best first, and whether any set was
 *   compared by meaning. Some may be gone: those near in meaning are not
 *   looked up, since all of them are here.
 */
export async function weighSets(
  text: string,
  wanted: number,
  vector: Promise<SearchVector | undefined>,
  sets: readonly ReadSet[],
  reads: SearchReads,
  how: Weighing = BOOK_WEIGHING,
): Promise<{ candidates: Candidate[]; meaning: boolean }> {
  const directories: WordDirectory[] = sets.map((set) => ({
    works: set.manifest.works,
    titles: set.titles,
    lookup: (terms) => lookUp(set, terms),
    posting: ({ offset, length }) => set.read("postings", offset, length),
  }));
  return weighRows(
    text,
    wanted,
    vector,
    sets,
    reads,
    how,
    wordLists(text.slice(0, MAX_SEARCH), directories, reads.postingBytes, how),
  );
}

/** A bounded physical shard. Global term and centroid routing can supply a subset of its rows. */
export type RowSet = Omit<ReadSet, "manifest"> & {
  /** A physical shard's width, vector space and row count. */
  readonly manifest: Pick<SearchManifest, "dims" | "revision" | "works">;
  /** Apply global tombstones, sparse posting scans and lexical fallback for missing vectors. */
  readonly routed?: boolean;
};

/** Apply a single global retrieval and ranking budget to all physical row files. */
export async function weighRows(
  text: string,
  wanted: number,
  vector: Promise<SearchVector | undefined>,
  sets: readonly RowSet[],
  reads: SearchReads,
  how: Weighing,
  postings: Promise<WordLists[] | undefined>,
): Promise<{ candidates: Candidate[]; meaning: boolean }> {
  const read = async ({
    set,
    first,
    count,
    clusterRows = count,
  }: RowRange): Promise<SearchRows> => {
    const { manifest, read, alignClusters } = sets[set] as RowSet;
    const size = rowBytes(manifest.dims);
    // Only the final cluster can be partial. Cache a stable range across
    // queries while keeping both the scoring and extra transfer bounded.
    const wanted = count * size;
    const length =
      alignClusters && (clusterRows - count) * size <= 512 * 1024 ? clusterRows * size : wanted;
    const bytes = await read("works", first * size, length);
    return new SearchRows(first, bytes.subarray(0, wanted), manifest.dims);
  };
  const byMeaning = async (): Promise<
    | {
        query: Float32Array;
        scale: (cosine: number) => number;
        compared: readonly boolean[];
        near: { set: number; rows: SearchRows }[];
      }
    | undefined
  > => {
    const made = await vector;
    if (made === undefined) return undefined;
    const query = made.vector;
    const centers = await Promise.all(
      sets.map(({ manifest, centers }) =>
        made.revision === manifest.revision && query.length === manifest.dims
          ? centers()
          : undefined,
      ),
    );
    const usable = centers.filter((own) => own !== undefined);
    if (usable.length === 0) return undefined;
    const near = await Promise.all(
      nearClusters(query, centers, reads).map(async (range) => ({
        set: range.set,
        rows: await read(range),
      })),
    );
    const compared = centers.map((own) => own !== undefined);
    return { query, scale: meaningScale(query, usable), compared, near };
  };
  const asked = text.slice(0, MAX_SEARCH);
  const [lists, meaning, gone] = await Promise.all([
    postings,
    byMeaning(),
    Promise.all(sets.map(({ gone }) => gone?.())),
  ]);

  let candidates: Candidate[] = [];
  let titled: (Candidate & { readonly level: number })[] = [];
  const wordShare = meaning === undefined ? 1 : how.wordShare(how.terms(asked).length);
  const weigh = (set: number, rows: SearchRows, shareOf: (row: number) => number): void => {
    const cosines = meaning?.compared[set] === true ? rows.closeness(meaning.query) : undefined;
    for (let at = 0; at < rows.count; at++) {
      if (sets[set]?.routed && gone[set]?.(rows.key(at))) continue;
      const cosine = cosines?.[at] ?? 0;
      const near = meaning === undefined ? 0 : meaning.scale(cosine);
      const { level, words } = partShare(shareOf(rows.first + at));
      const fit = Math.min(1, words);
      const score =
        sets[set]?.routed && !rows.hasVector(at) ? fit : wordShare * fit + (1 - wordShare) * near;
      const candidate = { set, rows, at, score, fit, cosine };
      if (level > 0) titled.push({ ...candidate, level });
      else if (score > 0) candidates.push(candidate);
    }
  };
  const most = meaning === undefined ? wanted * WEIGHED_PER_FOUND : reads.wordWorks;
  const titledRead = sets.some(({ titles }) => titles === "indexed")
    ? TITLED_READ
    : sets.some(({ titles }) => titles === "ranked")
      ? FEW_TITLED
      : 0;
  // Global term and centroid pages reserve some of the request budget for routed reads.
  const replacements = sets[0]?.routed ? 256 : MAX_REPLACED;
  // Refill copies from the existing replacement allowance. With no
  // removals, bound additional title reads by the indexed title limit.
  const removals = gone.some((own) => own !== undefined);
  const extra = removals ? replacements : titledRead === FEW_TITLED ? TITLED_READ - FEW_TITLED : 0;
  const listed = most + titledRead + extra;
  type Hit = { set: number; row: number; share: number };
  const byWords: Hit[] = [];
  const byTitle: Hit[] = [];
  const trim = (hits: Hit[]): void => {
    hits.sort((a, b) => b.share - a.share);
    if (hits.length > listed) hits.length = listed;
  };
  let totals = new Float32Array(0);
  sets.forEach(({ manifest: { works } }, set) => {
    const own = lists?.[set] ?? [];
    const near = (meaning?.near ?? []).filter((read) => read.set === set);
    if (own.length === 0) {
      for (const { rows } of near) weigh(set, rows, () => 0);
      return;
    }
    if (totals.length < works) totals = new Float32Array(works);
    const touched = sets[set]?.routed ? ([] as number[]) : undefined;
    const shares = totals.subarray(0, works);
    if (!touched) shares.fill(0);
    for (const { list, share, least, coverage } of own)
      addPostings(list, share, shares, least, touched, coverage, share >= TITLE_SHARE);
    for (const { rows } of near) {
      weigh(set, rows, (row) => shares[row] ?? 0);
      // Weighed, so not to be read again for their words.
      shares.fill(0, rows.first, rows.first + rows.count);
    }
    for (const row of best(shares, listed, touched)) {
      const share = shares[row] as number;
      const group = partShare(share).level > 0 ? byTitle : byWords;
      group.push({ set, row, share });
      if (group.length > 4 * listed) trim(group);
    }
    if (touched) for (const row of touched) shares[row] = 0;
  });
  trim(byTitle);
  trim(byWords);
  // Keep a full ordinary shortlist alongside the reserved title slots.
  // Extra titles can fill vacancies without expanding the read budget.
  const reserved = Math.min(titledRead, byTitle.length);
  const needed = most + reserved;
  // Refill a deleted or duplicate title from its list even with many
  // ordinary hits. Double the batch on each retry, sharing one global cap.
  const titleCopies = new Set<bigint>();
  let nonDeletedTitles = 0;
  let titlesRead = 0,
    wordsRead = 0,
    liveTitles = 0,
    liveWords = 0;
  let width = 0;
  while (titlesRead + wordsRead < listed) {
    const titlesLeft = byTitle.length - titlesRead;
    const wordsLeft = byWords.length - wordsRead;
    const short = needed - liveTitles - liveWords;
    // Only take a slot from the other list if it cannot supply enough rows.
    const needTitles = Math.min(titlesLeft, Math.max(0, reserved - liveTitles, short - wordsLeft));
    const needWords = Math.min(wordsLeft, Math.max(0, most - liveWords, short - titlesLeft));
    if (!needTitles && !needWords) break;
    // One duplicate can leave just one vacancy. Start its replacement
    // at the actual shortfall, doubling only if that refill also fails.
    // With tombstones an entire run of hits may have been removed.
    const room = Math.min(listed - titlesRead - wordsRead, Math.max(width, needTitles + needWords));
    if (removals || titlesRead + wordsRead > 0) width = room * 2;
    const titleCount = Math.min(
      titlesLeft,
      Math.ceil((room * needTitles) / (needTitles + needWords)),
    );
    const words = needWords ? Math.min(wordsLeft, room - titleCount) : 0;
    const titles = needTitles ? Math.min(titlesLeft, room - words) : 0;
    const batch = [
      ...byTitle.slice(titlesRead, titlesRead + titles),
      ...byWords.slice(wordsRead, wordsRead + words),
    ];
    titlesRead += titles;
    wordsRead += words;
    // Adjacent word hits need just one range. Keep the scoring order
    // unchanged even when file order differs, including ties and removals.
    const ranges: { set: number; first: number; count: number }[] = [];
    const locations = new Map<(typeof batch)[number], { index: number; at: number }>();
    for (const hit of [...batch].sort((a, b) => a.set - b.set || a.row - b.row)) {
      let range = ranges.at(-1);
      if (!range || range.set !== hit.set || range.first + range.count !== hit.row) {
        range = { set: hit.set, first: hit.row, count: 0 };
        ranges.push(range);
      }
      locations.set(hit, { index: ranges.length - 1, at: range.count++ });
    }

    const score = (hits: readonly Hit[], rows: readonly SearchRows[]) => {
      for (const hit of hits) {
        const { set, share } = hit;
        const place = locations.get(hit);
        if (!place) throw new Error("missing search row");
        const own = (rows[place.index] as SearchRows).single(place.at);
        if (!own || gone[set]?.(own.key(0)) === true) continue;
        if (partShare(share).level > 0) {
          nonDeletedTitles++;
          if (sets[set]?.titles === "ranked" && titleCopies.size < MAX_TITLED) {
            const book = own.work(0);
            if (book?.title) titleCopies.add(book.copyKey);
            liveTitles = titleCopies.size < MAX_TITLED ? titleCopies.size : nonDeletedTitles;
          } else liveTitles = nonDeletedTitles;
        } else liveWords++;
        weigh(set, own, () => share);
      }
    };

    // Three waves of six reads cover all reserved titles and ordinary
    // word hits that may establish a floor. Only try the first batch,
    // keeping coalesced reads, lexical fallback and tombstones unchanged.
    const prefix = 18;
    const next = batch[prefix];
    const staged =
      next &&
      titles === reserved &&
      titles <= prefix &&
      wanted <= prefix &&
      meaning &&
      how === BOOK_WEIGHING &&
      !removals &&
      titlesRead === titles &&
      wordsRead === words &&
      batch.length === ranges.length &&
      sets.every((s) => s.routed && s.titles === "ranked");

    // The remaining ordinary hits are ordered by descending word share.
    // Fit alone applies to a missing vector. A perfect semantic match can
    // add at most the remaining semantic weight to the weighted fit.
    const fit = staged ? Math.min(1, partShare(next.share).words) : 1;
    const ceiling = roundScore(Math.max(fit, wordShare * fit + (1 - wordShare)));
    if (ceiling >= 1) {
      score(batch, await Promise.all(ranges.map(read)));
      continue;
    }

    const loaded: SearchRows[] = [];
    const load = async (hits: readonly Hit[]) => {
      await Promise.all(
        hits.map(async (hit) => {
          const i = locations.get(hit)!.index;
          loaded[i] = await read(ranges[i]!);
        }),
      );
      score(hits, loaded);
    };
    await load(batch.slice(0, prefix));
    if (liveTitles === reserved) {
      // Finalize copies so a failed test leaves the original tie order
      // untouched. Count only distinct displayed books, and keep all ties.
      const ranked = finalize([...candidates], [...titled]);
      const visible = foundBooks(ranked.candidates, wanted, true);
      if ((visible.books[wanted - 1]?.score ?? 0) > ceiling) return ranked;
    }
    await load(batch.slice(prefix));
  }
  if (how.languages !== undefined) {
    const guessed = how.languages(asked);
    const voting = [...candidates, ...titled].filter(({ fit }) => fit >= VOTING_FIT);
    const own =
      guessed.length > 0
        ? guessed
        : votedLanguage(
            voting.map(({ rows, at, fit }) => ({ language: rows.marks(at).language, fit })),
          );
    const ahead = <T extends Candidate>(candidate: T): T => {
      const { language, recommended } = candidate.rows.marks(candidate.at);
      const more =
        (own.includes(language) ? LANGUAGE_BOOST : 0) +
        ((how.recommended ?? 0) * recommended) / 255;
      return { ...candidate, score: candidate.score + more };
    };
    candidates = candidates.map(ahead);
    titled = titled.map((own) => (own.score > 0 ? ahead(own) : own));
  }
  return finalize(candidates, titled);
  /** Apply title priority and order ordinary scores. Trial callers pass copies to sort. */
  function finalize(candidates: Candidate[], titled: (Candidate & { readonly level: number })[]) {
    // The scale ends at 1, so the very near ones are told apart by their closeness.
    const byFit = (a: Candidate, b: Candidate): number =>
      b.score - a.score || Number(!!b.credited) - Number(!!a.credited) || b.cosine - a.cosine;
    // The best of those titled as the search fit in full, whatever their texts
    // say; a leading article counts between them. The rest are works like any other.
    const spelled = foldedWords(text).join(" ");
    const title = titleTerm(text);
    const titleOf = ({ rows, at }: Candidate): string => rows.wholeTitle(at, text) ?? "";
    candidates.sort(byFit);
    // Existing book generations predate BM25F name weights. On a lexical
    // fallback prefer the author's own books to repeated mentions. Limit
    // decoding to the same short list inspected for title matches.
    if (!meaning && spelled) {
      for (const [i, candidate] of candidates.slice(0, TITLES_READ).entries()) {
        if (sets[candidate.set]?.titles !== "ranked") continue;
        const work = candidate.rows.work(candidate.at);
        if (work?.authors.some((author) => foldedWords(author).join(" ") === spelled))
          candidates[i] = { ...candidate, score: 1, credited: true };
      }
      candidates.sort(byFit);
    }
    const others = candidates.filter((own, i) => {
      const same =
        i < TITLES_READ &&
        sets[own.set]?.titles === "read" &&
        title !== undefined &&
        titleTerm(titleOf(own)) === title &&
        // One that is gone is left out later, and must not take a live one's place.
        gone[own.set]?.(own.rows.key(own.at)) !== true;
      if (same) titled.push({ ...own, level: 1 });
      return !same;
    });
    const whole = new Set(titled.filter((own) => foldedWords(titleOf(own)).join(" ") === spelled));
    titled.sort(
      (a, b) => b.level - a.level || Number(whole.has(b)) - Number(whole.has(a)) || byFit(a, b),
    );
    // Copies of a book consume only one of the leading slots. Shows and
    // episodes have distinct identities and retain their own deduplication.
    const promoted = new Set<bigint>();
    const lead: Candidate[] = [];
    const rest = [...others];
    for (const own of titled) {
      if (lead.length < MAX_TITLED) {
        if (sets[own.set]?.titles === "ranked") {
          const work = own.rows.work(own.at);
          if (!work?.title || promoted.has(work.copyKey)) continue;
          promoted.add(work.copyKey);
        }
        lead.push({ ...own, score: 1 });
      } else if (own.score > 0) rest.push(own);
    }
    const after = rest.sort(byFit).map((own) => ({ ...own, score: Math.min(own.score, 1) }));
    return { candidates: [...lead, ...after], meaning: meaning !== undefined };
  }
}

/**
 * A score as it is answered.
 *
 * @param score - From 0 to 1.
 * @returns It with three decimals.
 */
export function roundScore(score: number): number {
  return Math.round(score * 1000) / 1000;
}

/**
 * Finds works by words and meaning.
 *
 * @param text - The search.
 * @param limit - Most works wanted, held within 1 to MAX_FOUND.
 * @param vector - The search's vector; without one, or with one another
 *   revision made, only words are compared.
 * @param set - The search set.
 * @returns The works, best first, copies of one book once.
 */
export async function searchBooks(
  text: string,
  limit: number,
  vector: Promise<SearchVector | undefined>,
  set: SearchSet,
): Promise<Found> {
  const { manifest, readRange } = set;
  const wanted = wantedOf(limit);
  const { candidates, meaning } = await weighSets(
    text,
    wanted,
    vector,
    [
      {
        manifest,
        read: (file, offset, length) =>
          readRange(
            searchFilePath(manifest.generation, file),
            offset,
            length,
            manifest.sizes[file],
          ),
        alignClusters: set.alignClusters === true,
        centers: () => set.centers.get(manifest, readRange),
        titles: "ranked",
      },
    ],
    BOOK_READS,
  );
  return foundBooks(candidates, wanted, meaning);
}

/** Collapse duplicate works and copies after reranking across the entire query. */
export function foundBooks(
  candidates: readonly Candidate[],
  wanted: number,
  meaning: boolean,
): Found {
  const ids = new Set<string>();
  const books = new Map<bigint, FoundBook>();
  for (const { rows, at, score } of candidates) {
    if (books.size === wanted) break;
    const work = rows.work(at);
    if (work === undefined || work.title === "") continue;
    const { copyKey, ...book } = work;
    if (!books.has(copyKey) && !ids.has(book.id)) {
      ids.add(book.id);
      books.set(copyKey, keyedBook({ ...book, score: roundScore(score) }, copyKey));
    }
  }
  return { books: [...books.values()], meaning };
}
