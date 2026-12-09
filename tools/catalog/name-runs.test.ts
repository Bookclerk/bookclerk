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
  keyRange,
  mergeNameRuns,
  sparseIndex,
  sparseRange,
  splitKeys,
  type NameEntry,
} from "./name-runs.ts";
import { nameGroups, namePartitionStep, nameScratchPath } from "./name-import.ts";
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

describe("name runs", () => {
  it("sorts, merges and decodes like a plain sort", () => {
    const parts = [randomEntries(300, 1), randomEntries(200, 2), randomEntries(1, 3), []];
    const merged = mergeNameRuns(parts.map(buildNameRun));
    assert.deepEqual(decodeNameRun(merged), sortedUnique(parts.flat()));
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

  it("finds key ranges from sparse indexes", () => {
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
      const slice = keyRange(run.subarray(start, end), bounds[p], bounds[p + 1]);
      for (const e of decodeNameRun(slice)) pieces.push(e);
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
    assert.deepEqual(nameGroups([5, 5, 50, 1], 20), [
      { first: 0, sizes: [5, 5] },
      { first: 2, sizes: [50] },
      { first: 3, sizes: [1] },
    ]);
  });
});
