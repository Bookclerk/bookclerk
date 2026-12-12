// Packed index rows for the import's sort
// (docs/adr/global-catalog.md#open-library-import).
//
// An import cannot hold a whole dump's index rows in one step, so each
// decoding step writes its rows as one run: packed 33-byte rows (16-byte
// key, 1-byte scheme, 16-byte catalog id) sorted by key, with the row
// offset where each of 256 partitions (the key's first 8 bits) starts. A
// partition step then reads its slice of every run, sorts it, and writes
// the partition's 16 index shards. Sans-IO: bytes in, bytes out.

import { compareBytes, INDEX_SHARDS, KEY_BYTES } from "./identifiers.ts";
import type { IndexRow } from "./parquet-index.ts";

/** Bytes of one packed row. */
export const ROW_BYTES = KEY_BYTES + 1 + 16;

/** Partitions a run is split into: the key's first 8 bits. */
export const PARTITIONS = 256;

/** Index shards in one partition. */
export const SHARDS_PER_PARTITION = INDEX_SHARDS / PARTITIONS;

/** A sorted run and where each partition starts in it. */
export interface Run {
  /** Packed rows, sorted by key then id, without duplicates. */
  readonly bytes: Uint8Array;
  /** PARTITIONS + 1 row offsets: partition p is rows [offsets[p], offsets[p + 1]). */
  readonly offsets: number[];
}

/**
 * Packs rows into the 33-byte layout.
 *
 * @param rows - Rows in any order.
 * @returns The packed rows, in the same order.
 * @throws RangeError when a key or id is not 16 bytes, or a scheme is not a byte.
 */
export function packRows(rows: readonly IndexRow[]): Uint8Array {
  const out = new Uint8Array(rows.length * ROW_BYTES);
  rows.forEach((row, i) => {
    if (row.key.length !== KEY_BYTES || row.cid.length !== 16)
      throw new RangeError("index keys and ids are 16 bytes");
    if (!Number.isInteger(row.scheme) || row.scheme < 0 || row.scheme > 255)
      throw new RangeError("scheme codes are one byte");
    const at = i * ROW_BYTES;
    out.set(row.key, at);
    out[at + KEY_BYTES] = row.scheme;
    out.set(row.cid, at + KEY_BYTES + 1);
  });
  return out;
}

/**
 * Sorts packed rows by key, then id, then scheme, and drops exact duplicates.
 *
 * @param packed - Packed rows.
 * @returns A new sorted buffer.
 * @throws RangeError when the length is not a whole number of rows.
 */
export function sortPacked(packed: Uint8Array): Uint8Array {
  if (packed.length % ROW_BYTES !== 0) throw new RangeError("not a whole number of rows");
  const count = packed.length / ROW_BYTES;
  const view = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  // The key's first four bytes decide most comparisons without a byte loop.
  const head = new Uint32Array(count);
  for (let i = 0; i < count; i++) head[i] = view.getUint32(i * ROW_BYTES);
  const order = Uint32Array.from({ length: count }, (_, i) => i);
  const row = (i: number): Uint8Array => packed.subarray(i * ROW_BYTES, (i + 1) * ROW_BYTES);
  const compare = (a: number, b: number): number => {
    const ha = head[a] ?? 0;
    const hb = head[b] ?? 0;
    if (ha !== hb) return ha < hb ? -1 : 1;
    const ra = row(a);
    const rb = row(b);
    return (
      compareBytes(ra.subarray(0, KEY_BYTES), rb.subarray(0, KEY_BYTES)) ||
      compareBytes(ra.subarray(KEY_BYTES + 1), rb.subarray(KEY_BYTES + 1)) ||
      (ra[KEY_BYTES] ?? 0) - (rb[KEY_BYTES] ?? 0)
    );
  };
  order.sort(compare);
  const out = new Uint8Array(packed.length);
  let written = 0;
  let previous = -1;
  for (const i of order) {
    if (previous >= 0 && compare(previous, i) === 0) continue;
    out.set(row(i), written * ROW_BYTES);
    written++;
    previous = i;
  }
  return written === count ? out : out.slice(0, written * ROW_BYTES);
}

/**
 * Compares two packed rows in sortPacked's order: key, then catalog id,
 * then scheme.
 *
 * @param a - Rows holding the first.
 * @param ai - Byte offset of the first.
 * @param b - Rows holding the second.
 * @param bi - Byte offset of the second.
 * @returns Negative, zero or positive.
 */
function compareRowsAt(a: Uint8Array, ai: number, b: Uint8Array, bi: number): number {
  for (let i = 0; i < KEY_BYTES; i++) {
    const d = (a[ai + i] ?? 0) - (b[bi + i] ?? 0);
    if (d !== 0) return d;
  }
  for (let i = KEY_BYTES + 1; i < ROW_BYTES; i++) {
    const d = (a[ai + i] ?? 0) - (b[bi + i] ?? 0);
    if (d !== 0) return d;
  }
  return (a[ai + KEY_BYTES] ?? 0) - (b[bi + KEY_BYTES] ?? 0);
}

/**
 * Merges sorted row sets into one sorted set without duplicates, holding
 * only the inputs and the output (a sort of their concatenation would
 * hold about twice as much).
 *
 * @param parts - Packed rows, each sorted as sortPacked sorts.
 * @returns The merged rows.
 * @throws RangeError when a part is not a whole number of rows or is not sorted.
 */
export function mergeSorted(parts: readonly Uint8Array[]): Uint8Array {
  const live = parts.filter((p) => p.length > 0);
  for (const p of live)
    if (p.length % ROW_BYTES !== 0) throw new RangeError("not a whole number of rows");
  const total = live.reduce((n, p) => n + p.length, 0);
  const pos = live.map(() => 0);
  // A binary min-heap of part numbers, ordered by each part's next row.
  const heap: number[] = [];
  const less = (x: number, y: number): boolean => {
    const c = compareRowsAt(live[x] as Uint8Array, pos[x] ?? 0, live[y] as Uint8Array, pos[y] ?? 0);
    return c < 0 || (c === 0 && x < y);
  };
  const swap = (i: number, j: number): void => {
    const t = heap[i] as number;
    heap[i] = heap[j] as number;
    heap[j] = t;
  };
  const down = (start: number): void => {
    let i = start;
    for (;;) {
      const l = 2 * i + 1;
      const r = l + 1;
      let m = i;
      if (l < heap.length && less(heap[l] as number, heap[m] as number)) m = l;
      if (r < heap.length && less(heap[r] as number, heap[m] as number)) m = r;
      if (m === i) return;
      swap(i, m);
      i = m;
    }
  };
  for (let i = 0; i < live.length; i++) heap.push(i);
  for (let i = Math.floor(heap.length / 2) - 1; i >= 0; i--) down(i);
  const out = new Uint8Array(total);
  let written = 0;
  while (heap.length > 0) {
    const x = heap[0] as number;
    const part = live[x] as Uint8Array;
    const at = pos[x] ?? 0;
    if (written === 0 || compareRowsAt(out, written - ROW_BYTES, part, at) !== 0) {
      if (written > 0 && compareRowsAt(out, written - ROW_BYTES, part, at) > 0)
        throw new RangeError("a part is not sorted");
      out.set(part.subarray(at, at + ROW_BYTES), written);
      written += ROW_BYTES;
    }
    const next = at + ROW_BYTES;
    pos[x] = next;
    if (next >= part.length) {
      heap[0] = heap[heap.length - 1] as number;
      heap.pop();
    }
    down(0);
  }
  return written === total ? out : out.slice(0, written);
}

/**
 * Partition offsets of sorted rows.
 *
 * @param bytes - Sorted rows.
 * @returns The run: the rows and where each partition starts.
 */
export function runFromSorted(bytes: Uint8Array): Run {
  const offsets = new Array<number>(PARTITIONS + 1).fill(0);
  const count = bytes.length / ROW_BYTES;
  // Count rows per partition, then turn the counts into starting offsets.
  for (let i = 0; i < count; i++) {
    const p = bytes[i * ROW_BYTES] ?? 0;
    offsets[p + 1] = (offsets[p + 1] ?? 0) + 1;
  }
  for (let p = 1; p <= PARTITIONS; p++) offsets[p] = (offsets[p] ?? 0) + (offsets[p - 1] ?? 0);
  return { bytes, offsets };
}

/**
 * Builds a run from one step's rows.
 *
 * @param rows - The step's rows, in any order.
 * @returns The sorted run and its partition offsets.
 */
export function buildRun(rows: readonly IndexRow[]): Run {
  return runFromPacked(packRows(rows));
}

/**
 * Builds a run from packed rows, such as several runs put end to end.
 *
 * @param packed - Packed rows, in any order.
 * @returns The sorted run and its partition offsets.
 * @throws RangeError when the length is not a whole number of rows.
 */
export function runFromPacked(packed: Uint8Array): Run {
  return runFromSorted(sortPacked(packed));
}

/**
 * Checks a run's partition offsets as a later step reads them back.
 *
 * @param offsets - Offsets from a decoding step's result.
 * @returns True when there are PARTITIONS + 1 non-decreasing whole numbers from 0.
 */
export function validOffsets(offsets: unknown): offsets is number[] {
  if (!Array.isArray(offsets) || offsets.length !== PARTITIONS + 1 || offsets[0] !== 0)
    return false;
  for (let p = 0; p <= PARTITIONS; p++) {
    const value: unknown = offsets[p];
    if (typeof value !== "number" || !Number.isSafeInteger(value)) return false;
    if (p > 0 && value < (offsets[p - 1] as number)) return false;
  }
  return true;
}

/** Lowest scheme code of a name key (names.ts NAME_KINDS); identifiers sit below it. */
export const FIRST_NAME_SCHEME = 16;

/**
 * Most rows kept under one name key. A very common title ("Poems") or its
 * phonetic code would otherwise put thousands of rows behind one lookup.
 */
export const MAX_NAME_ROWS = 256;

/**
 * Drops the rows of a name key past the first `max`, keeping identifier
 * rows whole.
 *
 * @param sorted - Sorted rows (sortPacked), so a key's rows are adjacent.
 * @param max - Most rows per name key.
 * @returns The rows kept, still sorted; `sorted` itself when none is dropped.
 */
export function capNameRows(sorted: Uint8Array, max: number = MAX_NAME_ROWS): Uint8Array {
  if (sorted.length % ROW_BYTES !== 0) throw new RangeError("not a whole number of rows");
  const keep: [number, number][] = [];
  let runStart = 0;
  let count = 0;
  let dropped = false;
  for (let at = 0; at < sorted.length; at += ROW_BYTES) {
    const sameKey =
      at > 0 &&
      compareBytes(
        sorted.subarray(at - ROW_BYTES, at - ROW_BYTES + KEY_BYTES),
        sorted.subarray(at, at + KEY_BYTES),
      ) === 0;
    count = sameKey ? count + 1 : 1;
    const isName = (sorted[at + KEY_BYTES] ?? 0) >= FIRST_NAME_SCHEME;
    if (isName && count > max) {
      if (at > runStart) keep.push([runStart, at]);
      runStart = at + ROW_BYTES;
      dropped = true;
    }
  }
  if (!dropped) return sorted;
  if (sorted.length > runStart) keep.push([runStart, sorted.length]);
  const out = new Uint8Array(keep.reduce((n, [a, b]) => n + b - a, 0));
  let written = 0;
  for (const [a, b] of keep) {
    out.set(sorted.subarray(a, b), written);
    written += b - a;
  }
  return out;
}

/** Where one index shard's rows sit in a partition's sorted rows. */
export interface ShardSlice {
  /** The shard, 0 to 4,095. */
  readonly shard: number;
  /** Byte offset of its first row. */
  readonly start: number;
  /** Byte offset just past its last row. */
  readonly end: number;
}

/**
 * Splits a partition's sorted rows into its index shards, as byte ranges,
 * so a caller unpacks one shard at a time.
 *
 * @param sorted - The partition's rows, sorted (sortPacked); every key must
 *   start with the partition's byte.
 * @param partition - 0 to PARTITIONS - 1.
 * @returns The partition's SHARDS_PER_PARTITION shards, in order.
 * @throws RangeError when a row belongs to another partition.
 */
export function partitionShards(sorted: Uint8Array, partition: number): ShardSlice[] {
  if (sorted.length % ROW_BYTES !== 0) throw new RangeError("not a whole number of rows");
  const counts = new Array<number>(SHARDS_PER_PARTITION).fill(0);
  for (let at = 0; at < sorted.length; at += ROW_BYTES) {
    if (sorted[at] !== partition) throw new RangeError("row from another partition");
    const i = (sorted[at + 1] ?? 0) >> 4;
    counts[i] = (counts[i] ?? 0) + 1;
  }
  let start = 0;
  return counts.map((count, i) => {
    const slice = {
      shard: partition * SHARDS_PER_PARTITION + i,
      start,
      end: start + count * ROW_BYTES,
    };
    start = slice.end;
    return slice;
  });
}

/**
 * Unpacks rows as views into the packed bytes.
 *
 * @param packed - Packed rows.
 * @param start - Byte offset of the first row.
 * @param end - Byte offset just past the last row.
 * @returns The rows.
 */
export function unpackRows(packed: Uint8Array, start: number, end: number): IndexRow[] {
  const rows: IndexRow[] = [];
  for (let at = start; at < end; at += ROW_BYTES) {
    rows.push({
      key: packed.subarray(at, at + KEY_BYTES),
      scheme: packed[at + KEY_BYTES] ?? 0,
      cid: packed.subarray(at + KEY_BYTES + 1, at + ROW_BYTES),
    });
  }
  return rows;
}
