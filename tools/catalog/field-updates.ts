/** A bounded cumulative update file per immutable base. No request-scoped I/O is cached. */
import { displayRow, DISPLAY, fieldRoot, type Collection } from "./field-format.ts";
import type { RangeReader } from "./search.ts";
import { episodeKey } from "./episode-embed.ts";

/** Maximum bytes of outstanding changes before compaction into a new base. */
export const MAX_UPDATE = 2 * 1024 * 1024;
/** Limit row iteration even with only deletion markers. */
export const MAX_CHANGED = 4096;
/** Pin a small update file to the base against which it was built. */
export interface FieldRelease {
  /** Snapshot generation. */
  base: string;
  /** Immutable change file name in the base namespace. */
  update: string;
  /** Expected whole object length. */
  bytes: number;
}
/** A validated visible result. */
type Item = NonNullable<ReturnType<typeof displayRow>>;
/** Stable key used to suppress superseded base records. */
export function itemKey(item: Item) {
  return item.show === undefined ? item.id : episodeKey(item.show, item.id);
}
/** Never allow a configured path outside this immutable base. */
export function updateKey(collection: Collection, base: string, update: string) {
  if (!/^[a-z0-9-]{1,64}$/.test(update)) throw new Error("invalid update name");
  return fieldRoot(collection, base) + "updates/" + update + ".bin";
}
/** One row consists of a label, a term count and sorted 16-byte keys. Zero terms means deleted. */
export function parseUpdate(data: Uint8Array, collection: Collection) {
  if (data.length > MAX_UPDATE || !data.length) throw new Error("bad update size");
  const view = new DataView(data.buffer, data.byteOffset, data.length);
  const rows = new Map<string, { item: Item; bytes: Uint8Array }>();
  for (let at = 0; at < data.length;) {
    if (rows.size >= MAX_CHANGED || data.length - at < DISPLAY + 4)
      throw new Error("bad update row");
    const item = displayRow(data.subarray(at, at + DISPLAY), collection);
    if (!item) throw new Error("bad update display");
    const key = itemKey(item);
    const end = at + DISPLAY + 4 + 16 * view.getUint32(at + DISPLAY);
    if (end > data.length || rows.has(key)) throw new Error("bad update length or duplicate");
    rows.set(key, { item, bytes: data.subarray(at, end) });
    at = end;
  }
  return rows;
}
/** Binary search the sorted digest list within a single replacement. */
function contains(row: Uint8Array, key: Uint8Array) {
  const first = DISPLAY + 4;
  let lo = 0,
    hi = (row.length - first) / 16;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    let order = 0;
    for (let i = 0; i < 16 && !order; i++) order = row[first + mid * 16 + i]! - key[i]!;
    if (!order) return true;
    if (order < 0) lo = mid + 1;
    else hi = mid;
  }
  return false;
}
/** Cache only fully parsed files from the current releases. */
const updates = new Map<
  Collection,
  { path: string; size: number; rows: ReturnType<typeof parseUpdate> }
>();
/** Resolve one release. A short or missing file must never resurrect old results. */
export async function changedRows(
  collection: Collection,
  release: FieldRelease,
  read: RangeReader,
) {
  const path = updateKey(collection, release.base, release.update);
  const size = release.bytes;
  if (!Number.isInteger(size) || size < DISPLAY + 4 || size > MAX_UPDATE)
    throw new Error("invalid update length");
  const prior = updates.get(collection);
  if (prior?.path === path && prior.size === size) return prior.rows;
  const data = await read(path, 0, size, size);
  if (data.length !== size) throw new Error("short update file");
  const rows = parseUpdate(data, collection);
  updates.set(collection, { path, size, rows });
  return rows;
}
/** Filter replacements using the same digest keys as the base. */
export function changedHits(
  rows: ReturnType<typeof parseUpdate>,
  keys: Uint8Array[],
  start: number,
  limit: number,
) {
  let at = 0;
  const results: Item[] = [];
  for (const { item, bytes } of rows.values()) {
    if (at++ < start) continue;
    if (keys.every((key) => contains(bytes, key))) results.push(item);
    if (results.length === limit) break;
  }
  return { at, results };
}
