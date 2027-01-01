/** The score ceiling must preserve the exact first page, ties and title refills. */
import assert from "node:assert/strict";
import { it } from "vitest";
import {
  BOOK_READS,
  BOOK_WEIGHING,
  foundBooks,
  weighRows,
  type RowSet,
  type WordLists,
} from "./search.ts";
import { rowBytes, writePostings, writeSearchRow } from "./search-files.ts";
import { DIMS, REVISION, vectorOf } from "./test-support/search-set.ts";

/** An immutable ranked shard. Odd rows separate the 32 word candidates. */
async function replay(
  prefix: "strong" | "tied" | "duplicates" | "refill" | "adjacent",
  optimized: boolean,
  vector = true,
  tombstone = false,
  wanted = 10,
) {
  const size = rowBytes(DIMS);
  const reads: number[] = [];
  const sample = new Int8Array(2 * DIMS);
  sample[0] = 1;
  sample[DIMS] = -1;
  const set: RowSet = {
    routed: true,
    titles: "ranked",
    manifest: { works: 96, revision: REVISION, dims: DIMS },
    centers: async () => ({
      starts: new Uint32Array(0),
      centers: new Int8Array(0),
      centerUnits: new Float32Array(0),
      // A small spread lets a later vector reach full semantic strength.
      sample,
      sampleUnits: new Float32Array([0.01, 0.01]),
    }),
    ...(tombstone ? { gone: async () => () => false } : {}),
    read: async (file, offset, length) => {
      assert.equal(file, "works");
      const out = new Uint8Array(length);
      for (let at = 0; at < length; at += size) {
        const row = (offset + at) / size;
        reads.push(row);
        const id = new Uint8Array(16);
        id[0] = row;
        const embedding = new Int8Array(DIMS);
        if (row >= 36) embedding[0] = 127;
        const same =
          (prefix === "duplicates" && row < 36) || (prefix === "refill" && row >= 64 && row < 80);
        writeSearchRow(
          { id, vector: embedding, title: same ? "Copy" : "Work " + row, authors: [] },
          out.subarray(at, at + size),
        );
      }
      return out;
    },
  };
  const list = (rows: number[], share: number, weight: (row: number) => number) => ({
    list: Uint8Array.from(writePostings(rows.map((row) => ({ row, weight: weight(row) })))),
    share,
    least: 0,
    coverage: 0,
  });
  const posts: WordLists = [
    list(
      Array.from({ length: 32 }, (_, i) => (prefix === "adjacent" ? i : i * 2)),
      1,
      (row) => (row >= 36 ? 85 : prefix === "tied" ? 170 : 240),
    ),
    ...(prefix === "refill"
      ? [
          list(
            Array.from({ length: 12 }, (_, i) => 64 + 2 * i),
            8,
            () => 255,
          ),
        ]
      : []),
  ];
  // A copy of the scorer is numerically identical but does not opt into
  // the routed book shortcut. Both versions read the same source data.
  const result = await weighRows(
    "example",
    wanted,
    Promise.resolve(vector ? { revision: REVISION, vector: vectorOf({ 0: 1 }) } : undefined),
    [set],
    BOOK_READS,
    optimized ? BOOK_WEIGHING : { ...BOOK_WEIGHING },
    Promise.resolve([posts]),
  );
  return { reads, page: foundBooks(result.candidates, wanted, result.meaning) };
}

it("skips only a strictly weaker suffix and always honors ties, copies and replacement titles", async () => {
  for (const kind of ["strong", "tied", "duplicates", "refill", "adjacent"] as const) {
    const ordinary = await replay(kind, false);
    const staged = await replay(kind, true);
    assert.deepEqual(staged.page, ordinary.page, kind);
    assert.equal(staged.page.books.length, 10);
    if (kind === "strong") {
      assert.equal(ordinary.reads.length, 32);
      assert.equal(staged.reads.length, 18);
    } else {
      // Priority slots can be fetched first. Every needed address must still be visited once.
      assert.deepEqual(
        staged.reads.toSorted((a, b) => a - b),
        ordinary.reads.toSorted((a, b) => a - b),
        kind,
      );
      if (kind === "refill") assert.ok(staged.reads.includes(80));
    }
  }
});
it("retains full reads for lexical fallback, tombstones and longer pages", async () => {
  for (const [vector, tombstone, wanted] of [
    [false, false, 10],
    [true, true, 10],
    [true, false, 25],
  ] as const) {
    const expected = await replay("strong", false, vector, tombstone, wanted);
    assert.deepEqual(await replay("strong", true, vector, tombstone, wanted), expected);
  }
});
