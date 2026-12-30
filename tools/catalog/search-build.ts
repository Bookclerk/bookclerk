// Builds the files a search reads (docs/adr/global-catalog.md#search), for
// scripts/build-search.ts, which runs outside Cloudflare.
//
// Two halves: groupVectors puts works near in meaning into clusters, which
// sets the order of the rows, and WordIndex collects which works hold which
// words, then writes the posting lists in that order. Sans-IO.

import { keyBytes } from "./records.ts";
import {
  rowBytes,
  vectorUnit,
  writeCenters,
  writePostings,
  writeSearchRow,
  writeTerms,
  type Centers,
  type Posting,
  type SearchFile,
  type SearchManifest,
  type TermEntry,
} from "./search-files.ts";
import { searchTerms, termHash, titleTerm, type TermHash } from "./search-terms.ts";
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

/** Growing list of whole numbers, kept in pieces so it never moves. */
class Numbers {
  /** Finished pieces. */
  private readonly pieces: Uint32Array[] = [];
  /** The piece being filled. */
  private piece = new Uint32Array(1 << 20);
  /** How much of it is filled. */
  private used = 0;

  /**
   * Adds a number.
   *
   * @param value - A 32-bit whole number.
   */
  push(value: number): void {
    if (this.used === this.piece.length) {
      this.pieces.push(this.piece);
      this.piece = new Uint32Array(this.piece.length);
      this.used = 0;
    }
    this.piece[this.used++] = value;
  }

  /**
   * Every number in the order added.
   *
   * @yields Each number.
   */
  *all(): Generator<number> {
    for (const piece of this.pieces) yield* piece;
    yield* this.piece.subarray(0, this.used);
  }
}

/** Repeats past this many count no more. */
const MAX_REPEATS = 255;

/** How fast repeats of a word stop counting (BM25's k1). */
const K1 = 1.2;

/** How much a text's length weighs against its repeats (BM25's b). */
const B = 0.75;

/** Which works hold which words. */
export class WordIndex {
  /** Each stem's number. */
  private readonly terms = new Map<string, number>();
  /** The numbers of the terms that stand for a whole title. */
  private readonly titles = new Set<number>();
  /** How many works hold each stem. */
  private readonly held: number[] = [];
  /** A stem's number and its repeats, for each word of each work. */
  private readonly words = new Numbers();
  /** Each work's distinct stems and its length in words, in input order. */
  private readonly works: { readonly stems: number; readonly length: number }[] = [];

  /**
   * Adds the next work.
   *
   * @param text - Everything a search may find it by.
   * @param title - Its title, when a search for exactly that is to find it
   *   first (titleTerm).
   */
  add(text: string, title = ""): void {
    const repeats = new Map<string, number>();
    const words = searchTerms(text);
    for (const word of words) repeats.set(word, (repeats.get(word) ?? 0) + 1);
    const whole = titleTerm(title);
    if (whole !== undefined) repeats.set(whole, 1);
    for (const [word, count] of repeats) {
      let term = this.terms.get(word);
      if (term === undefined) {
        term = this.terms.size;
        this.terms.set(word, term);
        if (word === whole) this.titles.add(term);
      }
      this.held[term] = (this.held[term] ?? 0) + 1;
      this.words.push(term);
      this.words.push(Math.min(count, MAX_REPEATS));
    }
    this.works.push({ stems: repeats.size, length: words.length });
  }

  /**
   * Writes every stem's posting list.
   *
   * @param order - The input number of the work on each row.
   * @param commonShare - Share of the works past which a word is common.
   * @yields Each stem's hash, how many works hold it, and its list: empty
   *   for a common word.
   */
  *lists(
    order: Uint32Array,
    commonShare: number = COMMON_SHARE,
  ): Generator<{ hash: TermHash; works: number; list: number[] }> {
    const rowOf = new Uint32Array(order.length);
    order.forEach((work, row) => (rowOf[work] = row));
    const common = this.works.length * commonShare;
    const kept = this.held.map((works) => (works > common ? 0 : works));
    const starts = new Uint32Array(kept.length + 1);
    kept.forEach((n, i) => (starts[i + 1] = (starts[i] as number) + n));
    const next = starts.slice(0, kept.length);
    const rows = new Uint32Array(starts[kept.length] as number);
    const weights = new Uint8Array(rows.length);
    const average = this.works.reduce((sum, w) => sum + w.length, 0) / this.works.length;
    const words = this.words.all();
    this.works.forEach(({ stems, length }, work) => {
      const k = K1 * (1 - B + (B * length) / average);
      for (let i = 0; i < stems; i++) {
        const term = words.next().value as number;
        const repeats = words.next().value as number;
        if (kept[term] === 0) continue;
        const at = next[term]!++;
        rows[at] = rowOf[work] as number;
        // A title is the search or it is not, however long the text.
        weights[at] = this.titles.has(term)
          ? 255
          : Math.max(1, Math.round((repeats / (repeats + k)) * 255));
      }
    });
    for (const [word, term] of this.terms) {
      const list: Posting[] = [];
      for (let i = starts[term] as number; i < (starts[term + 1] as number); i++)
        list.push({ row: rows[i] as number, weight: weights[i] as number });
      list.sort((a, b) => a.row - b.row);
      yield { hash: termHash(word), works: this.held[term] ?? 0, list: writePostings(list) };
    }
  }
}

/** A work's id as 32 lowercase hex digits. */
const KEY_PATTERN = /^[0-9a-f]{32}$/;

/** A work as export-texts.ts writes it for a search. */
export interface SearchWork extends WorkFields {
  /** The work's id, 32 hex digits. */
  readonly key: string;
}

/**
 * Parses one line of export-texts.ts's --search file.
 *
 * @param line - The line.
 * @returns The work.
 * @throws SyntaxError when the line is anything else.
 */
export function parseSearchLine(line: string): SearchWork {
  const { id, title, authors, series, genres, description } = JSON.parse(line) as Record<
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
    !strings(authors) ||
    !strings(series) ||
    !strings(genres)
  )
    throw new SyntaxError("not a search line");
  return { key: id, title, authors, series, genres, description };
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

/** Everything a search set is written from. */
export interface SetInput {
  /** Each work's id (32 hex digits), title and authors. */
  readonly works: readonly Pick<SearchWork, "key" | "title" | "authors">[];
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
    const { key, title, authors } = works[work] as (typeof works)[number];
    const vector = all.subarray(work * dims, (work + 1) * dims);
    const row = new Uint8Array(rowBytes(dims));
    writeSearchRow({ id: keyBytes(key), vector, title, authors }, row);
    yield piece("works", row);
  }
  yield piece("centers", writeCenters(centers));
  const terms: [TermHash, TermEntry][] = [];
  for (const { hash, works: holding, list } of words.lists(order, commonShare)) {
    terms.push([hash, { works: holding, offset: sizes.postings, length: list.length }]);
    yield piece("postings", Uint8Array.from(list));
  }
  yield piece("terms", writeTerms(terms));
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
