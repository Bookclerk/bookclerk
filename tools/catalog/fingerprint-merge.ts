// Merging the layers of the published fingerprint set
// (docs/adr/global-catalog.md#merging-layers).
//
// Every fold that publishes adds a layer, and every lookup reads every
// layer, so layers are merged to keep them few. Layers are grouped into
// tiers by how many postings they hold, each tier four times the one
// below; when a tier has four layers no merge names, they are merged into
// one layer of the tier above (or of the same tier, when they are small).
// A layer is so rewritten once per tier, not once per fold.
//
// A merge is too much work for one run, so it is done a few shards a run:
//
// 1. Starting it writes the new layer's prints file from the prints files
//    of its sources, a print listed in two of them becoming one row with
//    the subjects of both, and records the merge in the manifest.
// 2. Each run then writes the new layer's next postings files, one output
//    shard at a time from the source shards that cover it, with print
//    numbers changed to the new prints file's rows, and records how far it
//    got. A run that dies before it records them writes the same files
//    again.
// 3. Once every shard is written, the new layer takes its sources' place
//    in the manifest and they are listed as retired. Readers see the old
//    layers or the new one, never a mix.
// 4. A retired layer's files are deleted an hour later, when no reader
//    still holds a manifest that names them.
//
// Runs hold the fold's lease, so a merge and a fold never rewrite the
// manifest at the same time.

import type { CatalogBucket } from "./bucket.ts";
import {
  FINGERPRINT_MANIFEST_KEY,
  MAX_MERGES,
  MAX_MERGE_SOURCES,
  MAX_RETIRED,
  MAX_ROW_SUBJECTS,
  MAX_SHARD_BITS,
  fingerprintManifestBytes,
  mergeName,
  postingsPath,
  printsPath,
  readPostingsFile,
  readPrintsFile,
  writePostingsFile,
  writePrintsFile,
  type FingerprintManifest,
  type Layer,
  type Merge,
  type PostingColumns,
  type PrintRow,
  type Retired,
} from "./fingerprint-files.ts";
import { readFingerprintManifest, shardBits } from "./fingerprint-fold.ts";
import { compareBytes } from "./identifiers.ts";

/** Postings below which a layer is in the lowest tier: more than one fold publishes. */
export const TIER_BASE = 4_194_304;

/** Layers of one tier that are merged, and how many times larger each tier is. */
export const TIER_FANOUT = 4;

/**
 * Most postings of one output shard. A run sorts a shard in memory, in
 * buffers of this many rows (28 MB), beside one source file read whole
 * (36 MB at most) and the small ones it keeps.
 */
export const MAX_MERGE_SHARD_ROWS = 1_048_576;

/** Most rows of a source file a run keeps for the next output shards it covers. */
export const MAX_HELD_ROWS = 262_144;

/** Most postings a merged layer may hold: every shard at its most. */
export const MAX_MERGE_POSTINGS = 2 ** MAX_SHARD_BITS * MAX_MERGE_SHARD_ROWS;

/** Postings one run writes before it stops, the shard it is on aside. */
export const MAX_MERGE_ROWS = 4_000_000;

/** Seconds a replaced layer's files are kept: longer than any reader holds a manifest. */
export const RETIRE_SECONDS = 3600;

/** Most files one run deletes. */
export const MAX_MERGE_DELETES = 500;

/** What a merge run needs. */
export interface MergeDeps {
  /** The catalog bucket. */
  readonly bucket: CatalogBucket;
  /** Current time, whole seconds since the Unix epoch. */
  readonly now: number;
  /**
   * Takes or renews the fold's lease for this run.
   *
   * @returns False when another run holds it.
   */
  readonly lease: () => Promise<boolean>;
  /** Postings to write before stopping; MAX_MERGE_ROWS unless a test needs fewer. */
  readonly rows?: number;
  /** Most postings of one output shard; MAX_MERGE_SHARD_ROWS unless a test needs fewer. */
  readonly shardRows?: number;
}

/** What a merge run did. */
export interface MergeResult {
  /** Names of the layers whose merge this run started. */
  readonly started: readonly string[];
  /** Postings files this run wrote or found empty. */
  readonly shards: number;
  /** Postings this run wrote. */
  readonly postings: number;
  /** Names of the merged layers this run published. */
  readonly finished: readonly string[];
  /** Names of the merges this run gave up, because a shard of theirs would be too large. */
  readonly abandoned: readonly string[];
  /** Files of retired layers this run deleted. */
  readonly deleted: number;
  /** Set when another run holds the lease and this one changed nothing. */
  readonly stopped?: "busy";
}

/**
 * The tier of a layer.
 *
 * @param postings - Postings the layer holds.
 * @returns 0 below TIER_BASE, and one more for each TIER_FANOUT times that.
 */
export function tierOf(postings: number): number {
  let tier = 0;
  for (let top = TIER_BASE; postings >= top; top *= TIER_FANOUT) tier++;
  return tier;
}

/**
 * The layers to merge next, if any tier is full.
 *
 * @param manifest - The manifest.
 * @returns The oldest layers of the lowest tier that has TIER_FANOUT
 *   layers that no merge names and that are not apart: at most MAX_MERGE_SOURCES of them, and no more
 *   than together hold MAX_MERGE_POSTINGS. Undefined when no tier has, or
 *   two of its layers are already too large to merge.
 */
export function planMerge(manifest: FingerprintManifest): Layer[] | undefined {
  const busy = new Set(manifest.merges.flatMap((merge) => merge.sources));
  const tiers = new Map<number, Layer[]>();
  for (const layer of manifest.layers) {
    if (busy.has(layer.name) || layer.apart) continue;
    const tier = tierOf(layer.postings);
    const list = tiers.get(tier);
    if (list === undefined) tiers.set(tier, [layer]);
    else list.push(layer);
  }
  for (const tier of [...tiers.keys()].sort((a, b) => a - b)) {
    const list = tiers.get(tier) ?? [];
    if (list.length < TIER_FANOUT) continue;
    const sources: Layer[] = [];
    let total = 0;
    for (const layer of list.slice(0, MAX_MERGE_SOURCES)) {
      if (total + layer.postings > MAX_MERGE_POSTINGS) break;
      sources.push(layer);
      total += layer.postings;
    }
    if (sources.length >= 2) return sources;
  }
  return undefined;
}

/**
 * The prints of several layers as one layer lists them.
 *
 * @param sources - Each source layer's prints, sorted by digest.
 * @returns `rows`, every print once, sorted by digest, with the subjects
 *   of all its rows (the first MAX_ROW_SUBJECTS in order, should there be
 *   more); and `maps`, for each source, the new row of each of its rows.
 */
export function mergePrints(sources: readonly (readonly PrintRow[])[]): {
  rows: PrintRow[];
  maps: Int32Array[];
} {
  const maps = sources.map((rows) => new Int32Array(rows.length));
  const at = sources.map(() => 0);
  const rows: PrintRow[] = [];
  for (;;) {
    let least: Uint8Array | undefined;
    for (const [i, source] of sources.entries()) {
      const digest = source[at[i] ?? 0]?.digest;
      if (digest !== undefined && (least === undefined || compareBytes(digest, least) < 0))
        least = digest;
    }
    if (least === undefined) break;
    const subjects = new Set<string>();
    let hashes = 0;
    for (const [i, source] of sources.entries()) {
      const place = at[i] ?? 0;
      const row = source[place];
      if (row === undefined || compareBytes(row.digest, least) !== 0) continue;
      for (const subject of row.subjects) subjects.add(subject);
      hashes = row.hashes;
      (maps[i] as Int32Array)[place] = rows.length;
      at[i] = place + 1;
    }
    rows.push({
      digest: least,
      hashes,
      subjects: [...subjects].sort().slice(0, MAX_ROW_SUBJECTS),
    });
  }
  return { rows, maps };
}

/**
 * Reads the prints files of some layers.
 *
 * @param bucket - The catalog bucket.
 * @param layers - The layers.
 * @returns Each layer's prints.
 * @throws Error when a file is missing, malformed or not as long as the manifest says.
 */
async function sourcePrints(
  bucket: CatalogBucket,
  layers: readonly Layer[],
): Promise<PrintRow[][]> {
  const out: PrintRow[][] = [];
  for (const layer of layers) {
    const bytes = await bucket.get(printsPath(layer.name));
    if (bytes === undefined) throw new Error(`the prints file of layer ${layer.name} is missing`);
    const rows = await readPrintsFile(new Uint8Array(bytes));
    if (rows.length !== layer.prints)
      throw new Error(`the prints file of layer ${layer.name} is not the one its manifest names`);
    out.push(rows);
  }
  return out;
}

/**
 * The first place in a sorted column at or above a value.
 *
 * @param column - Values that do not fall.
 * @param value - The value sought.
 * @returns The least index whose value is at least `value`, or the length.
 */
function lowerBound(column: Int32Array, value: number): number {
  let low = 0;
  let high = column.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if ((column[middle] ?? 0) < value) low = middle + 1;
    else high = middle;
  }
  return low;
}

/** One source of a merge while its postings are read. */
interface Source {
  /** The layer. */
  readonly layer: Layer;
  /** The new row of each of the layer's print rows. */
  readonly map: Int32Array;
  /** A small shard last read from the layer, kept for the output shards it also covers. */
  held?: { readonly shard: number; readonly columns: PostingColumns };
}

/** The buffers a run sorts one output shard in. */
interface Scratch {
  /** Rows the buffers hold: the most one output shard may. */
  readonly rows: number;
  /** Each posting's hash without the output shard's bits, as gathered. */
  readonly rest: Int32Array;
  /** Each posting's print, as a row of the new prints file. */
  readonly print: Int32Array;
  /** Each posting's position in its print. */
  readonly position: Int32Array;
  /** The gathered rows' numbers, sorted. */
  readonly order: Uint32Array;
  /** The sorted hashes, without repeats. */
  readonly outRest: Int32Array;
  /** The sorted prints. */
  readonly outPrint: Int32Array;
  /** The sorted positions. */
  readonly outPosition: Int32Array;
}

/**
 * Buffers for output shards of up to some number of postings.
 *
 * @param rows - The most postings of one output shard.
 * @returns The buffers, 28 bytes a row.
 */
function scratchOf(rows: number): Scratch {
  return {
    rows,
    rest: new Int32Array(rows),
    print: new Int32Array(rows),
    position: new Int32Array(rows),
    order: new Uint32Array(rows),
    outRest: new Int32Array(rows),
    outPrint: new Int32Array(rows),
    outPosition: new Int32Array(rows),
  };
}

/**
 * Writes one output shard of a merge.
 *
 * Sources are read one at a time and their rows copied into the scratch
 * buffers, so a run holds one source file whole, the small ones it keeps
 * and the buffers, whatever the shard turns out to hold.
 *
 * @param bucket - The catalog bucket.
 * @param name - The new layer's name.
 * @param bits - The new layer's shard bits, no fewer than any source's.
 * @param shard - The output shard.
 * @param sources - The merge's sources.
 * @param scratch - The buffers to sort in.
 * @returns The file's size in bytes, 0 when the shard has no postings and
 *   no file, and the postings written; or undefined when the sources hold
 *   more postings for the shard than the buffers do, and nothing was
 *   written.
 * @throws Error when a source file is missing or malformed.
 */
async function writeShard(
  bucket: CatalogBucket,
  name: string,
  bits: number,
  shard: number,
  sources: readonly Source[],
  scratch: Scratch,
): Promise<{ size: number; postings: number } | undefined> {
  // Hashes of the output shard, as numbers: [first, first + span).
  const span = 2 ** (32 - bits);
  const first = shard * span;
  const { rest, print, position } = scratch;
  let total = 0;
  for (const source of sources) {
    const { layer } = source;
    const from = Math.floor(shard / 2 ** (bits - layer.bits));
    if ((layer.shards[from] ?? 0) === 0) continue;
    let columns = source.held?.shard === from ? source.held.columns : undefined;
    if (columns === undefined) {
      delete source.held;
      const bytes = await bucket.get(postingsPath(layer.name, from));
      if (bytes === undefined) throw new Error(`a postings file of layer ${layer.name} is missing`);
      columns = await readPostingsFile(new Uint8Array(bytes), layer.bits, layer.prints);
      // Only a source with fewer shard bits is read again for the next shard.
      if (layer.bits < bits && columns.rest.length <= MAX_HELD_ROWS)
        source.held = { shard: from, columns };
    }
    // The output shard's hashes without the source shard's leading bits.
    const low = first - from * 2 ** (32 - layer.bits);
    const start = lowerBound(columns.rest, low);
    const end = lowerBound(columns.rest, low + span);
    if (total + (end - start) > scratch.rows) return undefined;
    for (let i = start; i < end; i++) {
      rest[total] = (columns.rest[i] ?? 0) - low;
      print[total] = source.map[columns.print[i] ?? 0] ?? 0;
      position[total] = columns.position[i] ?? 0;
      total++;
    }
  }
  if (total === 0) return { size: 0, postings: 0 };
  const order = scratch.order.subarray(0, total);
  for (let i = 0; i < total; i++) order[i] = i;
  order.sort(
    (a, b) =>
      (rest[a] ?? 0) - (rest[b] ?? 0) ||
      (print[a] ?? 0) - (print[b] ?? 0) ||
      (position[a] ?? 0) - (position[b] ?? 0),
  );
  // A posting two sources both hold, as after a fold that published a
  // print again, is written once.
  const { outRest, outPrint, outPosition } = scratch;
  let kept = 0;
  for (const i of order) {
    const same =
      kept > 0 &&
      outRest[kept - 1] === rest[i] &&
      outPrint[kept - 1] === print[i] &&
      outPosition[kept - 1] === position[i];
    if (same) continue;
    outRest[kept] = rest[i] ?? 0;
    outPrint[kept] = print[i] ?? 0;
    outPosition[kept] = position[i] ?? 0;
    kept++;
  }
  const bytes = new Uint8Array(
    writePostingsFile(
      outRest.subarray(0, kept),
      outPrint.subarray(0, kept),
      outPosition.subarray(0, kept),
    ),
  );
  await bucket.put(postingsPath(name, shard), bytes);
  return { size: bytes.length, postings: kept };
}

/**
 * The published layers a merge names.
 *
 * @param manifest - The manifest.
 * @param merge - The merge.
 * @returns Its sources, in the merge's order.
 * @throws Error when one is not a published layer, which a parsed manifest rules out.
 */
function sourcesOf(manifest: FingerprintManifest, merge: Merge): Layer[] {
  return merge.sources.map((name) => {
    const layer = manifest.layers.find((candidate) => candidate.name === name);
    if (layer === undefined) throw new Error(`merge ${merge.name} names an unpublished layer`);
    return layer;
  });
}

/**
 * Deletes files of retired layers that have waited RETIRE_SECONDS.
 *
 * @param bucket - The catalog bucket.
 * @param retired - The retired layers.
 * @param now - Current time in seconds.
 * @returns The layers that still have files, and how many files were deleted.
 */
async function deleteRetired(
  bucket: CatalogBucket,
  retired: readonly Retired[],
  now: number,
): Promise<{ left: Retired[]; deleted: number }> {
  const left: Retired[] = [];
  let deleted = 0;
  for (const layer of retired) {
    if (now - layer.at < RETIRE_SECONDS || deleted >= MAX_MERGE_DELETES) {
      left.push(layer);
      continue;
    }
    const shards = [...layer.shards];
    const keys: string[] = [];
    for (const [shard, size] of shards.entries()) {
      if (size === 0) continue;
      if (deleted + keys.length >= MAX_MERGE_DELETES) break;
      keys.push(postingsPath(layer.name, shard));
      shards[shard] = 0;
    }
    // The prints file goes last, with the last of the postings.
    const whole = shards.every((size) => size === 0) && deleted + keys.length < MAX_MERGE_DELETES;
    if (whole && layer.printsSize > 0) keys.push(printsPath(layer.name));
    if (keys.length > 0) await bucket.delete(keys);
    deleted += keys.length;
    if (!whole) left.push({ ...layer, shards });
  }
  return { left, deleted };
}

/**
 * Runs the merge once: starts the merges that are due, writes the next
 * shards of those under way, publishes the ones that are whole and deletes
 * the files of layers replaced over an hour ago.
 *
 * @param deps - The bucket, the clock and the lease.
 * @returns What the run did.
 * @throws Error when the stored manifest or a source file is missing or
 *   malformed, or a read or write fails; the manifest is then unchanged.
 */
export async function mergeFingerprints(deps: MergeDeps): Promise<MergeResult> {
  const { bucket, now } = deps;
  const none = { started: [], shards: 0, postings: 0, finished: [], abandoned: [], deleted: 0 };
  if (!(await deps.lease())) return { ...none, stopped: "busy" };
  let manifest = await readFingerprintManifest(bucket);
  const started: string[] = [];
  const finished: string[] = [];
  const abandoned: string[] = [];

  // Start the merges that are due. The new layer's prints are written
  // first: every later step numbers prints by that file's rows.
  while (manifest.merges.length < MAX_MERGES) {
    const sources = planMerge(manifest);
    if (sources === undefined) break;
    const { rows } = mergePrints(await sourcePrints(bucket, sources));
    const name = mergeName(manifest.sequence);
    const prints = new Uint8Array(writePrintsFile(rows));
    await bucket.put(printsPath(name), prints);
    const total = sources.reduce((sum, layer) => sum + layer.postings, 0);
    const merge: Merge = {
      name,
      sources: sources.map((layer) => layer.name),
      printsSize: prints.length,
      prints: rows.length,
      bits: Math.max(shardBits(total), ...sources.map((layer) => layer.bits)),
      shards: [],
      postings: 0,
    };
    manifest = {
      ...manifest,
      sequence: manifest.sequence + 1,
      merges: [...manifest.merges, merge],
    };
    started.push(name);
  }

  // Write shards, the smallest merge first: it is the one that frees
  // layers soonest, and a large merge must not hold up the small ones.
  let budget = deps.rows ?? MAX_MERGE_ROWS;
  let shards = 0;
  let postings = 0;
  let scratch: Scratch | undefined;
  const size = (merge: Merge): number =>
    sourcesOf(manifest, merge).reduce((sum, layer) => sum + layer.postings, 0);
  for (const pending of [...manifest.merges].sort((a, b) => size(a) - size(b))) {
    if (budget <= 0) break;
    if (pending.shards.length === 1 << pending.bits) continue;
    const layers = sourcesOf(manifest, pending);
    const { rows, maps } = mergePrints(await sourcePrints(bucket, layers));
    if (rows.length !== pending.prints)
      throw new Error(`merge ${pending.name} no longer matches its sources`);
    const sources = layers.map((layer, i): Source => ({ layer, map: maps[i] as Int32Array }));
    const sizes = [...pending.shards];
    let written = pending.postings;
    let fits = true;
    while (sizes.length < 1 << pending.bits && budget > 0) {
      scratch ??= scratchOf(deps.shardRows ?? MAX_MERGE_SHARD_ROWS);
      const made = await writeShard(
        bucket,
        pending.name,
        pending.bits,
        sizes.length,
        sources,
        scratch,
      );
      if (made === undefined) {
        fits = false;
        break;
      }
      sizes.push(made.size);
      written += made.postings;
      postings += made.postings;
      budget -= made.postings;
      shards++;
    }
    const next: Merge = { ...pending, shards: sizes, postings: written };
    if (fits || manifest.retired.length >= MAX_RETIRED) {
      // A merge that cannot go on waits here while the retired list is full.
      manifest = {
        ...manifest,
        merges: manifest.merges.map((merge) => (merge.name === next.name ? next : merge)),
      };
      continue;
    }
    // One shard of the merged layer would hold more than a run can sort,
    // and a layer has no more shard bits to cut it with. The merge is
    // given up: its sources stay as they are, apart from later merges,
    // and what it wrote is deleted as a retired layer's files are.
    const gone = new Set(pending.sources);
    const files = [...sizes, ...new Array<number>((1 << pending.bits) - sizes.length).fill(0)];
    manifest = {
      ...manifest,
      layers: manifest.layers.map((layer) =>
        gone.has(layer.name) ? { ...layer, apart: true } : layer,
      ),
      merges: manifest.merges.filter((merge) => merge.name !== pending.name),
      retired: [
        ...manifest.retired,
        {
          name: pending.name,
          at: 0,
          printsSize: pending.printsSize,
          bits: pending.bits,
          shards: files,
        },
      ],
    };
    abandoned.push(pending.name);
  }

  // Delete what was replaced long enough ago, which also makes room in
  // the retired list for the layers replaced next.
  const { left, deleted } = await deleteRetired(bucket, manifest.retired, now);
  manifest = { ...manifest, retired: left };

  // Publish the merges that are whole, while the retired list has room.
  for (const merge of manifest.merges) {
    if (merge.shards.length !== 1 << merge.bits) continue;
    if (manifest.retired.length + merge.sources.length > MAX_RETIRED) continue;
    const gone = new Set(merge.sources);
    const layer: Layer = {
      name: merge.name,
      printsSize: merge.printsSize,
      prints: merge.prints,
      bits: merge.bits,
      shards: merge.shards,
      postings: merge.postings,
    };
    const layers: Layer[] = [];
    const retired: Retired[] = [...manifest.retired];
    for (const old of manifest.layers) {
      if (!gone.has(old.name)) {
        layers.push(old);
        continue;
      }
      // The new layer stands where its oldest source stood.
      if (old.name === merge.sources[0]) layers.push(layer);
      retired.push({
        name: old.name,
        at: now,
        printsSize: old.printsSize,
        bits: old.bits,
        shards: old.shards,
      });
    }
    manifest = {
      sequence: manifest.sequence + 1,
      layers,
      merges: manifest.merges.filter((other) => other.name !== merge.name),
      retired,
    };
    finished.push(merge.name);
  }

  const changed =
    started.length > 0 || shards > 0 || finished.length > 0 || abandoned.length > 0 || deleted > 0;
  if (changed) {
    // The manifest is replaced only while the lease still holds. What
    // this run wrote is then written again by the run that has it.
    if (!(await deps.lease())) return { ...none, stopped: "busy" };
    await bucket.put(FINGERPRINT_MANIFEST_KEY, fingerprintManifestBytes(manifest));
  }
  return { started, shards, postings, finished, abandoned, deleted };
}
