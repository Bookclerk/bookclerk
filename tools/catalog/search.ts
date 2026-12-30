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
import { foldedWords, searchTerms, termHash, titleTerm } from "./search-terms.ts";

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
  /** Works near in meaning, in whole clusters. */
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
const BOOK_WEIGHING: Weighing = { terms: searchTerms, wordShare: () => 0.5 };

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

/** One of the sets a search goes over, and how to read it. */
export interface ReadSet {
  /** Its manifest. */
  readonly manifest: SearchManifest;
  /** Reads bytes of one of its files. */
  readonly read: (file: SearchFile, offset: number, length: number) => Promise<Uint8Array>;
  /** Its centers; undefined when the file is damaged. */
  readonly centers: () => Promise<Centers | undefined>;
  /** Tells by its key whether a work is gone; without it none is. */
  readonly gone?: () => Promise<(key: string) => boolean>;
  /**
   * Set when works whose title is the search lead. `indexed`: the whole
   * titles are terms of the set too (titleTerm), so every one is found.
   * `read`: only the titles of the best works are compared (TITLES_READ).
   */
  readonly titles?: "indexed" | "read";
}

/**
 * Most works read for their words in place of ones that turn out to be gone.
 * That a work is gone shows only once its row is read.
 */
const MAX_REPLACED = 512;

/**
 * What a title that is the search adds to a work's share of the words. The
 * share alone is at most 1, or 1 and PAIR_SHARE with pairs, so the sum tells
 * the two apart.
 */
const TITLE_SHARE = 2;

/** Most works whose title is the search that lead; dozens can share one such as "True Crime". */
const MAX_TITLED = 3;

/** Most works read because their indexed title is the search, to choose those that lead. */
const TITLED_READ = 64;

/** Best works whose titles are compared with the search where they are no terms. */
const TITLES_READ = 256;

/** The posting lists of a search's words in one set. */
type WordLists = readonly { readonly list: Uint8Array; readonly share: number }[];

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

/**
 * Reads the posting lists of a search's words. A word counts the same in
 * every set: by how many works of all sets hold it. One that no work holds
 * counts toward the most a text could hold.
 *
 * @param text - The search.
 * @param sets - The sets.
 * @param most - Most bytes read.
 * @param how - How the search is cut into terms.
 * @returns Each set's lists, that of a title that is the search among them
 *   (TITLE_SHARE); undefined when neither it nor a word of the search tells
 *   works apart.
 */
async function wordLists(
  text: string,
  sets: readonly ReadSet[],
  most: number,
  how: Weighing,
): Promise<WordLists[] | undefined> {
  const words = [...new Set(how.terms(text))].slice(0, MAX_LOOKUPS);
  const pairs = [...new Set(how.pairs?.(text))].slice(0, MAX_PAIRS);
  const terms = [...words, ...pairs];
  const title = titleTerm(text);
  const [found, titled] = await Promise.all([
    Promise.all(sets.map((set) => lookUp(set, terms))),
    Promise.all(
      sets.map(async (set) =>
        set.titles === "indexed" && title !== undefined
          ? (await lookUp(set, [title]))[0]
          : undefined,
      ),
    ),
  ]);
  const works = sets.reduce((sum, { manifest }) => sum + manifest.works, 0);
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
  let bytes = 0;
  const rarest = counted.filter(({ pair }) => !pair).slice(0, MAX_TERMS);
  const kept = counted
    .filter((term) => term.pair || rarest.includes(term))
    // Rarest first, so one list too many ends it.
    .filter((term) => (bytes += term.length) <= most)
    .map((term) => ({ ...term, worth: wordWorth(works, Math.min(term.works, works)) }));
  if (![...kept, ...titled].some((entry) => (entry?.length ?? 0) > 0)) return undefined;
  const totalOf = (pair: boolean): number =>
    kept.reduce((sum, term) => sum + (term.pair === pair ? term.worth : 0), 0);
  const [total, paired] = [totalOf(false), totalOf(true)];
  return Promise.all(
    sets.map(({ read }, set) =>
      Promise.all(
        [
          { entry: titled[set], share: TITLE_SHARE },
          ...kept.map(({ entries, worth, pair }) => ({
            entry: entries[set],
            share: pair ? (PAIR_SHARE * worth) / paired : worth / total,
          })),
        ].flatMap(({ entry, share }) =>
          entry === undefined || entry.length === 0
            ? []
            : [read("postings", entry.offset, entry.length).then((list) => ({ list, share }))],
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
  /** How many. */
  readonly count: number;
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
        (cluster) => own.starts[cluster] !== own.starts[cluster + 1],
      );
      return filled
        .sort((a, b) => (near[b] as number) - (near[a] as number))
        .slice(0, reads.nearClusters)
        .map((cluster) => ({
          set,
          first: own.starts[cluster] as number,
          count: (own.starts[cluster + 1] as number) - (own.starts[cluster] as number),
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
    out.push({ set, first, count: part });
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
 * @param most - How many to keep.
 * @returns Numbers of the highest values above 0, best first; of equals,
 *   the lower number.
 */
function best(values: Float32Array, most: number): number[] {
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
    if ((values[i] as number) <= floor) continue;
    kept.push(i);
    if (kept.length >= 4 * most) settle();
  }
  settle();
  return kept;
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
  const read = async ({ set, first, count }: RowRange): Promise<SearchRows> => {
    const { manifest, read } = sets[set] as ReadSet;
    const size = rowBytes(manifest.dims);
    return new SearchRows(first, await read("works", first * size, count * size), manifest.dims);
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
    const [made, all] = await Promise.all([
      vector,
      Promise.all(sets.map(({ centers }) => centers())),
    ]);
    if (made === undefined) return undefined;
    const query = made.vector;
    const centers = all.map((own, i) => {
      const { revision, dims } = (sets[i] as ReadSet).manifest;
      return made.revision === revision && query.length === dims ? own : undefined;
    });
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
    wordLists(asked, sets, reads.postingBytes, how),
    byMeaning(),
    Promise.all(sets.map(({ gone }) => gone?.())),
  ]);

  let candidates: Candidate[] = [];
  let titled: Candidate[] = [];
  const wordShare = meaning === undefined ? 1 : how.wordShare(how.terms(asked).length);
  const weigh = (set: number, rows: SearchRows, shareOf: (row: number) => number): void => {
    const cosines = meaning?.compared[set] === true ? rows.closeness(meaning.query) : undefined;
    for (let at = 0; at < rows.count; at++) {
      const cosine = cosines?.[at] ?? 0;
      const near = meaning === undefined ? 0 : meaning.scale(cosine);
      const total = shareOf(rows.first + at);
      const fit = Math.min(1, total < TITLE_SHARE ? total : total - TITLE_SHARE);
      const score = wordShare * fit + (1 - wordShare) * near;
      const candidate = { set, rows, at, score, fit, cosine };
      if (total >= TITLE_SHARE) titled.push(candidate);
      else if (score > 0) candidates.push(candidate);
    }
  };
  const most = meaning === undefined ? wanted * WEIGHED_PER_FOUND : reads.wordWorks;
  const listed =
    most +
    (gone.some((own) => own !== undefined) ? MAX_REPLACED : 0) +
    (sets.some(({ titles }) => titles === "indexed") ? TITLED_READ : 0);
  const byWords: { set: number; row: number; share: number }[] = [];
  let totals = new Float32Array(0);
  sets.forEach(({ manifest: { works } }, set) => {
    const own = lists?.[set] ?? [];
    const near = (meaning?.near ?? []).filter((read) => read.set === set);
    if (own.length === 0) {
      for (const { rows } of near) weigh(set, rows, () => 0);
      return;
    }
    if (totals.length < works) totals = new Float32Array(works);
    const shares = totals.subarray(0, works).fill(0);
    for (const { list, share } of own) addPostings(list, share, shares);
    for (const { rows } of near) {
      weigh(set, rows, (row) => shares[row] ?? 0);
      // Weighed, so not to be read again for their words.
      shares.fill(0, rows.first, rows.first + rows.count);
    }
    for (const row of best(shares, listed))
      byWords.push({ set, row, share: shares[row] as number });
  });
  const alone = byWords.sort((a, b) => b.share - a.share).slice(0, listed);
  // All of one title are read, and as many others as without them: which of
  // the title lead is decided by how each is spelled, and few do.
  const needed =
    most + Math.min(alone.filter(({ share }) => share >= TITLE_SHARE).length, TITLED_READ);
  // Each round after the first doubles what was read, so there are few.
  for (let at = 0, live = 0; at < alone.length && live < needed;) {
    const batch = alone.slice(at, at + Math.max(at, needed));
    at += batch.length;
    const rows = await Promise.all(
      batch.map(({ set, row }) => read({ set, first: row, count: 1 })),
    );
    batch.forEach(({ set, share }, i) => {
      const own = rows[i] as SearchRows;
      if (gone[set]?.(own.key(0)) === true) return;
      live++;
      weigh(set, own, () => share);
    });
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
    const ahead = (candidate: Candidate): Candidate => {
      const { language, recommended } = candidate.rows.marks(candidate.at);
      const more =
        (own.includes(language) ? LANGUAGE_BOOST : 0) +
        ((how.recommended ?? 0) * recommended) / 255;
      return { ...candidate, score: candidate.score + more };
    };
    candidates = candidates.map(ahead);
    titled = titled.map((own) => (own.score > 0 ? ahead(own) : own));
  }
  // The scale ends at 1, so the very near ones are told apart by their closeness.
  const byFit = (a: Candidate, b: Candidate): number => b.score - a.score || b.cosine - a.cosine;
  // The best of those titled as the search fit in full, whatever their texts
  // say; a leading article counts between them. The rest are works like any other.
  const spelled = foldedWords(text).join(" ");
  const title = titleTerm(text);
  const titleOf = ({ rows, at }: Candidate): string => rows.wholeTitle(at, text) ?? "";
  candidates.sort(byFit);
  const others = candidates.filter((own, i) => {
    const same =
      i < TITLES_READ &&
      sets[own.set]?.titles === "read" &&
      title !== undefined &&
      titleTerm(titleOf(own)) === title &&
      // One that is gone is left out later, and must not take a live one's place.
      gone[own.set]?.(own.rows.key(own.at)) !== true;
    if (same) titled.push(own);
    return !same;
  });
  const whole = new Set(titled.filter((own) => foldedWords(titleOf(own)).join(" ") === spelled));
  titled.sort((a, b) => Number(whole.has(b)) - Number(whole.has(a)) || byFit(a, b));
  const lead = titled.slice(0, MAX_TITLED).map((own) => ({ ...own, score: 1 }));
  const rest = [...others, ...titled.slice(MAX_TITLED).filter(({ score }) => score > 0)];
  const after = rest.sort(byFit).map((own) => ({ ...own, score: Math.min(own.score, 1) }));
  return { candidates: [...lead, ...after], meaning: meaning !== undefined };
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
          readRange(searchFilePath(manifest.generation, file), offset, length),
        centers: () => set.centers.get(manifest, readRange),
      },
    ],
    BOOK_READS,
  );
  const books = new Map<bigint, FoundBook>();
  for (const { rows, at, score } of candidates) {
    if (books.size === wanted) break;
    const work = rows.work(at);
    if (work === undefined || work.title === "") continue;
    const { copyKey, ...book } = work;
    if (!books.has(copyKey)) books.set(copyKey, { ...book, score: roundScore(score) });
  }
  return { books: [...books.values()], meaning };
}
