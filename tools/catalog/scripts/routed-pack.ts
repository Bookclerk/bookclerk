/** Resumable private bucket build. No method in this module selects a live generation. */
import { createHash, hash } from "node:crypto";
import type { CatalogBucket } from "../bucket.ts";
import { keyBytes } from "../records.ts";
import { bookTerms, groupVectors, WordIndex, type SearchWork } from "../search-build.ts";
import { rowBytes, TermFile, writeCenters, writeSearchRow, vectorUnit } from "../search-files.ts";
import {
  LIST_HEADER,
  LOCATION_BYTES,
  MAX_CHANGES,
  MAX_LAYERS,
  OBJECT_ID,
  SHARD_ROWS,
  parseRouting,
  routingKey,
  selection,
  type Block,
  type Dictionary,
  type Routing,
} from "../search-routing.ts";
import { releaseChecks } from "./routed-check.ts";
import { Scratch } from "./title-scratch.ts";

/** Embedding contract of all shards and incremental additions. */
export type Space = Pick<Routing, "dims" | "model" | "revision">;

/** One projected work. Missing embeddings remain searchable by words. */
export interface Input {
  /** Public search projection. */
  readonly work: SearchWork;
  /** Reuse signed int8 bytes from the vector seed exactly. */
  readonly vector?: Int8Array;
}

/** A digest identifies the exact bytes, irrespective of generation. */
function digest(bytes: Uint8Array) {
  return hash("sha256", bytes, "hex");
}

/** Read back the entire object before accepting it for reuse or publication. */
export async function verified(bucket: CatalogBucket, block: Block) {
  const data = await bucket.get(routingKey(block.id));
  if (!data || data.length !== block.bytes || digest(data) !== block.id)
    throw new Error("missing or corrupt search block");
  return Buffer.from(data.buffer, data.byteOffset, data.length);
}

/** Never overwrite an object. A pre-existing entry still has to pass readback. */
async function seal(bucket: CatalogBucket, data: Uint8Array): Promise<Block> {
  if (!data.length || data.length > 64 * 1024 * 1024) throw new Error("split search block");
  const block = { id: digest(data), bytes: data.length };
  const key = routingKey(block.id);
  if (!(await bucket.list(key)).keys.includes(key)) await bucket.put(key, data);
  await verified(bucket, block);
  return block;
}

/** Number of graph references examined, total and sum of their verified bytes. */
type Progress = (completed: number, total: number, bytes: number) => void;

/** At most four independent transfers at once. Always settle outstanding writes before failing. */
async function checkedGraph(
  source: CatalogBucket,
  manifest: Routing,
  progress?: Progress,
  target?: CatalogBucket,
) {
  const checks = releaseChecks(manifest);
  const transferred = new Set<string>();
  let bytes = 0;
  for (let i = 0; i < checks.length; i += 4) {
    const batch = checks.slice(i, i + 4);
    const results = await Promise.allSettled(
      batch.map(async ({ block, inspect }) => {
        const data = await verified(source, block);
        inspect(data);
        if (target && !transferred.has(block.id)) {
          transferred.add(block.id);
          await seal(target, data);
        }
        bytes += block.bytes;
      }),
    );
    for (const result of results) if (result.status === "rejected") throw result.reason;
    progress?.(i + batch.length, checks.length, bytes);
  }
  return bytes;
}

/** The staged manifest and all referenced objects pass a complete readback before promotion. */
export async function verifyGeneration(bucket: CatalogBucket, pin: string, progress?: Progress) {
  const manifest = parseRouting(await verified(bucket, selection(pin)));
  if (!manifest) throw new Error("invalid search manifest");
  const bytes = await checkedGraph(bucket, manifest, progress);
  return { manifest, bytes };
}

/** Seal a validated graph after a build or an advance of its private source checkpoint. */
export async function sealRouting(bucket: CatalogBucket, graph: Routing) {
  const bytes = Buffer.from(JSON.stringify(graph));
  if (!parseRouting(bytes)) throw new Error("invalid generated routing manifest");
  const manifest = await seal(bucket, bytes);
  return manifest.id + "." + manifest.bytes;
}

/** Immutable material from one input partition. */
export interface Finished {
  /** Ordered public work rows. */
  rows: Block;
  /** Nonempty cluster vectors with first and last local rows. */
  leaves: Block;
  /** Local term hashes and posting lists for external merge. */
  words: Block;
  /** Small sample of unrelated works for scoring. */
  sample: Block;
}

/** Authenticate a restart record against its full input fingerprint, independent of object order. */
function checkpoint(fingerprint: string, value: Finished) {
  const body = JSON.stringify(value);
  return Buffer.from(hash("sha256", fingerprint + body) + body);
}

/** A damaged or stale checkpoint cannot supply paths or change a generation. */
export function restoreShard(fingerprint: string, bytes: Uint8Array): Finished | undefined {
  if (bytes.length > 1024) return;
  const text = Buffer.from(bytes).toString("utf8");
  if (hash("sha256", fingerprint + text.slice(64)) !== text.slice(0, 64)) return;
  try {
    const value = JSON.parse(text.slice(64)) as Finished;
    for (const ref of [value.rows, value.leaves, value.words, value.sample]) {
      if (
        !ref ||
        typeof ref.id !== "string" ||
        !OBJECT_ID.test(ref.id) ||
        !Number.isInteger(ref.bytes) ||
        ref.bytes <= 0 ||
        ref.bytes > 64 * 1024 * 1024
      )
        return;
    }
    return value;
  } catch {
    return;
  }
}

/** Pack one stable partition. A completed shard can be reused in a later compaction. */
export async function buildShard(bucket: CatalogBucket, space: Space, input: Input[]) {
  if (!input.length || input.length > SHARD_ROWS) throw new Error("wrong routed shard size");
  const { dims } = space;
  const fingerprint = createHash("sha256").update(JSON.stringify(["routing-v3-series", space]));
  const bytes = new Int8Array(dims * input.length);
  input.forEach(({ work, vector }, i) => {
    fingerprint.update(JSON.stringify(work));
    if (!vector) return;
    if (vector.length !== dims) throw new Error("wrong vector width");
    bytes.set(vector, i * dims);
  });
  const id = fingerprint.update(bytes).digest("hex");
  const path = "search/scratch/shards/v1/" + id;
  const marker = await bucket.get(path);
  if (marker) {
    const old = restoreShard(id, marker);
    if (!old || old.rows.bytes !== input.length * rowBytes(dims))
      throw new Error("invalid search checkpoint");
    await verified(bucket, old.rows);
    return { finished: old, reused: true };
  }
  const { order, centers } = groupVectors({ bytes, dims }, { sample: Math.min(input.length, 32) });
  const index = new WordIndex();
  for (const { work } of input) index.add(bookTerms(work));
  const stride = rowBytes(dims);
  const rows = Buffer.alloc(input.length * stride);
  order.forEach((number, row) => {
    const { key, title, authors } = input[number]!.work;
    const vector = bytes.subarray(number * dims, (number + 1) * dims);
    writeSearchRow(
      { id: keyBytes(key), vector, title, authors },
      rows.subarray(row * stride, (row + 1) * stride),
    );
  });
  const width = LOCATION_BYTES + dims;
  const leaves = Buffer.alloc(centers.centerUnits.length * width);
  let end = 0;
  centers.centerUnits.forEach((_, c) => {
    const first = centers.starts[c]!,
      stop = centers.starts[c + 1]!;
    if (first === stop) return;
    leaves.writeUInt32LE(first, end + 2);
    leaves.writeUInt32LE(stop, end + 6);
    leaves.set(centers.centers.subarray(c * dims, (c + 1) * dims), end + LOCATION_BYTES);
    end += width;
  });
  // Compact intermediate records. Counts are globalized before dropping common terms.
  const pieces: Buffer[] = [];
  let part = Buffer.allocUnsafe(1024 * 1024),
    at = 0;
  for (const {
    hash: [high, low],
    works,
    list,
  } of index.lists(order, 1)) {
    if (at + 16 + list.length > part.length) {
      pieces.push(part.subarray(0, at));
      part = Buffer.allocUnsafe(1024 * 1024);
      at = 0;
    }
    part.writeUInt32LE(high, at);
    part.writeUInt32LE(low, at + 4);
    part.writeUInt32LE(works, at + 8);
    part.writeUInt32LE(list.length, at + 12);
    part.set(list, at + 16);
    at += 16 + list.length;
  }
  pieces.push(part.subarray(0, at));
  const finished = {
    rows: await seal(bucket, rows),
    leaves: await seal(bucket, leaves.subarray(0, end)),
    words: await seal(bucket, Buffer.concat(pieces)),
    sample: await seal(bucket, Buffer.from(centers.sample)),
  };
  await bucket.put(path, checkpoint(id, finished));
  return { finished, reused: false };
}

/** Partition byte buffers for a bounded-memory external merge. */
class Spill {
  /** Compressed chunks in order per term-hash partition. */
  readonly keys: string[][];
  /** Active buffers take at most 256 MiB at full scale. */
  private readonly parts: { bytes: Buffer; used: number }[];
  /** Private temporary storage shared by this invocation only. */
  private readonly scratch: Scratch;

  /** Allocate once per run, not per source shard. */
  constructor(count: number, scratch: Scratch) {
    this.keys = Array.from({ length: count }, () => []);
    this.parts = this.keys.map(() => ({ bytes: Buffer.allocUnsafe(256 * 1024), used: 0 }));
    this.scratch = scratch;
  }

  /** Store one finished buffer then reuse its memory. */
  private async flush(slot: number) {
    const part = this.parts[slot]!;
    if (!part.used) return;
    this.keys[slot]!.push(await this.scratch.put(part.bytes.subarray(0, part.used)));
    part.used = 0;
  }

  /** Repartition each local list by its low hash, independently of the page hash. */
  async add(shard: number, words: Buffer) {
    for (let i = 0; i < words.length;) {
      const n = words.readUInt32LE(i + 12);
      if (!n || i + 16 + n > words.length) throw new Error("invalid search scratch posting");
      const slot = words.readUInt32LE(i + 4) % this.keys.length;
      const part = this.parts[slot]!;
      const size = 18 + n;
      if (size > part.bytes.length) throw new Error("oversized local posting");
      if (part.used + size > part.bytes.length) await this.flush(slot);
      words.copy(part.bytes, part.used, i, i + 12);
      part.bytes.writeUInt16LE(shard, part.used + 12);
      words.copy(part.bytes, part.used + 14, i + 12, i + 16 + n);
      part.used += size;
      i += 16 + n;
    }
  }

  /** Flush all staged bytes before reading any partition. */
  async finish() {
    for (let i = 0; i < this.keys.length; i++) await this.flush(i);
    this.parts.length = 0;
    await this.scratch.flush();
  }

  /** Merge a directory page and each shard's lists in ascending shard order. */
  async dictionary(keys: string[]) {
    const byHash = new Map<bigint, { works: number; size: number; pieces: Buffer[] }>();
    for (const key of keys) {
      const data = await this.scratch.read(key);
      for (let i = 0; i < data.length;) {
        const value = data.readBigUInt64LE(i);
        const entry = byHash.get(value) ?? { works: 0, size: 0, pieces: [] };
        const n = data.readUInt32LE(i + 14) + LIST_HEADER;
        entry.works += data.readUInt32LE(i + 8);
        entry.size += n;
        entry.pieces.push(data.subarray(i + 12, i + 12 + n));
        byHash.set(value, entry);
        i += 12 + n;
      }
    }
    const directory = new TermFile();
    const pieces: Buffer[] = [];
    let offset = 0;
    for (const [value, { works, size, pieces: lists }] of byHash) {
      // No single common stem can displace a full query's rare terms.
      const length = size <= 1024 * 1024 ? size : 0;
      directory.add([Number(value & 0xffffffffn), Number(value >> 32n)], { works, offset, length });
      if (length) pieces.push(...lists);
      offset += length;
    }
    const pages = directory.bytes();
    const block = await seal(this.scratch.bucket, Buffer.concat([pages, ...pieces]));
    return { ...block, pages: pages.length };
  }
}

/** Group fine centers from all shards, with no query-time scan of shard directories. */
async function semantic(bucket: CatalogBucket, shards: Finished[], dims: number) {
  const width = LOCATION_BYTES + dims;
  const count = shards.reduce((sum, s) => sum + s.leaves.bytes, 0) / width;
  if (!Number.isInteger(count) || count > 160000) throw new Error("split semantic router");
  const leaves = Buffer.alloc(count * width);
  const bytes = new Int8Array(count * dims);
  const samples: Buffer[] = [];
  let offset = 0;
  for (const [shard, finished] of shards.entries()) {
    const leaf = await verified(bucket, finished.leaves);
    if (leaf.length % width) throw new Error("invalid saved centers");
    for (let i = 0; i < leaf.length; i += width) {
      bytes.set(leaf.subarray(i + LOCATION_BYTES, i + width), offset * dims);
      leaf.copy(leaves, offset * width, i, i + width);
      leaves.writeUInt16LE(shard, offset * width);
      offset++;
    }
    samples.push(await verified(bucket, finished.sample));
  }
  const { centers, order } = groupVectors(
    { bytes, dims },
    { clusters: Math.max(1, Math.ceil(count / 256)), sample: 1 },
  );
  const reordered = Buffer.alloc(leaves.length);
  order.forEach((i, j) => leaves.copy(reordered, j * width, i * width, (i + 1) * width));
  const pool = Buffer.concat(samples);
  const sample = Math.min(1024, pool.length / dims);
  const selected = new Int8Array(sample * dims);
  const sampleUnits = Float32Array.from({ length: sample }, (_, i) => {
    const at = Math.floor((i * (pool.length / dims)) / sample) * dims;
    selected.set(pool.subarray(at, at + dims), i * dims);
    return vectorUnit(selected.subarray(i * dims, (i + 1) * dims));
  });
  return {
    root: await seal(bucket, writeCenters({ ...centers, sample: selected, sampleUnits })),
    leaves: await seal(bucket, reordered),
    clusters: centers.centerUnits.length,
    sample,
    works: count,
  };
}

/** Append a bounded change layer, or compact by walking the complete current source. */
export async function packRouted(
  bucket: CatalogBucket,
  space: Space,
  works: AsyncIterable<Input> | Iterable<Input>,
  delta?: { previous: string; replaces: readonly string[] },
  dependencies?: () => Promise<string>,
) {
  const { model, revision, dims } = space;
  const previous = delta
    ? parseRouting(await verified(bucket, selection(delta.previous)))
    : undefined;
  const changed = new Set(delta?.replaces);
  if (
    delta &&
    (!previous ||
      previous.model !== model ||
      previous.dims !== dims ||
      previous.revision !== revision ||
      previous.layers.length >= MAX_LAYERS ||
      !changed.size ||
      changed.size > MAX_CHANGES ||
      [...changed].some((id) => !/^[0-9a-f]{32}$/.test(id)))
  )
    throw new Error("compact or correct the search update");
  const shards: Finished[] = [];
  const input: Input[] = [];
  let reused = 0,
    count = 0,
    last = "",
    slot = -1;
  const flush = async () => {
    if (!input.length) return;
    const result = await buildShard(bucket, space, input);
    if (result.reused) reused++;
    shards.push(result.finished);
    input.length = 0;
  };
  for await (const row of works) {
    const key = row.work.key;
    if (!/^[0-9a-f]{32}$/.test(key) || key <= last || (delta && !changed.has(key)))
      throw new Error("invalid or unordered routed work");
    last = key;
    // Split on stable id ranges. An insertion cannot move unrelated shards.
    const next = delta ? 0 : Number.parseInt(key.slice(0, 3), 16) >>> 2;
    if (next !== slot || input.length === SHARD_ROWS) await flush();
    slot = next;
    input.push(row);
    count++;
  }
  await flush();
  if (!count && !delta) throw new Error("empty search base");
  return finishRouted(
    bucket,
    space,
    shards,
    reused,
    previous,
    [...changed],
    await dependencies?.(),
  );
}

/** Merge completed immutable checkpoints in source order under one content-addressed pin. */
export async function finishRouted(
  bucket: CatalogBucket,
  space: Space,
  shards: Finished[],
  reused: number,
  previous?: Routing,
  changed: readonly string[] = [],
  dependencies?: string,
) {
  const { model, revision, dims } = space;
  const count = shards.reduce((n, shard) => n + shard.rows.bytes / rowBytes(dims), 0);
  const scratch = new Scratch(bucket, "search/scratch/merge/");
  const terms: Dictionary[] = [];
  try {
    if (count) {
      const spill = new Spill(Math.min(1024, Math.ceil(count / 45000)), scratch);
      for (const [i, shard] of shards.entries())
        await spill.add(i, await verified(bucket, shard.words));
      await spill.finish();
      for (const keys of spill.keys) terms.push(await spill.dictionary(keys));
    }
  } finally {
    if (scratch.keys.length) await bucket.delete(scratch.keys);
  }
  const layer = {
    ...(dependencies ? { dependencies } : {}),
    rows: shards.map((s) => s.rows),
    terms,
    replaces: [...changed].sort(),
    router: count ? await semantic(bucket, shards, dims) : null,
  };
  const pin = await sealRouting(bucket, {
    version: 1,
    model,
    revision,
    dims,
    layers: [...(previous?.layers ?? []), layer],
  });
  return {
    pin,
    count,
    shards: shards.length,
    reused,
    scratchBytes: scratch.bytes,
  };
}

/** Transfer only the serving graph to private staging, verifying every digest and the manifest last. */
export async function stageRouted(
  from: CatalogBucket,
  to: CatalogBucket,
  pin: string,
  progress?: Progress,
) {
  const data = await verified(from, selection(pin));
  const manifest = parseRouting(data);
  if (!manifest) throw new Error("invalid routing pin");
  const bytes = await checkedGraph(from, manifest, progress, to);
  await seal(to, data);
  return { pin, bytes };
}
