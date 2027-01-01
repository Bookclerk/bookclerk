/** Check immutable posting ranges directly, including cache reuse and page boundaries. */
import assert from "node:assert/strict";
import { it } from "vitest";
import {
  DISPLAY,
  ENTRY,
  FIELD_MAP,
  FieldMaps,
  fieldRoot,
  parseFields,
  searchFields,
  type PostingPages,
} from "./field-search.ts";
import type { RangeReader } from "./search.ts";

/** Six adjacent ten-row bitmap blocks, one sparse list and one contiguous span. */
async function fixture({ ids = [1, 11, 21, 31, 41, 51], split = 6, small = -1, last = 59 } = {}) {
  const root = fieldRoot("show", "fixture");
  const files = new Map<string, Uint8Array>();
  const sizes = new Uint8Array(FIELD_MAP);
  const map = new DataView(sizes.buffer);
  map.setUint32(FIELD_MAP - 4, 60);
  files.set(root + "sizes.bin", sizes);
  const rows = new Uint8Array(60 * DISPLAY);
  const encoder = new TextEncoder();
  for (let i = 0; i < 60; i++)
    rows.set(encoder.encode(JSON.stringify([String(i + 1), "Show " + i])), DISPLAY * i);
  files.set(root + "rows-0.bin", rows);
  const query = parseFields(
    JSON.stringify({ collection: "show", fields: { host: "Alice", genre: "news", year: 2025 } }),
  );
  assert.ok(query);
  const broad: string[] = [];
  for (const [i, term] of query.terms.entries()) {
    const key = new Uint8Array(await crypto.subtle.digest("SHA-256", encoder.encode(term)));
    const index = new DataView(key.buffer).getUint16(0);
    const path = root + (index >>> 4).toString(16).padStart(3, "0");
    const directory = new Uint8Array(ENTRY * (i === 1 ? 6 : i === 2 ? 2 : 1));
    files.set(path + ".idx", directory);
    map.setUint32(index * 12 + 4, directory.length);
    map.setUint32(index * 12 + 8, directory.length);
    const entry = (
      n: number,
      first: number,
      last: number,
      offset: number,
      length: number,
      size: number,
      part = 0,
      cardinality = 0,
    ) => {
      const at = ENTRY * n;
      directory.set(key.subarray(0, 16), at);
      const view = new DataView(directory.buffer, at, ENTRY);
      view.setUint32(16, first);
      view.setUint32(20, last);
      view.setUint32(24, part);
      view.setUint32(28, offset);
      view.setUint16(32, cardinality);
      view.setUint16(34, length);
      view.setUint32(36, size);
    };
    if (i === 0) {
      const data = new Uint8Array(ids.length * 4);
      ids.forEach((id, j) => new DataView(data.buffer).setUint32(j * 4, id));
      entry(0, ids[0]!, ids.at(-1)!, 0, data.length, data.length);
      files.set(path + "-0.bin", data);
    } else if (i === 1) {
      const data = new Uint8Array(6 * 4);
      for (let j = 0; j < 6; j++) {
        // Omit row 8 in each group. A smaller block can take over as the shortest.
        new DataView(data.buffer).setUint32(j * 4, j === small ? 0x203 : 0x2ff, true);
        const part = Number(j >= split);
        entry(
          j,
          j * 10,
          j * 10 + 9,
          4 * (j - part * split),
          4,
          4 * (part ? 6 - split : split),
          part,
          j === small ? 3 : 9,
        );
      }
      broad.push(path + "-0.bin", path + "-1.bin");
      files.set(broad[0]!, data.subarray(0, 4 * split));
      files.set(broad[1]!, data.subarray(4 * split));
    } else {
      // The span costs no reads. The bitmap that follows spans several rounds.
      entry(0, 0, 9, 0, 10 * 4, 0);
      const data = new Uint8Array(4 * Math.ceil((last - 9) / 32));
      for (let row = 0; row <= last - 10; row++)
        data[row >>> 3] = data[row >>> 3]! | (1 << (row & 7));
      data[0] = data[0]! & ~4;
      entry(1, 10, last, 0, data.length, data.length, 0, last - 10);
      files.set(path + "-0.bin", data);
    }
  }
  const calls: number[][] = [];
  const read: RangeReader = async (path, offset, length, size) => {
    const bytes = files.get(path);
    assert.ok(bytes);
    assert.equal(bytes.length, size);
    assert.ok(offset >= 0 && offset + length <= bytes.length);
    if (broad.includes(path)) calls.push([broad.indexOf(path), offset, length]);
    return bytes.slice(offset, offset + length);
  };
  const loaded: PostingPages = new Map();
  const maps = new FieldMaps();
  const page = async (limit = 10, cursor?: string, reader = read) => {
    const result = await searchFields(
      { ...query, limit, cursor },
      "fixture",
      reader,
      maps,
      undefined,
      loaded,
    );
    assert.ok(result);
    return { ids: result.results.map(({ id }) => Number(id) - 1), next: result.next };
  };
  return { page, calls, read, broad };
}

it("reads only necessary consecutive blocks and preserves the four-round cursor", async () => {
  const { page, calls } = await fixture();
  const first = await page();
  assert.deepEqual(first, { ids: [1, 11, 21, 31], next: "fixture:41" });
  assert.deepEqual(calls, [
    [0, 0, 4],
    [0, 4, 12],
  ]);
  assert.deepEqual(await page(3, "fixture:11"), { ids: [11, 21, 31], next: "fixture:32" });
  assert.equal(calls.length, 2);
  assert.deepEqual(await page(10, "fixture:41"), { ids: [41, 51], next: null });
  assert.deepEqual(calls.slice(2), [
    [0, 16, 4],
    [0, 20, 4],
  ]);
});

it("stops at a possible full page and skips already loaded slices", async () => {
  const short = await fixture();
  assert.deepEqual(await short.page(2), { ids: [1, 11], next: "fixture:12" });
  assert.deepEqual(short.calls, [
    [0, 0, 4],
    [0, 4, 4],
  ]);
  const { page, calls } = await fixture();
  assert.deepEqual(await page(1, "fixture:21"), { ids: [21], next: "fixture:22" });
  assert.deepEqual(await page(), { ids: [1, 11, 21, 31], next: "fixture:41" });
  assert.deepEqual(calls, [
    [0, 8, 4],
    [0, 0, 4],
    [0, 4, 4],
    [0, 12, 4],
  ]);
});

it("never bridges skipped ranges or other objects and checks membership in every block", async () => {
  const skipped = await fixture({ ids: [1, 18, 31, 41, 51] });
  assert.deepEqual(await skipped.page(), { ids: [1, 31, 41], next: "fixture:51" });
  assert.deepEqual(skipped.calls, [
    [0, 0, 4],
    [0, 4, 4],
    [0, 12, 8],
  ]);
  const split = await fixture({ split: 2 });
  assert.deepEqual(await split.page(), { ids: [1, 11, 21, 31], next: "fixture:41" });
  assert.deepEqual(split.calls, [
    [0, 0, 4],
    [0, 4, 4],
    [1, 0, 8],
  ]);
});

it("stops planning when the shortest posting switches or the remaining ranges are disjoint", async () => {
  const shifted = await fixture({ small: 1 });
  assert.deepEqual(await shifted.page(), { ids: [1, 11, 21, 31], next: "fixture:41" });
  assert.deepEqual(shifted.calls, [
    [0, 0, 4],
    [0, 4, 4],
    [0, 8, 4],
    [0, 12, 4],
  ]);
  const bounded = await fixture({ last: 19 });
  assert.deepEqual(await bounded.page(), { ids: [1, 11], next: null });
  assert.deepEqual(bounded.calls, [
    [0, 0, 4],
    [0, 4, 4],
  ]);
});

it("rejects malformed batches and validates each bitmap independently", async () => {
  for (const damaged of ["short", "long", "second"]) {
    const { page, read, broad } = await fixture();
    await assert.rejects(
      page(10, undefined, async (path, o, n, size) => {
        const bytes = await read(path, o, n, size);
        if (!broad.includes(path) || n === 4) return bytes;
        if (damaged === "short") return bytes.subarray(1);
        if (damaged === "long") return new Uint8Array([...bytes, 0]);
        bytes[4] = 0;
        return bytes;
      }),
      damaged === "second" ? /bitmap contents/ : /short posting/,
    );
  }
});
