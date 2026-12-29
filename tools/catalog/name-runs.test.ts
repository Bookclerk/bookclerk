// Name runs and name files: sort, merge, sparse ranges and prefix reads
// checked against plain sorting of the decoded entries.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { compareBytes } from "./identifiers.ts";
import {
  nameFiles,
  prefixFiles,
  prefixRowGroups,
  readNamePrefix,
  writeNameFile,
} from "./name-files.ts";
import {
  buildNameRun,
  decodeNameRun,
  decodeSparse,
  encodeSparse,
  EntryError,
  mergeNameRuns,
  mergeNameStreams,
  sparseIndex,
  sparseRange,
  splitKeys,
  type NameEntry,
  type RunPieces,
} from "./name-runs.ts";
import {
  nameGroups,
  nameMergeStep,
  namePartitionStep,
  namePlanStep,
  nameScratchPath,
} from "./name-import.ts";
import { PARTITIONS } from "./index-runs.ts";
import { GroupCounter, mergeGroups, MAX_STEPS, stepsNeeded } from "./ol-import.ts";
import { readIndexFooter } from "./parquet-index.ts";
import type { KindCode } from "./names.ts";
import { rng } from "./test-support/fuzz.ts";

/** UTF-8 encoder for the tests. */
const encoder = new TextEncoder();

/**
 * Random entries with short keys from a small alphabet, so keys repeat and
 * share prefixes, plus some non-ASCII keys.
 *
 * @param count - Entries.
 * @param seed - PRNG seed.
 * @returns The entries.
 */
function randomEntries(count: number, seed: number): NameEntry[] {
  const rand = rng(seed);
  const letters = ["a", "b", "c", "é", "ж", "😀", " "];
  const out: NameEntry[] = [];
  for (let i = 0; i < count; i++) {
    const key = Array.from(
      { length: 1 + Math.floor(rand() * 5) },
      () => letters[Math.floor(rand() * letters.length)],
    ).join("");
    const cid = new Uint8Array(16);
    cid[0] = Math.floor(rand() * 4);
    out.push({ key, name: rand() < 0.5 ? "" : `n${Math.floor(rand() * 3)}`, kind: 16, cid });
  }
  return out;
}

/**
 * The expected order: key bytes, name bytes, kind, id; duplicates dropped.
 *
 * @param entries - Entries.
 * @returns Sorted, unique entries.
 */
function sortedUnique(entries: readonly NameEntry[]): NameEntry[] {
  const cmp = (a: NameEntry, b: NameEntry): number =>
    compareBytes(encoder.encode(a.key), encoder.encode(b.key)) ||
    compareBytes(encoder.encode(a.name), encoder.encode(b.name)) ||
    a.kind - b.kind ||
    compareBytes(a.cid, b.cid);
  const sorted = [...entries].sort(cmp);
  return sorted.filter((e, i) => i === 0 || cmp(sorted[i - 1] as NameEntry, e) !== 0);
}

/**
 * A run's bytes given in pieces of a fixed size.
 *
 * @param bytes - The run.
 * @param size - Bytes per piece.
 * @returns The piece reader.
 */
function pieceSource(bytes: Uint8Array, size: number): RunPieces {
  let at = 0;
  return async () => {
    if (at >= bytes.length) return undefined;
    const piece = bytes.slice(at, at + size);
    at += size;
    return piece;
  };
}

/**
 * Collects an async stream of entries.
 *
 * @param entries - The stream.
 * @returns The entries.
 */
async function collect(entries: AsyncIterable<NameEntry>): Promise<NameEntry[]> {
  const out: NameEntry[] = [];
  for await (const e of entries) out.push(e);
  return out;
}

/**
 * An in-memory bucket for the step tests.
 *
 * @returns The store and its objects.
 */
function memoryStore(): {
  objects: Map<string, Uint8Array>;
  store: Parameters<typeof namePartitionStep>[0];
} {
  const objects = new Map<string, Uint8Array>();
  return {
    objects,
    store: {
      get: async (key: string, range?: { offset: number; length: number }) => {
        const bytes = objects.get(key);
        if (bytes === undefined || range === undefined) return bytes;
        return bytes.slice(range.offset, range.offset + range.length);
      },
      put: async (key: string, bytes: Uint8Array) => void objects.set(key, bytes),
      putIfAbsent: async () => true,
      lease: async () => true,
      list: async () => ({ keys: [] }),
      delete: async () => undefined,
    },
  };
}

describe("name runs", () => {
  it("sorts, merges and decodes like a plain sort", () => {
    const parts = [randomEntries(300, 1), randomEntries(200, 2), randomEntries(1, 3), []];
    const merged = mergeNameRuns(parts.map(buildNameRun));
    assert.deepEqual(decodeNameRun(merged), sortedUnique(parts.flat()));
  });

  it("merges runs read in pieces like whole runs", async () => {
    const parts = [randomEntries(400, 11), randomEntries(250, 12), randomEntries(3, 13), []];
    const runs = parts.map(buildNameRun);
    const expected = decodeNameRun(mergeNameRuns(runs));
    for (const size of [1, 7, 64, 100_000])
      assert.deepEqual(
        await collect(mergeNameStreams(runs.map((r) => pieceSource(r, size)))),
        expected,
        `pieces of ${size}`,
      );
    const low = encoder.encode("b");
    const high = encoder.encode("é");
    assert.deepEqual(
      await collect(
        mergeNameStreams(
          runs.map((r) => pieceSource(r, 5)),
          low,
          high,
        ),
      ),
      expected.filter((e) => {
        const key = encoder.encode(e.key);
        return compareBytes(key, low) >= 0 && compareBytes(key, high) < 0;
      }),
    );
    // Many entries decode without passing them all as arguments.
    const many = buildNameRun(
      Array.from({ length: 200_000 }, (_, i) => {
        const cid = new Uint8Array(16);
        new DataView(cid.buffer).setUint32(0, i);
        return { key: "k", name: "", kind: 16, cid };
      }),
    );
    assert.equal(decodeNameRun(many).length, 200_000);
  });

  it("refuses unsorted or cut runs read in pieces", async () => {
    const entries = decodeNameRun(buildNameRun(randomEntries(50, 14)));
    const a = buildNameRun([entries[1] as NameEntry]);
    const b = buildNameRun([entries[0] as NameEntry]);
    const reversed = new Uint8Array(a.length + b.length);
    reversed.set(a);
    reversed.set(b, a.length);
    await assert.rejects(collect(mergeNameStreams([pieceSource(reversed, 3)])), EntryError);
    await assert.rejects(
      collect(mergeNameStreams([pieceSource(a.subarray(0, a.length - 1), 3)])),
      EntryError,
    );
  });

  it("refuses unsorted or malformed runs", () => {
    const run = buildNameRun(randomEntries(50, 4));
    const entries = decodeNameRun(run);
    const reversed = new Uint8Array(run.length);
    // Two entries in the wrong order.
    const a = buildNameRun([entries[1] as NameEntry]);
    const b = buildNameRun([entries[0] as NameEntry]);
    reversed.set(a);
    reversed.set(b, a.length);
    assert.throws(() => mergeNameRuns([reversed.subarray(0, a.length + b.length)]), EntryError);
    assert.throws(() => decodeNameRun(run.subarray(0, run.length - 1)), EntryError);
    assert.throws(() => decodeNameRun(Uint8Array.of(0, 1, 0xff, 0, 0)), EntryError);
    assert.throws(() =>
      buildNameRun([
        { key: "a", name: "", kind: 300 as unknown as KindCode, cid: new Uint8Array(16) },
      ]),
    );
    assert.throws(() =>
      buildNameRun([
        { key: "a", name: "", kind: 1 as unknown as KindCode, cid: new Uint8Array(3) },
      ]),
    );
  });

  it("finds key ranges from sparse indexes", async () => {
    const entries = sortedUnique(randomEntries(2000, 5));
    const run = buildNameRun(entries);
    const points = decodeSparse(encodeSparse(sparseIndex(run, 16)));
    assert.equal(points[0]?.offset, 0);
    const splits = splitKeys([points], 8);
    assert.ok(splits.length > 2);
    const bounds = [undefined, ...splits, undefined];
    const pieces: NameEntry[] = [];
    for (let p = 0; p + 1 < bounds.length; p++) {
      const [start, end] = sparseRange(points, run.length, bounds[p], bounds[p + 1]);
      const slice = run.subarray(start, end);
      for await (const e of mergeNameStreams([pieceSource(slice, 1000)], bounds[p], bounds[p + 1]))
        pieces.push(e);
    }
    assert.deepEqual(pieces, entries, "the parts cover every entry once, in order");
    assert.throws(() => decodeSparse(Uint8Array.of(0, 0, 0, 0, 0)), EntryError);
    assert.throws(
      () =>
        decodeSparse(
          encodeSparse([
            { key: Uint8Array.of(1), offset: 5 },
            { key: Uint8Array.of(2), offset: 5 },
          ]),
        ),
      EntryError,
    );
    assert.deepEqual(splitKeys([], 4), []);
  });
});

describe("name files", () => {
  it("reads every entry under a prefix across files", async () => {
    const entries = sortedUnique(randomEntries(3000, 6));
    const files = [...nameFiles(buildNameRun(entries), 700)];
    const listed = files.map((f) => ({ first: f.first, size: f.bytes.length }));
    for (const prefix of ["a", "ab", "é", "ж😀", "zz", "", " "]) {
      const expected = entries.filter((e) => e.key.startsWith(prefix));
      const got: NameEntry[] = [];
      for (const i of prefixFiles(listed, prefix)) {
        const bytes = files[i]?.bytes ?? new Uint8Array(0);
        const buffer = bytes.slice().buffer;
        const file = {
          byteLength: bytes.length,
          slice: async (s: number, e?: number): Promise<ArrayBuffer> => buffer.slice(s, e),
        };
        const metadata = await readIndexFooter(file);
        for (const e of await readNamePrefix(file, metadata, prefix, 100_000, { groups: Infinity }))
          got.push(e);
      }
      assert.deepEqual(got, expected, `prefix ${JSON.stringify(prefix)}`);
    }
  });

  it("picks no file a prefix sorts before", () => {
    const listed = [{ first: "m" }, { first: "ma" }, { first: "n" }];
    assert.deepEqual(prefixFiles(listed, "a"), []);
    assert.deepEqual(prefixFiles(listed, "m"), [0, 1]);
    assert.deepEqual(prefixFiles(listed, "mz"), [1]);
    assert.deepEqual(prefixFiles(listed, "z"), [2]);
  });

  it("stops at the limit and skips row groups outside the prefix", async () => {
    const entries = sortedUnique(randomEntries(3000, 7));
    const bytes = new Uint8Array(writeNameFile(entries, 100));
    const buffer = bytes.slice().buffer;
    const file = {
      byteLength: bytes.length,
      slice: async (s: number, e?: number): Promise<ArrayBuffer> => buffer.slice(s, e),
    };
    const metadata = await readIndexFooter(file);
    assert.ok(prefixRowGroups(metadata, "c").length < metadata.row_groups.length);
    assert.equal((await readNamePrefix(file, metadata, "a", 5, { groups: Infinity })).length, 5);
  });
});

describe("name import plan", () => {
  it("refuses a malformed plan", async () => {
    const objects = new Map<string, Uint8Array>();
    const store = {
      get: async (key: string) => objects.get(key),
      put: async (key: string, bytes: Uint8Array) => void objects.set(key, bytes),
      putIfAbsent: async () => true,
      lease: async () => true,
      list: async () => ({ keys: [] }),
      delete: async () => undefined,
    };
    const path = nameScratchPath("g", "names", "plan", 0);
    await assert.rejects(namePartitionStep(store, "g", "names", 0), /plan is missing/);
    for (const bad of [
      "{",
      "null",
      '{"splits":[1],"ranges":[]}',
      '{"splits":["zz"],"ranges":[]}',
      '{"splits":[],"ranges":[[["0","x"]]]}',
      '{"splits":[],"ranges":[[[5,2]]]}',
    ]) {
      objects.set(path, encoder.encode(bad));
      await assert.rejects(namePartitionStep(store, "g", "names", 0), /malformed name plan/, bad);
    }
    assert.deepEqual(nameGroups([0, 5, 0, 5, 50, 1, 0], 20), [
      { first: 1, sizes: [5, 0, 5] },
      { first: 4, sizes: [50] },
      { first: 5, sizes: [1, 0] },
    ]);
    assert.deepEqual(nameGroups([0, 0]), []);
    assert.deepEqual(nameGroups([5, 5, 50, 1], 20), [
      { first: 0, sizes: [5, 5] },
      { first: 2, sizes: [50] },
      { first: 3, sizes: [1] },
    ]);
  });
});

describe("name partition step", () => {
  it("writes the same files whether it reads slices whole or in pieces", async () => {
    const { objects, store } = memoryStore();
    const runs = [randomEntries(900, 21), randomEntries(700, 22), randomEntries(500, 23)];
    const sizes: number[] = [];
    for (const [step, entries] of runs.entries()) {
      const run = buildNameRun(entries);
      objects.set(nameScratchPath("g", "names", "run", step), run);
      sizes.push(run.length);
    }
    const merged = await Promise.all(
      [
        [0, sizes.slice(0, 2)],
        [2, sizes.slice(2)],
      ].map(([first, group], g) =>
        nameMergeStep(store, "g", "names", g, first as number, group as number[]),
      ),
    );
    const parts = await namePlanStep(store, "g", "names", merged, 4);
    assert.ok(parts > 1);
    const read = async (partBytes: number | undefined): Promise<NameEntry[]> => {
      const out: NameEntry[] = [];
      for (let p = 0; p < parts; p++)
        for (const file of await namePartitionStep(store, "g", "names", p, 50, partBytes)) {
          const bytes = objects.get(file.path) ?? new Uint8Array(0);
          const buffer = bytes.slice().buffer;
          const handle = {
            byteLength: bytes.length,
            slice: async (s: number, e?: number): Promise<ArrayBuffer> => buffer.slice(s, e),
          };
          const metadata = await readIndexFooter(handle);
          out.push(
            ...(await readNamePrefix(handle, metadata, "", 1_000_000, { groups: Infinity })),
          );
        }
      return out;
    };
    const expected = sortedUnique(runs.flat());
    assert.deepEqual(await read(undefined), expected);
    assert.deepEqual(await read(40), expected, "pieces of 40 bytes");
  });
});

describe("import step budget", () => {
  it("counts merge groups as the list functions split them", () => {
    const rand = rng(31);
    for (let trial = 0; trial < 50; trial++) {
      const sizes = Array.from({ length: Math.floor(rand() * 80) }, () =>
        rand() < 0.3 ? 0 : Math.floor(rand() * 30),
      );
      const names = new GroupCounter(40, true);
      for (const size of sizes) names.add(size);
      assert.equal(names.groups, nameGroups(sizes, 40).length);
      const index = new GroupCounter(40 * 33);
      const offsets = sizes.map((size) => {
        const o = new Array<number>(PARTITIONS + 1).fill(0);
        o[PARTITIONS] = size;
        index.add(size * 33);
        return o;
      });
      assert.equal(index.groups, mergeGroups(offsets, 40 * 33).length);
    }
  });

  it("counts every phase's steps", () => {
    // 1 claim + 100 decode + 7 merges + 256 partitions + names (7 + 1 + 128)
    // + sounds (3 + 1 + 128) + works (1 + 1 + 16 look-alike parts) +
    // records (2 + 64 groups for look-alike runs + 1 + 128) + 1 publish +
    // cleanup of 600 + 7 + 15 + 7 + 3 + 5 + 1,024 look-alike runs + 128
    // objects + 64 for deleting replaced generations.
    assert.equal(
      stepsNeeded({ decode: 100, indexGroups: 7, nameGroups: [7, 3, 1, 2] }),
      1 + 100 + 7 + 256 + 136 + 132 + 18 + 195 + 1 + 3 + 64,
    );
    // An import whose decoding alone fits can still need too many steps.
    assert.ok(
      stepsNeeded({ decode: 8500, indexGroups: 532, nameGroups: [532, 532, 1, 532] }) > MAX_STEPS,
    );
  });
});
