// The published fingerprint set: vested prints and the index from their
// hashes to them (docs/adr/global-catalog.md#fingerprint-files).
//
// The set grows in layers. Each fold (fingerprint-fold.ts) that finds
// newly vested prints writes one layer and never changes an older one:
//
// - `fingerprints/<layer>/prints.parquet` lists the layer's prints, sorted
//   by digest in row groups of 256: the digest, how many hashes the print
//   has, and the subjects it is vested for. A print's row number in this
//   file is its number in the layer's postings.
// - `postings/<layer>/<shard>.parquet` holds one row per hash of each print
//   the layer indexed: the hash, the print's number and the hash's position
//   in the print, sorted by hash in row groups of 4,096. A layer cuts the
//   hash space into 2^bits shards by a hash's leading bits and stores only
//   the bits below them, so a file's statistics order as unsigned numbers.
// - `fingerprints/prints/<digest>` is the print itself, byte for byte what
//   was uploaded, read in ranges when a clip is checked against it.
//
// `fingerprints/manifest.json` names the layers. It is the one object of
// the set that is rewritten.

import { parquetReadObjects, type AsyncBuffer, type FileMetaData } from "hyparquet";
import { parquetWriteBuffer } from "hyparquet-writer";

import { compareBytes } from "./identifiers.ts";
import type { ReadBudget } from "./name-files.ts";
import { PREFIX_COUNT } from "./parquet-index.ts";
import { MAX_PRINT_HASHES } from "./prints.ts";
import { base64Url, fixedBytes } from "./session.ts";

/** Key of the fingerprint set's manifest. */
export const FINGERPRINT_MANIFEST_KEY = "fingerprints/manifest.json";

/** Rows per row group of a prints file. */
export const PRINT_ROW_GROUP = 256;

/** Rows per row group of a postings file: what one hash lookup reads. */
export const POSTING_ROW_GROUP = 4096;

/**
 * Most layers a manifest may name. Every lookup reads each layer, so the
 * fold stops adding layers here until layers are merged.
 */
export const MAX_LAYERS = 16;

/** Fewest leading bits a layer shards by: one, so stored hashes fit 31 bits. */
export const MIN_SHARD_BITS = 1;

/** Most leading bits a layer shards by: 4,096 files. */
export const MAX_SHARD_BITS = 12;

/**
 * Most subjects one row of a prints file may list, so a row group stays a
 * few megabytes at most. A print vested for more gets a row in a later
 * layer for the rest.
 */
export const MAX_ROW_SUBJECTS = 256;

/**
 * The hash Chromaprint gives silence. It was 0.13% of all postings over 993
 * measured books and says nothing about which book a clip is from, so it is
 * neither indexed nor looked up.
 */
export const SILENCE_HASH = 627_964_279;

/** Bytes in a digest. */
export const DIGEST_BYTES = 32;

/** A layer's name: lowercase letters, digits and dashes. */
const LAYER_PATTERN = /^[a-z0-9-]{1,40}$/;

/** One print as a prints file lists it. */
export interface PrintRow {
  /** The print's digest, DIGEST_BYTES bytes. */
  readonly digest: Uint8Array;
  /** Hashes in the print. */
  readonly hashes: number;
  /** The subjects the print is vested for, `<scheme>:<value>#<part>/<parts>`. */
  readonly subjects: readonly string[];
}

/** One layer of the set. */
export interface Layer {
  /** The layer's name, the folder its files are under. */
  readonly name: string;
  /** Size of the layer's prints file, in bytes. */
  readonly printsSize: number;
  /** Rows in the layer's prints file. */
  readonly prints: number;
  /** Leading bits of a hash that pick its shard, MIN_SHARD_BITS to MAX_SHARD_BITS. */
  readonly bits: number;
  /** Size of each shard's postings file in bytes, 2^bits of them; 0 for a shard with no file. */
  readonly shards: readonly number[];
}

/** The fingerprint set's manifest. */
export interface FingerprintManifest {
  /** How many layers were ever published; the next layer's number. */
  readonly sequence: number;
  /** The layers, oldest first. */
  readonly layers: readonly Layer[];
}

/** One posting: a place a hash occurs. */
export interface Posting {
  /** The print's row number in its layer's prints file. */
  readonly print: number;
  /** The hash's position in the print, counted in hashes from 0. */
  readonly position: number;
}

/**
 * Key of a layer's prints file.
 *
 * @param layer - The layer's name.
 * @returns `fingerprints/<layer>/prints.parquet`.
 */
export function printsPath(layer: string): string {
  return `fingerprints/${layer}/prints.parquet`;
}

/**
 * Key of one postings file.
 *
 * @param layer - The layer's name.
 * @param shard - The shard, 0 to 4,095.
 * @returns `postings/<layer>/<three hex digits>.parquet`.
 */
export function postingsPath(layer: string, shard: number): string {
  return `postings/${layer}/${shard.toString(16).padStart(3, "0")}.parquet`;
}

/**
 * Key of a published print.
 *
 * @param digest - The print's digest, 43 base64url characters.
 * @returns `fingerprints/prints/<digest>`.
 */
export function printPath(digest: string): string {
  return `fingerprints/prints/${digest}`;
}

/**
 * Size of a print's object.
 *
 * @param hashes - Hashes in the print.
 * @returns The algorithm byte and four bytes a hash.
 */
export function printSize(hashes: number): number {
  return 1 + 4 * hashes;
}

/**
 * The name of the layer a fold publishes.
 *
 * @param sequence - The manifest's sequence when the fold began.
 * @returns `l` and the number, eight digits.
 */
export function layerName(sequence: number): string {
  return `l${String(sequence).padStart(8, "0")}`;
}

/**
 * The shard a hash's postings are in.
 *
 * @param hash - The hash, an unsigned 32-bit number.
 * @param bits - The layer's shard bits.
 * @returns The shard, 0 to 2^bits - 1.
 */
export function hashShard(hash: number, bits: number): number {
  return hash >>> (32 - bits);
}

/**
 * The part of a hash a postings file stores: the bits below its shard.
 *
 * @param hash - The hash, an unsigned 32-bit number.
 * @param bits - The layer's shard bits.
 * @returns A number from 0 to 2^(32 - bits) - 1.
 */
export function hashRest(hash: number, bits: number): number {
  return hash & (0xffffffff >>> bits);
}

/**
 * Whether a value is a whole number in a range.
 *
 * @param value - Untrusted value.
 * @param min - Lowest accepted.
 * @param max - Highest accepted.
 * @returns True when it is.
 */
function wholeIn(value: unknown, min: number, max: number): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= min && value <= max;
}

/**
 * Validates a fingerprint manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed: at most MAX_LAYERS
 *   layers with distinct names, each with a prints file that has rows,
 *   shard bits in range and exactly 2^bits shard sizes, and a sequence no
 *   lower than the number of layers.
 */
export function parseFingerprintManifest(value: unknown): FingerprintManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, sequence, layers } = value as Record<string, unknown>;
  if (version !== 1 || !Array.isArray(layers) || layers.length > MAX_LAYERS) return undefined;
  if (!wholeIn(sequence, layers.length, Number.MAX_SAFE_INTEGER)) return undefined;
  const out: Layer[] = [];
  for (const item of layers) {
    if (typeof item !== "object" || item === null) return undefined;
    const { name, printsSize, prints, bits, shards } = item as Record<string, unknown>;
    if (typeof name !== "string" || !LAYER_PATTERN.test(name)) return undefined;
    if (out.some((layer) => layer.name === name)) return undefined;
    if (!wholeIn(printsSize, 1, Number.MAX_SAFE_INTEGER)) return undefined;
    if (!wholeIn(prints, 1, 0x7fffffff)) return undefined;
    if (!wholeIn(bits, MIN_SHARD_BITS, MAX_SHARD_BITS)) return undefined;
    if (!Array.isArray(shards) || shards.length !== 1 << bits) return undefined;
    const sizes: number[] = [];
    for (const size of shards) {
      if (!wholeIn(size, 0, Number.MAX_SAFE_INTEGER)) return undefined;
      sizes.push(size);
    }
    out.push({ name, printsSize, prints, bits, shards: sizes });
  }
  return { sequence, layers: out };
}

/**
 * A manifest as the bucket keeps it.
 *
 * @param manifest - The manifest.
 * @returns The JSON document's bytes.
 */
export function fingerprintManifestBytes(manifest: FingerprintManifest): Uint8Array<ArrayBuffer> {
  return new TextEncoder().encode(
    JSON.stringify({ version: 1, sequence: manifest.sequence, layers: manifest.layers }),
  );
}

/**
 * Writes a layer's prints file.
 *
 * @param rows - The layer's prints, sorted by digest without repeats.
 * @param rowGroupSize - Rows per row group; PRINT_ROW_GROUP unless a test needs another.
 * @returns The Parquet file's bytes.
 * @throws RangeError when a digest is not DIGEST_BYTES bytes, digests do
 *   not rise, or a row has no subject or more than MAX_ROW_SUBJECTS.
 */
export function writePrintsFile(
  rows: readonly PrintRow[],
  rowGroupSize: number = PRINT_ROW_GROUP,
): ArrayBuffer {
  let previous: Uint8Array | undefined;
  for (const row of rows) {
    if (row.digest.length !== DIGEST_BYTES) throw new RangeError("digests are 32 bytes");
    if (previous !== undefined && compareBytes(previous, row.digest) >= 0)
      throw new RangeError("digests must rise");
    if (row.subjects.length === 0 || row.subjects.length > MAX_ROW_SUBJECTS)
      throw new RangeError("a print lists 1 to 256 subjects");
    previous = row.digest;
  }
  const utf8 = new TextEncoder();
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize,
    statisticsTruncateLength: Infinity,
    columnData: [
      { name: "digest", data: rows.map((r) => r.digest), type: "BYTE_ARRAY", nullable: false },
      { name: "hashes", data: rows.map((r) => r.hashes), type: "INT32", nullable: false },
      {
        name: "subjects",
        data: rows.map((r) => utf8.encode(JSON.stringify(r.subjects))),
        type: "BYTE_ARRAY",
        nullable: false,
        statistics: false,
      },
    ],
  });
}

/**
 * A typed row from a decoded prints row.
 *
 * @param row - The row as hyparquet returned it.
 * @returns The print, or undefined when a column is missing or malformed.
 */
function printRow(row: Record<string, unknown>): PrintRow | undefined {
  const { digest, hashes, subjects } = row;
  if (!(digest instanceof Uint8Array) || digest.length !== DIGEST_BYTES) return undefined;
  if (!wholeIn(hashes, 1, MAX_PRINT_HASHES) || !(subjects instanceof Uint8Array)) return undefined;
  let list: unknown;
  try {
    list = JSON.parse(new TextDecoder().decode(subjects));
  } catch {
    return undefined;
  }
  if (!Array.isArray(list) || !list.every((s): s is string => typeof s === "string"))
    return undefined;
  return { digest, hashes, subjects: list };
}

/**
 * The first 20 bits of a digest.
 *
 * @param digest - The digest's bytes.
 * @returns The prefix, 0 to PREFIX_COUNT - 1.
 */
export function digestPrefix(digest: Uint8Array): number {
  return (((digest[0] ?? 0) << 12) | ((digest[1] ?? 0) << 4) | ((digest[2] ?? 0) >> 4)) >>> 0;
}

/**
 * Where each row group of a file starts.
 *
 * @param metadata - The file's footer.
 * @returns Half-open row ranges, in file order.
 */
function groupRanges(metadata: FileMetaData): [number, number][] {
  let start = 0;
  return metadata.row_groups.map((group) => {
    const from = start;
    start += Number(group.num_rows);
    return [from, start];
  });
}

/**
 * Every print of one layer whose digest starts with a prefix.
 *
 * @param file - The layer's prints file, read by ranges.
 * @param metadata - Its footer, read with byte-array statistics kept as bytes.
 * @param prefix - 0 to PREFIX_COUNT - 1.
 * @param budget - Row groups this read may still spend; spent here.
 * @returns The prints, in digest order.
 * @throws RangeError when the prefix is out of range.
 */
export async function readPrintPrefix(
  file: AsyncBuffer,
  metadata: FileMetaData,
  prefix: number,
  budget: ReadBudget,
): Promise<PrintRow[]> {
  if (!Number.isInteger(prefix) || prefix < 0 || prefix >= PREFIX_COUNT)
    throw new RangeError("prefix out of range");
  const found: PrintRow[] = [];
  const ranges = groupRanges(metadata);
  for (const [g, group] of metadata.row_groups.entries()) {
    const stats = group.columns[0]?.meta_data?.statistics;
    const min = stats?.min_value;
    const max = stats?.max_value;
    // A group without statistics cannot be ruled out.
    if (
      min instanceof Uint8Array &&
      max instanceof Uint8Array &&
      (digestPrefix(min) > prefix || digestPrefix(max) < prefix)
    )
      continue;
    if (budget.groups <= 0) {
      budget.stopped = true;
      break;
    }
    budget.groups--;
    const [rowStart, rowEnd] = ranges[g] ?? [0, 0];
    const rows = await parquetReadObjects({ file, metadata, rowStart, rowEnd, utf8: false });
    for (const raw of rows) {
      const row = printRow(raw);
      if (row !== undefined && digestPrefix(row.digest) === prefix) found.push(row);
    }
  }
  return found;
}

/**
 * One print of a layer, by its number.
 *
 * @param file - The layer's prints file, read by ranges.
 * @param metadata - Its footer.
 * @param print - The print's row number.
 * @returns The print, or undefined when the file has no such row.
 */
export async function readPrintRow(
  file: AsyncBuffer,
  metadata: FileMetaData,
  print: number,
): Promise<PrintRow | undefined> {
  if (!Number.isInteger(print) || print < 0 || print >= Number(metadata.num_rows)) return undefined;
  const rows = await parquetReadObjects({
    file,
    metadata,
    rowStart: print,
    rowEnd: print + 1,
    utf8: false,
  });
  const row = rows[0];
  return row === undefined ? undefined : printRow(row);
}

/**
 * Writes one shard's postings file.
 *
 * @param rest - Each posting's hash without its shard bits (hashRest), not falling.
 * @param print - Each posting's print number.
 * @param position - Each posting's position in its print.
 * @param rowGroupSize - Rows per row group; POSTING_ROW_GROUP unless a test needs another.
 * @returns The Parquet file's bytes.
 * @throws RangeError when the columns differ in length or the hashes fall.
 */
export function writePostingsFile(
  rest: Int32Array,
  print: Int32Array,
  position: Int32Array,
  rowGroupSize: number = POSTING_ROW_GROUP,
): ArrayBuffer {
  if (rest.length !== print.length || rest.length !== position.length)
    throw new RangeError("posting columns differ in length");
  for (let i = 1; i < rest.length; i++)
    if ((rest[i] ?? 0) < (rest[i - 1] ?? 0)) throw new RangeError("posting hashes must not fall");
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize,
    columnData: [
      // Sorted hashes are a run of small steps, which delta packing stores
      // in a fraction of their four bytes.
      {
        name: "hash",
        data: rest,
        type: "INT32",
        nullable: false,
        encoding: "DELTA_BINARY_PACKED",
      },
      { name: "print", data: print, type: "INT32", nullable: false, statistics: false },
      { name: "position", data: position, type: "INT32", nullable: false, statistics: false },
    ],
  });
}

/**
 * The first places one hash occurs in one postings file. Reading stops at
 * the limit, so a hash that repeats through a long print costs neither the
 * memory for all of its postings nor the row groups that hold the rest.
 *
 * @param file - The hash's shard file, read by ranges.
 * @param metadata - Its footer.
 * @param rest - The hash without its shard bits (hashRest).
 * @param budget - Row groups this read may still spend; spent here.
 * @param limit - The most postings to return.
 * @returns The postings, in file order.
 */
export async function readPostings(
  file: AsyncBuffer,
  metadata: FileMetaData,
  rest: number,
  budget: ReadBudget,
  limit: number,
): Promise<Posting[]> {
  const found: Posting[] = [];
  const ranges = groupRanges(metadata);
  for (const [g, group] of metadata.row_groups.entries()) {
    if (found.length >= limit) break;
    const stats = group.columns[0]?.meta_data?.statistics;
    const min = stats?.min_value;
    const max = stats?.max_value;
    if (typeof min === "number" && typeof max === "number" && (min > rest || max < rest)) continue;
    if (budget.groups <= 0) {
      budget.stopped = true;
      break;
    }
    budget.groups--;
    const [rowStart, rowEnd] = ranges[g] ?? [0, 0];
    const rows = await parquetReadObjects({ file, metadata, rowStart, rowEnd });
    for (const { hash, print, position } of rows) {
      if (hash !== rest) continue;
      if (found.length >= limit) break;
      if (wholeIn(print, 0, 0x7fffffff) && wholeIn(position, 0, MAX_PRINT_HASHES))
        found.push({ print, position });
    }
  }
  return found;
}

/**
 * A digest's bytes.
 *
 * @param digest - 43 base64url characters.
 * @returns The 32 bytes, or undefined when the text is not a digest.
 */
export function digestBytes(digest: string): Uint8Array | undefined {
  return fixedBytes(digest, DIGEST_BYTES);
}

/**
 * A digest as text.
 *
 * @param digest - The 32 bytes.
 * @returns 43 base64url characters.
 */
export function digestText(digest: Uint8Array): string {
  return base64Url(digest);
}
