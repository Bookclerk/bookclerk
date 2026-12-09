// Packed index runs: sorting, partition offsets and shard splitting,
// checked against a sort of plain objects.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { compareBytes } from "./identifiers.ts";
import {
  buildRun,
  packRows,
  PARTITIONS,
  partitionShards,
  ROW_BYTES,
  SHARDS_PER_PARTITION,
  sortPacked,
  unpackRows,
  validOffsets,
} from "./index-runs.ts";
import type { IndexRow } from "./parquet-index.ts";
import { rng } from "./test-support/fuzz.ts";

/**
 * Random rows, some sharing keys and some exact duplicates.
 *
 * @param seed - PRNG seed.
 * @param count - Rows.
 * @returns The rows.
 */
function randomRows(seed: number, count: number): IndexRow[] {
  const rand = rng(seed);
  const bytes = (): Uint8Array => Uint8Array.from({ length: 16 }, () => Math.floor(rand() * 256));
  const rows: IndexRow[] = [];
  for (let i = 0; i < count; i++) {
    const previous = rows[Math.floor(rand() * rows.length)];
    const r = rand();
    if (previous !== undefined && r < 0.1) rows.push(previous);
    else if (previous !== undefined && r < 0.2)
      rows.push({ key: previous.key, scheme: 1 + Math.floor(rand() * 5), cid: bytes() });
    else rows.push({ key: bytes(), scheme: 1 + Math.floor(rand() * 5), cid: bytes() });
  }
  return rows;
}

/**
 * The oracle: rows sorted as plain objects, exact duplicates removed.
 *
 * @param rows - Rows.
 * @returns Sorted unique rows.
 */
function oracle(rows: readonly IndexRow[]): IndexRow[] {
  const sorted = [...rows].sort(
    (a, b) => compareBytes(a.key, b.key) || compareBytes(a.cid, b.cid) || a.scheme - b.scheme,
  );
  return sorted.filter(
    (row, i) =>
      i === 0 ||
      compareBytes(row.key, sorted[i - 1]!.key) !== 0 ||
      compareBytes(row.cid, sorted[i - 1]!.cid) !== 0 ||
      row.scheme !== sorted[i - 1]!.scheme,
  );
}

describe("index runs", () => {
  it("sort and deduplicate like the oracle", () => {
    for (const seed of [1, 2, 3]) {
      const rows = randomRows(seed, 2000);
      assert.deepEqual(sortPacked(packRows(rows)), packRows(oracle(rows)));
    }
    assert.equal(sortPacked(new Uint8Array(0)).length, 0);
    assert.throws(() => sortPacked(new Uint8Array(ROW_BYTES + 1)), RangeError);
  });

  it("start each partition where its first key's byte says", () => {
    const rows = randomRows(4, 3000);
    const run = buildRun(rows);
    assert.ok(validOffsets(run.offsets));
    const expected = oracle(rows);
    assert.equal(run.offsets[PARTITIONS], expected.length);
    for (let p = 0; p < PARTITIONS; p++) {
      const inside = expected.filter((r) => r.key[0] === p).length;
      assert.equal((run.offsets[p + 1] ?? 0) - (run.offsets[p] ?? 0), inside);
    }
  });

  it("split a partition into its shards", () => {
    const rows = randomRows(5, 4000).map((r) => ({
      ...r,
      key: Uint8Array.from([0x7a, ...r.key.subarray(1)]),
    }));
    const sorted = sortPacked(packRows(rows));
    const shards = partitionShards(sorted, 0x7a);
    assert.equal(shards.length, SHARDS_PER_PARTITION);
    const expected = oracle(rows);
    let previousEnd = 0;
    const unpacked: IndexRow[] = [];
    shards.forEach(({ shard, start, end }, i) => {
      assert.equal(shard, 0x7a * SHARDS_PER_PARTITION + i);
      assert.equal(start, previousEnd);
      previousEnd = end;
      for (const row of unpackRows(sorted, start, end)) {
        assert.equal(((row.key[0] ?? 0) << 4) | ((row.key[1] ?? 0) >> 4), shard);
        unpacked.push(row);
      }
    });
    assert.equal(previousEnd, sorted.length);
    assert.deepEqual(
      unpacked.map((r) => [...r.key, r.scheme, ...r.cid]),
      expected.map((r) => [...r.key, r.scheme, ...r.cid]),
    );
    assert.throws(() => partitionShards(sortPacked(packRows(rows)), 0x7b), RangeError);
    assert.throws(() => partitionShards(new Uint8Array(5), 0), RangeError);
  });

  it("refuse malformed rows and offsets", () => {
    const key = new Uint8Array(16);
    assert.throws(() => packRows([{ key: new Uint8Array(15), scheme: 1, cid: key }]), RangeError);
    assert.throws(() => packRows([{ key, scheme: 256, cid: key }]), RangeError);
    assert.throws(() => packRows([{ key, scheme: 1.5, cid: key }]), RangeError);
    const good = new Array<number>(PARTITIONS + 1).fill(0);
    assert.ok(validOffsets(good));
    assert.ok(!validOffsets(good.slice(1)));
    assert.ok(!validOffsets("x"));
    assert.ok(!validOffsets([1, ...good.slice(1)]));
    assert.ok(!validOffsets([...good.slice(0, -1), -1]));
    assert.ok(!validOffsets([...good.slice(0, -1), "1"]));
    assert.ok(!validOffsets([...good.slice(0, -1), 0.5]));
  });
});
