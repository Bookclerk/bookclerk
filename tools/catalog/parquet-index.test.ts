// The identifier index as Parquet: write, then look keys up by row group.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { compareBytes } from "./identifiers.ts";
import {
  coveringRowGroups,
  keyPrefix,
  lookupIndex,
  lookupPrefix,
  PREFIX_COUNT,
  prefixShard,
  readIndexFooter,
  writeIndexFile,
  type IndexRow,
} from "./parquet-index.ts";
import { rng } from "./test-support/fuzz.ts";

/**
 * Random 16 bytes from a PRNG.
 *
 * @param rand - PRNG.
 * @returns The bytes.
 */
function bytes16(rand: () => number): Uint8Array {
  return Uint8Array.from({ length: 16 }, () => Math.floor(rand() * 256));
}

/**
 * An in-memory file that counts the bytes read from it.
 *
 * @param buffer - The file.
 * @returns The file and a read counter.
 */
function countingFile(buffer: ArrayBuffer): {
  file: { byteLength: number; slice: (s: number, e?: number) => ArrayBuffer };
  read: () => number;
} {
  let read = 0;
  return {
    file: {
      byteLength: buffer.byteLength,
      slice(start: number, end?: number): ArrayBuffer {
        read += (end ?? buffer.byteLength) - start;
        return buffer.slice(start, end);
      },
    },
    read: () => read,
  };
}

describe("identifier index files", () => {
  const rand = rng(42);
  const rows: IndexRow[] = Array.from({ length: 6000 }, (_, i) => ({
    key: bytes16(rand),
    scheme: 1 + (i % 5),
    cid: bytes16(rand),
  }));
  // One identifier naming three records, straddling row groups when sorted.
  const shared = bytes16(rand);
  for (let i = 0; i < 3; i++) rows.push({ key: shared, scheme: 1, cid: bytes16(rand) });

  it("finds every key, reading only its row group", async () => {
    const buffer = writeIndexFile(rows, 500);
    const { file, read } = countingFile(buffer);
    const metadata = await readIndexFooter(file);
    assert.equal(metadata.row_groups.length, Math.ceil(rows.length / 500));
    const footerBytes = read();
    assert.ok(footerBytes <= 16_384, "the footer fetch reads only the file's end");
    for (const row of rows.slice(0, 50)) {
      const found = await lookupIndex(file, metadata, row.key);
      assert.ok(found.some((f) => compareBytes(f.cid, row.cid) === 0 && f.scheme === row.scheme));
    }
    // Each lookup reads about one row group, far less than the file.
    assert.ok((read() - footerBytes) / 50 < buffer.byteLength / 4);
  });

  it("returns every record of a shared identifier and nothing for a missing one", async () => {
    const buffer = writeIndexFile(rows, 500);
    const { file } = countingFile(buffer);
    const metadata = await readIndexFooter(file);
    assert.equal((await lookupIndex(file, metadata, shared)).length, 3);
    assert.deepEqual(await lookupIndex(file, metadata, new Uint8Array(16).fill(0)), []);
    const covering = coveringRowGroups(metadata, new Uint8Array(16).fill(255));
    assert.ok(covering.length <= 1);
  });

  it("answers a prefix with exactly the rows under it", async () => {
    // Crowd a few prefixes so each spans row groups, as a dense shard would.
    const crowded = [0x12345, 0x12346, 0xfffff, 0];
    const dense: IndexRow[] = [...rows];
    for (const prefix of crowded) {
      for (let i = 0; i < 700; i++) {
        const key = bytes16(rand);
        key[0] = prefix >>> 12;
        key[1] = (prefix >>> 4) & 0xff;
        key[2] = ((prefix & 0xf) << 4) | ((key[2] ?? 0) & 0x0f);
        dense.push({ key, scheme: 1, cid: bytes16(rand) });
      }
    }
    const { file } = countingFile(writeIndexFile(dense, 500));
    const metadata = await readIndexFooter(file);
    for (const prefix of [...crowded, ...dense.slice(0, 20).map((r) => keyPrefix(r.key))]) {
      // Oracle: a plain filter over every row.
      const expected = dense.filter((r) => keyPrefix(r.key) === prefix).length;
      const found = await lookupPrefix(file, metadata, prefix);
      assert.equal(found.length, expected, `prefix ${prefix.toString(16)}`);
      assert.ok(found.every((r) => keyPrefix(r.key) === prefix));
    }
    await assert.rejects(lookupPrefix(file, metadata, PREFIX_COUNT), RangeError);
    await assert.rejects(lookupPrefix(file, metadata, -1), RangeError);
    assert.equal(prefixShard(0xfffff), 4095);
    assert.equal(prefixShard(0x12345), 0x123);
  });

  it("refuses keys and ids that are not 16 bytes", () => {
    assert.throws(
      () => writeIndexFile([{ key: new Uint8Array(15), scheme: 1, cid: new Uint8Array(16) }]),
      RangeError,
    );
    assert.throws(
      () => writeIndexFile([{ key: new Uint8Array(16), scheme: 1, cid: new Uint8Array(17) }]),
      RangeError,
    );
  });
});
