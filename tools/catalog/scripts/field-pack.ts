/** Offline writer. The final sizes file marks completion without selecting a live release. */
import { hash } from "node:crypto";
import type { CatalogBucket } from "../bucket.ts";
import {
  BLOCK,
  DISPLAY,
  ENTRY,
  FIELD_MAP,
  MAX_DIRECTORY,
  ROWS,
  displayRow,
  fieldRoot,
  type Collection,
} from "../field-search.ts";
import { MAX_CHANGED, MAX_UPDATE, parseUpdate, updateKey } from "../field-updates.ts";
import { EVIDENCE_PART, MAX_EVIDENCE, REF_BYTES } from "../book-evidence.ts";
import { FieldDocument } from "./field-documents.ts";
import { Scratch } from "./title-scratch.ts";

/** Object payload cap for posting blocks. */
const MAX_PART = 16 * 1024 * 1024;
/** Sorted hits in a scratch stream are grouped by the first 12 hash bits. */
type Hit = [key: string, row: number];

/** Store a truncated digest and ordinal directly, without per-term JSON. */
const HIT_SIZE = 20;
/** Allocate up to one GiB over all 4,096 shards. */
const BUFFER_SIZE = HIT_SIZE * 13107;
/** Fixed-width external sort input. Only full buffers trigger an async write. */
class PostingBuffers {
  /** Per-prefix write position. */
  readonly buffers = new Map<number, { data: Buffer; used: number }>();
  /** Ordered chunks. */
  readonly files = new Map<number, string[]>();
  /** Temporary keys owned by this invocation. */
  readonly scratch: Scratch;
  /** Bind to a single writer. */
  constructor(scratch: Scratch) {
    this.scratch = scratch;
  }
  /** Append to the proper shard and apply backpressure when it fills. */
  add(term: string, row: number) {
    const digest = hash("sha256", term, "buffer");
    const part = digest.readUInt16BE() >>> 4;
    let buffer = this.buffers.get(part);
    if (!buffer) {
      buffer = { data: Buffer.allocUnsafe(BUFFER_SIZE), used: 0 };
      this.buffers.set(part, buffer);
    }
    digest.copy(buffer.data, buffer.used, 0, 16);
    buffer.data.writeUInt32BE(row, buffer.used + 16);
    buffer.used += HIT_SIZE;
    if (buffer.used < BUFFER_SIZE) return undefined;
    buffer.used = 0;
    return this.spill(part, buffer.data);
  }
  /** Preserve insertion order across chunks. */
  private async spill(part: number, data: Buffer) {
    const files = this.files.get(part) ?? [];
    files.push(await this.scratch.put(data));
    this.files.set(part, files);
  }
  /** Close all buffers before packing. */
  async finish() {
    for (const [part, { data, used }] of this.buffers)
      if (used) await this.spill(part, data.subarray(0, used));
    this.buffers.clear();
    await this.scratch.flush();
  }
  /** Read digest-verified chunks in row order.
   * @yields A posting key and its ordinal.
   */
  async *rows(part: number): AsyncGenerator<Hit> {
    const files = this.files.get(part) ?? [];
    for (let i = 0; i < files.length; i += 8) {
      const chunks = await Promise.all(files.slice(i, i + 8).map((key) => this.scratch.read(key)));
      for (const data of chunks) {
        if (data.length % HIT_SIZE) throw new Error("short posting chunk");
        for (let at = 0; at < data.length; at += HIT_SIZE)
          yield [data.toString("hex", at, at + 16), data.readUInt32BE(at + 16)];
      }
    }
  }
}

/** Keep complete UTF-8 code points, including when the label contains JSON escapes. */
export function label(doc: FieldDocument, ref?: Buffer) {
  const chars = Array.from(doc.title.slice(0, DISPLAY));
  for (;;) {
    const bytes = Buffer.from(JSON.stringify([doc.id, chars.join("")]));
    if (bytes.length <= DISPLAY - (ref ? REF_BYTES + 1 : 0)) {
      const row = Buffer.alloc(DISPLAY);
      bytes.copy(row);
      ref?.copy(row, DISPLAY - REF_BYTES);
      if (!displayRow(row, doc.collection)) throw new Error("invalid field result");
      return row;
    }
    if (!chars.length) throw new Error("oversized field id");
    chars.pop();
  }
}

/** Preserve edition boundaries. Extremely prolific works keep the largest complete prefix that fits. */
export function evidence(doc: FieldDocument) {
  let high = Math.min(4096, doc.parts.length);
  const encode = (count: number) =>
    Buffer.from(JSON.stringify([doc.id, count < doc.parts.length, doc.parts.slice(0, count)]));
  let data = encode(high);
  if (data.length <= MAX_EVIDENCE) return data;
  let low = 0;
  while (low + 1 < high) {
    const mid = (low + high) >>> 1;
    data = encode(mid);
    if (data.length <= MAX_EVIDENCE) low = mid;
    else high = mid;
  }
  if (!low) throw new Error("oversized work metadata");
  return encode(low);
}

/** Reserve a NUL-terminated display label and a private fixed-width trailer. */
export function reference(kind: 1 | 2, bytes: Buffer): Buffer {
  const ref = Buffer.alloc(REF_BYTES);
  ref[0] = kind;
  ref.writeUInt32BE(bytes.length, 1);
  return ref;
}

/** Write a single shard. Very frequent terms get several ordered blocks. */
export async function pack(
  part: number,
  hits: AsyncIterable<Hit>,
  sizes: Buffer,
  content: Buffer,
  write: (key: string, bytes: Buffer) => Promise<void>,
) {
  const prefix = part.toString(16).padStart(3, "0");
  const entries: Buffer[] = [];
  let piece = 0,
    used = 0;

  const pending: Buffer[] = [];
  const flush = async () => {
    if (!used) return;
    for (const entry of pending) entry.writeUInt32BE(used, 36);
    pending.length = 0;
    await write(prefix + "-" + piece++ + ".bin", content.subarray(0, used));
    used = 0;
  };
  const lists = new Map<string, number[]>();
  const finish = async () => {
    for (const [key, ids] of lists) {
      for (let start = 0; start < ids.length; start += BLOCK) {
        const n = Math.min(BLOCK, ids.length - start);
        const first = ids[start]!;
        const width = ids[start + n - 1]! - first + 1;
        const bitmapBytes = 4 * Math.ceil(width / 32);
        const bitmap = width !== n && bitmapBytes < 4 * n;
        const length = bitmap ? bitmapBytes : 4 * n;
        if (width !== n && used + length > MAX_PART) await flush();
        const entry = Buffer.alloc(ENTRY);
        entry.write(key, 0, 16, "hex");
        entry.writeUInt32BE(ids[start]!, 16);
        entry.writeUInt32BE(ids[start + n - 1]!, 20);
        entry.writeUInt32BE(piece, 24);
        entry.writeUInt32BE(used, 28);
        // The high half is zero for legacy lists and spans, or the bitmap cardinality.
        entry.writeUInt16BE(bitmap ? n : 0, 32);
        entry.writeUInt16BE(length, 34);
        // Encode contiguous spans directly in the directory, including singletons.
        if (width === n) entry.writeUInt32BE(0, 28);
        else if (bitmap) {
          pending.push(entry);
          content.fill(0, used, used + length);
          for (let i = start; i < start + n; i++) {
            const bit = ids[i]! - first;
            const byte = used + (bit >>> 3);
            content[byte] = content[byte]! | (1 << (bit & 7));
          }
          used += length;
        } else {
          pending.push(entry);
          for (let i = start; i < start + n; i++) {
            content.writeUInt32BE(ids[i]!, used);
            used += 4;
          }
        }
        entries.push(entry);
        if (entries.length * ENTRY > MAX_DIRECTORY * 16) throw new Error("field shard size limit");
      }
    }
    lists.clear();
  };
  let buffered = 0;
  for await (const [key, row] of hits) {
    const ids = lists.get(key) ?? [];
    ids.push(row);
    lists.set(key, ids);
    if (++buffered === 500000) {
      await finish();
      buffered = 0;
    }
  }
  await finish();
  await flush();
  entries.sort(Buffer.compare);
  const bytes = Buffer.concat(entries);
  let at = 0;
  for (let slot = 0; slot < 16; slot++) {
    const high = part * 16 + slot;
    const offset = at;
    while (at < bytes.length && bytes.readUInt16BE(at) === high) at += ENTRY;
    if (at - offset > MAX_DIRECTORY) throw new Error("field directory size limit");
    sizes.writeUInt32BE(offset, 12 * high);
    sizes.writeUInt32BE(at - offset, 12 * high + 4);
    sizes.writeUInt32BE(bytes.length, 12 * high + 8);
  }
  if (at !== bytes.length) throw new Error("misplaced field term");
  await write(prefix + ".idx", bytes);
}

/** Stage an immutable collection using B2 for scratch and release files.
 * Each invocation requires a fresh generation and one writer. No live pointers are written.
 */
export async function buildFields(
  bucket: CatalogBucket,
  collection: Collection,
  generation: string,
  documents: AsyncIterable<FieldDocument> | Iterable<FieldDocument>,
) {
  const root = fieldRoot(collection, generation);
  if ((await bucket.list(root)).keys.length) throw new Error("field generation already in use");
  const scratch = new Scratch(bucket, "fields/scratch/v1/");
  const postings = new PostingBuffers(scratch);
  const released = new Set<string>();
  const completed: string[] = [];
  const sizes = Buffer.alloc(FIELD_MAP);
  let count = 0,
    bytes = 0,
    terms = 0;
  const write = async (key: string, data: Buffer) => {
    await bucket.put(root + key, new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
    bytes += data.length;
  };
  const labels = Buffer.allocUnsafe(ROWS * DISPLAY);
  const values = collection === "work" ? Buffer.allocUnsafe(EVIDENCE_PART) : undefined;
  // Byte zero keeps a one-row object a proper range read on B2.
  if (values) values[0] = 0;
  let part = 0,
    used = 1;
  const flush = async () => {
    if (values && used > 1) await write("evidence-" + part++ + ".bin", values.subarray(0, used));
    used = 1;
  };
  try {
    for await (const doc of documents) {
      if (doc.collection !== collection || count >= 0xffffffff)
        throw new Error("wrong field collection or capacity");
      let ref: Buffer | undefined;
      if (values) {
        const data = evidence(doc);
        if (used + data.length > values.length) await flush();
        ref = reference(1, data);
        ref.writeUInt32BE(part, 5);
        ref.writeUInt32BE(used, 9);
        data.copy(values, used);
        used += data.length;
      }
      label(doc, ref).copy(labels, (count % ROWS) * DISPLAY);
      for (const term of doc.keys) {
        const spill = postings.add(term, count);
        if (spill) await spill;
        terms++;
      }
      if (++count % ROWS === 0) await write("rows-" + (count / ROWS - 1) + ".bin", labels);
    }
    if (!count || !terms) throw new Error("empty field collection");
    if (count % ROWS)
      await write(
        "rows-" + Math.floor(count / ROWS) + ".bin",
        labels.subarray(0, (count % ROWS) * DISPLAY),
      );
    await flush();
    await postings.finish();
    const content = Buffer.allocUnsafe(MAX_PART);
    for (const [part, files] of postings.files) {
      await pack(part, postings.rows(part), sizes, content, write);
      // A completed shard no longer needs its runs. Keep peak scratch bounded as output grows.
      completed.push(...files);
      if (completed.length >= 256) {
        await bucket.delete(completed);
        for (const key of completed) released.add(key);
        completed.length = 0;
      }
    }
  } finally {
    const pending = scratch.keys.filter((key) => !released.has(key));
    if (pending.length) await bucket.delete(pending);
  }
  sizes.writeUInt32BE(count, FIELD_MAP - 4);
  await write("sizes.bin", sizes);
  return { collection, generation, count, terms, bytes, scratchBytes: scratch.bytes };
}

/** Merge full replacements or stable deletion keys into one bounded immutable update.
 * The caller supplies all affected public rows including dependent changes.
 */
export async function updateFields(
  bucket: CatalogBucket,
  collection: Collection,
  base: string,
  update: string,
  changes: AsyncIterable<FieldDocument | string> | Iterable<FieldDocument | string>,
  previous?: string,
) {
  const path = updateKey(collection, base, update);
  if ((await bucket.get(fieldRoot(collection, base) + "sizes.bin"))?.length !== FIELD_MAP)
    throw new Error("missing field base");
  if ((await bucket.list(path)).keys.length) throw new Error("field update already exists");
  const rows = new Map<string, Uint8Array>();
  let total = 0,
    changed = 0;
  if (previous !== undefined) {
    const prior = await bucket.get(updateKey(collection, base, previous));
    if (!prior) throw new Error("missing previous update");
    for (const [id, row] of parseUpdate(prior, collection)) rows.set(id, row.bytes);
    total = prior.length;
  }
  for await (const change of changes) {
    const doc = typeof change === "string" ? new FieldDocument(collection, change, "") : change;
    if (doc.collection !== collection || (typeof change !== "string" && !doc.keys.size))
      throw new Error("invalid replacement");
    const size = DISPLAY + 4 + doc.keys.size * 16;
    total += size - (rows.get(doc.id)?.length ?? 0);
    if (total > MAX_UPDATE || (!rows.has(doc.id) && rows.size >= MAX_CHANGED))
      throw new Error("compact field updates");
    const count = Buffer.alloc(4);
    count.writeUInt32BE(doc.keys.size);
    const keys = Array.from(doc.keys, (term) =>
      hash("sha256", term, "buffer").subarray(0, 16),
    ).sort(Buffer.compare);
    let ref: Buffer | undefined;
    if (collection === "work" && typeof change !== "string") {
      const data = evidence(doc);
      ref = reference(2, data);
      const digest = hash("sha256", data, "buffer");
      digest.copy(ref, 5);
      const key = fieldRoot(collection, base) + "corrections/" + digest.toString("hex") + ".bin";
      const existing = await bucket.get(key);
      if (!existing) await bucket.put(key, data);
      else if (!data.equals(existing)) throw new Error("damaged work metadata");
    }
    rows.set(doc.id, Buffer.concat([label(doc, ref), count, ...keys]));
    changed++;
  }
  if (!changed) throw new Error("no changes");
  const bytes = Buffer.concat([...rows.values()]);
  parseUpdate(bytes, collection);
  await bucket.put(path, bytes);
  return { base, update, bytes: bytes.length };
}
