/** Parallel, restartable book projections for an offline builder on a private scratch volume. */
import { Buffer } from "node:buffer";
import { createHash, hash, randomUUID } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { EVIDENCE_PART } from "../book-evidence.ts";
import { DISPLAY, FIELD_MAP, ROWS, fieldRoot, type Collection } from "../field-search.ts";
import type { FieldDocument } from "./field-documents.ts";
import { evidence, label, reference, pack } from "./field-pack.ts";

/** Independent reductions, each covering 32 of the 4,096 posting shards. */
export const GROUPS = 128;
/** Number of grouped posting directories per run. */
const WIDTH = 4096 / GROUPS;
/** Bytes in the final map for a group of 32 adjacent shards. */
const MAP_BYTES = WIDTH * 16 * 12;
/** At most 65,535 local ordinals per batch, so an ordinal and a list length each take two bytes. */
export const BATCH_ROWS = 65535;
/** Each slot owns a non-overlapping range of evidence object names. */
const FILES = 2048;
/** Upper bound for per-batch compressed postings of a single reduction. */
const RUN_LIMIT = 32 * 1024 * 1024;
/** Header words for version, slot, document count, posting count and evidence file count. */
const HEADER = 5 * 4;
/** Complete content fingerprint. */
function digest(bytes: Uint8Array) {
  return hash("sha256", bytes, "buffer");
}

/** Persist only complete immutable files. An interrupted run may already have written some of them. */
function put(file: string, bytes: Buffer) {
  mkdirSync(dirname(file), { recursive: true });
  if (existsSync(file)) {
    if (statSync(file).size !== bytes.length || !readFileSync(file).equals(bytes))
      throw new Error("stale batch output");
    return;
  }
  const temp = file + "." + randomUUID();
  writeFileSync(temp, bytes, { flag: "wx" });
  renameSync(temp, file);
}

/** Bind a checkpoint to one source file and to all the derived objects it owns. */
export function checkpoint(bytes: Buffer, slot: number, work = true) {
  if (
    bytes.length < HEADER + 32 * (2 + GROUPS) ||
    bytes.readUInt32BE(0) !== 1 ||
    bytes.readUInt32BE(4) !== slot
  )
    return undefined;
  const rows = bytes.readUInt32BE(8),
    terms = bytes.readUInt32BE(12),
    files = bytes.readUInt32BE(16);
  if (
    !rows ||
    rows > BATCH_ROWS ||
    terms < rows ||
    (work ? !files : files !== 0) ||
    files > FILES ||
    bytes.length !== HEADER + 32 * (2 + GROUPS + files)
  )
    return undefined;
  const key = (i: number) => bytes.subarray(HEADER + i * 32, HEADER + (i + 1) * 32);
  return {
    signature: digest(bytes),
    slot,
    rows,
    terms,
    files,
    source: key(0),
    labels: key(1),
    runs: Array.from({ length: GROUPS }, (_, i) => key(i + 2)),
    evidence: Array.from({ length: files }, (_, i) => key(i + 2 + GROUPS)),
  };
}

/** A reduction starts with its per-shard offsets. Every following list carries a digest and row ordinals.
 * @yields The slices that the packer can read separately.
 */
export function* splitRun(data: Buffer) {
  if (data.length < WIDTH * 4 || data.length > RUN_LIMIT) throw new Error("invalid batch run");
  let offset = WIDTH * 4;
  for (let shard = 0; shard < WIDTH; shard++) {
    const end = offset + data.readUInt32BE(shard * 4);
    if (end > data.length) throw new Error("short batch run");
    yield data.subarray(offset, end);
    offset = end;
  }
  if (offset !== data.length) throw new Error("trailing batch run");
}

/** Restore absolute ordinals from a compact list. Never mix posting shards.
 * @yields A verified key and row for the standard writer.
 */
export function* unpackRun(
  data: Buffer,
  shard: number,
  base: number,
  rows: number,
): Generator<[string, number]> {
  for (let at = 0; at < data.length;) {
    if (data.length - at < 18 || data.readUInt16BE(at) >>> 4 !== shard)
      throw new Error("misplaced batch key");
    const key = data.toString("hex", at, at + 16);
    const count = data.readUInt16BE(at + 16);
    at += 18;
    if (!count || at + 2 * count > data.length) throw new Error("short batch list");
    let previous = -1;
    for (let i = 0; i < count; i++, at += 2) {
      const row = data.readUInt16BE(at);
      if (row <= previous || row >= rows) throw new Error("bad batch ordinal");
      previous = row;
      yield [key, base + row];
    }
  }
}

/** Map each distinct key only once per input partition.
 * @yields A compact list for each reduction.
 */
function* compact(lists: Map<string, number | number[]>) {
  const slots = Array.from({ length: 4096 }, () => ({ data: Buffer.allocUnsafe(4096), used: 0 }));
  for (const [term, rows] of lists) {
    const key = hash("sha256", term, "buffer");
    const part = slots[key.readUInt16BE(0) >>> 4]!;
    const count = typeof rows === "number" ? 1 : rows.length;
    const need = part.used + 18 + 2 * count;
    if (need > RUN_LIMIT) throw new Error("batch posting limit");
    if (need > part.data.length) {
      const data = Buffer.allocUnsafe(Math.max(need, 2 * part.data.length));
      part.data.copy(data, 0, 0, part.used);
      part.data = data;
    }
    key.copy(part.data, part.used, 0, 16);
    part.data.writeUInt16BE(count, part.used + 16);
    if (typeof rows === "number") part.data.writeUInt16BE(rows, part.used + 18);
    else for (let i = 0; i < count; i++) part.data.writeUInt16BE(rows[i]!, part.used + 18 + i * 2);
    part.used = need;
  }
  lists.clear();
  for (let first = 0; first < slots.length; first += WIDTH) {
    const sizes = Buffer.alloc(WIDTH * 4);
    const parts = slots.slice(first, first + WIDTH).map(({ data, used }, i) => {
      sizes.writeUInt32BE(used, i * 4);
      return data.subarray(0, used);
    });
    if (parts.reduce((size, b) => size + b.length, sizes.length) > RUN_LIMIT)
      throw new Error("batch run limit");
    yield Buffer.concat([sizes, ...parts]);
  }
}

/** A local, immutable generation and its temporary files. */
export class FieldBatches {
  /** Final files use exactly the ordinary production format. */
  readonly root: string;
  /** Temporary data lives outside the release and must never be uploaded as part of it. */
  readonly scratch: string;
  /** Number of ordered source slots, independent of worker concurrency. */
  readonly count: number;
  /** The collection determines whether a row holds an evidence reference. */
  readonly collection: Collection;

  /** Assign distinct filenames before launching any producers. */
  constructor(folder: string, generation: string, count: number, collection: Collection = "work") {
    if (!Number.isInteger(count) || count < 1 || count > 65535)
      throw new Error("invalid batch count");
    this.collection = collection;
    this.root = join(folder, fieldRoot(collection, generation));
    this.scratch = join(
      folder,
      "fields/scratch/batches",
      collection === "work" ? "" : collection,
      generation,
    );
    this.count = count;
  }

  /** Read a single completed input partition. */
  private header(slot: number) {
    if (!Number.isInteger(slot) || slot < 0 || slot >= this.count)
      throw new Error("invalid batch slot");
    const file = join(this.scratch, String(slot), "done.bin");
    if (!existsSync(file)) return undefined;
    if (statSync(file).size > HEADER + 32 * (FILES + GROUPS + 2))
      throw new Error("oversized batch header");
    const result = checkpoint(readFileSync(file), slot, this.collection === "work");
    if (!result) throw new Error("invalid batch header");
    return result;
  }

  /** A retry must refer to the same public input, even when filenames were reused. */
  async prepare(
    slot: number,
    source: Buffer,
    docs: AsyncIterable<FieldDocument> | Iterable<FieldDocument>,
  ) {
    const prior = this.header(slot);
    if (source.length !== 32 || (prior && !prior.source.equals(source)))
      throw new Error("batch source mismatch");
    if (prior) return { rows: prior.rows, terms: prior.terms };
    const path = join(this.scratch, String(slot));
    const labels = Buffer.allocUnsafe(DISPLAY * BATCH_ROWS);
    const values = Buffer.allocUnsafe(EVIDENCE_PART);
    values[0] = 0;
    const files: Buffer[] = [];
    let used = 1,
      count = 0,
      terms = 0;
    const flush = () => {
      if (files.length >= FILES) throw new Error("batch evidence file count");
      const data = values.subarray(0, used);
      put(join(this.root, "evidence-" + (slot * FILES + files.length) + ".bin"), data);
      files.push(digest(data));
      used = 1;
    };
    const lists = new Map<string, number | number[]>();
    for await (const doc of docs) {
      if (count >= BATCH_ROWS || doc.collection !== this.collection || !doc.keys.size)
        throw new Error("invalid field batch");
      let ref: Buffer | undefined;
      if (this.collection === "work") {
        const data = evidence(doc);
        if (used + data.length > values.length) flush();
        ref = reference(1, data);
        ref.writeUInt32BE(slot * FILES + files.length, 5);
        ref.writeUInt32BE(used, 9);
        data.copy(values, used);
        used += data.length;
      }
      label(doc, ref).copy(labels, count * DISPLAY);
      for (const key of doc.keys) {
        const rows = lists.get(key);
        if (rows === undefined) lists.set(key, count);
        else if (typeof rows === "number") lists.set(key, [rows, count]);
        else rows.push(count);
      }
      terms += doc.keys.size;
      count++;
    }
    if (!count) throw new Error("empty batch");
    if (this.collection === "work") flush();
    const rows = labels.subarray(0, count * DISPLAY);
    put(join(path, "rows.bin"), rows);
    const checks: Buffer[] = [];
    for (const block of compact(lists)) {
      put(join(path, checks.length + ".bin"), block);
      checks.push(digest(block));
    }
    const header = Buffer.alloc(HEADER);
    for (const [i, value] of [1, slot, count, terms, files.length].entries())
      header.writeUInt32BE(value, i * 4);
    put(join(path, "done.bin"), Buffer.concat([header, source, digest(rows), ...checks, ...files]));
    return { rows: count, terms };
  }

  /** A generation cannot mix posting reductions from two different input histories. */
  private manifest() {
    const hash = createHash("sha256");
    let rows = 0,
      terms = 0;
    const batches = Array.from({ length: this.count }, (_, slot) => {
      const batch = this.header(slot);
      if (!batch) throw new Error("incomplete field input");
      hash.update(batch.signature);
      const base = rows;
      rows += batch.rows;
      terms += batch.terms;
      return { ...batch, base };
    });
    return { batches, signature: hash.digest(), rows, terms };
  }

  /** Read one bounded file only after its expected byte length is plausible. */
  private read(path: string, max: number, expected?: Buffer) {
    if (statSync(path).size > max) throw new Error("oversized field run");
    const data = readFileSync(path);
    if (expected && !expected.equals(digest(data))) throw new Error("field run digest");
    return data;
  }

  /** Read and validate one stamp, optionally rechecking every output object. */
  private reduction(group: number, source: Buffer, verify: boolean) {
    const path = join(this.scratch, "group-" + group + ".bin");
    if (!existsSync(path)) return undefined;
    const bytes = this.read(path, STAMP_BYTES);
    const stamp = groupStamp(bytes, group);
    if (!stamp || !stamp.source.equals(source)) throw new Error("invalid reduction stamp");
    if (verify) {
      const hash = createHash("sha256");
      for (let i = 0; i < WIDTH; i++) {
        const key = (group * WIDTH + i).toString(16).padStart(3, "0");
        for (let piece = 0; piece < stamp.counts[i]!; piece++)
          hash.update(
            digest(this.read(join(this.root, key + "-" + piece + ".bin"), EVIDENCE_PART)),
          );
        if (stamp.map.readUInt32BE(i * 16 * 12 + 8))
          hash.update(digest(this.read(join(this.root, key + ".idx"), 64 * 1024 * 1024)));
      }
      if (!hash.digest().equals(stamp.outputs)) throw new Error("damaged reduction");
    }
    return stamp.map;
  }

  /** Reclaim only this group's intermediate lists after verifying its durable posting files. */
  private release(group: number, source: Buffer) {
    if (!this.reduction(group, source, true)) throw new Error("incomplete field reduction");
    for (let slot = 0; slot < this.count; slot++) {
      const file = join(this.scratch, String(slot), group + ".bin");
      if (existsSync(file)) unlinkSync(file);
    }
  }

  /** Pack independent posting groups in parallel after every input slot has a checkpoint. */
  async reduce(groups: Iterable<number>, prune = false) {
    const { batches, signature } = this.manifest();
    const sizes = Buffer.alloc(FIELD_MAP);
    const content = Buffer.allocUnsafe(EVIDENCE_PART);
    for (const group of groups) {
      if (!Number.isInteger(group) || group < 0 || group >= GROUPS)
        throw new Error("invalid field group");
      if (this.reduction(group, signature, false)) {
        if (prune) this.release(group, signature);
        continue;
      }
      const runs = batches.map((batch) => [
        ...splitRun(
          this.read(
            join(this.scratch, String(batch.slot), group + ".bin"),
            RUN_LIMIT,
            batch.runs[group],
          ),
        ),
      ]);
      const hash = createHash("sha256");
      const counts = Buffer.alloc(WIDTH * 4);
      const first = group * WIDTH;
      for (let i = 0; i < WIDTH; i++) {
        const shard = first + i;
        if (!runs.some((run) => run[i]!.length)) continue;
        /** Batches follow source order, so equal keys have increasing global ordinals.
         * @yields One posting at a time without retaining the expanded lists.
         */
        async function* hits() {
          for (const batch of batches)
            yield* unpackRun(runs[batch.slot]![i]!, shard, batch.base, batch.rows);
        }
        let pieces = 0;
        await pack(shard, hits(), sizes, content, async (name, bytes) => {
          put(join(this.root, name), bytes);
          hash.update(digest(bytes));
          if (name.endsWith(".bin")) pieces++;
        });
        counts.writeUInt32BE(pieces, i * 4);
      }
      const header = Buffer.alloc(8);
      header.writeUInt32BE(1, 0);
      header.writeUInt32BE(group, 4);
      const map = sizes.subarray(group * MAP_BYTES, (group + 1) * MAP_BYTES);
      const body = Buffer.concat([header, signature, hash.digest(), counts, map]);
      put(join(this.scratch, "group-" + group + ".bin"), Buffer.concat([body, digest(body)]));
      if (prune) this.release(group, signature);
    }
  }

  /** Verify all published bytes, join display rows, and write the readiness marker last. */
  seal(available: () => void = () => {}) {
    const { batches, signature, rows, terms } = this.manifest();
    const sizes = Buffer.alloc(FIELD_MAP);
    for (let g = 0; g < GROUPS; g++) {
      const map = this.reduction(g, signature, true);
      if (!map) throw new Error("incomplete field reductions");
      map.copy(sizes, g * MAP_BYTES);
    }
    const labels = Buffer.allocUnsafe(ROWS * DISPLAY);
    let used = 0,
      part = 0;
    for (const batch of batches) {
      available();
      for (const [i, key] of batch.evidence.entries())
        this.read(
          join(this.root, "evidence-" + (batch.slot * FILES + i) + ".bin"),
          EVIDENCE_PART,
          key,
        );
      const bytes = this.read(
        join(this.scratch, String(batch.slot), "rows.bin"),
        batch.rows * DISPLAY,
        batch.labels,
      );
      if (bytes.length !== batch.rows * DISPLAY) throw new Error("short labels");
      for (let at = 0; at < bytes.length;) {
        const n = Math.min(labels.length - used, bytes.length - at);
        bytes.copy(labels, used, at, at + n);
        at += n;
        used += n;
        if (used === labels.length) {
          put(join(this.root, "rows-" + part++ + ".bin"), labels);
          used = 0;
        }
      }
    }
    if (used) put(join(this.root, "rows-" + part + ".bin"), labels.subarray(0, used));
    sizes.writeUInt32BE(rows, FIELD_MAP - 4);
    put(join(this.root, "sizes.bin"), sizes);
    return { rows, terms };
  }
}

/** Version and group, input and output fingerprints, piece counts, map and a final checksum. */
const STAMP_BYTES = 8 + 32 + 32 + 4 * WIDTH + MAP_BYTES + 32;

/** Bounded restoration of a completed reduction. No filenames come from disk. */
export function groupStamp(bytes: Buffer, group: number) {
  if (
    bytes.length !== STAMP_BYTES ||
    bytes.readUInt32BE(0) !== 1 ||
    bytes.readUInt32BE(4) !== group ||
    !digest(bytes.subarray(0, -32)).equals(bytes.subarray(-32))
  )
    return undefined;
  const counts = Array.from({ length: WIDTH }, (_, i) => bytes.readUInt32BE(72 + 4 * i));
  if (counts.some((n) => n > 65536)) return undefined;
  return {
    source: bytes.subarray(8, 40),
    outputs: bytes.subarray(40, 72),
    counts,
    map: bytes.subarray(72 + 4 * WIDTH, -32),
  };
}

/** Stage a single ordered export in bounded checkpoints. Replay revalidates the source projection
 * and skips completed posting runs. CPU-heavy reductions can be resumed independently.
 */
export async function batchFields(
  folder: string,
  generation: string,
  collection: Collection,
  documents: AsyncIterable<FieldDocument> | Iterable<FieldDocument>,
  available: () => void = () => {},
  prune = false,
) {
  const prepare = new FieldBatches(folder, generation, 65535, collection);
  let count = 0,
    terms = 0,
    rows = 0;
  const batch: FieldDocument[] = [];
  let source = createHash("sha256");
  const flush = async () => {
    available();
    const result = await prepare.prepare(count, source.digest(), batch);
    rows += result.rows;
    batch.length = 0;
    count++;
    terms = 0;
    source = createHash("sha256");
    if (count % 16 === 0) console.error("Prepared public field batches and rows", count, rows);
  };
  for await (const doc of documents) {
    source.update(JSON.stringify([doc.id, doc.title, doc.parts, [...doc.keys]]) + "\n");
    batch.push(doc);
    terms += doc.keys.size;
    if (batch.length >= ROWS || terms >= 1_000_000) await flush();
  }
  if (batch.length) await flush();
  const packer = new FieldBatches(folder, generation, count, collection);
  /** Check space before each independent group.
   * @yields Groups in posting order.
   */
  function* groups() {
    for (let group = 0; group < GROUPS; group++) {
      available();
      if (group % 8 === 0) console.error("Reducing public field group", group);
      yield group;
    }
  }
  await packer.reduce(groups(), prune);
  available();
  const finished = packer.seal(available);
  if (finished.rows !== rows) throw new Error("field batch size mismatch");
  return { collection, generation, count: rows, terms: finished.terms, batches: count };
}
