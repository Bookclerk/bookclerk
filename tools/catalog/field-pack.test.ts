/** Exercise the offline B2 builder and the Worker reader over the same bytes. */
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  FieldBatches,
  batchFields,
  GROUPS,
  checkpoint,
  groupStamp,
  unpackRun,
  splitRun,
} from "./scripts/field-batches.ts";
import { FieldMaps } from "./field-search.ts";
import { unifiedSearch } from "./unified-search.ts";
import { seeds, rng } from "./test-support/fuzz.ts";
import { it } from "vitest";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { FieldDocument, recordDocument, episodeDocument } from "./scripts/field-documents.ts";
import { buildFields, updateFields } from "./scripts/field-pack.ts";
import { parseFields, searchFields, BLOCK, type Collection } from "./field-search.ts";
import { openLibraryEditionId, formatId } from "./ids.ts";
/** Construct a request just as a library client does. */
function query(
  collection: Collection,
  fields: Record<string, string>,
  limit = 10,
  cursor?: string,
) {
  const parsed = parseFields(JSON.stringify({ collection, fields, limit, cursor }));
  assert.ok(parsed);
  return parsed;
}

it("intersects fields and serves only a minimal authenticated JSON response", async () => {
  const files = new Map<string, Uint8Array>();
  const bucket = memoryBucket(files);
  const documents = await Promise.all(
    [1, 2, 3].map(async (i) =>
      recordDocument(
        {
          type: "edition",
          id: formatId(await openLibraryEditionId("OL" + i + "M")),
          data: {
            title: "Edition " + i,
            authors: [],
            series: [],
            inSeries: [{ name: "The Archive", position: "3.5" }],
            languages: ["eng"],
            covers: [],
            identifiers: [["isbn13", "978000000000" + i]],
            published: i === 2 ? "1991" : "1994",
            publishers: ["Éditions Soleil"],
            media: "audio",
            recording: { seconds: 123, narrators: [{ id: "P", name: "A. Smith" }] },
          },
        },
        { authors: ["Ann Lee"] },
      ),
    ),
  );
  const stats = await buildFields(bucket, "edition", "e1", documents);
  assert.equal(stats.count, 3);
  assert.ok([...files.keys()].every((key) => key.startsWith("fields/v1/edition/e1/")));
  await assert.rejects(buildFields(bucket, "edition", "e1", documents), /already in use/);
  const fields = {
    publisher: "editions soleil",
    year: "1994",
    narrator: "smith",
    language: "eng",
    position: "3.5",
  };
  const search = (q: ReturnType<typeof query>) => searchFields(q, "e1", memoryRanges(files));
  const a = await search(query("edition", fields, 1));
  assert.equal(a?.results[0]?.title, "Edition 1");
  assert.ok(a?.next);
  const b = await search(query("edition", fields, 1, a.next));
  assert.equal(b?.results[0]?.title, "Edition 3");
  assert.equal(b?.next, null);
  assert.equal(await search(query("edition", fields, 1, "other:1")), undefined);
  assert.equal(
    (await search(query("edition", { identifier: "978-0-00000000-2" })))?.results[0]?.title,
    "Edition 2",
  );
  assert.equal(
    (await search(query("edition", { author: "Ann Lee", series: "Archive" })))?.results.length,
    3,
  );
  assert.deepEqual((await search(query("edition", { author: "no such author" })))?.results, []);
  files.delete("fields/v1/edition/e1/rows-0.bin");
  await assert.rejects(search(query("edition", fields, 1)));
});

it("searches public episode credits and notes without indexing transcript text or addresses", async () => {
  const doc = episodeDocument(7, {
    id: "0000000000000001",
    title: "Whales",
    notes: "Deep ocean",
    guid: "private URL",
    kind: "full",
    explicit: false,
    tags: {
      people: [{ name: "Maya", role: "guest", group: "cast" }],
      transcripts: [{ type: "text/vtt", page: "https://example.org/private" }],
    },
  });
  assert.ok([...doc.keys].every((k) => !k.includes("private")));
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "episode", "p1", [doc]);
  const result = await searchFields(
    query("episode", { notes: "ocean", guest: "maya", transcript: "true" }),
    "p1",
    memoryRanges(files),
  );
  assert.deepEqual(result?.results, [{ show: 7, id: "0000000000000001", title: "Whales" }]);
});

it("seeks across common blocks and resumes without duplicates", async () => {
  const files = new Map<string, Uint8Array>();
  const docs = Array.from({ length: BLOCK + 5 }, (_, i) => {
    const d = new FieldDocument("show", String(i + 1), "Show " + i);
    d.add("genre", "news");
    if (i >= BLOCK - 1) d.add("language", "fr");
    return d;
  });
  await buildFields(memoryBucket(files), "show", "test", docs);
  const fields = { genre: "news", language: "fr" };
  const first = await searchFields(query("show", fields, 2), "test", memoryRanges(files));
  assert.ok(first?.next);
  const rest = await searchFields(
    query("show", fields, 10, first.next),
    "test",
    memoryRanges(files),
  );
  assert.deepEqual(
    [...first.results, ...(rest?.results ?? [])].map((hit) => hit.id),
    docs.slice(-6).map((doc) => doc.id),
  );
});

it("spills sparse postings across chunks and serves dense spans from the directory", async () => {
  const files = new Map<string, Uint8Array>();
  function* shows() {
    for (let i = 1; i <= 28000; i++) {
      const d = new FieldDocument("show", String(i), "show " + i);
      d.add("genre", "news");
      if (i % 2 === 0) d.add("host", "Alice");
      if ([1, 20482, 24592, 27998].includes(i)) d.add("year", 2003);
      yield d;
    }
  }
  await buildFields(memoryBucket(files), "show", "batch", shows());
  const paths: string[] = [];
  const read = memoryRanges(files);
  const page = await searchFields(
    query("show", { genre: "news" }, 2, "batch:16383"),
    "batch",
    async (key, ...args) => {
      paths.push(key);
      return read(key, ...args);
    },
  );
  assert.deepEqual(
    page?.results.map((item) => item.title),
    ["show 16384", "show 16385"],
  );
  assert.equal(paths.length, 4);
  const sparse = await searchFields(
    query("show", { genre: "news", host: "Alice" }, 2, "batch:26213"),
    "batch",
    read,
  );
  assert.deepEqual(
    sparse?.results.map((item) => item.id),
    ["26214", "26216"],
  );
  // The first rare row misses. The next is more than four common blocks away.
  const fields = { genre: "news", host: "Alice", year: "2003" };
  const left = await searchFields(query("show", fields, 2), "batch", read);
  assert.deepEqual(
    left?.results.map((item) => item.id),
    ["20482", "24592"],
  );
  assert.ok(left?.next);
  const right = await searchFields(query("show", fields, 2, left.next), "batch", read);
  assert.deepEqual(
    right?.results.map((item) => item.id),
    ["27998"],
  );
  assert.equal(right?.next, null);
});
it("matches explicitly disclosed generation flags without assuming undisclosed values", async () => {
  const files = new Map<string, Uint8Array>();
  const shows = [true, false, undefined].map((generated, i) => {
    const doc = new FieldDocument("show", String(i + 1), "Show " + i);
    doc.add("title", doc.title);
    if (generated !== undefined) doc.tags({ generated });
    return doc;
  });
  await buildFields(memoryBucket(files), "show", "disclosed", shows);
  for (const generated of [true, false]) {
    const parsed = parseFields(JSON.stringify({ collection: "show", fields: { generated } }));
    assert.ok(parsed);
    assert.deepEqual(parsed, query("show", { generated: String(generated) }));
    const hits = await searchFields(parsed, "disclosed", memoryRanges(files));
    assert.deepEqual(
      hits?.results.map((row) => row.id),
      [generated ? "1" : "2"],
    );
  }
  for (const generated of ["yes", 1, null])
    assert.equal(
      parseFields(JSON.stringify({ collection: "show", fields: { generated } })),
      undefined,
    );
});

it("keeps transcript filters boolean and normalizes equivalent ISBNs", () => {
  assert.equal(
    parseFields(JSON.stringify({ collection: "episode", fields: { transcript: "a phrase" } })),
    undefined,
  );
  assert.deepEqual(
    query("edition", { isbn: "0-451-52338-5" }).terms,
    query("edition", { isbn: "9780451523389" }).terms,
  );
});

it("merges corrections, removes obsolete matches and pins pagination to one release", async () => {
  const files = new Map<string, Uint8Array>();
  const bucket = memoryBucket(files);
  const doc = (id: string, genre: string) => {
    const d = new FieldDocument("show", id, "Label " + id);
    d.add("genre", genre);
    d.add("title", "Label " + id);
    return d;
  };
  await buildFields(
    bucket,
    "show",
    "original",
    ["1", "2", "3"].map((id) => doc(id, "old")),
  );
  const before = new Map(files);
  const first = await updateFields(bucket, "show", "original", "one", [
    doc("1", "new"),
    "2",
    doc("4", "new"),
  ]);
  const second = await updateFields(
    bucket,
    "show",
    "original",
    "two",
    [doc("4", "later"), doc("5", "new")],
    "one",
  );
  assert.equal(files.size, before.size + 2);
  for (const [key, value] of before) assert.equal(files.get(key), value);
  const read = memoryRanges(files);
  const old = query("show", { genre: "old" });
  assert.deepEqual(
    (await searchFields(old, second, read))?.results.map((r) => r.id),
    ["3"],
  );
  assert.deepEqual(
    (await searchFields(old, "original", read))?.results.map((r) => r.id),
    ["1", "2", "3"],
  );
  const page = await searchFields(query("show", { genre: "new" }, 1), second, read);
  assert.equal(page?.results[0]?.id, "1");
  assert.ok(page?.next);
  const next = query("show", { genre: "new" }, 10, page.next);
  assert.equal(await searchFields(next, first, read), undefined);
  assert.deepEqual(
    (await searchFields(next, second, read))?.results.map((r) => r.id),
    ["5"],
  );
  assert.deepEqual(
    (await searchFields(query("show", { title: "Label" }), second, read))?.results.map((r) => r.id),
    ["1", "4", "5", "3"],
  );
  await assert.rejects(updateFields(bucket, "show", "original", "two", ["1"]));
  await assert.rejects(updateFields(bucket, "show", "original", "three", ["1"], "missing"));
  await assert.rejects(searchFields(old, { ...second, update: "missing" }, read));
  await assert.rejects(searchFields(old, { ...second, bytes: second.bytes - 1 }, read));
});

it("uses spans, dense bitmaps and sparse lists together without returning gap rows", async () => {
  const files = new Map<string, Uint8Array>();
  const docs = Array.from({ length: 1024 }, (_, i) => {
    const d = new FieldDocument("show", String(i + 1), "Show " + i);
    d.add("genre", "science");
    if (i % 2 === 0) d.add("host", "Anne");
    if (i === 0 || i === 2 || i === 10 || i === 999) d.add("author", "Lee");
    return d;
  });
  await buildFields(memoryBucket(files), "show", "mixed", docs);
  const read = memoryRanges(files);
  const sizes: number[] = [],
    labels: number[] = [];
  const found = await searchFields(
    query("show", { genre: "science", host: "Anne", author: "Lee" }),
    "mixed",
    async (path, offset, length, size) => {
      if (path.includes("rows-")) labels.push(length);
      else if (path.endsWith(".bin") && !path.endsWith("sizes.bin")) sizes.push(length);
      return read(path, offset, length, size);
    },
  );
  assert.deepEqual(
    found?.results.map((r) => r.id),
    ["1", "3", "11"],
  );
  assert.deepEqual(
    sizes.sort((a, b) => a - b),
    [16, 128],
  );
  assert.deepEqual(labels, [3 * 256, 256]);
});

it("intersects adjacent unspaced character pairs with independently normalized words", async () => {
  const files = new Map<string, Uint8Array>();
  const docs = ["東京旅行 with Alice", "東京散歩 with Alice", "東京旅行 with Bob"].map(
    (title, i) => {
      const doc = new FieldDocument("show", String(i + 1), title);
      doc.add("title", title);
      return doc;
    },
  );
  await buildFields(memoryBucket(files), "show", "mixed-language", docs);
  const request = query("show", { title: "東京旅 ALICE" });
  assert.ok(request.terms.includes("title\0東京"));
  assert.ok(request.terms.includes("title\0京旅"));
  const page = await searchFields(request, "mixed-language", memoryRanges(files));
  assert.deepEqual(page?.results, [{ id: "1", title: "東京旅行 with Alice" }]);
  assert.equal(query("show", { title: "旅" }).terms[0], "title\0旅");
});

it("finds Latin words with the same spelling across script boundaries", async () => {
  const files = new Map<string, Uint8Array>();
  const docs = ["東京 Running", "Running", "東京 Run"].map((title, i) => {
    const doc = new FieldDocument("show", String(i + 1), title);
    doc.add("title", title);
    return doc;
  });
  await buildFields(memoryBucket(files), "show", "mixed-script", docs);
  for (const [text, expected] of [
    ["Running", ["1", "2"]],
    ["東京 running", ["1"]],
    ["Run", ["3"]],
  ] as const) {
    const page = await searchFields(
      query("show", { title: text }),
      "mixed-script",
      memoryRanges(files),
    );
    assert.deepEqual(
      page?.results.map((row) => row.id),
      expected,
    );
  }
});

it("indexes omitted show flags as false and accepts localized capitalization", async () => {
  const files = new Map<string, Uint8Array>();
  const shows = [1, 2].map((i) =>
    recordDocument({
      type: "work",
      id: "work" + i,
      data: {
        title: "Show " + i,
        authors: [],
        subjects: [],
        podcast: {
          feed: "https://feed.example/" + i,
          podcastIndex: i,
          language: i === 1 ? "nor" : "fre",
          ...(i === 2 ? { explicit: true, serial: true } : {}),
        },
      },
    }),
  );
  await buildFields(memoryBucket(files), "show", "flags", shows);
  for (const [id, language, flag] of [
    ["1", "Norwegian BOKMÅL", false],
    ["2", "French of France", true],
  ] as const) {
    const parsed = parseFields(
      JSON.stringify({ collection: "show", fields: { language, explicit: flag, serial: flag } }),
    );
    assert.ok(parsed);
    assert.deepEqual(
      (await searchFields(parsed, "flags", memoryRanges(files)))?.results.map((row) => row.id),
      [id],
    );
  }
});

it("resumes slots and reductions out of order, verifies all files then serves the ordinary format", async () => {
  const path = mkdtempSync(join(tmpdir(), "field-join-"));
  try {
    const build = new FieldBatches(path, "batch", 2);
    const doc = (n: number) => {
      const key = Buffer.alloc(16);
      key[0] = n;
      const item = new FieldDocument("work", formatId({ kind: "work", bytes: key }), "Title " + n);
      item.add("title", item.title);
      item.add("identifier", item.id);
      item.add("author", "Ann");
      return item;
    };
    const source = Buffer.alloc(32, 7);
    const stats = await build.prepare(1, source, [doc(3)]);
    assert.deepEqual(await build.prepare(1, source, []), stats);
    await assert.rejects(build.prepare(1, Buffer.alloc(32), []), /mismatch/);
    await assert.rejects(build.reduce([1]), /incomplete/);
    const prior = await build.prepare(0, source, [doc(1), doc(2)]);
    await build.reduce([0, 3, 7]);
    assert.throws(() => build.seal(), /incomplete/);
    assert.equal(existsSync(join(build.root, "sizes.bin")), false);
    await build.reduce(Array.from({ length: GROUPS }, (_, i) => GROUPS - 1 - i));
    assert.throws(
      () =>
        build.seal(() => {
          throw new Error("low space");
        }),
      /low space/,
    );
    assert.equal(existsSync(join(build.root, "sizes.bin")), false);
    assert.deepEqual(build.seal(), { rows: 3, terms: prior.terms + stats.terms });
    const read = async (key: string, offset: number, length: number) =>
      readFileSync(join(path, key)).subarray(offset, offset + length);
    const result = await searchFields(query("work", { author: "Ann" }), "batch", read);
    assert.deepEqual(
      result?.results.map((book) => book.title),
      ["Title 1", "Title 2", "Title 3"],
    );
    const ranked = await unifiedSearch('title:"Title 3" author:Ann', 10, [], {
      fields: "batch",
      read,
      maps: new FieldMaps(),
      retrieve: undefined,
      vector: async () => undefined,
    });
    assert.deepEqual(
      ranked?.books.map((book) => book.title),
      ["Title 3"],
    );
    const header = readFileSync(join(build.scratch, "0/done.bin"));
    const stamp = readFileSync(join(build.scratch, "group-0.bin"));
    assert.equal(checkpoint(header, 0)?.rows, 2);
    assert.equal(groupStamp(stamp, 0)?.map.length, 6144);
    for (let i = 0; i < 500; i++) {
      const bad = Buffer.from(header);
      bad.writeUInt32BE((i * 7919) >>> 0, (i % 5) * 4);
      const restored = checkpoint(bad, 0);
      if (restored) {
        assert.equal(restored.slot, 0);
        assert.ok(restored.rows > 0 && restored.rows < 65536);
        assert.equal(restored.files, 1);
        assert.equal(restored.runs.length, GROUPS);
        assert.ok(restored.terms >= restored.rows);
      }
      const other = Buffer.from(stamp);
      const at = (i * 17) % other.length;
      other[at] = other[at]! ^ 0x80;
      assert.equal(groupStamp(other, 0), undefined);
    }
    const shard = readdirSync(build.root).find((name) => name.endsWith(".idx"))!;
    const group = Math.floor((parseInt(shard.slice(0, 3), 16) * GROUPS) / 4096);
    const file = join(build.root, shard);
    const content = readFileSync(file);
    writeFileSync(file, "damaged");
    await assert.rejects(build.reduce([group], true), /damaged/);
    const run = join(build.scratch, "0", group + ".bin");
    assert.equal(existsSync(run), true);
    writeFileSync(file, content);
    await build.reduce([group], true);
    assert.equal(existsSync(run), false);
    await build.reduce([group], true);
    assert.equal(build.seal().rows, 3);
    writeFileSync(join(build.root, "evidence-0.bin"), "damaged");
    assert.throws(() => build.seal(), /digest/);
  } finally {
    rmSync(path, { recursive: true, force: true });
  }
});

it("replays compact posting lists against an independent ordinal oracle", () => {
  for (const [name, text] of seeds("field_batch"))
    for (let i = 0; i < 500; i++) {
      const bytes = Buffer.from(text.trim(), "hex");
      const random = rng(i);
      if (i) bytes[Math.floor(random() * bytes.length)] = Math.floor(random() * 256);
      const count = bytes.readUInt16BE(16);
      const ids = Array.from({ length: (bytes.length - 18) / 2 }, (_, j) =>
        bytes.readUInt16BE(18 + 2 * j),
      );
      const valid =
        bytes.readUInt16BE(0) < 16 &&
        count === ids.length &&
        ids.every((n, j) => n < 4 && (j === 0 || n > ids[j - 1]!));
      const data = Buffer.concat([Buffer.alloc(128), bytes]);
      data.writeUInt32BE(bytes.length, 0);
      const part = [...splitRun(data)][0]!;
      if (!i) assert.equal(valid, name === "one.hex" || name === "two.hex");
      if (valid)
        assert.deepEqual(
          [...unpackRun(part, 0, 7, 4)].map(([, id]) => id),
          ids.map((n) => n + 7),
        );
      else assert.throws(() => [...unpackRun(part, 0, 7, 4)]);
      data.writeUInt32BE(bytes.length + 1, 0);
      assert.throws(() => [...splitRun(data)]);
    }
});

it("resumes a non-book projection without writing edition evidence", async () => {
  const path = mkdtempSync(join(tmpdir(), "field-show-"));
  try {
    const row = new FieldDocument("show", "7", "The Journal");
    row.add("title", "The Journal");
    row.add("host", "Anne");
    const run = () => batchFields(path, "pod", "show", [row], undefined, true);
    const first = await run();
    assert.equal(first.count, 1);
    assert.deepEqual(await run(), first);
    const files = new FieldBatches(path, "pod", 1, "show");
    assert.equal(existsSync(join(files.root, "evidence-0.bin")), false);
    const read = async (key: string, offset: number, length: number) =>
      readFileSync(join(path, key)).subarray(offset, offset + length);
    const result = await searchFields(query("show", { host: "Anne" }), "pod", read);
    assert.deepEqual(result?.results, [{ id: "7", title: "The Journal" }]);
    row.add("guest", "Jill");
    await assert.rejects(run(), /source mismatch/);
  } finally {
    rmSync(path, { recursive: true, force: true });
  }
});

it("accepts only unambiguous release pins and never emits configuration supplied as text", async () => {
  const { configureIndex } = await import("./scripts/select-index.ts");
  const original = '[vars]\nB2_BUCKET = "catalog"\n';
  const pin = "a".repeat(64) + ".1500";
  assert.equal(configureIndex(original, "off", "off"), original);
  const pair = "59657fc42004e55f0fec2ae447407a7f4c79f59eda2b6b1f8e5881fa98100833";
  const checked = configureIndex(
    original,
    "work=books~overlay-1~1024,show=public-pod-1,episode=public-pod-2",
    pin,
    pair,
  );
  assert.ok(checked.includes('work = { base = "books", update = "overlay-1", bytes = 1024 }'));
  assert.ok(checked.includes('show = "public-pod-1"'));
  assert.ok(checked.includes('episode = "public-pod-2"'));
  for (const field of ["show=public-pod-1", "episode=public-pod-2"]) {
    assert.throws(() => configureIndex(original, field, pin, "off"));
    assert.throws(() => configureIndex(original, field, pin, "a".repeat(64)));
    assert.throws(() => configureIndex(original, field + "~delta~1024", pin, pair));
    assert.throws(() => configureIndex(original, field + "-other", pin, pair));
    assert.ok(configureIndex(original, field, pin, pair).includes("FIELD_GENERATIONS"));
  }
  assert.ok(checked.includes('SEARCH_ROUTING = "' + pin + '"'));
  for (const bad of [
    "foo=1",
    "work=one,work=two",
    "work=../keys",
    "work=1~abc~2",
    "work=a\n[vars]",
    "work=a~b~9999999",
    "episode=abc,",
    "series=a #",
  ])
    assert.throws(() => configureIndex(original, bad, pin));
  assert.throws(() => configureIndex(original, "", pin + "\nother="));
  assert.throws(() => configureIndex(checked, "work=second", pin));
});
