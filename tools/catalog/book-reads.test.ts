// Book reads for our own Workers, over in-memory files: suggestions as
// someone types, pasted identifiers and books by id.

import assert from "node:assert/strict";
import { createExecutionContext } from "cloudflare:test";
import { describe, it } from "vitest";

import {
  AUTHORS_MS,
  findBooks,
  getBooks,
  MAX_BOOKS,
  MAX_SUGGESTIONS,
  suggestBooks,
  type BookFiles,
} from "./book-reads.ts";
import { compareBytes, indexKey, indexShard, INDEX_SHARDS, normalize } from "./identifiers.ts";
import { formatId, type CatalogId, type CatalogKind } from "./ids.ts";
import { nameFiles, RECORD_LAYOUT, type NameFile } from "./name-files.ts";
import { nameFilePath } from "./name-import.ts";
import { buildNameRun, type NameEntry } from "./name-runs.ts";
import { NAME_KINDS, normalizeName } from "./names.ts";
import { writeIndexFile } from "./parquet-index.ts";
import { LINK_NAME, RECORD_KINDS, recordKey, type RecordKindCode } from "./records.ts";
import { BLOCK, FooterCache, indexPath, MANIFEST_KEY, type Manifest } from "./storage.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { CatalogBooks, withBookFiles, type Env } from "./worker.ts";

const generation = "g-books";
const files = new Map<string, Uint8Array>();

/**
 * A test id.
 *
 * @param n - Its number, spread over the first byte so ids fall under
 *   different prefixes.
 * @returns The id's 16 bytes.
 */
function bytes(n: number): Uint8Array {
  return Uint8Array.of(n * 7, n, ...new Array<number>(14).fill(n));
}

/**
 * An id's text form.
 *
 * @param kind - What it is an id of.
 * @param n - Its number.
 * @returns The text.
 */
function id(kind: CatalogKind, n: number): string {
  return formatId({ kind, bytes: bytes(n) } satisfies CatalogId);
}

/**
 * A record entry.
 *
 * @param n - The id's number.
 * @param kind - The entry's kind.
 * @param value - Its JSON value, or LINK_NAME for a link.
 * @param cid - The id it names, its own when left out.
 * @returns The entry.
 */
function record(n: number, kind: RecordKindCode, value: unknown, cid = n): NameEntry {
  return {
    key: recordKey(bytes(n)),
    name: value === LINK_NAME ? LINK_NAME : JSON.stringify(value),
    kind,
    cid: bytes(cid),
  };
}

/**
 * A title entry of the name index.
 *
 * @param title - The title.
 * @param n - The work's number.
 * @returns The entry.
 */
function title(title: string, n: number): NameEntry {
  return { key: normalizeName(title) ?? "", name: title, kind: NAME_KINDS.title, cid: bytes(n) };
}

/**
 * Stores entries as files.
 *
 * @param set - The set they belong to.
 * @param entries - The entries.
 * @param part - The part of the set the files are, so two do not share a path.
 * @returns The files as a manifest lists them.
 */
function store(set: "names" | "records", entries: NameEntry[], part = 0): NameFile[] {
  const run = buildNameRun(entries);
  const made = set === "names" ? nameFiles(run) : nameFiles(run, 1000, undefined, RECORD_LAYOUT);
  return [...made].map(({ first, bytes: body }, i) => {
    const path = nameFilePath(generation, set, part, i);
    files.set(path, body);
    return { path, first, size: body.length };
  });
}

// Works 1 to 4 (2 repeats 1, 3 has the title and another author, 4 has no
// record), people 11 and 12, editions 21 (of work 1) and 22 (of no work).
const names = store("names", [
  title("Tide Clock", 1),
  title("Tide Clock", 2),
  title("Tide Clock", 3),
  title("Tidewater", 4),
]);
const records = store("records", [
  record(1, RECORD_KINDS.work, {
    title: "Tide Clock",
    authors: [id("person", 11)],
    subjects: ["Lighthouses"],
  }),
  record(1, RECORD_KINDS.workDescription, { text: "A keeper hides.", source: "openlibrary" }),
  record(1, RECORD_KINDS.editionOf, LINK_NAME, 21),
  record(2, RECORD_KINDS.work, { title: "Tide clock", authors: [id("person", 11)], subjects: [] }),
  record(3, RECORD_KINDS.work, {
    title: "Tide Clock",
    // The second author has no name, the third no record.
    authors: [id("person", 12), id("person", 13), id("person", 14)],
    subjects: [],
  }),
  record(5, RECORD_KINDS.work, { title: "", authors: [], subjects: [] }),
  record(11, RECORD_KINDS.person, { name: "Ada Reef", alternateNames: [] }),
  record(12, RECORD_KINDS.person, { name: "Bo Shoal", alternateNames: [] }),
  record(13, RECORD_KINDS.person, { name: "", alternateNames: [] }),
  record(21, RECORD_KINDS.edition, {
    title: "Tide Clock",
    publishers: [],
    work: id("work", 1),
    authors: [],
    series: [],
    inSeries: [],
    languages: [],
    covers: [],
    identifiers: [],
  }),
  record(22, RECORD_KINDS.edition, {
    title: "Loose",
    publishers: [],
    authors: [],
    series: [],
    inSeries: [],
    languages: [],
    covers: [],
    identifiers: [],
  }),
]);

const isbn = normalize("isbn", "9780306406157");
if (isbn === undefined) throw new Error("test ISBN does not normalize");
const key = await indexKey(isbn);
const shard = indexShard(key);
const index = new Uint8Array(
  writeIndexFile(
    [
      { key, scheme: 1, cid: bytes(21) },
      { key, scheme: 1, cid: bytes(22) },
      // The same key under another scheme is not the ISBN's.
      { key, scheme: 2, cid: bytes(3) },
    ].sort((a, b) => compareBytes(a.key, b.key)),
    500,
  ),
);
files.set(indexPath(generation, shard), index);

const manifest: Manifest = {
  generation,
  indexSizes: Array.from({ length: INDEX_SHARDS }, (_, i) => (i === shard ? index.length : 0)),
  names: { names, sounds: [] },
  records,
};

/** Reads blocks from memory. */
const readBlock: BookFiles["readBlock"] = async (path, i, _size, count) =>
  (files.get(path) ?? new Uint8Array()).subarray(i * BLOCK, (i + count) * BLOCK);

/**
 * The live files with nothing cached.
 *
 * @returns The files.
 */
function live(): BookFiles {
  return { manifest, layers: [], readBlock, footers: new FooterCache() };
}

const first = { id: id("work", 1), title: "Tide Clock", authors: ["Ada Reef"] };
const other = { id: id("work", 3), title: "Tide Clock", authors: ["Bo Shoal"] };
const whole = {
  ...first,
  description: "A keeper hides.",
  genres: ["Lighthouses"],
  series: [],
  audio: false,
};

describe("suggestBooks", () => {
  it("names authors, folds copies and leaves out works without a record", async () => {
    assert.deepEqual(await suggestBooks("tide", 10, live()), { ok: true, value: [first, other] });
  });

  it("holds the limit within bounds", async () => {
    for (const [limit, count] of [
      [1, 1],
      [0, 1],
      [-5, 1],
      [2.5, 2],
      [Number.NaN, 2],
      [MAX_SUGGESTIONS + 100, 2],
    ] as const) {
      const got = await suggestBooks("tide c", limit, live());
      assert.ok(got.ok);
      assert.equal(got.value.length, count, String(limit));
    }
  });

  it("answers titles alone when the authors take too long", async () => {
    const slow: BookFiles = {
      ...live(),
      readBlock: (path, i, size, count) =>
        path.includes("records") ? new Promise(() => {}) : readBlock(path, i, size, count),
    };
    assert.ok(AUTHORS_MS <= 100);
    const got = await suggestBooks("tide", 10, slow);
    assert.ok(got.ok);
    assert.deepEqual(
      got.value.map((b) => [b.title, b.authors]),
      [
        ["Tide Clock", []],
        ["Tidewater", []],
      ],
    );
  });

  it("keeps printed titles when only the authors take too long", async () => {
    // The index holds no name for a title that is its own key.
    const bare = store("names", [{ ...title("Tide Clock", 1), name: "" }], 7);
    const people = store("records", [record(11, RECORD_KINDS.person, { name: "Ada Reef" })], 8);
    const works = store(
      "records",
      [record(1, RECORD_KINDS.work, { title: "Tide Clock", authors: [id("person", 11)] })],
      9,
    );
    const slow: BookFiles = {
      ...live(),
      manifest: { ...manifest, names: { names: bare, sounds: [] }, records: [...works, ...people] },
      readBlock: (path, i, size, count) =>
        people.some((file) => file.path === path)
          ? new Promise(() => {})
          : readBlock(path, i, size, count),
    };
    const got = await suggestBooks("tide", 10, slow, 50);
    assert.deepEqual(got, {
      ok: true,
      value: [{ id: id("work", 1), title: "Tide Clock", authors: [] }],
    });
  });

  it("keeps the printed titles that arrived when another work takes too long", async () => {
    const bare = store(
      "names",
      [
        { ...title("Tide Clock", 1), name: "" },
        { ...title("Tidewater", 2), name: "" },
      ],
      10,
    );
    const quick = store(
      "records",
      [record(1, RECORD_KINDS.work, { title: "Tide Clock", authors: [], subjects: [] })],
      11,
    );
    const stalled = store(
      "records",
      [record(2, RECORD_KINDS.work, { title: "Tidewater", authors: [], subjects: [] })],
      12,
    );
    const slow: BookFiles = {
      ...live(),
      manifest: {
        ...manifest,
        names: { names: bare, sounds: [] },
        records: [...quick, ...stalled],
      },
      readBlock: (path, i, size, count) =>
        stalled.some((file) => file.path === path)
          ? new Promise(() => {})
          : readBlock(path, i, size, count),
    };
    const got = await suggestBooks("tide", 10, slow, 50);
    assert.ok(got.ok);
    assert.deepEqual(
      got.value.map((b) => b.title),
      ["Tide Clock", "tidewater"],
    );
  });

  it("retains titles after a failed optional read but requires the title index", async () => {
    const broken: BookFiles = {
      ...live(),
      readBlock: async (path, i, size, count) => {
        if (path.includes("records")) throw new Error("bucket");
        return readBlock(path, i, size, count);
      },
    };
    const got = await suggestBooks("tide", 10, broken);
    assert.ok(got.ok);
    assert.deepEqual(
      got.value.map(({ title }) => title),
      ["Tide Clock", "Tidewater"],
    );
    await assert.rejects(
      suggestBooks("tide", 10, {
        ...live(),
        readBlock: async () => {
          throw new Error("bucket");
        },
      }),
      /bucket/,
    );
  });

  it("starts no author reads once the optional time is spent", async () => {
    const got = await suggestBooks("tide", 10, live(), 0);
    assert.ok(got.ok);
    assert.deepEqual(
      got.value.map(({ title, authors }) => [title, authors]),
      [
        ["Tide Clock", []],
        ["Tidewater", []],
      ],
    );
  });

  it("answers nothing for a title it lacks and refuses text with no letters", async () => {
    assert.deepEqual(await suggestBooks("zebra", 10, live()), { ok: true, value: [] });
    for (const text of ["", "  ", "!!", "x".repeat(5000)])
      assert.deepEqual(await suggestBooks(text, 10, live()), { ok: false, reason: "invalid" });
  });
});

describe("records that are hard to read", () => {
  /** An id under one shared 20-bit prefix, however large its number. */
  const crowded = (i: number): Uint8Array =>
    Uint8Array.of(0xaa, 0xbb, 0xc0, i >> 8, i & 0xff, ...new Array<number>(11).fill(4));

  it("finds the last of more works than one prefix's budget reads", async () => {
    const list = store(
      "records",
      Array.from({ length: 1200 }, (_, i) => ({
        key: recordKey(crowded(i)),
        name: JSON.stringify({ title: `Tide ${i}`, authors: [], subjects: [] }),
        kind: RECORD_KINDS.work,
        cid: crowded(i),
      })),
      20,
    );
    const ids = [1199, 0, 600].map((i) => formatId({ kind: "work", bytes: crowded(i) }));
    const got = await getBooks(ids, { ...live(), manifest: { ...manifest, records: list } });
    assert.ok(got.ok);
    assert.deepEqual(
      got.value.map((b) => b.title),
      ["Tide 1199", "Tide 0", "Tide 600"],
    );
  });

  it("fails rather than call a record it did not reach absent", async () => {
    const links = Array.from({ length: 1500 }, (_, i) => ({
      key: recordKey(crowded(1)),
      name: LINK_NAME,
      kind: RECORD_KINDS.editionOf,
      cid: crowded(i),
    }));
    const list = store("records", links, 21);
    const files: BookFiles = { ...live(), manifest: { ...manifest, records: list } };
    const wanted = formatId({ kind: "work", bytes: crowded(1) });
    await assert.rejects(getBooks([wanted], files), /cut short/);
  });
});

describe("findBooks", () => {
  it("finds a book by ISBN, edition id and work id", async () => {
    for (const text of [
      "978-0-306-40615-7",
      " 0306406152 ",
      id("edition", 21),
      id("work", 1).toLowerCase(),
    ])
      assert.deepEqual(await findBooks(text, live()), { ok: true, value: [whole] }, text);
  });

  it("answers an empty list for a book it lacks", async () => {
    for (const text of ["9781861972712", "B002V5BRKW", id("work", 99), id("edition", 22)])
      assert.deepEqual(await findBooks(text, live()), { ok: true, value: [] }, text);
  });

  it("refuses text that is no identifier", async () => {
    for (const text of ["", "tide clock", "123", id("person", 11), "9".repeat(5000)])
      assert.deepEqual(await findBooks(text, live()), { ok: false, reason: "invalid" }, text);
  });
});

describe("getBooks", () => {
  it("answers in the order asked for, once each, without unknown or untitled works", async () => {
    const ids = [3, 5, 1, 99, 3].map((n) => id("work", n));
    const got = await getBooks(ids, live());
    assert.ok(got.ok);
    assert.deepEqual(got.value, [{ ...other, genres: [], series: [], audio: false }, whole]);
    assert.deepEqual(await getBooks([], live()), { ok: true, value: [] });
  });

  it("refuses ids that are not works' and too many of them", async () => {
    const invalid = { ok: false, reason: "invalid" };
    assert.deepEqual(await getBooks(["nope"], live()), invalid);
    assert.deepEqual(await getBooks([id("person", 11)], live()), invalid);
    const many = new Array<string>(MAX_BOOKS + 1).fill(id("work", 1));
    assert.deepEqual(await getBooks(many, live()), invalid);
  });

  it("gives resolved genres, series, date and audio editions", async () => {
    const extra = store(
      "records",
      [
        record(1, RECORD_KINDS.work, { title: "Tide Clock", authors: [], subjects: ["Old"] }),
        record(1, RECORD_KINDS.audioEdition, { audio: [["isbn", "9780306406157"]] }, 21),
        record(1, RECORD_KINDS.workFacts, {
          qid: "Q1",
          authors: [],
          series: [{ qid: "Q2", label: "Shoreline", ordinal: "2" }],
          genres: [{ qid: "Q3", label: "mystery" }],
          awards: [],
          published: "1998",
        }),
      ],
      1,
    );
    const got = await getBooks([id("work", 1)], {
      ...live(),
      manifest: { ...manifest, records: extra },
    });
    assert.ok(got.ok);
    const [book] = got.value;
    assert.equal(book?.genres[0], "mystery");
    assert.deepEqual(book?.series, [{ name: "Shoreline", place: "2" }]);
    assert.equal(book?.published, "1998");
    assert.equal(book?.audio, true);
    assert.equal(book?.isbn, "9780306406157");
    assert.equal("asin" in book, false);
  });

  it("groups confirmed formats without borrowing identifiers from other editions", async () => {
    const edition = (n: number, fields: Record<string, unknown>) =>
      record(n, RECORD_KINDS.edition, {
        title: "Clock",
        work: id("work", 1),
        publishers: [],
        authors: [],
        series: [],
        inSeries: [],
        languages: [],
        covers: [],
        identifiers: [],
        ...fields,
      });
    const records = store(
      "records",
      [
        record(1, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] }),
        ...[21, 22, 23, 24, 25, 26].map((n) => record(1, RECORD_KINDS.editionOf, LINK_NAME, n)),
        record(1, RECORD_KINDS.audioEdition, { audio: [["asin", "B00AAAAAA1"]] }, 21),
        record(1, RECORD_KINDS.audioEdition, { audio: [["isbn", "9780306406157"]] }, 22),
        edition(21, {
          media: "audio",
          recording: { seconds: 601, narrators: [{ name: "A. Voice" }] },
        }),
        edition(22, { media: "audio", covers: [-1, 88], identifiers: [["isbn", "9780306406157"]] }),
        edition(23, { media: "ebook", identifiers: [["isbn", "9780261102217"]] }),
        edition(24, {
          media: "print",
          work: id("work", 2),
          identifiers: [["isbn", "9780306406157"]],
        }),
        edition(25, { media: "print" }),
        edition(26, { media: "print", identifiers: [["isbn", "9780441172719"]] }),
      ],
      1,
    );
    const got = await getBooks([id("work", 1)], { ...live(), manifest: { ...manifest, records } });
    assert.ok(got.ok);
    const [book] = got.value;
    assert.deepEqual(book?.editions, [
      { format: "audio", asin: "B00AAAAAA1" },
      { format: "ebook", isbn: "9780261102217" },
      { format: "print", isbn: "9780441172719" },
    ]);
    assert.equal(book?.coverId, 88);
    assert.equal(book?.minutes, 11);
    assert.deepEqual(book?.narrators, ["A. Voice"]);
  });

  it("names one audio edition by both identifiers where it can", async () => {
    const asin = (value: string): [string, string] => ["asin", value];
    const isbn = (value: string): [string, string] => ["isbn", value];
    const ask = async (editions: [string, string][][]) => {
      const records = store(
        "records",
        [
          record(1, RECORD_KINDS.work, { title: "Tide Clock", authors: [], subjects: [] }),
          ...editions.map((audio, at) => record(1, RECORD_KINDS.audioEdition, { audio }, 21 + at)),
        ],
        1,
      );
      const got = await getBooks([id("work", 1)], {
        ...live(),
        manifest: { ...manifest, records },
      });
      assert.ok(got.ok);
      return [got.value[0]?.asin, got.value[0]?.isbn];
    };
    const [first, both] = ["B00AAAAAA1", "B00AAAAAA2"];
    const [other, same] = ["9780306406157", "9780261102217"];
    assert.deepEqual(await ask([[asin(first)], [isbn(other)], [asin(both), isbn(same)]]), [
      both,
      same,
    ]);
    assert.deepEqual(await ask([[asin(first)], [isbn(other)]]), [first, other]);
  });
});

describe("the entrypoint", () => {
  it("answers not_loaded without a manifest", async () => {
    const deps = { bucket: memoryBucket(), readBlock, now: () => 10_000 };
    const got = await withBookFiles(deps, (live) => suggestBooks("tide", 10, live));
    assert.deepEqual(got, { ok: false, reason: "not_loaded" });
  });

  it("reads the published generation", async () => {
    const objects = new Map([
      [MANIFEST_KEY, new TextEncoder().encode(JSON.stringify({ version: 1, ...manifest }))],
    ]);
    // Later than the answer above is kept.
    const deps = { bucket: memoryBucket(objects), readBlock, now: () => 20_000 };
    const got = await withBookFiles(deps, (live) => getBooks([id("work", 1)], live));
    assert.deepEqual(got, { ok: true, value: [whole] });
  });

  it("refuses malformed bucket settings on every method", async () => {
    const books = new CatalogBooks(createExecutionContext(), { B2_BUCKET: "bad_bucket" } as Env);
    for (const call of [
      () => books.suggest("tide"),
      () => books.find("tide"),
      () => books.books([]),
      () => books.search("tide"),
    ])
      await assert.rejects(async () => call(), /B2_BUCKET/);
  });
});
