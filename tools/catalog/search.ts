// Search over the catalog's described works, by words and by meaning
// (docs/adr/global-catalog.md#search).
//
// A work's score is half what the search's words count for in its text and
// half how close the text's vector is to the search's, the mix a library
// uses for its own books. The files are search-files.ts's; which bytes to
// read is decided here and the reads are passed in, so this module is
// sans-IO. The words searched for are used for the one call and never
// logged.

import { normalizeName } from "./names.ts";
import {
  addPostings,
  closenessTo,
  findTerm,
  readCenters,
  rowBytes,
  searchFilePath,
  SearchRows,
  TERM_PAGE,
  termPage,
  type Centers,
  type SearchFile,
  type SearchManifest,
} from "./search-files.ts";
import { searchTerms, termHash } from "./search-terms.ts";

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

/** Most bytes of posting lists one search reads; the most common words go first. */
const MAX_POSTING_BYTES = 4 * 1024 * 1024;

/** Works near in meaning that one search reads, in whole clusters. */
export const NEAR_WORKS = 8192;

/** Most clusters one search reads. */
export const NEAR_CLUSTERS = 24;

/** Works outside those clusters read for their words alone. */
export const WORD_WORKS = 32;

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
export type RangeReader = (path: string, offset: number, length: number) => Promise<Uint8Array>;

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
  /** The centers, or their read under way. */
  private centers: Promise<Centers | undefined> | undefined;

  /**
   * A set's centers, read once.
   *
   * @param manifest - The set.
   * @param readRange - Reads file ranges.
   * @returns The centers, or undefined when the file is damaged.
   */
  get(manifest: SearchManifest, readRange: RangeReader): Promise<Centers | undefined> {
    if (this.centers !== undefined && this.generation === manifest.generation) return this.centers;
    const path = searchFilePath(manifest.generation, "centers");
    const centers = readRange(path, 0, manifest.sizes.centers).then((bytes) =>
      readCenters(bytes, manifest),
    );
    this.generation = manifest.generation;
    this.centers = centers;
    // A failed read is tried again by the next search.
    centers.catch(() => {
      if (this.centers === centers) this.centers = undefined;
    });
    return centers;
  }
}

/** The live search set and how to read it. */
export interface SearchSet {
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

/**
 * What each work's text holds of the search's words, as a share of the
 * most any text could hold. A word no work holds counts toward the most.
 *
 * @param text - The search.
 * @param set - The search set.
 * @returns One share per work, or undefined when no word of the search
 *   tells works apart.
 */
async function wordShares(text: string, set: SearchSet): Promise<Float32Array | undefined> {
  const { manifest, readRange } = set;
  const { works, sizes, generation } = manifest;
  const path = (file: SearchFile): string => searchFilePath(generation, file);
  const pages = sizes.terms / TERM_PAGE;
  const terms = [...new Set(searchTerms(text))].slice(0, MAX_LOOKUPS);
  const reads = new Map<number, Promise<Uint8Array>>();
  const entries = await Promise.all(
    terms.map(async (term) => {
      const hash = termHash(term);
      const page = termPage(hash, pages);
      let read = reads.get(page);
      if (read === undefined) {
        read = readRange(path("terms"), page * TERM_PAGE, TERM_PAGE);
        reads.set(page, read);
      }
      return findTerm(await read, hash, sizes.postings) ?? { works: 0, offset: 0, length: 0 };
    }),
  );
  const counted = entries
    .filter((entry) => entry.works === 0 || entry.length > 0)
    .sort((a, b) => a.works - b.works)
    .slice(0, MAX_TERMS);
  let most = 0;
  let bytes = 0;
  const lists: Promise<{ list: Uint8Array; worth: number }>[] = [];
  for (const { works: holding, offset, length } of counted) {
    bytes += length;
    if (bytes > MAX_POSTING_BYTES) break;
    const worth = wordWorth(works, Math.min(holding, works));
    most += worth;
    if (length > 0)
      lists.push(readRange(path("postings"), offset, length).then((list) => ({ list, worth })));
  }
  if (lists.length === 0) return undefined;
  const shares = new Float32Array(works);
  for (const { list, worth } of await Promise.all(lists)) addPostings(list, worth / most, shares);
  return shares;
}

/**
 * The clusters a search reads: the nearest ones, until they hold
 * NEAR_WORKS works.
 *
 * @param query - The search's vector.
 * @param centers - The set's centers.
 * @returns First row and row count of each.
 */
function nearClusters(query: Float32Array, centers: Centers): [number, number][] {
  const near = closenessTo(query, centers.centers, centers.centerUnits);
  const byNearness = Array.from(near, (_, i) => i).sort(
    (a, b) => (near[b] as number) - (near[a] as number),
  );
  const out: [number, number][] = [];
  let rows = 0;
  for (const cluster of byNearness) {
    if (out.length === NEAR_CLUSTERS || rows >= NEAR_WORKS) break;
    const first = centers.starts[cluster] as number;
    // One huge cluster is read only as far as a search may read at all.
    const count = Math.min((centers.starts[cluster + 1] as number) - first, NEAR_WORKS - rows);
    if (count === 0) continue;
    rows += count;
    out.push([first, count]);
  }
  return out;
}

/**
 * How much a closeness counts, measured against how close the sample's
 * works are: nothing within a standard deviation of their mean, in full
 * from eight.
 *
 * @param query - The search's vector.
 * @param centers - The set's sample.
 * @returns A function from a cosine to 0 up to 1.
 */
function meaningScale(query: Float32Array, centers: Centers): (cosine: number) => number {
  const sample = closenessTo(query, centers.sample, centers.sampleUnits);
  const mean = sample.reduce((sum, c) => sum + c, 0) / sample.length;
  const spread = Math.sqrt(sample.reduce((sum, c) => sum + (c - mean) ** 2, 0) / sample.length);
  return (cosine) => {
    const deviations = spread > 0 ? (cosine - mean) / spread : 0;
    return deviations < LEAST_DEVIATIONS ? 0 : Math.min(deviations / FULL_DEVIATIONS, 1);
  };
}

/** A work under consideration. */
interface Candidate {
  /** The rows it was read with. */
  readonly rows: SearchRows;
  /** Its place among them. */
  readonly at: number;
  /** Its score. */
  readonly score: number;
}

/**
 * The best of some numbered values.
 *
 * @param values - The values.
 * @param skip - Numbers to leave out, marked 1.
 * @param most - How many to keep.
 * @returns Numbers of the highest values above 0, best first; of equals,
 *   the lower number.
 */
function best(values: Float32Array, skip: Uint8Array, most: number): number[] {
  // A heap would do; a rising floor does too, and stays short.
  let kept: number[] = [];
  let floor = 0;
  const settle = (): void => {
    kept = kept
      .sort((a, b) => (values[b] as number) - (values[a] as number) || a - b)
      .slice(0, most);
    if (kept.length === most) floor = values[kept[most - 1] as number] as number;
  };
  for (let i = 0; i < values.length; i++) {
    if ((values[i] as number) <= floor || skip[i] === 1) continue;
    kept.push(i);
    if (kept.length >= 4 * most) settle();
  }
  settle();
  return kept;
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
  const { dims, works, generation } = manifest;
  const size = rowBytes(dims);
  const read = async (first: number, count: number): Promise<SearchRows> => {
    const path = searchFilePath(generation, "works");
    return new SearchRows(first, await readRange(path, first * size, count * size), dims);
  };
  const byMeaning = async (): Promise<
    { query: Float32Array; scale: (cosine: number) => number; near: SearchRows[] } | undefined
  > => {
    const [made, centers] = await Promise.all([vector, set.centers.get(manifest, readRange)]);
    if (made === undefined || centers === undefined) return undefined;
    if (made.revision !== manifest.revision || made.vector.length !== dims) return undefined;
    const query = made.vector;
    const near = await Promise.all(
      nearClusters(query, centers).map(([first, count]) => read(first, count)),
    );
    return { query, scale: meaningScale(query, centers), near };
  };
  const [shares, meaning] = await Promise.all([
    wordShares(text.slice(0, MAX_SEARCH), set),
    byMeaning(),
  ]);

  const candidates: Candidate[] = [];
  const weigh = (rows: SearchRows): void => {
    const cosines = meaning === undefined ? undefined : rows.closeness(meaning.query);
    for (let at = 0; at < rows.count; at++) {
      const near = meaning === undefined ? 0 : meaning.scale(cosines?.[at] ?? 0);
      const share = shares?.[rows.first + at] ?? 0;
      const score = meaning === undefined ? share : (near + share) / 2;
      if (score > 0) candidates.push({ rows, at, score });
    }
  };
  const wanted = Number.isInteger(limit) ? Math.min(Math.max(limit, 1), MAX_FOUND) : DEFAULT_FOUND;
  const seen = new Uint8Array(works);
  for (const rows of meaning?.near ?? []) {
    weigh(rows);
    seen.fill(1, rows.first, rows.first + rows.count);
  }
  if (shares !== undefined) {
    const most = meaning === undefined ? wanted * WEIGHED_PER_FOUND : WORD_WORKS;
    (await Promise.all(best(shares, seen, most).map((row) => read(row, 1)))).forEach(weigh);
  }

  candidates.sort((a, b) => b.score - a.score);
  const books = new Map<string, FoundBook>();
  for (const { rows, at, score } of candidates) {
    if (books.size === wanted) break;
    const work = rows.work(at);
    if (work === undefined || work.title === "") continue;
    const reads = JSON.stringify([work.title, work.authors[0] ?? ""].map(foldedName));
    if (!books.has(reads)) books.set(reads, { ...work, score: Math.round(score * 1000) / 1000 });
  }
  return { books: [...books.values()], meaning: meaning !== undefined };
}

/**
 * A name as copies of one book share it.
 *
 * @param name - The name.
 * @returns Its folded spelling, or the name itself when it folds to nothing.
 */
function foldedName(name: string): string {
  return normalizeName(name) ?? name;
}
