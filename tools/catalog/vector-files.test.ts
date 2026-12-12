// Work vector files: quantizing, writing and reading by id prefix.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parquetMetadataAsync } from "hyparquet";

import type { ReadBudget } from "./name-files.ts";
import { recordKey } from "./records.ts";
import {
  dequantize,
  quantize,
  readVectorPrefix,
  vectorFilePath,
  writeVectorFile,
  type VectorRow,
} from "./vector-files.ts";

/**
 * A row for a work whose id starts with the given bytes.
 *
 * @param head - Leading id bytes.
 * @param values - The float vector.
 * @returns The row.
 */
function row(head: number[], values: number[]): VectorRow {
  const bytes = Uint8Array.of(...head, ...new Array<number>(16 - head.length).fill(1));
  return { key: recordKey(bytes), ...quantize(values) };
}

describe("vector files", () => {
  it("quantizes to int8 within half a step and keeps a zero vector", () => {
    const values = [0.5, -1, 0.25, 0.001, 1];
    const q = quantize(values);
    assert.equal(q.scale, Math.fround(1 / 127));
    assert.deepEqual(Array.from(q.vector), [64, -127, 32, 0, 127]);
    dequantize(q).forEach((v, i) =>
      assert.ok(Math.abs(v - (values[i] ?? 0)) <= q.scale / 2 + 1e-9),
    );
    assert.deepEqual(quantize([0, 0]), { vector: new Int8Array(2), scale: 0 });
    assert.throws(() => quantize([1, Number.NaN]), RangeError);
    assert.throws(() => quantize([1e41, 0]), RangeError);
    assert.throws(() => quantize([1e-50, 0]), RangeError);
  });

  it("refuses rows of the wrong width or out of order", () => {
    const a = row([1], new Array<number>(16).fill(1));
    const b = row([2], new Array<number>(16).fill(1));
    assert.throws(() => writeVectorFile([a], 32), RangeError);
    assert.throws(() => writeVectorFile([b, a], 16), RangeError);
    assert.throws(() => writeVectorFile([a, a], 16), RangeError);
    assert.throws(() => writeVectorFile([{ ...a, key: "XYZ" }], 16), RangeError);
  });

  it("reads every vector under a prefix within its budget", async () => {
    const rows = [
      row([0x12, 0x34, 0x50], new Array<number>(16).fill(1)),
      row([0x12, 0x34, 0x51], new Array<number>(16).fill(-1)),
      row([0x12, 0x34, 0x5f], new Array<number>(16).fill(2)),
      row([0x99], new Array<number>(16).fill(3)),
    ];
    const bytes = writeVectorFile(rows, 16, 1);
    const file = {
      byteLength: bytes.byteLength,
      slice: (start: number, end?: number) => bytes.slice(start, end),
    };
    const metadata = await parquetMetadataAsync(file);
    const all = await readVectorPrefix(file, metadata, "12345", 16, { groups: 10 });
    assert.deepEqual(
      all.map((r) => r.key),
      rows.slice(0, 3).map((r) => r.key),
    );
    assert.deepEqual(Array.from(all[1]?.vector ?? []), Array.from(rows[1]?.vector ?? []));
    const budget: ReadBudget = { groups: 2 };
    assert.equal((await readVectorPrefix(file, metadata, "12345", 16, budget)).length, 2);
    assert.equal(budget.stopped, true);
    assert.deepEqual(await readVectorPrefix(file, metadata, "12345", 32, { groups: 10 }), []);
  });

  it("names files by generation, model and position", () => {
    assert.equal(vectorFilePath("v1", "bge-m3", 1002), "vectors/v1/bge-m3/001-002.parquet");
  });
});
