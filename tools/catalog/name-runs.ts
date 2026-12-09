// Sorted name entries for the autocomplete files
// (docs/adr/global-catalog.md#name-index).
//
// Prefix search needs names sorted as text, which hashed index keys cannot
// give. The import therefore writes a second kind of run beside the index
// runs: name entries, each a sort key (the normalized name, or its
// phonetic code), the normalized name it stands for (empty when it is the
// key itself), the name's kind code and the 16-byte catalog id, sorted by
// key bytes. Keys sort as UTF-8 bytes, which is code point order.
//
// Each run carries a sparse index (every SPARSE_EVERY-th entry's key and
// byte offset), so a later step can fetch the byte range of a key range
// from a run it has not read, and so the import can pick partition split
// keys from samples without reading the runs. Sans-IO: bytes in, bytes out.

import { compareBytes } from "./identifiers.ts";
import { NAME_KINDS, type KindCode } from "./names.ts";

/** Entries between two sparse index points. */
export const SPARSE_EVERY = 256;

/** Longest key or name an entry holds, in UTF-8 bytes. */
export const MAX_ENTRY_TEXT = 4096;

/** The two sorted sets: by normalized name, and by phonetic code. */
export type NameSet = "names" | "sounds";

/** Both sets, in the order an import writes them. */
export const NAME_SETS: readonly NameSet[] = ["names", "sounds"];

/** One name entry. */
export interface NameEntry {
  /** What the set sorts by: the normalized name, or its phonetic code. */
  readonly key: string;
  /** The normalized name, when the key is a phonetic code; else empty. */
  readonly name: string;
  /** The name's kind as its exact scheme code (names.ts NAME_KINDS). */
  readonly kind: KindCode;
  /** 16 bytes of the catalog id the name points at. */
  readonly cid: Uint8Array;
}

/** A point of a run's sparse index. */
export interface SparsePoint {
  /** Key of the entry at this point. */
  readonly key: Uint8Array;
  /** Byte offset of that entry in the run. */
  readonly offset: number;
}

/** Thrown when entry bytes are malformed. */
export class EntryError extends Error {}

/** UTF-8 encoder shared by this module. */
const encoder = new TextEncoder();

/**
 * Encodes one entry: key length (2 bytes, big-endian), key, name length,
 * name, kind (1 byte) and the 16-byte id.
 *
 * @param entry - The entry.
 * @returns Its bytes.
 * @throws RangeError when a text is too long, the kind is not a byte or the
 *   id is not 16 bytes.
 */
function encodeEntry(entry: NameEntry): Uint8Array {
  const key = encoder.encode(entry.key);
  const name = encoder.encode(entry.name);
  if (key.length > MAX_ENTRY_TEXT || name.length > MAX_ENTRY_TEXT)
    throw new RangeError("name entry text is too long");
  if (!Number.isInteger(entry.kind) || entry.kind < 0 || entry.kind > 255)
    throw new RangeError("kind codes are one byte");
  if (entry.cid.length !== 16) throw new RangeError("catalog ids are 16 bytes");
  const out = new Uint8Array(2 + key.length + 2 + name.length + 1 + 16);
  const view = new DataView(out.buffer);
  view.setUint16(0, key.length);
  out.set(key, 2);
  view.setUint16(2 + key.length, name.length);
  out.set(name, 4 + key.length);
  out[4 + key.length + name.length] = entry.kind;
  out.set(entry.cid, 5 + key.length + name.length);
  return out;
}

/** Where the parts of one encoded entry sit. */
interface EntryAt {
  /** First byte of the key. */
  readonly keyStart: number;
  /** One past the key's last byte. */
  readonly keyEnd: number;
  /** First byte of the name. */
  readonly nameStart: number;
  /** One past the name's last byte. */
  readonly nameEnd: number;
  /** One past the entry's last byte. */
  readonly end: number;
}

/**
 * Finds the parts of the entry starting at an offset.
 *
 * @param bytes - Encoded entries.
 * @param at - The entry's first byte.
 * @returns Its layout.
 * @throws EntryError when the entry runs past the end or a text is too long.
 */
function entryAt(bytes: Uint8Array, at: number): EntryAt {
  if (at + 2 > bytes.length) throw new EntryError("name entry is cut short");
  const keyLength = ((bytes[at] ?? 0) << 8) | (bytes[at + 1] ?? 0);
  const keyStart = at + 2;
  const keyEnd = keyStart + keyLength;
  if (keyEnd + 2 > bytes.length) throw new EntryError("name entry is cut short");
  const nameLength = ((bytes[keyEnd] ?? 0) << 8) | (bytes[keyEnd + 1] ?? 0);
  const nameStart = keyEnd + 2;
  const nameEnd = nameStart + nameLength;
  const end = nameEnd + 17;
  if (keyLength > MAX_ENTRY_TEXT || nameLength > MAX_ENTRY_TEXT)
    throw new EntryError("name entry text is too long");
  if (end > bytes.length) throw new EntryError("name entry is cut short");
  return { keyStart, keyEnd, nameStart, nameEnd, end };
}

/**
 * Compares two encoded entries: key bytes, then name bytes, then kind,
 * then id.
 *
 * @param a - Bytes holding the first.
 * @param ea - Its layout.
 * @param b - Bytes holding the second.
 * @param eb - Its layout.
 * @returns Negative, zero or positive.
 */
function compareAt(a: Uint8Array, ea: EntryAt, b: Uint8Array, eb: EntryAt): number {
  return (
    compareBytes(a.subarray(ea.keyStart, ea.keyEnd), b.subarray(eb.keyStart, eb.keyEnd)) ||
    compareBytes(a.subarray(ea.nameStart, ea.nameEnd), b.subarray(eb.nameStart, eb.nameEnd)) ||
    compareBytes(a.subarray(ea.nameEnd, ea.end), b.subarray(eb.nameEnd, eb.end))
  );
}

/**
 * Sorts entries by key bytes, then name, kind and id, drops duplicates and
 * encodes them as one run.
 *
 * @param entries - Entries in any order.
 * @returns The run's bytes.
 * @throws RangeError when an entry cannot be encoded.
 */
export function buildNameRun(entries: readonly NameEntry[]): Uint8Array {
  const encoded = entries.map(encodeEntry);
  const layouts = encoded.map((e) => entryAt(e, 0));
  const order = encoded.map((_, i) => i);
  const compare = (x: number, y: number): number =>
    compareAt(
      encoded[x] as Uint8Array,
      layouts[x] as EntryAt,
      encoded[y] as Uint8Array,
      layouts[y] as EntryAt,
    );
  order.sort(compare);
  const kept: Uint8Array[] = [];
  let previous = -1;
  for (const i of order) {
    if (previous >= 0 && compare(previous, i) === 0) continue;
    kept.push(encoded[i] as Uint8Array);
    previous = i;
  }
  return concatAll(kept);
}

/**
 * Concatenates byte strings.
 *
 * @param parts - The strings.
 * @returns One buffer.
 */
function concatAll(parts: readonly Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/**
 * A stored kind byte as a kind code.
 *
 * @param byte - The byte.
 * @returns The code.
 * @throws EntryError when the byte is no kind's code.
 */
function kindCode(byte: number | undefined): KindCode {
  if (byte === NAME_KINDS.title || byte === NAME_KINDS.person || byte === NAME_KINDS.series)
    return byte;
  throw new EntryError("name entry kind is unknown");
}

/**
 * Decodes encoded entries.
 *
 * @param bytes - Whole entries.
 * @returns The entries, in order.
 * @throws EntryError when the bytes are not whole, valid entries.
 */
export function decodeNameRun(bytes: Uint8Array): NameEntry[] {
  const out: NameEntry[] = [];
  for (const chunk of nameRunChunks(bytes, Number.MAX_SAFE_INTEGER)) out.push(...chunk);
  return out;
}

/**
 * Decodes encoded entries a chunk at a time, so a caller never holds more
 * than one chunk of decoded entries.
 *
 * @param bytes - Whole entries.
 * @param size - Most entries per chunk, at least 1.
 * @yields The chunks, in order; none for empty input.
 * @throws EntryError when the bytes are not whole, valid entries.
 */
export function* nameRunChunks(bytes: Uint8Array, size: number): Generator<NameEntry[]> {
  const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  let out: NameEntry[] = [];
  for (let at = 0; at < bytes.length;) {
    const e = entryAt(bytes, at);
    const kind = kindCode(bytes[e.nameEnd]);
    let key: string;
    let name: string;
    try {
      key = decoder.decode(bytes.subarray(e.keyStart, e.keyEnd));
      name = decoder.decode(bytes.subarray(e.nameStart, e.nameEnd));
    } catch {
      throw new EntryError("name entry text is not UTF-8");
    }
    out.push({ key, name, kind, cid: bytes.slice(e.nameEnd + 1, e.end) });
    at = e.end;
    if (out.length >= size) {
      yield out;
      out = [];
    }
  }
  if (out.length > 0) yield out;
}

/**
 * Merges sorted runs into one without duplicates, comparing the encoded
 * bytes in place so the step holds only its inputs and its output.
 *
 * @param parts - Runs, each sorted as buildNameRun sorts.
 * @returns The merged run.
 * @throws EntryError when a part is malformed or not sorted.
 */
export function mergeNameRuns(parts: readonly Uint8Array[]): Uint8Array {
  const live = parts.filter((p) => p.length > 0);
  const out = new Uint8Array(live.reduce((n, p) => n + p.length, 0));
  const pos = live.map(() => 0);
  const heads: (EntryAt | undefined)[] = live.map((p) => entryAt(p, 0));
  // A binary min-heap of part numbers, ordered by each part's next entry.
  const heap: number[] = [];
  const less = (x: number, y: number): boolean => {
    const c = compareAt(
      live[x] as Uint8Array,
      heads[x] as EntryAt,
      live[y] as Uint8Array,
      heads[y] as EntryAt,
    );
    return c < 0 || (c === 0 && x < y);
  };
  const swap = (i: number, j: number): void => {
    const t = heap[i] as number;
    heap[i] = heap[j] as number;
    heap[j] = t;
  };
  const up = (i: number): void => {
    while (i > 0) {
      const parent = (i - 1) >> 1;
      if (!less(heap[i] as number, heap[parent] as number)) return;
      swap(i, parent);
      i = parent;
    }
  };
  const down = (i: number): void => {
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
  live.forEach((_, i) => {
    heap.push(i);
    up(heap.length - 1);
  });
  let written = 0;
  let lastStart = -1;
  let last: EntryAt | undefined;
  while (heap.length > 0) {
    const p = heap[0] as number;
    const part = live[p] as Uint8Array;
    const head = heads[p] as EntryAt;
    const start = pos[p] ?? 0;
    const length = head.end - start;
    const relative: EntryAt = {
      keyStart: head.keyStart - start,
      keyEnd: head.keyEnd - start,
      nameStart: head.nameStart - start,
      nameEnd: head.nameEnd - start,
      end: length,
    };
    const entry = part.subarray(start, head.end);
    const order =
      last === undefined ? 1 : compareAt(entry, relative, out.subarray(lastStart), last);
    if (order < 0) throw new EntryError("a name run is not sorted");
    if (order > 0) {
      out.set(entry, written);
      lastStart = written;
      last = relative;
      written += length;
    }
    pos[p] = head.end;
    if (head.end < part.length) {
      const next = entryAt(part, head.end);
      // Each part must itself be sorted, or the merge would be wrong.
      if (compareAt(part, next, part, head) < 0) throw new EntryError("a name run is not sorted");
      heads[p] = next;
      down(0);
    } else {
      heap[0] = heap[heap.length - 1] as number;
      heap.pop();
      down(0);
    }
  }
  return written === out.length ? out : out.slice(0, written);
}

/**
 * The sparse index of a run: the first entry and every SPARSE_EVERY-th
 * after it.
 *
 * @param run - A sorted run.
 * @param every - Entries between points; SPARSE_EVERY unless a test needs less.
 * @returns The points, by offset.
 * @throws EntryError when the run is malformed.
 */
export function sparseIndex(run: Uint8Array, every: number = SPARSE_EVERY): SparsePoint[] {
  const points: SparsePoint[] = [];
  let n = 0;
  for (let at = 0; at < run.length; n++) {
    const e = entryAt(run, at);
    if (n % every === 0) points.push({ key: run.slice(e.keyStart, e.keyEnd), offset: at });
    at = e.end;
  }
  return points;
}

/**
 * Encodes a sparse index: per point, the offset (4 bytes), key length (2)
 * and key.
 *
 * @param points - The points.
 * @returns The bytes.
 */
export function encodeSparse(points: readonly SparsePoint[]): Uint8Array {
  const out = new Uint8Array(points.reduce((n, p) => n + 6 + p.key.length, 0));
  const view = new DataView(out.buffer);
  let at = 0;
  for (const p of points) {
    view.setUint32(at, p.offset);
    view.setUint16(at + 4, p.key.length);
    out.set(p.key, at + 6);
    at += 6 + p.key.length;
  }
  return out;
}

/**
 * Decodes a sparse index written by encodeSparse.
 *
 * @param bytes - The bytes.
 * @returns The points.
 * @throws EntryError when the bytes are malformed or offsets do not rise.
 */
export function decodeSparse(bytes: Uint8Array): SparsePoint[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const points: SparsePoint[] = [];
  for (let at = 0; at < bytes.length;) {
    if (at + 6 > bytes.length) throw new EntryError("sparse index is cut short");
    const offset = view.getUint32(at);
    const length = view.getUint16(at + 4);
    if (length > MAX_ENTRY_TEXT || at + 6 + length > bytes.length)
      throw new EntryError("sparse index is cut short");
    const previous = points[points.length - 1];
    if (previous !== undefined && offset <= previous.offset)
      throw new EntryError("sparse index offsets do not rise");
    points.push({ key: bytes.slice(at + 6, at + 6 + length), offset });
    at += 6 + length;
  }
  return points;
}

/**
 * Picks keys that split all runs' entries into about equal parts, from
 * their sparse indexes alone: each point stands for the entries up to the
 * next point.
 *
 * @param indexes - Every run's sparse index.
 * @param parts - How many parts to split into.
 * @returns Up to parts - 1 split keys, strictly rising; part p holds keys
 *   from split p - 1 (inclusive) to split p (exclusive).
 */
export function splitKeys(indexes: readonly SparsePoint[][], parts: number): Uint8Array[] {
  const keys = indexes.flatMap((points) => points.map((p) => p.key));
  keys.sort(compareBytes);
  const out: Uint8Array[] = [];
  for (let p = 1; p < parts; p++) {
    const key = keys[Math.floor((p * keys.length) / parts)];
    if (key === undefined) break;
    const previous = out[out.length - 1];
    if (previous === undefined ? key.length > 0 : compareBytes(key, previous) > 0) out.push(key);
  }
  return out;
}

/**
 * The byte range of a run that holds every entry with a key in
 * [low, high), found from its sparse index. The range may hold a few
 * entries outside the key range too; keyRange drops them after fetching.
 *
 * @param points - The run's sparse index.
 * @param size - The run's size in bytes.
 * @param low - Lowest key wanted, inclusive; from the run's start when undefined.
 * @param high - Key the range stops before; to the run's end when undefined.
 * @returns [start, end) byte offsets; empty when no entry can be in range.
 */
export function sparseRange(
  points: readonly SparsePoint[],
  size: number,
  low: Uint8Array | undefined,
  high: Uint8Array | undefined,
): [number, number] {
  let start = 0;
  let end = size;
  for (const p of points) {
    // Entries before a point with key < low are all below low.
    if (low !== undefined && compareBytes(p.key, low) < 0) start = p.offset;
    // Entries from a point with key >= high on are all at or above high.
    if (high !== undefined && compareBytes(p.key, high) >= 0) {
      end = p.offset;
      break;
    }
  }
  return start < end ? [start, end] : [start, start];
}

/**
 * The entries of whole encoded entries whose keys lie in [low, high).
 *
 * @param bytes - Whole entries, sorted.
 * @param low - Lowest key kept, inclusive; no bound when undefined.
 * @param high - Key the kept entries stop before; no bound when undefined.
 * @returns The kept entries' bytes, a view of the input.
 * @throws EntryError when the bytes are malformed.
 */
export function keyRange(
  bytes: Uint8Array,
  low: Uint8Array | undefined,
  high: Uint8Array | undefined,
): Uint8Array {
  let start = bytes.length;
  let end = bytes.length;
  for (let at = 0; at < bytes.length;) {
    const e = entryAt(bytes, at);
    const key = bytes.subarray(e.keyStart, e.keyEnd);
    if (high !== undefined && compareBytes(key, high) >= 0) {
      end = at;
      break;
    }
    if (start === bytes.length && (low === undefined || compareBytes(key, low) >= 0)) start = at;
    at = e.end;
  }
  return bytes.subarray(Math.min(start, end), end);
}
