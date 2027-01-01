// Builds the files a search reads (docs/adr/global-catalog.md#search), for
// scripts/build-search.ts, which runs outside Cloudflare.
//
// Two halves: groupVectors puts works near in meaning into clusters, which
// sets the order of the rows, and WordIndex collects which works hold which
// words, then writes the posting lists in that order. Sans-IO.

import type { NameCount, WorkNames } from "./edition-names.ts";
import { keyBytes } from "./records.ts";
import {
  rowBytes,
  TermFile,
  vectorUnit,
  writeCenters,
  writePostings,
  writeSearchRow,
  type Centers,
  type Posting,
  type SearchFile,
  type SearchManifest,
  type SearchRow,
} from "./search-files.ts";
import {
  bookTitleTerms,
  searchTerms,
  termHash,
  seriesTitle,
  titleLevel,
  type TermHash,
} from "./search-terms.ts";
import { plainDescription, type WorkFields } from "./work-texts.ts";

/** Works per cluster the build aims for. */
export const CLUSTER_WORKS = 512;

/** Vectors in the random sample a search measures itself against. */
export const SAMPLE = 1024;

/**
 * Share of the works past which a word is common: "book", "story" and "the"
 * tell no work from another, so no list is kept for them.
 */
export const COMMON_SHARE = 0.1;

/** Vectors looked at to place each center. */
const TRAIN_PER_CENTER = 64;

/** Rounds of moving the centers. */
const ROUNDS = 8;

/** Coarse groups whose centers a work is compared with. */
const NEAR_GROUPS = 4;

/**
 * Random numbers that repeat for a seed, so a build can be repeated.
 *
 * @param seed - Any whole number.
 * @returns A function that answers numbers from 0 up to 1.
 */
export function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), state | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
}

/** Vectors stored one after another. */
export interface Vectors {
  /** The bytes of each. */
  readonly bytes: Int8Array;
  /** Their dimensions. */
  readonly dims: number;
}

/**
 * Picks some numbers below a count, without repeats.
 *
 * @param count - The count.
 * @param most - Most numbers picked.
 * @param random - Random numbers.
 * @returns The numbers, rising.
 */
function pick(count: number, most: number, random: () => number): Uint32Array {
  if (most >= count) return Uint32Array.from({ length: count }, (_, i) => i);
  const picked = new Set<number>();
  while (picked.size < most) picked.add(Math.floor(random() * count));
  return Uint32Array.from(picked).sort();
}

/**
 * The center nearest to a vector.
 *
 * @param vectors - The vectors.
 * @param row - Which one.
 * @param centers - The centers, one after another, each of length one.
 * @param from - The first center to compare.
 * @param to - The one after the last.
 * @returns The center's number and how close it is, not scaled.
 */
function nearest(
  vectors: Vectors,
  row: number,
  centers: Float32Array,
  from: number,
  to: number,
): [number, number] {
  const { bytes, dims } = vectors;
  let best = from;
  let bestDot = -Infinity;
  for (let c = from; c < to; c++) {
    let dot = 0;
    for (let i = 0, a = row * dims, b = c * dims; i < dims; i++)
      dot += (bytes[a + i] as number) * (centers[b + i] as number);
    if (dot > bestDot) {
      bestDot = dot;
      best = c;
    }
  }
  return [best, bestDot];
}

/**
 * Places centers among some vectors (spherical k-means).
 *
 * @param vectors - The vectors.
 * @param rows - Which of them to place the centers by.
 * @param count - How many centers.
 * @param random - Random numbers.
 * @returns The centers, each of length one. With fewer rows than centers,
 *   some repeat; no work is nearest to a repeat.
 */
function placeCenters(
  vectors: Vectors,
  rows: Uint32Array,
  count: number,
  random: () => number,
): Float32Array {
  const { bytes, dims } = vectors;
  const centers = new Float32Array(count * dims);
  const seat = (center: number, row: number): void => {
    const vector = bytes.subarray(row * dims, (row + 1) * dims);
    const unit = vectorUnit(vector);
    for (let i = 0; i < dims; i++) centers[center * dims + i] = (vector[i] as number) * unit;
  };
  const start = pick(rows.length, count, random);
  for (let c = 0; c < count; c++) seat(c, rows[start[c % start.length] as number] as number);
  for (let round = 0; round < ROUNDS; round++) {
    const sums = new Float64Array(count * dims);
    const members = new Uint32Array(count);
    for (const row of rows) {
      const [c] = nearest(vectors, row, centers, 0, count);
      members[c]!++;
      const unit = vectorUnit(bytes.subarray(row * dims, (row + 1) * dims));
      for (let i = 0; i < dims; i++)
        sums[c * dims + i]! += (bytes[row * dims + i] as number) * unit;
    }
    for (let c = 0; c < count; c++) {
      // A center nobody is near is tried elsewhere, except in the last round.
      if (members[c] === 0) {
        if (round < ROUNDS - 1) seat(c, rows[Math.floor(random() * rows.length)] as number);
        continue;
      }
      let square = 0;
      for (let i = 0; i < dims; i++) square += (sums[c * dims + i] as number) ** 2;
      const unit = square === 0 ? 0 : 1 / Math.sqrt(square);
      for (let i = 0; i < dims; i++) centers[c * dims + i] = (sums[c * dims + i] as number) * unit;
    }
  }
  return centers;
}

/** Works in the order their rows are written. */
export interface Grouped {
  /** The input number of the work on each row. */
  readonly order: Uint32Array;
  /** What `centers.bin` holds. */
  readonly centers: Centers;
}

/**
 * Groups works near in meaning. Centers are placed in two steps, coarse
 * groups and then centers within each, so two million works take minutes
 * and not days.
 *
 * @param vectors - The works' vectors.
 * @param options - `clusters` to make, one per CLUSTER_WORKS unless given;
 *   `sample`, how many vectors to sample; and a `seed`.
 * @returns The order and the centers.
 */
export function groupVectors(
  vectors: Vectors,
  options: { clusters?: number; sample?: number; seed?: number } = {},
): Grouped {
  const { bytes, dims } = vectors;
  const works = bytes.length / dims;
  const random = seededRandom(options.seed ?? 1);
  const wanted = options.clusters ?? Math.max(1, Math.round(works / CLUSTER_WORKS));
  const groups = Math.max(1, Math.round(Math.sqrt(wanted)));
  const each = Math.ceil(wanted / groups);
  const clusters = groups * each;

  const trained = pick(works, clusters * TRAIN_PER_CENTER, random);
  const coarse = placeCenters(vectors, trained, groups, random);
  const inGroup: number[][] = Array.from({ length: groups }, () => []);
  for (const row of trained) inGroup[nearest(vectors, row, coarse, 0, groups)[0]]?.push(row);
  const fine = new Float32Array(clusters * dims);
  inGroup.forEach((rows, g) => {
    if (rows.length > 0)
      fine.set(placeCenters(vectors, Uint32Array.from(rows), each, random), g * each * dims);
  });

  const cluster = new Uint32Array(works);
  const counts = new Uint32Array(clusters);
  const near = Math.min(NEAR_GROUPS, groups);
  for (let row = 0; row < works; row++) {
    const byGroup = Array.from({ length: groups }, (_, g) => {
      return [g, nearest(vectors, row, coarse, g, g + 1)[1]] as const;
    });
    byGroup.sort((a, b) => b[1] - a[1]);
    let best = 0;
    let bestDot = -Infinity;
    for (const [g] of byGroup.slice(0, near)) {
      if (inGroup[g]?.length === 0) continue;
      const [c, dot] = nearest(vectors, row, fine, g * each, (g + 1) * each);
      if (dot > bestDot) [best, bestDot] = [c, dot];
    }
    cluster[row] = best;
    counts[best]!++;
  }

  const starts = new Uint32Array(clusters + 1);
  for (let c = 0; c < clusters; c++) starts[c + 1] = (starts[c] as number) + (counts[c] as number);
  const next = starts.slice(0, clusters);
  const order = new Uint32Array(works);
  for (let row = 0; row < works; row++) order[next[cluster[row] as number]!++] = row;

  const signed = new Int8Array(clusters * dims);
  for (let c = 0; c < clusters; c++) {
    const center = fine.subarray(c * dims, (c + 1) * dims);
    const max = center.reduce((m, v) => Math.max(m, Math.abs(v)), 0);
    if (max > 0) center.forEach((v, i) => (signed[c * dims + i] = Math.round((v / max) * 127)));
  }
  const picked = pick(works, options.sample ?? SAMPLE, random);
  const sample = new Int8Array(picked.length * dims);
  picked.forEach((row, i) => sample.set(bytes.subarray(row * dims, (row + 1) * dims), i * dims));
  const units = (of: Int8Array): Float32Array =>
    Float32Array.from({ length: of.length / dims }, (_, i) =>
      vectorUnit(of.subarray(i * dims, (i + 1) * dims)),
    );
  return {
    order,
    centers: {
      starts,
      centers: signed,
      centerUnits: units(signed),
      sample,
      sampleUnits: units(sample),
    },
  };
}

/** Whole numbers of 8, 16 or 32 bits, stored one after another. */
type NumberArray = Uint8Array | Uint16Array | Uint32Array;

/** Numbers of one piece of a growing list. */
const PIECE = 1 << 20;

/** Growing list of whole numbers, kept in pieces so it never moves. */
class Numbers {
  /** The pieces; the last one is being filled. */
  private readonly pieces: NumberArray[] = [];
  /** Makes an empty piece. */
  private readonly make: () => NumberArray;
  /** How many numbers it holds. */
  length = 0;

  /**
   * Starts an empty list.
   *
   * @param kind - The array its pieces are, wide enough for every number.
   */
  constructor(kind: new (length: number) => NumberArray) {
    this.make = () => new kind(PIECE);
  }

  /**
   * Adds a number.
   *
   * @param value - A whole number that fits.
   */
  push(value: number): void {
    if (this.length === this.pieces.length * PIECE) this.pieces.push(this.make());
    this.set(this.length++, value);
  }

  /**
   * A number.
   *
   * @param at - Its place, below `length`.
   * @returns It.
   */
  get(at: number): number {
    // Past 2^31 a shift would turn negative.
    return this.pieces[Math.floor(at / PIECE)]?.[at % PIECE] as number;
  }

  /**
   * Changes a number.
   *
   * @param at - Its place, below `length`.
   * @param value - A whole number that fits.
   */
  set(at: number, value: number): void {
    (this.pieces[Math.floor(at / PIECE)] as NumberArray)[at % PIECE] = value;
  }
}

/**
 * The numbers of terms by their hashes. A big set has tens of millions of
 * terms, which take some 20 bytes each here and over 100 in a Map of texts.
 */
class TermNumbers {
  /** Each term's hash, its first half. */
  readonly high = new Numbers(Uint32Array);
  /** The second half. */
  readonly low = new Numbers(Uint32Array);
  /** An open-addressed table of numbers plus one; its length is a power of two. */
  private slots = new Uint32Array(1 << 16);

  /** How many terms there are. */
  get length(): number {
    return this.high.length;
  }

  /**
   * The slot a term is in, or the free one it would take.
   *
   * @param high - Its hash's first half.
   * @param low - The second half.
   * @returns The slot.
   */
  private slotOf(high: number, low: number): number {
    const last = this.slots.length - 1;
    let slot = low & last;
    for (;;) {
      const held = this.slots[slot] as number;
      if (held === 0 || (this.low.get(held - 1) === low && this.high.get(held - 1) === high))
        return slot;
      slot = (slot + 1) & last;
    }
  }

  /**
   * A term's number: the next one for a new term.
   *
   * @param hash - Its hash.
   * @returns The number, from 0.
   */
  of([high, low]: TermHash): number {
    const slot = this.slotOf(high, low);
    const held = this.slots[slot] as number;
    if (held > 0) return held - 1;
    this.high.push(high);
    this.low.push(low);
    this.slots[slot] = this.length;
    if (this.length * 3 > this.slots.length * 2) {
      this.slots = new Uint32Array(this.slots.length * 2);
      for (let i = 0; i < this.length; i++)
        this.slots[this.slotOf(this.high.get(i), this.low.get(i))] = i + 1;
    }
    return this.length - 1;
  }
}

/** Repeats past this many count no more. */
const MAX_REPEATS = 255;

/** How fast repeats of a word stop counting (BM25's k1). */
const K1 = 1.2;

/** How much a text's length weighs against its repeats (BM25's b). */
const B = 0.75;

/** How many times as much a word counts in a work's names as in the rest of its text (BM25F). */
const NAMES_WEIGHT = 4;

/** Postings whose lists are made at a time; each takes five bytes. */
const LISTS_AT_ONCE = 1 << 26;

/** What a search may find a work by. */
export interface WorkTerms {
  /** The terms of all its text, repeats kept. */
  readonly terms: readonly string[];
  /** Those of its names, such as its title and its author, which count more. They are in `terms` too. */
  readonly names?: readonly string[];
  /**
   * Terms it has or has not, which count in full: a whole title (titleTerm),
   * pairs of words (wordPairs).
   */
  readonly whole?: readonly string[];
  /** More terms like those, each with what it counts for, 1 to 255. */
  readonly weighed?: ReadonlyMap<string, number>;
}

/** Which works hold which words. */
export class WordIndex {
  /** The terms. */
  private readonly terms = new TermNumbers();
  /** How many works hold each. */
  private readonly held = new Numbers(Uint32Array);
  /** A term's number, for each term of each work. */
  private readonly words = new Numbers(Uint32Array);
  /** How often it is in the text and, in the high byte, in the names. One of `whole` is 0 times in the text, and its high byte is its weight. */
  private readonly repeats = new Numbers(Uint16Array);
  /** Each work's terms in `words`, their terms in the text, and those in the names. */
  private readonly works: {
    /** How many distinct ones, with those that count in full. */
    readonly distinct: Numbers;
    /** How many in the text. */
    readonly text: Numbers;
    /** How many in the names. */
    readonly names: Numbers;
  } = {
    distinct: new Numbers(Uint32Array),
    text: new Numbers(Uint32Array),
    names: new Numbers(Uint32Array),
  };

  /**
   * Adds the next work.
   *
   * @param work - What a search may find it by.
   */
  add({ terms, names = [], whole = [], weighed = new Map() }: WorkTerms): void {
    const repeats = new Map<string, number>();
    const count = (term: string, one: number, most: number): void => {
      const own = repeats.get(term) ?? 0;
      if ((own & most) < most) repeats.set(term, own + one);
    };
    for (const term of terms) count(term, 1, MAX_REPEATS);
    for (const term of names) count(term, 1 << 8, MAX_REPEATS << 8);
    for (const term of whole) repeats.set(term, MAX_REPEATS << 8);
    for (const [term, weight] of weighed) repeats.set(term, weight << 8);
    for (const [term, own] of repeats) {
      const number = this.terms.of(termHash(term));
      if (number === this.held.length) this.held.push(0);
      this.held.set(number, this.held.get(number) + 1);
      this.words.push(number);
      this.repeats.push(own);
    }
    this.works.distinct.push(repeats.size);
    this.works.text.push(terms.length);
    this.works.names.push(names.length);
  }

  /**
   * Writes every term's posting list.
   *
   * @param order - The input number of the work on each row.
   * @param commonShare - Share of the works past which a word is common.
   * @yields Each term's hash, how many works hold it, and its list: empty
   *   for a common word.
   */
  *lists(
    order: Uint32Array,
    commonShare: number = COMMON_SHARE,
  ): Generator<{ hash: TermHash; works: number; list: number[] }> {
    const { distinct, text, names } = this.works;
    const works = distinct.length;
    const starts = new Float64Array(works + 1);
    const sums = { text: 0, names: 0 };
    for (let work = 0; work < works; work++) {
      starts[work + 1] = (starts[work] as number) + distinct.get(work);
      sums.text += text.get(work);
      sums.names += names.get(work);
    }
    /** What a work's length takes from each repeat. */
    const norm = (length: number, sum: number): number =>
      sum === 0 ? 1 : 1 - B + (B * length * works) / sum;
    const common = works * commonShare;
    const kept = (term: number): number => {
      const own = this.held.get(term);
      return own > common ? 0 : own;
    };
    // A share of the terms at a time: all lists at once would take as much
    // memory again as the words.
    for (let first = 0; first < this.terms.length;) {
      let next = first;
      let size = 0;
      const at: number[] = [];
      while (next < this.terms.length && (next === first || size + kept(next) <= LISTS_AT_ONCE)) {
        at.push(size);
        size += kept(next++);
      }
      const ends = Uint32Array.from(at);
      const rows = new Uint32Array(size);
      const weights = new Uint8Array(size);
      // By row, so that every list's rows rise.
      order.forEach((work, row) => {
        const inText = norm(text.get(work), sums.text);
        const inNames = norm(names.get(work), sums.names);
        for (let i = starts[work] as number; i < (starts[work + 1] as number); i++) {
          const term = this.words.get(i);
          if (term < first || term >= next || kept(term) === 0) continue;
          const repeats = this.repeats.get(i);
          const share =
            (repeats & MAX_REPEATS) / inText + (NAMES_WEIGHT * (repeats >> 8)) / inNames;
          const to = ends[term - first]!++;
          rows[to] = row;
          // A title is the search or it is not, however long the text.
          weights[to] =
            (repeats & MAX_REPEATS) === 0
              ? repeats >> 8
              : Math.max(1, Math.round((share / (share + K1)) * 255));
        }
      });
      for (let term = first; term < next; term++) {
        const list: Posting[] = [];
        for (let i = at[term - first] as number; i < (ends[term - first] as number); i++)
          list.push({ row: rows[i] as number, weight: weights[i] as number });
        yield {
          hash: [this.terms.high.get(term), this.terms.low.get(term)],
          works: this.held.get(term),
          list: writePostings(list),
        };
      }
      first = next;
    }
  }
}

/** A work's id as 32 lowercase hex digits. */
const KEY_PATTERN = /^[0-9a-f]{32}$/;

/** A work as export-texts.ts writes it for a search. */
export interface SearchWork extends WorkFields {
  /** The work's id, 32 hex digits. */
  readonly key: string;
  /** What its editions call it, and how many there are. */
  readonly names: WorkNames;
}

/**
 * Whether a value is a list of names with how many editions carry each.
 *
 * @param value - The value.
 * @returns True when every entry is a name and a whole number above 0.
 */
function isNameCounts(value: unknown): value is NameCount[] {
  return (
    Array.isArray(value) &&
    value.every(
      (v) =>
        Array.isArray(v) &&
        v.length === 2 &&
        typeof v[0] === "string" &&
        Number.isSafeInteger(v[1]) &&
        v[1] > 0,
    )
  );
}

/**
 * Parses one line of export-texts.ts's --search file.
 *
 * @param line - The line.
 * @returns The work.
 * @throws SyntaxError when the line is anything else.
 */
export function parseSearchLine(line: string): SearchWork {
  const { id, title, authors, series, genres, description, names } = JSON.parse(line) as Record<
    string,
    unknown
  >;
  // Exports predating edition joins still have the work's own title.
  const {
    editions,
    titles,
    series: named,
  } = (names === undefined ? { editions: 0, titles: [], series: [] } : (names ?? {})) as Record<
    string,
    unknown
  >;
  const strings = (value: unknown): value is string[] =>
    Array.isArray(value) && value.every((v) => typeof v === "string");
  if (
    typeof id !== "string" ||
    !KEY_PATTERN.test(id) ||
    typeof title !== "string" ||
    typeof description !== "string" ||
    typeof editions !== "number" ||
    !Number.isSafeInteger(editions) ||
    editions < 0 ||
    !strings(authors) ||
    !strings(series) ||
    !strings(genres) ||
    !isNameCounts(titles) ||
    !isNameCounts(named)
  )
    throw new SyntaxError("not a search line");
  return {
    key: id,
    title,
    authors,
    series,
    genres,
    description,
    names: { editions, titles, series: named },
  };
}

/**
 * Everything the words of a search may find a work by.
 *
 * @param work - The work.
 * @returns Its title, authors, series, genres and plain description.
 */
export function wordText(work: WorkFields): string {
  const { title, authors, series, genres, description } = work;
  return [title, ...authors, ...series, ...genres, plainDescription(description)].join("\n");
}

/** Share of a work's editions that must have a title of which there is only one. */
const LONE_TITLE_SHARE = 0.2;

/**
 * What a search may find a book by.
 *
 * Its own title counts for all its editions, another for the editions that
 * have it; a single edition's among many is left out, since it is as likely
 * another book filed under the work. A series counts for half of the
 * editions that name it, so that a book of that very title comes first, and
 * for half of all when the record names it.
 *
 * @param work - The work.
 * @returns Its words, and its titles and series weighed by how well known
 *   it is under each.
 */
export function bookTerms(work: Omit<SearchWork, "key">): WorkTerms {
  const { title, authors, names } = work;
  const known = new Map<string, number>();
  for (const [other, editions] of names.titles)
    for (const term of bookTitleTerms(other, authors))
      known.set(term, (known.get(term) ?? 0) + editions);
  for (const [term, editions] of known)
    if (editions < 2 && editions < names.editions * LONE_TITLE_SHARE) known.delete(term);
  const atLeast = (term: string, editions: number): void => {
    known.set(term, Math.max(known.get(term) ?? 0, editions));
  };
  for (const [name, editions] of [
    ...names.series,
    ...work.series.map((name): NameCount => [name, names.editions]),
  ])
    for (const term of bookTitleTerms(seriesTitle(name) ?? "", authors))
      atLeast(term, editions / 2);
  for (const term of bookTitleTerms(title, authors)) atLeast(term, names.editions);
  return {
    terms: searchTerms(wordText(work)),
    names: searchTerms([title, ...authors, ...work.series].join("\n")),
    weighed: new Map([...known].map(([term, editions]) => [term, titleLevel(editions)])),
  };
}

/** Bytes of posting lists handed on together. */
const POSTINGS_PIECE = 1 << 20;

/** Everything a search set is written from. */
export interface SetInput {
  /** Each work's id (32 hex digits), title and authors, and what a podcast's row holds besides. */
  readonly works: readonly (Pick<SearchWork, "key" | "title" | "authors"> &
    Pick<SearchRow, "language" | "recommended">)[];
  /** Their vectors, in the same order. */
  readonly vectors: Vectors;
  /** Their words, added in the same order. */
  readonly words: WordIndex;
  /** The set's generation. */
  readonly generation: string;
  /** The model the vectors were made with. */
  readonly model: string;
  /** Its revision. */
  readonly revision: string;
  /** Share of the works past which a word is common; COMMON_SHARE unless a test needs another. */
  readonly commonShare?: number;
}

/**
 * Writes a search set piece by piece.
 *
 * @param input - The works.
 * @yields Each file's next bytes; one file's pieces follow each other.
 * @returns The set's manifest.
 */
export function* writeSearchSet(
  input: SetInput,
): Generator<{ file: SearchFile; bytes: Uint8Array }, SearchManifest & { version: 1 }> {
  const { works, vectors, words, generation, model, revision, commonShare } = input;
  const { dims, bytes: all } = vectors;
  const { order, centers } = groupVectors(vectors);
  const sizes = { works: 0, centers: 0, terms: 0, postings: 0 };
  const piece = (file: SearchFile, bytes: Uint8Array): { file: SearchFile; bytes: Uint8Array } => {
    sizes[file] += bytes.length;
    return { file, bytes };
  };
  for (const work of order) {
    const { key, ...rest } = works[work] as (typeof works)[number];
    const vector = all.subarray(work * dims, (work + 1) * dims);
    const row = new Uint8Array(rowBytes(dims));
    writeSearchRow({ id: keyBytes(key), vector, ...rest }, row);
    yield piece("works", row);
  }
  yield piece("centers", writeCenters(centers));
  const terms = new TermFile();
  // Most lists are a few bytes, so they are handed on many at a time.
  let lists = new Uint8Array(POSTINGS_PIECE);
  let used = 0;
  for (const { hash, works: holding, list } of words.lists(order, commonShare)) {
    terms.add(hash, {
      works: holding,
      offset: sizes.postings + used,
      length: list.length,
    });
    if (used + list.length > lists.length) {
      yield piece("postings", lists.subarray(0, used));
      lists = new Uint8Array(Math.max(POSTINGS_PIECE, list.length));
      used = 0;
    }
    lists.set(list, used);
    used += list.length;
  }
  yield piece("postings", lists.subarray(0, used));
  yield piece("terms", terms.bytes());
  return {
    version: 1,
    generation,
    model,
    revision,
    dims,
    works: works.length,
    clusters: centers.centerUnits.length,
    sample: centers.sampleUnits.length,
    sizes,
  };
}
