/** Replay and mutate filter bodies and check all storage bounds independently. */
import assert from "node:assert/strict";
import { it } from "vitest";
import {
  parseFields,
  fieldBlock,
  bitmapPosting,
  displayRow,
  DISPLAY,
  ENTRY,
  FIELD_MAP,
  PUBLIC_FIELDS,
  COLLECTIONS,
  searchFields,
} from "./field-search.ts";
import { parseUpdate, changedHits, MAX_UPDATE } from "./field-updates.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

it("limits public fields and block reads even with damaged inputs", async () => {
  const corpus = seeds("field_search");
  for (let i = 0; i < 2000; i++) {
    const random = rng(i);
    const input =
      corpus[i]?.[1] ??
      mutate(random, choose(random, corpus)[1], [
        "edition",
        "work",
        "publisher",
        "token",
        "null",
        "\u0000",
        "__proto__",
        "../",
        "1",
        "20",
      ]);
    const query = parseFields(input);
    if (i < corpus.length) assert.equal(!!query, corpus[i]?.[0].startsWith("valid"));
    if (query) {
      const parsed = JSON.parse(input);
      assert.ok(COLLECTIONS.includes(parsed.collection));
      assert.deepEqual(Object.keys(parsed.fields), query.names);
      assert.ok(query.names.length > 0 && query.names.length <= 6);
      assert.ok(
        query.names.every(
          (n) =>
            PUBLIC_FIELDS.some((f) => f === n) &&
            ["string", "boolean", "number"].includes(typeof parsed.fields[n]),
        ),
      );
      assert.ok(query.terms.length >= 1 && query.terms.length <= 12);
      assert.ok(query.terms.every((t) => query.names.includes(t.split("\0")[0] ?? "")));
      assert.ok(query.limit > 0 && query.limit <= 20 && Number.isInteger(query.limit));
    }
    const row = new Uint8Array(DISPLAY);
    const text = mutate(random, '["123","Title"]', ["9", "../", "secret", "]", "42"]);
    row.set(new TextEncoder().encode(text).subarray(0, DISPLAY));
    const item = displayRow(row, "show");
    if (item) {
      assert.match(item.id, /^[1-9][0-9]*$/);
      assert.equal(typeof item.title, "string");
      assert.deepEqual(Object.keys(item), ["id", "title"]);
    }
    const bytes = new Uint8Array(ENTRY);
    const view = new DataView(bytes.buffer);
    const first = Math.floor(random() * 10),
      last = first + Math.floor(random() * 10000);
    const values = [
      first,
      last,
      Math.floor(random() * 80000),
      4 * Math.floor(random() * 1000),
      4 * Math.floor(random() * 6000),
      Math.floor(random() * 25000),
    ];
    values.forEach((n, j) => view.setUint32(16 + j * 4, n));
    const block = fieldBlock(bytes, 0, 9500);
    if (block) {
      if (!block.size) {
        assert.equal(block.offset, 0);
        assert.equal(block.length / 4, block.last - block.first + 1);
      } else assert.ok(block.offset + block.length <= block.size && block.size <= 2 ** 24);
      assert.ok(block.length > 0 && block.length <= 16384 && block.length % 4 === 0);
      assert.ok(block.first <= block.last && block.last < 9500 && block.part < 65536);
    }
  }
  const q = parseFields(corpus.find(([name]) => name === "valid.json")![1]);
  assert.ok(q);
  let reads = 0;
  await assert.rejects(
    searchFields(q, "test", async (path, offset, length) => {
      reads++;
      assert.equal(path, "fields/v1/edition/test/sizes.bin");
      assert.equal(offset, 0);
      assert.equal(length, FIELD_MAP);
      return new Uint8Array(FIELD_MAP).fill(255);
    }),
  );
  assert.equal(reads, 1);
});

it("checks update lengths, deletion markers, duplicate IDs and digest lookup", () => {
  const corpus = seeds("field_updates");
  const key = new Uint8Array(16);
  for (let i = 0; i < 1000; i++) {
    const random = rng(i);
    const text =
      i < corpus.length
        ? corpus[i]![1]
        : i % 2
          ? mutate(random, choose(random, corpus)[1], ["0", "001", "..", "1", "]"])
          : '["7","ok"]';
    const count = i % 4;
    const bytes = new Uint8Array(DISPLAY + 4 + count * 16);
    bytes.set(new TextEncoder().encode(text).subarray(0, DISPLAY));
    const view = new DataView(bytes.buffer);
    view.setUint32(DISPLAY, count);
    if (i % 3 === 0 && count) bytes.fill(1, DISPLAY + 4);
    let rows;
    try {
      rows = parseUpdate(bytes, "show");
    } catch (error) {
      assert.match(String(error), /bad update display/);
      assert.equal(displayRow(bytes.subarray(0, DISPLAY), "show"), undefined);
      continue;
    }
    assert.equal(rows.size, 1);
    const matches = changedHits(rows, [key], 0, 1);
    assert.equal(matches.results.length, count && i % 3 !== 0 ? 1 : 0);
    assert.throws(() => parseUpdate(bytes.subarray(0, -1), "show"));
    const duplicate = new Uint8Array(bytes.length * 2);
    duplicate.set(bytes);
    duplicate.set(bytes, bytes.length);
    assert.throws(() => parseUpdate(duplicate, "show"));
    view.setUint32(DISPLAY, 0xffffffff);
    assert.throws(() => parseUpdate(bytes, "show"));
  }
  assert.throws(() => parseUpdate(new Uint8Array(MAX_UPDATE + 1), "show"));
});

it("checks bitmap bounds, padding, counts and membership against individual ordinals", () => {
  const corpus = seeds("field_bitmap");
  for (let i = 0; i < 512; i++) {
    const random = rng(i);
    const width = 33 + Math.floor(random() * 240);
    const ids: number[] =
      i < corpus.length
        ? JSON.parse(corpus[i]![1])
        : Array.from({ length: width }, (_, n) => n).filter(
            (n) => n === 0 || n === width - 1 || random() < 0.45,
          );
    const last = ids.at(-1)!;
    const bytes = new Uint8Array(Math.ceil((last + 1) / 32) * 4);
    const first = 0xffffffff - 512;
    for (const id of ids) bytes[Math.floor(id / 8)] = bytes[Math.floor(id / 8)]! + 2 ** (id % 8);
    const page = bitmapPosting(bytes, first, first + last, ids.length);
    assert.deepEqual(
      [...page.rows()],
      ids.map((n) => first + n),
    );
    const expected = new Set(ids);
    for (let n = -1; n <= last + 1; n++) assert.equal(page.has(first + n), expected.has(n));
    assert.throws(() => bitmapPosting(bytes, first, first + last, ids.length + 1));
    assert.throws(() => bitmapPosting(bytes.subarray(1), first, first + last, ids.length));
    const bit = Math.floor(random() * bytes.length * 8);
    bytes[bit >>> 3] = bytes[bit >>> 3]! ^ (1 << (bit & 7));
    assert.throws(() => bitmapPosting(bytes, first, first + last, ids.length));
  }
});

it("reads narrow slices only when the entire posting key is covered", async () => {
  const query = parseFields('{"collection":"show","fields":{"host":"Anne"},"limit":3}')!;
  const key = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(query.terms[0])),
  );
  const index = key[0]! * 256 + key[1]!;
  const sizes = new Uint8Array(FIELD_MAP);
  const map = new DataView(sizes.buffer);
  const total = 4096;
  const dir = new Uint8Array(ENTRY * total);
  const view = new DataView(dir.buffer);
  const extra = 2 * ENTRY;
  map.setUint32(FIELD_MAP - 4, total);
  map.setUint32(index * 12, extra);
  map.setUint32(index * 12 + 4, dir.length);
  map.setUint32(index * 12 + 8, dir.length + extra);
  for (let trial = 0; trial < 100; trial++) {
    const random = rng(trial);
    const predicted = Math.floor((key[2]! * 256 + key[3]!) / 16);
    const first = trial === 0 ? predicted : Math.floor(random() * total);
    const count =
      trial === 0 ? 1 : trial % 4 === 0 ? 0 : Math.min(total - first, Math.floor(random() * 1200));
    for (let i = 0; i < total; i++) {
      const pos = i * ENTRY;
      dir.fill(i < first ? 0 : 255, pos, pos + 16);
      dir.set(key.subarray(0, 2), pos);
      if (first <= i && i < first + count) dir.set(key.subarray(0, 16), pos);
      view.setUint32(pos + 16, i);
      view.setUint32(pos + 20, i);
      view.setUint16(pos + 34, 4);
    }
    const reads: number[] = [];
    const result = await searchFields(query, "test", async (path, offset, length) => {
      if (path.endsWith("sizes.bin")) return sizes;
      if (path.endsWith(".idx")) {
        assert.ok(offset >= extra && offset + length <= dir.length + extra);
        assert.equal((offset - extra) % ENTRY, 0);
        assert.equal(length % ENTRY, 0);
        reads.push(length);
        return dir.subarray(offset - extra, offset - extra + length);
      }
      assert.ok(path.endsWith("rows-0.bin"));
      const rows = new Uint8Array(length);
      for (let i = 0; i < length; i += DISPLAY) {
        const id = String(1 + (offset + i) / DISPLAY);
        rows.set(new TextEncoder().encode(JSON.stringify([id, "Show"])), i);
      }
      return rows;
    });
    const expected = Array.from({ length: Math.min(count, 3) }, (_, i) => String(first + i + 1));
    assert.deepEqual(
      result?.results.map((item) => item.id),
      expected,
    );
    assert.ok(reads.length <= 2);
    if (!trial) assert.deepEqual(reads, [20 * 1024]);
    if (count > 512) assert.equal(reads.at(-1), dir.length);
  }
});
