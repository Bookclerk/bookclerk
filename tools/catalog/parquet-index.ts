// The identifier index as Parquet files
// (docs/adr/global-catalog.md#identifier-index).
//
// Each of the 4,096 index files holds the rows whose key starts with its
// 12-bit shard number, sorted by key, in row groups of about 1,500 rows. A
// reader fetches the file's footer once, finds the row groups whose key
// range covers the key from the footer's statistics, and reads only those:
// one range request of about 55 KB. A request reveals the shard and the row
// group, a group of about 1,500 identifiers, never the identifier itself.

import {
  parquetMetadataAsync,
  parquetReadObjects,
  type AsyncBuffer,
  type FileMetaData,
} from "hyparquet";
import { parquetWriteBuffer } from "hyparquet-writer";

import { compareBytes, KEY_BYTES } from "./identifiers.ts";
import { BOUNDED } from "./snappy.ts";

/** Rows per row group: the privacy group size and the bytes one lookup reads. */
export const INDEX_ROW_GROUP = 1500;

/**
 * Bytes fetched from the end of a file for its footer: a full-size shard
 * has about 21 row groups at about 260 bytes of footer each.
 */
export const FOOTER_FETCH = 16_384;

/** One row of the identifier index. */
export interface IndexRow {
  /** 16-byte index key (identifiers.ts indexKey). */
  readonly key: Uint8Array;
  /** Scheme code (identifiers.ts rowCode). */
  readonly scheme: number;
  /** 16 bytes of the catalog id the identifier belongs to. */
  readonly cid: Uint8Array;
}

/**
 * Writes one index file.
 *
 * @param rows - The shard's rows, in any order; they are sorted here.
 * @param rowGroupSize - Rows per row group; INDEX_ROW_GROUP unless a test needs another.
 * @returns The Parquet file's bytes.
 * @throws RangeError when a key or id is not 16 bytes.
 */
export function writeIndexFile(
  rows: readonly IndexRow[],
  rowGroupSize: number = INDEX_ROW_GROUP,
): ArrayBuffer {
  for (const row of rows) {
    if (row.key.length !== KEY_BYTES || row.cid.length !== 16)
      throw new RangeError("index keys and ids are 16 bytes");
  }
  const sorted = [...rows].sort((a, b) => compareBytes(a.key, b.key) || compareBytes(a.cid, b.cid));
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize,
    statisticsTruncateLength: Infinity,
    columnData: [
      { name: "key", data: sorted.map((r) => r.key), type: "BYTE_ARRAY", nullable: false },
      { name: "scheme", data: sorted.map((r) => r.scheme), type: "INT32", nullable: false },
      { name: "cid", data: sorted.map((r) => r.cid), type: "BYTE_ARRAY", nullable: false },
    ],
  });
}

/**
 * Reads an index file's footer. Callers cache the result per file.
 *
 * @param file - The file, read by ranges.
 * @param fetch - Bytes read from its end at first.
 * @returns Its metadata.
 */
export async function readIndexFooter(
  file: AsyncBuffer,
  fetch: number = FOOTER_FETCH,
): Promise<FileMetaData> {
  // Keep byte-array statistics as bytes: keys are binary, and decoding them
  // as UTF-8 would replace bytes and break the range comparisons.
  return parquetMetadataAsync(file, {
    initialFetchSize: fetch,
    parsers: { stringFromBytes: (bytes: Uint8Array) => bytes },
  });
}

/**
 * A statistics bound as bytes.
 *
 * @param value - Bound as hyparquet decoded it.
 * @returns The bytes, or undefined when the bound is missing or not bytes.
 */
function boundBytes(value: unknown): Uint8Array | undefined {
  return value instanceof Uint8Array ? value : undefined;
}

/** Bits of an index key that a node sends instead of the key. */
export const PREFIX_BITS = 20;

/** Number of distinct key prefixes. */
export const PREFIX_COUNT = 1 << PREFIX_BITS;

/**
 * Row ranges of the row groups whose key range overlaps [lo, hi].
 *
 * @param metadata - The file's footer.
 * @param lo - Lowest key of interest, 16 bytes.
 * @param hi - Highest key of interest, 16 bytes.
 * @returns Half-open row ranges, in file order.
 */
function overlappingRowGroups(
  metadata: FileMetaData,
  lo: Uint8Array,
  hi: Uint8Array,
): [number, number][] {
  const ranges: [number, number][] = [];
  let start = 0;
  for (const group of metadata.row_groups) {
    const rows = Number(group.num_rows);
    const stats = group.columns[0]?.meta_data?.statistics;
    const min = boundBytes(stats?.min_value);
    const max = boundBytes(stats?.max_value);
    // A group without statistics cannot be ruled out.
    if (
      min === undefined ||
      max === undefined ||
      (compareBytes(hi, min) >= 0 && compareBytes(lo, max) <= 0)
    ) {
      ranges.push([start, start + rows]);
    }
    start += rows;
  }
  return ranges;
}

/**
 * Row ranges of the row groups whose key range covers a key.
 *
 * @param metadata - The file's footer.
 * @param key - 16-byte index key.
 * @returns Half-open row ranges, in file order.
 */
export function coveringRowGroups(metadata: FileMetaData, key: Uint8Array): [number, number][] {
  return overlappingRowGroups(metadata, key, key);
}

/**
 * The first PREFIX_BITS bits of a key.
 *
 * @param key - Index key, at least 3 bytes.
 * @returns The prefix, 0 to PREFIX_COUNT - 1.
 */
export function keyPrefix(key: Uint8Array): number {
  return (((key[0] ?? 0) << 12) | ((key[1] ?? 0) << 4) | ((key[2] ?? 0) >> 4)) >>> 0;
}

/**
 * The lowest and highest 16-byte keys that start with a prefix.
 *
 * @param prefix - 0 to PREFIX_COUNT - 1.
 * @returns [lowest, highest].
 */
function prefixBounds(prefix: number): [Uint8Array, Uint8Array] {
  const lo = new Uint8Array(KEY_BYTES);
  lo[0] = prefix >>> 12;
  lo[1] = (prefix >>> 4) & 0xff;
  lo[2] = (prefix & 0xf) << 4;
  const hi = new Uint8Array(KEY_BYTES).fill(0xff);
  hi[0] = lo[0];
  hi[1] = lo[1];
  hi[2] = lo[2] | 0x0f;
  return [lo, hi];
}

/**
 * The index shard that holds a prefix's keys.
 *
 * @param prefix - 0 to PREFIX_COUNT - 1.
 * @returns The shard, 0 to 4,095.
 */
export function prefixShard(prefix: number): number {
  return prefix >>> (PREFIX_BITS - 12);
}

/**
 * Typed rows from a decoded row group.
 *
 * @param rows - Rows as hyparquet returned them.
 * @returns The rows that have the index columns with the right types.
 */
function indexRows(rows: readonly Record<string, unknown>[]): IndexRow[] {
  const out: IndexRow[] = [];
  for (const row of rows) {
    const key = row["key"];
    const cid = row["cid"];
    const scheme = row["scheme"];
    if (key instanceof Uint8Array && cid instanceof Uint8Array && typeof scheme === "number")
      out.push({ key, scheme, cid });
  }
  return out;
}

/**
 * Every row of one index file whose key starts with a prefix: the answer a
 * node gets for one lookup, about a hundred rows of which it keeps the one
 * matching its own key.
 *
 * @param file - The prefix's shard file (prefixShard), read by ranges.
 * @param metadata - Its footer (readIndexFooter), usually cached.
 * @param prefix - 0 to PREFIX_COUNT - 1.
 * @returns The rows, in key order.
 * @throws RangeError when the prefix is out of range.
 */
export async function lookupPrefix(
  file: AsyncBuffer,
  metadata: FileMetaData,
  prefix: number,
): Promise<IndexRow[]> {
  if (!Number.isInteger(prefix) || prefix < 0 || prefix >= PREFIX_COUNT)
    throw new RangeError("prefix out of range");
  const [lo, hi] = prefixBounds(prefix);
  const found: IndexRow[] = [];
  for (const [rowStart, rowEnd] of overlappingRowGroups(metadata, lo, hi)) {
    const rows = await parquetReadObjects({
      file,
      metadata,
      rowStart,
      rowEnd,
      utf8: false,
      compressors: BOUNDED,
    });
    for (const row of indexRows(rows)) if (keyPrefix(row.key) === prefix) found.push(row);
  }
  return found;
}

/**
 * Looks a key up in one index file.
 *
 * @param file - The file, read by ranges.
 * @param metadata - Its footer (readIndexFooter), usually cached.
 * @param key - 16-byte index key.
 * @returns Every row with that key; an identifier can name more than one record.
 */
export async function lookupIndex(
  file: AsyncBuffer,
  metadata: FileMetaData,
  key: Uint8Array,
): Promise<IndexRow[]> {
  const found: IndexRow[] = [];
  for (const [rowStart, rowEnd] of coveringRowGroups(metadata, key)) {
    const rows = await parquetReadObjects({
      file,
      metadata,
      rowStart,
      rowEnd,
      utf8: false,
      compressors: BOUNDED,
    });
    for (const row of indexRows(rows)) if (compareBytes(row.key, key) === 0) found.push(row);
  }
  return found;
}
