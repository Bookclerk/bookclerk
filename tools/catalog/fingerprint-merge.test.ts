// The merge of fingerprint layers: which layers are merged, that a merged
// layer answers exactly what its sources answered, that a merge resumes
// where a run stopped, and that replaced files are deleted only later.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import type { CatalogBucket } from "./bucket.ts";
import {
  FINGERPRINT_MANIFEST_KEY,
  MAX_RETIRED,
  fingerprintManifestBytes,
  hashRest,
  hashShard,
  postingsPath,
  printsPath,
  readPostingsFile,
  readPrintsFile,
  writePostingsFile,
  writePrintsFile,
  type FingerprintManifest,
  type Layer,
  type PrintRow,
  type Retired,
} from "./fingerprint-files.ts";
import { readFingerprintManifest } from "./fingerprint-fold.ts";
import {
  MAX_MERGE_DELETES,
  MAX_MERGE_POSTINGS,
  RETIRE_SECONDS,
  TIER_BASE,
  mergeFingerprints,
  mergePrints,
  planMerge,
  tierOf,
  type MergeResult,
} from "./fingerprint-merge.ts";
import { compareBytes } from "./identifiers.ts";
import { rng } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/** The time of a run, in seconds. */
const NOW = 1_800_000_000;

/** One posting before it is filed: a whole hash, the print's digest and a position. */
interface Fact {
  /** The 32-bit hash. */
  readonly hash: number;
  /** The first byte of the print's digest, which names it in these tests. */
  readonly print: number;
  /** The hash's position in the print. */
  readonly position: number;
}

/** The bucket's objects. */
let objects: Map<string, Uint8Array>;

/** The bucket. */
let bucket: CatalogBucket;

/**
 * A print's digest in these tests.
 *
 * @param id - A number below 256 that names the print.
 * @returns 32 bytes that begin with it.
 */
function digest(id: number): Uint8Array {
  return Uint8Array.from({ length: 32 }, (_, i) => (i === 0 ? id : 7));
}

/**
 * Writes a layer's files to the bucket.
 *
 * @param name - The layer's name.
 * @param bits - Its shard bits.
 * @param prints - Its prints: the number that names each and its subjects.
 * @param facts - Its postings.
 * @returns The layer as a manifest lists it.
 */
function publish(
  name: string,
  bits: number,
  prints: readonly (readonly [number, readonly string[]])[],
  facts: readonly Fact[],
): Layer {
  const rows: PrintRow[] = [...prints]
    .sort((a, b) => a[0] - b[0])
    .map(([id, subjects]) => ({ digest: digest(id), hashes: 500, subjects: [...subjects] }));
  const file = new Uint8Array(writePrintsFile(rows));
  objects.set(printsPath(name), file);
  const number = new Map(rows.map((row, i) => [row.digest[0], i]));
  const shards: number[] = [];
  for (let shard = 0; shard < 1 << bits; shard++) {
    const mine = facts
      .filter((fact) => hashShard(fact.hash, bits) === shard)
      .map((fact) => ({
        rest: hashRest(fact.hash, bits),
        print: number.get(fact.print) ?? 0,
        position: fact.position,
      }))
      .sort((a, b) => a.rest - b.rest || a.print - b.print || a.position - b.position);
    if (mine.length === 0) {
      shards.push(0);
      continue;
    }
    const bytes = new Uint8Array(
      writePostingsFile(
        Int32Array.from(mine, (p) => p.rest),
        Int32Array.from(mine, (p) => p.print),
        Int32Array.from(mine, (p) => p.position),
      ),
    );
    objects.set(postingsPath(name, shard), bytes);
    shards.push(bytes.length);
  }
  return {
    name,
    printsSize: file.length,
    prints: rows.length,
    bits,
    shards,
    postings: facts.length,
  };
}

/**
 * Stores a manifest.
 *
 * @param manifest - The manifest, whole or the parts that are not empty.
 */
function store(manifest: Partial<FingerprintManifest> & { layers: readonly Layer[] }): void {
  objects.set(
    FINGERPRINT_MANIFEST_KEY,
    fingerprintManifestBytes({
      sequence: manifest.layers.length,
      merges: [],
      retired: [],
      ...manifest,
    }),
  );
}

/**
 * Runs the merge with a lease that is always free.
 *
 * @param now - The time of the run.
 * @param rows - Postings to write before stopping.
 * @param shardRows - Most postings of one output shard.
 * @returns What the run did.
 */
function merge(now: number = NOW, rows?: number, shardRows?: number): Promise<MergeResult> {
  return mergeFingerprints({
    bucket,
    now,
    lease: async () => true,
    ...(rows === undefined ? {} : { rows }),
    ...(shardRows === undefined ? {} : { shardRows }),
  });
}

/**
 * Every posting a layer's files hold, by whole hash and print digest.
 *
 * @param layer - The layer.
 * @returns The postings as sorted text lines, and the layer's prints.
 */
async function contents(layer: Layer): Promise<{ lines: string[]; prints: PrintRow[] }> {
  const file = objects.get(printsPath(layer.name));
  assert.ok(file !== undefined, "the prints file exists");
  const prints = await readPrintsFile(file.slice());
  assert.equal(prints.length, layer.prints);
  const lines: string[] = [];
  let count = 0;
  for (const [shard, size] of layer.shards.entries()) {
    const bytes = objects.get(postingsPath(layer.name, shard));
    if (size === 0) {
      assert.equal(bytes, undefined, "an empty shard has no file");
      continue;
    }
    assert.equal(bytes?.length, size);
    const columns = await readPostingsFile((bytes as Uint8Array).slice(), layer.bits, layer.prints);
    for (let i = 0; i < columns.rest.length; i++) {
      const hash = shard * 2 ** (32 - layer.bits) + (columns.rest[i] ?? 0);
      const print = prints[columns.print[i] ?? 0];
      lines.push(`${hash} ${print?.digest[0]} ${columns.position[i]}`);
      count++;
    }
  }
  assert.equal(count, layer.postings);
  return { lines: lines.sort(), prints };
}

/**
 * Four layers that are due a merge: different shard bits, a print two of
 * them list and a posting two of them hold.
 *
 * @returns The layers and every distinct posting in them.
 */
function fourLayers(): { layers: Layer[]; facts: Fact[] } {
  const rand = rng(7);
  const facts: Fact[] = [];
  const layers: Layer[] = [];
  for (let l = 0; l < 4; l++) {
    const ids = [l * 10 + 1, l * 10 + 2, 200];
    const mine: Fact[] = Array.from({ length: 300 }, (_, i) => ({
      hash: Math.floor(rand() * 2 ** 32),
      print: ids[i % 3] as number,
      position: i,
    }));
    // The same posting of the shared print, in every layer.
    mine.push({ hash: 0xdeadbeef, print: 200, position: 499 });
    facts.push(...mine);
    layers.push(
      publish(
        `l0000000${l}`,
        1 + (l % 3),
        [
          [l * 10 + 1, [`isbn:${l}#1/1`]],
          [l * 10 + 2, [`asin:B${l}#1/1`]],
          [200, [`isbn:shared#1/1`, `isbn:from-${l}#1/1`]],
        ],
        mine,
      ),
    );
  }
  return { layers, facts };
}

beforeEach(() => {
  objects = new Map();
  bucket = memoryBucket(objects);
});

describe("choosing what to merge", () => {
  /**
   * A layer with only the fields the plan reads.
   *
   * @param name - Its name.
   * @param postings - Its postings.
   * @returns The layer.
   */
  const layer = (name: string, postings: number): Layer => ({
    name,
    printsSize: 1,
    prints: 1,
    bits: 1,
    shards: [0, 0],
    postings,
  });

  it("puts layers in tiers four times apart", () => {
    assert.equal(tierOf(0), 0);
    assert.equal(tierOf(TIER_BASE - 1), 0);
    assert.equal(tierOf(TIER_BASE), 1);
    assert.equal(tierOf(4 * TIER_BASE - 1), 1);
    assert.equal(tierOf(4 * TIER_BASE), 2);
  });

  it("merges the oldest layers of the lowest full tier", () => {
    const plan = (
      layers: Layer[],
      merges: FingerprintManifest["merges"] = [],
    ): string[] | undefined =>
      planMerge({ sequence: 99, layers, merges, retired: [] })?.map((l) => l.name);
    const small = ["a", "b", "c", "d"].map((name) => layer(name, 10));
    assert.equal(plan(small.slice(0, 3)), undefined);
    assert.deepEqual(plan(small), ["a", "b", "c", "d"]);
    // A larger layer between them is left alone, and the lower tier goes first.
    const big = ["w", "x", "y", "z"].map((name) => layer(name, TIER_BASE));
    assert.deepEqual(
      plan([...big, small[0], layer("v", 4 * TIER_BASE), ...small.slice(1)] as Layer[]),
      ["a", "b", "c", "d"],
    );
    assert.deepEqual(plan([...big, ...small.slice(1)]), ["w", "x", "y", "z"]);
    // At most eight at once.
    const many = Array.from({ length: 10 }, (_, i) => layer(`n${i}`, 5));
    assert.equal(plan(many)?.length, 8);
    // Layers a merge already names are not merged twice.
    const busy = {
      name: "m",
      sources: ["a", "b"],
      printsSize: 1,
      prints: 1,
      bits: 1,
      shards: [],
      postings: 0,
    };
    assert.equal(plan(small, [busy]), undefined);
    // Nor are layers a merge was given up for.
    assert.equal(plan([{ ...small[0], apart: true } as Layer, ...small.slice(1)]), undefined);
    // Layers too large to merge stay as they are.
    const huge = ["p", "q", "r", "s"].map((name) => layer(name, MAX_MERGE_POSTINGS - 1));
    assert.equal(plan(huge), undefined);
    const fits = ["p", "q", "r", "s"].map((name) => layer(name, MAX_MERGE_POSTINGS / 2 - 1));
    assert.deepEqual(plan(fits), ["p", "q"]);
  });

  it("lists a print two layers hold once, with the subjects of both", () => {
    const row = (id: number, subjects: string[]): PrintRow => ({
      digest: digest(id),
      hashes: 100 + id,
      subjects,
    });
    const { rows, maps } = mergePrints([
      [row(1, ["b"]), row(5, ["x"])],
      [],
      [row(0, ["z"]), row(1, ["a", "b"]), row(9, ["y"])],
    ]);
    assert.deepEqual(
      rows.map((r) => [r.digest[0], r.hashes, r.subjects]),
      [
        [0, 100, ["z"]],
        [1, 101, ["a", "b"]],
        [5, 105, ["x"]],
        [9, 109, ["y"]],
      ],
    );
    assert.deepEqual(
      maps.map((m) => [...m]),
      [[1, 2], [], [0, 1, 3]],
    );
    // Subjects past the most a row may list are left out.
    const wide = mergePrints([
      [
        row(
          1,
          Array.from({ length: 200 }, (_, i) => `a${i}`),
        ),
      ],
      [
        row(
          1,
          Array.from({ length: 200 }, (_, i) => `b${i}`),
        ),
      ],
    ]);
    assert.equal(wide.rows[0]?.subjects.length, 256);
  });
});

describe("merging layers", () => {
  it("does nothing when no tier is full", async () => {
    const { layers } = fourLayers();
    store({ layers: layers.slice(0, 3) });
    const before = objects.get(FINGERPRINT_MANIFEST_KEY);
    assert.deepEqual(await merge(), {
      started: [],
      shards: 0,
      postings: 0,
      finished: [],
      abandoned: [],
      deleted: 0,
    });
    assert.equal(objects.get(FINGERPRINT_MANIFEST_KEY), before);
    // With no manifest at all there is nothing to merge either.
    objects.clear();
    assert.equal((await merge()).shards, 0);
    assert.equal(objects.size, 0);
  });

  it("answers after a merge what the layers answered before it", async () => {
    const { layers, facts } = fourLayers();
    const other = publish("l00000004", 1, [[250, ["isbn:other#1/1"]]], []);
    // A layer of a higher tier between them stays where it is.
    const large = { ...other, postings: TIER_BASE };
    store({ layers: [layers[0], large, ...layers.slice(1)] as Layer[], sequence: 5 });
    const want = [...new Set(facts.map((f) => `${f.hash} ${f.print} ${f.position}`))].sort();
    const before = (await Promise.all(layers.map(contents))).flatMap((c) => c.lines);
    assert.deepEqual([...new Set(before)].sort(), want);

    const done = await merge();
    assert.deepEqual(done.started, ["m00000005"]);
    assert.deepEqual(done.finished, ["m00000005"]);
    assert.equal(done.shards, 8);
    assert.equal(done.postings, want.length);
    assert.equal(done.deleted, 0);

    const manifest = await readFingerprintManifest(bucket);
    // One number for the new layer's name and one for publishing it.
    assert.equal(manifest.sequence, 7);
    assert.deepEqual(
      manifest.layers.map((l) => l.name),
      ["m00000005", "l00000004"],
    );
    assert.deepEqual(manifest.merges, []);
    assert.deepEqual(
      manifest.retired.map((r) => [r.name, r.at]),
      layers.map((l) => [l.name, NOW]),
    );
    const merged = manifest.layers[0] as Layer;
    assert.equal(merged.bits, 3);
    assert.equal(merged.postings, want.length);
    const after = await contents(merged);
    assert.deepEqual(after.lines, want);
    // Nine prints: two of each layer and the one all four list.
    assert.equal(after.prints.length, 9);
    const shared = after.prints.find((p) => p.digest[0] === 200);
    assert.deepEqual(shared?.subjects, [
      "isbn:from-0#1/1",
      "isbn:from-1#1/1",
      "isbn:from-2#1/1",
      "isbn:from-3#1/1",
      "isbn:shared#1/1",
    ]);
    for (let i = 1; i < after.prints.length; i++)
      assert.ok(
        compareBytes(
          (after.prints[i - 1] as PrintRow).digest,
          (after.prints[i] as PrintRow).digest,
        ) < 0,
      );
    // The old files are still there for readers that hold the old manifest.
    for (const layer of layers) assert.ok(objects.has(printsPath(layer.name)));
  });

  it("writes a few shards a run and takes up where it stopped", async () => {
    const { layers, facts } = fourLayers();
    store({ layers });
    const want = [...new Set(facts.map((f) => `${f.hash} ${f.print} ${f.position}`))].sort();
    const first = await merge(NOW, 1);
    assert.deepEqual(first.started, ["m00000004"]);
    assert.equal(first.shards, 1);
    assert.deepEqual(first.finished, []);
    let manifest = await readFingerprintManifest(bucket);
    assert.equal(manifest.layers.length, 4);
    assert.equal(manifest.merges[0]?.shards.length, 1);
    assert.equal(manifest.merges[0]?.postings, first.postings);
    // A run that died after it wrote a file writes that file again.
    objects.set(postingsPath("m00000004", 1), Uint8Array.of(1, 2, 3));
    let runs = 1;
    for (;;) {
      const next = await merge(NOW + runs, 1);
      assert.deepEqual(next.started, []);
      runs++;
      if (next.finished.length > 0) break;
      assert.equal(next.shards, 1);
      assert.ok(runs < 20);
    }
    assert.equal(runs, 8);
    manifest = await readFingerprintManifest(bucket);
    assert.deepEqual(
      manifest.layers.map((l) => l.name),
      ["m00000004"],
    );
    assert.deepEqual((await contents(manifest.layers[0] as Layer)).lines, want);
  });

  it("starts a merge for each full tier and works on the smallest first", async () => {
    const { layers } = fourLayers();
    // Four more layers, which the manifest says are of the next tier.
    const big = [0, 1, 2, 3].map((i) => ({
      ...publish(
        `l0000001${i}`,
        1,
        [[100 + i, [`isbn:big-${i}#1/1`]]],
        [{ hash: 0x40000000 * i + 5, print: 100 + i, position: i }],
      ),
      postings: TIER_BASE,
    }));
    store({ layers: [...big, ...layers] });
    const first = await merge(NOW, 1);
    assert.deepEqual(first.started, ["m00000008", "m00000009"]);
    assert.equal(first.shards, 1);
    const pending = (await readFingerprintManifest(bucket)).merges;
    assert.deepEqual(
      pending.map((m) => [m.name, m.sources[0], m.shards.length]),
      [
        ["m00000008", "l00000000", 1],
        ["m00000009", "l00000010", 0],
      ],
    );
    const rest = await merge(NOW + 1);
    assert.deepEqual(rest.finished, ["m00000008", "m00000009"]);
    const manifest = await readFingerprintManifest(bucket);
    assert.deepEqual(
      manifest.layers.map((l) => l.name),
      ["m00000009", "m00000008"],
    );
    assert.equal(manifest.retired.length, 8);
    assert.equal((await contents(manifest.layers[0] as Layer)).lines.length, 4);
    // Two layers of a tier are not yet a merge.
    assert.equal((await merge(NOW + 2)).started.length, 0);
  });

  it("gives up a merge with a shard too large to sort, and leaves its layers apart", async () => {
    const { layers } = fourLayers();
    store({ layers });
    // The four layers hold about 150 postings for each of the 8 shards.
    const most = Math.max(
      ...(await Promise.all(layers.map(contents))).map(
        (c) => c.lines.filter((line) => Number(line.split(" ")[0]) < 2 ** 29).length,
      ),
    );
    assert.ok(most > 20 && most < 100);
    // A run that fills the retired list keeps the merge and its files for now.
    const full: Retired[] = Array.from({ length: MAX_RETIRED }, (_, i) => ({
      name: `l000001${String(i).padStart(2, "0")}`,
      at: NOW,
      printsSize: 1,
      bits: 1,
      shards: [0, 0],
    }));
    store({ layers, retired: full });
    const waiting = await merge(NOW, undefined, 100);
    assert.deepEqual([waiting.started, waiting.abandoned], [["m00000004"], []]);
    assert.ok(objects.has(printsPath("m00000004")));
    // With room, the merge is given up and what it wrote is deleted.
    const manifest = await readFingerprintManifest(bucket);
    store({ ...manifest, retired: [] });
    const done = await merge(NOW + 1, undefined, 100);
    assert.deepEqual(done.abandoned, ["m00000004"]);
    assert.deepEqual([done.started, done.finished, done.shards], [[], [], 0]);
    assert.equal(done.deleted, 1);
    assert.equal(objects.has(printsPath("m00000004")), false);
    const after = await readFingerprintManifest(bucket);
    assert.deepEqual(
      after.layers.map((l) => [l.name, l.apart]),
      layers.map((l) => [l.name, true]),
    );
    assert.deepEqual([after.merges, after.retired], [[], []]);
    // The layers still answer, and no later run tries them again.
    for (const layer of layers) await contents(layer);
    assert.deepEqual((await merge(NOW + 2)).started, []);

    // A merge given up part way has the shards it wrote deleted too.
    objects.clear();
    const again = fourLayers().layers;
    store({ layers: again });
    assert.equal((await merge(NOW, 1)).shards, 1);
    assert.ok(objects.has(postingsPath("m00000004", 0)));
    const late = await merge(NOW + 1, undefined, 100);
    assert.deepEqual([late.abandoned, late.deleted], [["m00000004"], 2]);
    assert.equal(objects.has(postingsPath("m00000004", 0)), false);
  });

  it("deletes replaced files an hour later, a bounded number a run", async () => {
    const { layers } = fourLayers();
    store({ layers });
    await merge();
    const old = layers.flatMap((layer) => [
      printsPath(layer.name),
      ...layer.shards.map((_, shard) => postingsPath(layer.name, shard)),
    ]);
    const early = await merge(NOW + RETIRE_SECONDS - 1);
    assert.equal(early.deleted, 0);
    assert.ok(old.every((key) => objects.has(key)));
    const late = await merge(NOW + RETIRE_SECONDS);
    assert.equal(late.deleted, old.length);
    assert.ok(old.every((key) => !objects.has(key)));
    const manifest = await readFingerprintManifest(bucket);
    assert.deepEqual(manifest.retired, []);
    assert.equal(manifest.layers.length, 1);
    await contents(manifest.layers[0] as Layer);

    // A layer with more files than one run deletes goes in two runs, its
    // prints file last.
    const wide: Retired = {
      name: "l00000009",
      at: 0,
      printsSize: 5,
      bits: 10,
      shards: Array.from({ length: 1024 }, (_, i) => (i < 600 ? 9 : 0)),
    };
    const waiting: Retired = { ...wide, name: "l00000010", bits: 1, shards: [3, 0] };
    for (let shard = 0; shard < 600; shard++)
      objects.set(postingsPath(wide.name, shard), Uint8Array.of(0));
    objects.set(printsPath(wide.name), Uint8Array.of(0));
    store({ layers: manifest.layers, sequence: 20, retired: [wide, waiting] });
    assert.equal((await merge()).deleted, MAX_MERGE_DELETES);
    const half = await readFingerprintManifest(bucket);
    assert.deepEqual(
      half.retired.map((r) => [r.name, r.shards.filter((size) => size > 0).length]),
      [
        [wide.name, 600 - MAX_MERGE_DELETES],
        [waiting.name, 1],
      ],
    );
    assert.ok(objects.has(printsPath(wide.name)));
    assert.equal((await merge()).deleted, 600 - MAX_MERGE_DELETES + 1 + 2);
    assert.deepEqual((await readFingerprintManifest(bucket)).retired, []);
    assert.equal(objects.has(printsPath(wide.name)), false);
  });

  it("keeps a whole merge unpublished while the retired list is full", async () => {
    const { layers } = fourLayers();
    const retired: Retired[] = Array.from({ length: MAX_RETIRED - 3 }, (_, i) => ({
      name: `l000001${String(i).padStart(2, "0")}`,
      at: NOW,
      printsSize: 1,
      bits: 1,
      shards: [0, 0],
    }));
    store({ layers, sequence: 200, retired });
    const held = await merge();
    assert.equal(held.shards, 8);
    assert.deepEqual(held.finished, []);
    assert.equal((await readFingerprintManifest(bucket)).layers.length, 4);
    // Once the list has room the merge is published without more writing.
    const later = await merge(NOW + RETIRE_SECONDS);
    assert.equal(later.shards, 0);
    assert.deepEqual(later.finished, ["m00000200"]);
  });

  it("changes nothing without the lease", async () => {
    const { layers } = fourLayers();
    store({ layers });
    const before = objects.get(FINGERPRINT_MANIFEST_KEY);
    const busy = await mergeFingerprints({ bucket, now: NOW, lease: async () => false });
    assert.equal(busy.stopped, "busy");
    // A run whose lease another run took while it worked leaves the manifest.
    let asked = 0;
    const lost = await mergeFingerprints({ bucket, now: NOW, lease: async () => asked++ === 0 });
    assert.deepEqual(lost, {
      started: [],
      shards: 0,
      postings: 0,
      finished: [],
      abandoned: [],
      deleted: 0,
      stopped: "busy",
    });
    assert.equal(objects.get(FINGERPRINT_MANIFEST_KEY), before);
    // The next run with the lease does the work again.
    assert.deepEqual((await merge()).finished, ["m00000004"]);
  });

  it("refuses sources that are missing or not what the manifest says", async () => {
    const { layers } = fourLayers();
    store({ layers });
    const before = objects.get(FINGERPRINT_MANIFEST_KEY);
    const first = layers[0] as Layer;
    const prints = objects.get(printsPath(first.name)) as Uint8Array;
    objects.delete(printsPath(first.name));
    await assert.rejects(merge(), /prints file of layer l00000000 is missing/);
    objects.set(printsPath(first.name), prints);
    store({ layers: [{ ...first, prints: first.prints + 1 }, ...layers.slice(1)] });
    await assert.rejects(merge(), /not the one its manifest names/);
    store({ layers });
    const shard = first.shards.findIndex((size) => size > 0);
    const postings = objects.get(postingsPath(first.name, shard)) as Uint8Array;
    objects.delete(postingsPath(first.name, shard));
    await assert.rejects(merge(), /postings file of layer l00000000 is missing/);
    objects.set(postingsPath(first.name, shard), postings.subarray(0, postings.length - 9));
    await assert.rejects(merge());
    objects.set(postingsPath(first.name, shard), postings);
    // A recorded merge whose prints no longer match its sources is not gone on with.
    store({
      layers,
      sequence: 5,
      merges: [
        {
          name: "m00000004",
          sources: layers.map((l) => l.name),
          printsSize: 1,
          prints: 3,
          bits: 3,
          shards: [],
          postings: 0,
        },
      ],
    });
    await assert.rejects(merge(), /no longer matches its sources/);
    store({ layers });
    assert.equal(objects.get(FINGERPRINT_MANIFEST_KEY)?.length, before?.length);
    assert.deepEqual((await merge()).finished, ["m00000004"]);
  });
});
