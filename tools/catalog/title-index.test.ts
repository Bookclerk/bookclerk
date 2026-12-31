/** Failure and retry behavior for immutable prefix reads. */
import assert from "node:assert/strict";
import { it } from "vitest";
import {
  DIRECTORY,
  TITLE_MAP_BYTES,
  TitleMapCache,
  readTitles,
  titleObject,
  titleRange,
} from "./title-index.ts";

it("does not cache a short map or read an invalid or unpopulated shard", async () => {
  const maps = new TitleMapCache();
  const empty = new Uint8Array(TITLE_MAP_BYTES);
  let reads = 0;
  const lookup = (prefix: string) =>
    readTitles(
      "root",
      prefix,
      "gen",
      async () => {
        reads++;
        return reads === 1 ? empty.slice(1) : empty;
      },
      maps,
    );
  assert.equal(await lookup("abcde0"), undefined);
  assert.equal(reads, 0);
  assert.equal(await lookup("abcde"), undefined);
  assert.equal(await lookup("abcde"), undefined);
  assert.equal(await lookup("fffff"), undefined);
  assert.equal(reads, 2);
  assert.equal(titleObject(empty, 4096), undefined);
  assert.equal(titleRange(new Uint8Array(DIRECTORY), 256), undefined);
});

it("falls back on unavailable, truncated and correctly hashed but mismatched pages", async () => {
  const page = new TextEncoder().encode(
    JSON.stringify({ generation: "v2", rows: { "11111": [] }, titles: [] }),
  );
  const directory = new Uint8Array(DIRECTORY);
  const view = new DataView(directory.buffer);
  view.setUint32(0, DIRECTORY);
  view.setUint32(4, page.length);
  directory.set(new Uint8Array(await crypto.subtle.digest("SHA-256", page)), 8);
  for (const mode of ["unavailable", "truncated", "mismatch"]) {
    let reads = 0;
    const result = await readTitles("root", "00000", "gen", async (_path, offset, length) => {
      reads++;
      if (length === TITLE_MAP_BYTES) return new Uint8Array(length).fill(1);
      if (offset === 0) return directory;
      if (mode === "unavailable") throw new Error("B2 unavailable");
      return mode === "truncated" ? page.slice(1) : page;
    });
    assert.equal(reads, 3);
    assert.equal(result, undefined);
  }
});
