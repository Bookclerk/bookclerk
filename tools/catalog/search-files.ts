// The files a search over the catalog reads (docs/adr/global-catalog.md#search).
//
// scripts/build-search.ts writes them outside Cloudflare for the works that
// have a description. A search set has a manifest of its own
// (SEARCH_MANIFEST_KEY) and four binary files, numbers little-endian:
//
// - `works.bin`: one fixed-size row per work (rowBytes): id, vector, title,
//   authors and what copies of one book share. Works near in meaning are neighbors: the rows are grouped
//   in clusters, so one read brings a cluster.
// - `centers.bin`: where each cluster starts, each cluster's center, and a
//   fixed random sample of the vectors, which says how close an unrelated
//   work is to a search. Kept in memory.
// - `terms.bin`: a hash table of 4 KB pages, stem to posting list.
// - `postings.bin`: for each stem, the works that hold it and how much each
//   counts, as row numbers.
//
// The Worker treats the files as untrusted: every reader checks sizes and
// bounds and answers undefined, or stops, rather than reading past them.
// Sans-IO.

import { formatId } from "./ids.ts";
import { MAX_NAME, normalizeName } from "./names.ts";
import { termHash, type TermHash } from "./search-terms.ts";
import { GENERATION_PATTERN, MAX_DIMS, MIN_DIMS, MODEL_PATTERN } from "./vector-files.ts";

/** Bucket key of the search manifest. */
export const SEARCH_MANIFEST_KEY = "search/manifest.json";

/** The files of a search set, as named in its folder and its manifest. */
export const SEARCH_FILES = ["works", "centers", "terms", "postings"] as const;

/** One file of a search set. */
export type SearchFile = (typeof SEARCH_FILES)[number];

/** Most works one set may hold: a search keeps four bytes for each. */
export const MAX_SEARCH_WORKS = 4_000_000;

/** Most clusters one set may have; their centers stay in memory. */
export const MAX_CLUSTERS = 8192;

/** Most sampled vectors one set may have. */
export const MAX_SAMPLE = 4096;

/** A model revision: what its pack calls itself. */
const REVISION_PATTERN = /^[\x21-\x7e]{1,200}$/;

/** A search set's manifest. */
export interface SearchManifest {
  /** The set's generation; its files are under `search/<generation>/`. */
  readonly generation: string;
  /** The model its vectors were made with. */
  readonly model: string;
  /** The model's revision; a search's vector must come from the same. */
  readonly revision: string;
  /** Dimensions of every vector. */
  readonly dims: number;
  /** How many works it holds. */
  readonly works: number;
  /** How many clusters they are grouped in. */
  readonly clusters: number;
  /** How many vectors the sample holds. */
  readonly sample: number;
  /** Each file's size in bytes. */
  readonly sizes: Readonly<Record<SearchFile, number>>;
}

/**
 * Path of one file of a search set.
 *
 * @param generation - The set's generation.
 * @param file - Which file.
 * @returns Its bucket key.
 */
export function searchFilePath(generation: string, file: SearchFile): string {
  return `search/${generation}/${file}.bin`;
}

/** Bytes of a row before its vector: id, norm, two text lengths, language, recommended, copy key. */
const ROW_HEAD = 32;

/** Bytes of a row for its title and authors. */
export const ROW_TEXT = 224;

/** Most bytes of a title in a row; the authors get at least the rest. */
export const ROW_TITLE = 160;

/** Bytes of a work id. */
const ID_BYTES = 16;

/** Where a row's language is. */
const LANGUAGE = ID_BYTES + 6;

/** Where a row says how often it is recommended. */
const RECOMMENDED = ID_BYTES + 7;

/** Where a row's copy key is. */
const COPY_KEY = ID_BYTES + 8;

/**
 * Size of one row of `works.bin`.
 *
 * @param dims - The vectors' dimensions.
 * @returns The size in bytes.
 */
export function rowBytes(dims: number): number {
  return ROW_HEAD + dims + ROW_TEXT;
}

/**
 * Size of `centers.bin`.
 *
 * @param manifest - The set's counts.
 * @returns The size in bytes.
 */
export function centersBytes(
  manifest: Pick<SearchManifest, "clusters" | "sample" | "dims">,
): number {
  const { clusters, sample, dims } = manifest;
  return 4 * (clusters + 1) + (clusters + sample) * (4 + dims);
}

/** Size of a page of `terms.bin`. */
export const TERM_PAGE = 4096;

/** Bytes of one entry of a page: hash (8), works (4), offset (4), length (4). */
const TERM_ENTRY = 20;

/** Bytes before a page's first entry: how many it has. */
const TERM_HEAD = 4;

/** Most entries of a page. */
export const PAGE_ENTRIES = Math.floor((TERM_PAGE - TERM_HEAD) / TERM_ENTRY);

/**
 * Whether a value is a whole number within bounds.
 *
 * @param value - Any value.
 * @param min - Lowest allowed.
 * @param max - Highest allowed.
 * @returns True when it is.
 */
function whole(value: unknown, min: number, max: number): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= min && value <= max;
}

/**
 * Validates a search manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed: counts out of range,
 *   or a file whose size does not follow from them.
 */
export function parseSearchManifest(value: unknown): SearchManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, generation, model, revision, dims, works, clusters, sample, sizes } =
    value as Record<string, unknown>;
  if (version !== 1) return undefined;
  if (typeof generation !== "string" || !GENERATION_PATTERN.test(generation)) return undefined;
  if (typeof model !== "string" || !MODEL_PATTERN.test(model)) return undefined;
  if (typeof revision !== "string" || !REVISION_PATTERN.test(revision)) return undefined;
  if (
    !whole(dims, MIN_DIMS, MAX_DIMS) ||
    !whole(works, 1, MAX_SEARCH_WORKS) ||
    !whole(clusters, 1, MAX_CLUSTERS) ||
    !whole(sample, 1, MAX_SAMPLE)
  )
    return undefined;
  if (typeof sizes !== "object" || sizes === null || Array.isArray(sizes)) return undefined;
  const { terms, postings, ...exact } = sizes as Record<string, unknown>;
  if (exact["works"] !== works * rowBytes(dims)) return undefined;
  if (exact["centers"] !== centersBytes({ clusters, sample, dims })) return undefined;
  if (!whole(terms, TERM_PAGE, 2 ** 32) || terms % TERM_PAGE !== 0) return undefined;
  // Offsets in the postings are 32-bit.
  if (!whole(postings, 0, 2 ** 32 - 1)) return undefined;
  return {
    generation,
    model,
    revision,
    dims,
    works,
    clusters,
    sample,
    sizes: { works: exact["works"], centers: exact["centers"], terms, postings },
  };
}

/** A work as a row of `works.bin` holds it. */
export interface SearchRow {
  /** The work's id, 16 bytes. */
  readonly id: Uint8Array;
  /** Its vector, one signed byte a dimension. */
  readonly vector: Int8Array;
  /** Its title, cut at ROW_TITLE bytes. */
  readonly title: string;
  /** Its authors' names, as many as fit. */
  readonly authors: readonly string[];
  /** Its language (languageByte); 0, as for books, when it says none. */
  readonly language?: number;
  /** How often other shows recommend a podcast, 0 to 255 (recommendedByte). */
  readonly recommended?: number;
}

/**
 * What scales a stored vector to length one.
 *
 * @param vector - The vector's bytes.
 * @returns One over its length; 0 for a vector of zeros.
 */
export function vectorUnit(vector: Int8Array): number {
  let sum = 0;
  for (const v of vector) sum += v * v;
  return sum === 0 ? 0 : Math.fround(1 / Math.sqrt(sum));
}

/**
 * A text's UTF-8 bytes, cut between characters to fit.
 *
 * @param text - The text.
 * @param most - Most bytes.
 * @returns The bytes.
 */
function cut(text: string, most: number): Uint8Array {
  const bytes = new Uint8Array(most);
  return bytes.subarray(0, new TextEncoder().encodeInto(text, bytes).written);
}

/**
 * What copies of one book share: a hash of its whole title and its first
 * author, both folded. A row's own title and authors may be cut, so they
 * cannot tell two long titles apart.
 *
 * @param title - The whole title.
 * @param author - The first author's name, or "".
 * @returns The key, 64 bits.
 */
export function copyKey(title: string, author: string): bigint {
  // normalizeName cuts past MAX_NAME, so a longer name is compared as it is.
  const folded = [title, author].map((name) =>
    name.length > MAX_NAME ? name : (normalizeName(name) ?? name),
  );
  const [high, low] = termHash(JSON.stringify(folded));
  return (BigInt(high) << 32n) | BigInt(low);
}

/** Parts the authors of a row. */
const AUTHOR_MARK = "\n";

/**
 * Writes one row of `works.bin`.
 *
 * @param row - The work.
 * @param into - The row's bytes, all zero, rowBytes long.
 */
export function writeSearchRow(row: SearchRow, into: Uint8Array): void {
  const view = new DataView(into.buffer, into.byteOffset, into.length);
  const dims = row.vector.length;
  into.set(row.id);
  view.setFloat32(ID_BYTES, vectorUnit(row.vector), true);
  const title = cut(row.title, ROW_TITLE);
  // Whole names only: half an author is another author.
  let names = "";
  const room = ROW_TEXT - title.length;
  for (const author of row.authors) {
    const name = author.replaceAll(AUTHOR_MARK, " ");
    const longer = names === "" ? name : `${names}${AUTHOR_MARK}${name}`;
    if (new TextEncoder().encode(longer).length > Math.min(room, 255)) break;
    names = longer;
  }
  const authors = cut(names, room);
  into[ID_BYTES + 4] = title.length;
  into[ID_BYTES + 5] = authors.length;
  into[LANGUAGE] = row.language ?? 0;
  into[RECOMMENDED] = row.recommended ?? 0;
  view.setBigUint64(COPY_KEY, copyKey(row.title, row.authors[0] ?? ""), true);
  into.set(new Uint8Array(row.vector.buffer, row.vector.byteOffset, dims), ROW_HEAD);
  into.set(title, ROW_HEAD + dims);
  into.set(authors, ROW_HEAD + dims + title.length);
}

/** Rows read from `works.bin`: some neighbors. */
export class SearchRows {
  /** Row number of the first. */
  readonly first: number;
  /** How many there are. */
  readonly count: number;
  /** Their bytes. */
  private readonly bytes: Uint8Array;
  /** The vectors' dimensions. */
  private readonly dims: number;
  /** Size of one row. */
  private readonly size: number;

  /**
   * Holds rows as read.
   *
   * @param first - Row number of the first.
   * @param bytes - Whole rows; a part row at the end is not counted.
   * @param dims - The vectors' dimensions.
   */
  constructor(first: number, bytes: Uint8Array, dims: number) {
    this.first = first;
    this.bytes = bytes;
    this.dims = dims;
    this.size = rowBytes(dims);
    this.count = Math.floor(bytes.length / this.size);
  }

  /** One row of a combined range, without copying its bytes. */
  single(at: number): SearchRows | undefined {
    if (!Number.isInteger(at) || at < 0 || at >= this.count) return undefined;
    if (this.count === 1) return this;
    return new SearchRows(
      this.first + at,
      this.bytes.subarray(at * this.size, (at + 1) * this.size),
      this.dims,
    );
  }

  /** A zero vector has no norm and contributes only lexical evidence. */
  hasVector(row: number) {
    if (row < 0 || row >= this.count) return false;
    return (
      new DataView(this.bytes.buffer, this.bytes.byteOffset, this.bytes.length).getFloat32(
        row * this.size + ID_BYTES,
        true,
      ) > 0
    );
  }

  /**
   * How close each work is to a search, from -1 to 1.
   *
   * @param query - The search's vector, of length one.
   * @returns The cosine of each row, in order; 0 where a row's own scale is
   *   no number.
   */
  closeness(query: Float32Array): Float32Array {
    const { bytes, dims, size, count } = this;
    const vectors = new Int8Array(bytes.buffer, bytes.byteOffset, bytes.length);
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
    const out = new Float32Array(count);
    for (let row = 0; row < count; row++) {
      const cosine =
        dot(query, vectors, row * size + ROW_HEAD, dims) *
        view.getFloat32(row * size + ID_BYTES, true);
      out[row] = Number.isFinite(cosine) ? cosine : 0;
    }
    return out;
  }

  /**
   * A row's id as the build was given it.
   *
   * @param row - Its place among these rows, from 0.
   * @returns 32 hex digits; fewer when there is no such row.
   */
  key(row: number): string {
    const at = row * this.size;
    return [...this.bytes.subarray(at, at + ID_BYTES)]
      .map((b) => b.toString(16).padStart(2, "0"))
      .join("");
  }

  /**
   * What a podcast's row says besides its text.
   *
   * @param row - Its place among these rows, from 0.
   * @returns Its language (languageByte) and how often it is recommended
   *   (recommendedByte), each 0 when unknown.
   */
  marks(row: number): { language: number; recommended: number } {
    const at = row * this.size;
    return {
      language: this.bytes[at + LANGUAGE] ?? 0,
      recommended: this.bytes[at + RECOMMENDED] ?? 0,
    };
  }

  /**
   * The stored vector, for rebuilding show summaries without decoding any text.
   *
   * @param row - Its place among these rows, from 0.
   * @returns A view of the signed bytes, or undefined outside these rows.
   */
  storedVector(row: number): Int8Array | undefined {
    if (row < 0 || row >= this.count || !Number.isInteger(row)) return undefined;
    const from = this.bytes.byteOffset + row * this.size + ROW_HEAD;
    return new Int8Array(this.bytes.buffer, from, this.dims);
  }

  /**
   * A row's vector.
   *
   * @param row - Its place among these rows, from 0.
   * @returns The vector scaled to length one; undefined when there is no such row.
   */
  vector(row: number): Float32Array | undefined {
    const held = this.storedVector(row);
    if (held === undefined) return undefined;
    const unit = vectorUnit(held);
    return Float32Array.from(held, (v) => v * unit);
  }

  /**
   * A work's id, title, authors and copy key.
   *
   * @param row - Its place among these rows, from 0.
   * @returns The work, or undefined when there is no such row or its text
   *   lengths are more than a row holds.
   */
  work(row: number): { id: string; title: string; authors: string[]; copyKey: bigint } | undefined {
    if (row < 0 || row >= this.count) return undefined;
    const bytes = this.bytes.subarray(row * this.size, (row + 1) * this.size);
    const titleBytes = bytes[ID_BYTES + 4] ?? 0;
    const authorBytes = bytes[ID_BYTES + 5] ?? 0;
    if (titleBytes + authorBytes > ROW_TEXT) return undefined;
    const text = ROW_HEAD + this.dims;
    const decode = (from: number, length: number): string =>
      new TextDecoder().decode(bytes.subarray(from, from + length));
    const authors = decode(text + titleBytes, authorBytes);
    return {
      id: formatId({ kind: "work", bytes: bytes.slice(0, ID_BYTES) }),
      title: decode(text, titleBytes),
      authors: authors === "" ? [] : authors.split(AUTHOR_MARK),
      copyKey: new DataView(bytes.buffer, bytes.byteOffset, bytes.length).getBigUint64(
        COPY_KEY,
        true,
      ),
    };
  }

  /**
   * A work's whole title, as far as a search needs it. A row may hold a long
   * title cut, and then only its copy key tells whether a text is that title.
   *
   * @param row - Its place among these rows, from 0.
   * @param asked - The text that may be the title.
   * @returns The title; `asked` when the cut one is that; undefined when it
   *   is another long one, or there is no such work.
   */
  wholeTitle(row: number, asked: string): string | undefined {
    const work = this.work(row);
    if (work === undefined) return undefined;
    // A character of four bytes may have been left out at the end.
    if (new TextEncoder().encode(work.title).length <= ROW_TITLE - 4) return work.title;
    return copyKey(asked, work.authors[0] ?? "") === work.copyKey ? asked : undefined;
  }
}

/**
 * The dot product of a search's vector and a stored one.
 *
 * @param query - The search's vector.
 * @param vectors - Bytes that hold the stored vector.
 * @param at - Where it starts.
 * @param dims - Its dimensions.
 * @returns The product, not yet scaled.
 */
function dot(query: Float32Array, vectors: Int8Array, at: number, dims: number): number {
  let sum = 0;
  for (let i = 0; i < dims; i++) sum += (query[i] as number) * (vectors[at + i] as number);
  return sum;
}

/** What `centers.bin` holds. */
export interface Centers {
  /** Exclusive ends when a routed subset skips disjoint clusters. Never serialized. */
  readonly ends?: Uint32Array;
  /** First row of each cluster, then the number of works. */
  readonly starts: Uint32Array;
  /** Each cluster's center, one after another. */
  readonly centers: Int8Array;
  /** What scales each center to length one. */
  readonly centerUnits: Float32Array;
  /** The sampled vectors, one after another. */
  readonly sample: Int8Array;
  /** What scales each sampled vector to length one. */
  readonly sampleUnits: Float32Array;
}

/**
 * Writes `centers.bin`.
 *
 * @param centers - What it holds.
 * @returns The file's bytes.
 */
export function writeCenters(centers: Centers): Uint8Array {
  const { starts, centerUnits, sampleUnits, sample } = centers;
  const numbers = starts.length + centerUnits.length + sampleUnits.length;
  const out = new Uint8Array(4 * numbers + centers.centers.length + sample.length);
  const view = new DataView(out.buffer);
  let at = 0;
  for (const start of starts) view.setUint32(at++ * 4, start, true);
  for (const unit of centerUnits) view.setFloat32(at++ * 4, unit, true);
  for (const unit of sampleUnits) view.setFloat32(at++ * 4, unit, true);
  const bytes = new Int8Array(out.buffer);
  bytes.set(centers.centers, 4 * numbers);
  bytes.set(sample, 4 * numbers + centers.centers.length);
  return out;
}

/**
 * Reads `centers.bin`.
 *
 * @param bytes - The file.
 * @param manifest - The set's manifest.
 * @returns What it holds, or undefined when its size is wrong, a scale is
 *   no number, or the clusters do not cover the works in order.
 */
export function readCenters(
  bytes: Uint8Array,
  manifest: Pick<SearchManifest, "clusters" | "sample" | "dims" | "works">,
): Centers | undefined {
  const { clusters, sample, dims, works } = manifest;
  if (bytes.length !== centersBytes(manifest)) return undefined;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const starts = Uint32Array.from({ length: clusters + 1 }, (_, i) => view.getUint32(i * 4, true));
  if (starts[0] !== 0 || starts[clusters] !== works) return undefined;
  for (let i = 0; i < clusters; i++)
    if ((starts[i] as number) > (starts[i + 1] as number)) return undefined;
  const units = (from: number, count: number): Float32Array =>
    Float32Array.from({ length: count }, (_, i) => view.getFloat32((from + i) * 4, true));
  const centerUnits = units(clusters + 1, clusters);
  const sampleUnits = units(2 * clusters + 1, sample);
  if (![...centerUnits, ...sampleUnits].every((unit) => Number.isFinite(unit))) return undefined;
  const vectors = 4 * (2 * clusters + 1 + sample);
  const signed = (from: number, length: number): Int8Array =>
    new Int8Array(bytes.buffer, bytes.byteOffset + from, length);
  return {
    starts,
    centers: signed(vectors, clusters * dims),
    centerUnits,
    sample: signed(vectors + clusters * dims, sample * dims),
    sampleUnits,
  };
}

/**
 * How close a search is to each of some vectors stored one after another.
 *
 * @param query - The search's vector, of length one.
 * @param vectors - The vectors.
 * @param units - What scales each to length one.
 * @returns The cosines, in order.
 */
export function closenessTo(
  query: Float32Array,
  vectors: Int8Array,
  units: Float32Array,
): Float32Array {
  const dims = query.length;
  return units.map((unit, i) => dot(query, vectors, i * dims, dims) * unit);
}

/** What the table says of one stem. */
export interface TermEntry {
  /** How many works hold it. */
  readonly works: number;
  /** Where its posting list starts. */
  readonly offset: number;
  /** The list's bytes; 0 for a word so common that no list is kept. */
  readonly length: number;
}

/**
 * The page of `terms.bin` a stem is on.
 *
 * @param hash - The stem's hash.
 * @param pages - How many pages the file has.
 * @returns The page's number.
 */
export function termPage(hash: TermHash, pages: number): number {
  return hash[0] % pages;
}

/**
 * Finds a stem on its page.
 *
 * @param page - The page's bytes.
 * @param hash - The stem's hash.
 * @param postings - Size of `postings.bin`, which a list must lie within.
 * @returns Its entry, or undefined when no work holds it.
 */
export function findTerm(
  page: Uint8Array,
  hash: TermHash,
  postings: number,
): TermEntry | undefined {
  if (page.length !== TERM_PAGE) return undefined;
  const view = new DataView(page.buffer, page.byteOffset, page.length);
  const entries = Math.min(view.getUint32(0, true), PAGE_ENTRIES);
  for (let i = 0; i < entries; i++) {
    const at = TERM_HEAD + i * TERM_ENTRY;
    if (view.getUint32(at, true) !== hash[0] || view.getUint32(at + 4, true) !== hash[1]) continue;
    const works = view.getUint32(at + 8, true);
    const offset = view.getUint32(at + 12, true);
    const length = view.getUint32(at + 16, true);
    return offset + length > postings ? undefined : { works, offset, length };
  }
  return undefined;
}

/**
 * Collects `terms.bin`. A big set has tens of millions of terms, so they are
 * held as numbers.
 */
export class TermFile {
  /** Each term's hash and entry as five numbers, in the order a page holds them. */
  private numbers = new Uint32Array(5 * 1024);
  /** How many terms there are. */
  private count = 0;

  /**
   * Adds a term.
   *
   * @param hash - Its hash; no two are the same.
   * @param entry - What the table says of it.
   */
  add(hash: TermHash, { works, offset, length }: TermEntry): void {
    if (5 * this.count === this.numbers.length) {
      const wider = new Uint32Array(2 * this.numbers.length);
      wider.set(this.numbers);
      this.numbers = wider;
    }
    this.numbers.set([hash[0], hash[1], works, offset, length], 5 * this.count++);
  }

  /**
   * Writes the file.
   *
   * @returns Its bytes: as many pages as keep every page within PAGE_ENTRIES.
   */
  bytes(): Uint8Array {
    const { count, numbers } = this;
    const pageOf = (term: number, pages: number): number =>
      termPage([numbers[5 * term] as number, 0], pages);
    // Pages start about two thirds full, so few sizes need a second try.
    let pages = Math.max(1, Math.ceil((count * 3) / (PAGE_ENTRIES * 2)));
    for (;;) {
      const held = new Uint32Array(pages);
      for (let i = 0; i < count; i++) held[pageOf(i, pages)]!++;
      if (held.every((n) => n <= PAGE_ENTRIES)) break;
      pages = Math.ceil(pages * 1.1) + 1;
    }
    const out = new Uint8Array(pages * TERM_PAGE);
    const view = new DataView(out.buffer);
    for (let i = 0; i < count; i++) {
      const page = pageOf(i, pages) * TERM_PAGE;
      const n = view.getUint32(page, true);
      view.setUint32(page, n + 1, true);
      for (let k = 0; k < 5; k++)
        view.setUint32(
          page + TERM_HEAD + n * TERM_ENTRY + k * 4,
          numbers[5 * i + k] as number,
          true,
        );
    }
    return out;
  }
}

/** One work of a posting list. */
export interface Posting {
  /** The work's row number. */
  readonly row: number;
  /** How much of the most a word can count it counts here, 1 to 255. */
  readonly weight: number;
}

/**
 * Writes a posting list: each row as the distance from the one before, in
 * seven-bit groups lowest first, then its weight.
 *
 * @param postings - The works, rows rising.
 * @returns The list's bytes.
 */
export function writePostings(postings: Iterable<Posting>): number[] {
  const out: number[] = [];
  let next = 0;
  for (const { row, weight } of postings) {
    let gap = row - next;
    next = row + 1;
    while (gap > 127) {
      out.push((gap & 127) | 128);
      gap >>>= 7;
    }
    out.push(gap, weight);
  }
  return out;
}

/**
 * Goes over the works of a posting list. One that runs past its end stops there.
 *
 * @param list - The list.
 * @param each - Takes a work's row and weight; false ends it.
 */
function readPostings(list: Uint8Array, each: (row: number, weight: number) => boolean): void {
  let row = 0;
  let at = 0;
  while (at < list.length) {
    let gap = 0;
    let shift = 0;
    let byte: number;
    do {
      // Four groups hold any row number; a longer one is damage.
      if (at >= list.length || shift > 21) return;
      byte = list[at++] as number;
      gap |= (byte & 127) << shift;
      shift += 7;
    } while (byte > 127);
    row += gap;
    if (at >= list.length || !each(row, list[at++] as number)) return;
    row++;
  }
}

/**
 * Adds what a word counts for each work that holds it.
 *
 * @param list - The posting list.
 * @param worth - What the word counts at most.
 * @param totals - One total per work, added to here. A list that runs past
 *   its end or past the works stops there.
 * @param least - The least weight that counts.
 * @param touched - Record each new nonzero row for sparse top-k selection.
 * @param coverage - Fraction from 0 to 1 awarded for matching the stem alone.
 * @param strongest - Title variants precede ordinary words and contribute once per work.
 */
export function addPostings(
  list: Uint8Array,
  worth: number,
  totals: Float32Array,
  least = 0,
  touched?: number[],
  coverage = 0,
  strongest = false,
): void {
  readPostings(list, (row, weight) => {
    if (row >= totals.length) return false;
    if (weight >= least && weight && worth > 0) {
      if (totals[row] === 0) touched?.push(row);
      const value = (worth * (weight + coverage * (255 - weight))) / 255;
      totals[row] = strongest ? Math.max(totals[row]!, value) : totals[row]! + value;
    }
    return true;
  });
}

/**
 * The works of a posting list.
 *
 * @param list - The list.
 * @returns Their rows, rising.
 */
export function postingRows(list: Uint8Array): number[] {
  const rows: number[] = [];
  readPostings(list, (row) => rows.push(row) > 0);
  return rows;
}
