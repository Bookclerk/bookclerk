// Book reads for our own Workers, over in-memory files: suggestions as
// someone types, pasted identifiers and books by id.

import assert from "node:assert/strict";
import { createExecutionContext } from "cloudflare:test";
import { describe, it, vi } from "vitest";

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
import { editionPriorities, PRIORITY_GENERATION } from "./work-editions.ts";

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
  display: { genres: [], series: [] },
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
  it("keeps work metadata but skips author names and identifier resolution for series", async () => {
    assert.deepEqual(await findBooks(id("work", 1), live(), "series"), {
      ok: true,
      value: [{ ...whole, authors: [] }],
    });
    for (const text of ["978-0-306-40615-7", id("edition", 21), "Tide Clock"])
      assert.deepEqual(await findBooks(text, live(), "series"), { ok: false, reason: "invalid" });
  });

  it("uses the fourth second of a series probe only when the binding still has time", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const wait = new Promise<void>((resolve) => setTimeout(resolve, 3500));
      const start = Date.now();
      const probe = (budget: number) =>
        findBooks(
          id("work", 1),
          {
            ...live(),
            readBlock: async (...args) => {
              await wait;
              return readBlock(...args);
            },
          },
          "series",
          start + budget,
        );
      const full = probe(4000);
      const short = probe(2500);
      await vi.advanceTimersByTimeAsync(2501);
      assert.deepEqual(await short, { ok: true, value: [] });
      await vi.advanceTimersByTimeAsync(1000);
      assert.deepEqual(await full, { ok: true, value: [{ ...whole, authors: [] }] });
    } finally {
      vi.useRealTimers();
    }
  });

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
  /** Confirmed edition of work one, with an override for each test's facts. */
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

  /** Read one work and its confirmed editions from a fresh record file. */
  async function oneBook(title: string, entries: NameEntry[], cover?: BookFiles["cover"]) {
    const records = store(
      "records",
      [
        record(1, RECORD_KINDS.work, { title, authors: [], subjects: [] }),
        ...entries
          .filter((e) => e.kind === RECORD_KINDS.edition)
          .map((e) => ({ ...record(1, RECORD_KINDS.editionOf, LINK_NAME), cid: e.cid })),
        ...entries,
      ],
      51,
    );
    const reply = await getBooks([id("work", 1)], {
      ...live(),
      ...(cover ? { cover } : {}),
      manifest: { ...manifest, records },
    });
    assert.ok(reply.ok && reply.value[0]);
    return reply.value[0];
  }

  it("falls back to a work jacket without supplying fake format or price evidence", async () => {
    const read = vi.fn(async () => 456);
    const bare = await oneBook("Luna", [], read);
    assert.equal(bare.coverId, 456);
    assert.equal(bare.editions, undefined);
    assert.equal(bare.audio, false);
    assert.deepEqual(read.mock.calls, [[{ kind: "work", bytes: bytes(1) }]]);
    assert.equal(
      (await oneBook("Luna", [edition(4, { title: "Luna", covers: [789] })], read)).coverId,
      789,
    );
    const failed = await oneBook("Luna", [], async () => {
      throw new Error("offline");
    });
    assert.equal(failed.coverId, undefined);
    assert.equal(failed.title, "Luna");
  });

  it("answers in the order asked for, once each, without unknown or untitled works", async () => {
    const ids = [3, 5, 1, 99, 3].map((n) => id("work", n));
    const got = await getBooks(ids, live());
    assert.ok(got.ok);
    assert.deepEqual(got.value, [
      { ...other, genres: [], series: [], display: { genres: [], series: [] }, audio: false },
      whole,
    ]);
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
    assert.deepEqual(book?.display, {
      genres: ["Mystery"],
      series: [{ name: "Shoreline", place: "2" }],
    });
    assert.equal(book?.published, "1998");
    assert.equal(book?.audio, true);
    assert.equal(book?.isbn, "9780306406157");
    assert.equal("asin" in book, false);
  });

  it("keeps edition facts and series for sparse ranked works without paying to name authors twice", async () => {
    const records = store(
      "records",
      [
        record(1, RECORD_KINDS.work, {
          title: "Space Travel",
          authors: [id("person", 11)],
          subjects: ["Space travelers"],
        }),
        record(11, RECORD_KINDS.person, { name: "John W. Mason", alternateNames: [] }),
        record(1, RECORD_KINDS.editionOf, LINK_NAME, 21),
        record(21, RECORD_KINDS.edition, {
          work: id("work", 1),
          title: "Space Travel",
          authors: [],
          series: ["Library of Our World"],
          inSeries: [{ name: "Library of Our World" }],
          languages: ["eng"],
          published: "December 1989",
          publishers: ["Silver Burdett Press"],
          pages: 48,
          covers: [],
          media: "print",
          identifiers: [["isbn", "9780808610410"]],
        }),
      ],
      1,
    );
    const files = { ...live(), manifest: { ...manifest, records } };
    const list = await getBooks([id("work", 1)], files, true);
    const detail = await getBooks([id("work", 1)], files);
    assert.ok(list.ok && detail.ok);
    assert.deepEqual(list.value[0]?.authors, []);
    assert.deepEqual(detail.value[0]?.authors, ["John W. Mason"]);
    assert.deepEqual(list.value[0]?.series, [{ name: "Library of Our World" }]);
    assert.deepEqual(list.value[0]?.editions, [
      {
        format: "print",
        isbn: "9780808610410",
        imprint: "Silver Burdett Press · December 1989 · 48 pages · English",
      },
    ]);
  });

  it("reads an explicit numbered series from a subtitle and never gives a recording a page count", async () => {
    const title = "Red Rising";
    for (const [subtitle, place] of [
      ["Book I of the Red Rising Trilogy", "1"],
      ["Volume 2 of the Red Rising Trilogy", "2"],
    ] as const) {
      const book = await oneBook(title, [
        edition(21, {
          title,
          subtitle,
          media: "audio",
          pages: 1,
          publishers: ["Recorded Books"],
          inSeries: [{ name: "Red Rising Saga" }],
        }),
      ]);
      assert.deepEqual(book.series, [{ name: "Red Rising Trilogy", place }]);
      assert.equal(book.editions?.[0]?.imprint, "Recorded Books");
    }
  });

  it("puts a story's numbered subtitle before a separate publisher collection", async () => {
    const title = "Red Rising";
    const extra = edition(21, {
      title,
      subtitle: "Book I of the Red Rising Trilogy",
      inSeries: [{ name: "Publisher Collection", position: "46" }],
    });
    assert.deepEqual((await oneBook(title, [extra])).series, [
      { name: "Red Rising Trilogy", place: "1" },
      { name: "Publisher Collection", place: "46" },
    ]);
    const structured = edition(22, {
      title,
      inSeries: [{ name: "Red Rising Trilogy", position: "2" }],
    });
    assert.deepEqual((await oneBook(title, [extra, structured])).series, [
      { name: "Red Rising Trilogy", place: "2" },
      { name: "Publisher Collection", place: "46" },
    ]);
  });

  it("fills only matching missing positions on an existing work, keeping explicit positions", async () => {
    const title = "Voyage";
    const work = record(1, RECORD_KINDS.workFacts, {
      qid: "Q1",
      authors: [],
      genres: [],
      awards: [],
      series: [
        { qid: "Q2", label: "North Trilogy" },
        { qid: "Q3", label: "Other Series", ordinal: "7" },
        { qid: "Q4", label: "Other Saga" },
      ],
    });
    for (const source of [
      { subtitle: "Volume 2 of the North Trilogy" },
      { inSeries: [{ name: "NORTH TRILOGY", position: "2" }] },
    ]) {
      const got = await oneBook(title, [
        work,
        edition(21, { title, ...source }),
        edition(22, { title, inSeries: [{ name: "Other Series", position: "4" }] }),
      ]);
      assert.deepEqual(got.series, [
        { name: "North Trilogy", place: "2" },
        { name: "Other Series", place: "7" },
        { name: "Other Saga" },
      ]);
    }
  });

  it("cleans only the display after getting positions from confirmed editions", async () => {
    const title = "Red Rising";
    const book = await oneBook(title, [
      record(1, RECORD_KINDS.workFacts, {
        qid: "Q1",
        authors: [],
        awards: [],
        series: [
          { qid: "Q2", label: "Red Rising Saga", ordinal: "1" },
          { qid: "Q3", label: "Red Rising Trilogy" },
        ],
        genres: ["science fiction", "genre:science fiction", "Fantasy"].map((label, i) => ({
          qid: "Q" + (4 + i),
          label,
        })),
      }),
      edition(21, { title, subtitle: "Book I of the Red Rising Trilogy" }),
    ]);
    assert.deepEqual(book.series, [
      { name: "Red Rising Saga", place: "1" },
      { name: "Red Rising Trilogy", place: "1" },
    ]);
    assert.deepEqual(book.genres, ["science fiction", "genre:science fiction", "Fantasy"]);
    assert.deepEqual(book.display, {
      genres: ["Science Fiction", "Fantasy"],
      series: [{ name: "Red Rising Saga", place: "1" }],
    });
  });

  it("selects the paperback's own ISBN and imprint even when its row lists a hardcover too", async () => {
    const library = "9780606394604";
    const hard = "9780345539786";
    const paper = "9780345539809";
    const book = await oneBook("Clock", [
      edition(21, { media: "print", binding: "library", identifiers: [["isbn", library]] }),
      edition(22, {
        media: "print",
        binding: "paperback",
        publishers: ["Paper Press"],
        identifiers: [
          ["isbn", hard],
          ["isbn", paper],
          ["asin", "0345539788"],
        ],
      }),
      edition(23, { media: "print", binding: "hardcover", identifiers: [["isbn", hard]] }),
    ]);
    assert.deepEqual(book.editions, [{ format: "print", isbn: paper, imprint: "Paper Press" }]);
    assert.deepEqual(book.printIsbns, [paper, hard, library]);
  });

  it("ranks older library imprints last and excludes a translation even on an unlabeled duplicate", async () => {
    const foreign = "9783453534414";
    const library = "9780606394604";
    const regular = "9780345539786";
    const book = await oneBook("Clock", [
      edition(21, { media: "print", publishers: ["Turtleback"], identifiers: [["isbn", library]] }),
      edition(22, { media: "print", identifiers: [["isbn", foreign]] }),
      edition(23, {
        title: "Uhr",
        media: "print",
        languages: ["ger"],
        translatedFrom: ["eng"],
        identifiers: [["isbn", foreign]],
      }),
      edition(24, {
        media: "print",
        publishers: ["Press"],
        languages: ["eng"],
        identifiers: [
          ["isbn", regular],
          ["isbn", "9780345539780"],
        ],
      }),
      edition(25, { media: "audio", identifiers: [["isbn", "9781664411425"]] }),
      edition(26, { media: "ebook", identifiers: [["isbn", "9780345539793"]] }),
      edition(27, {
        work: id("work", 2),
        media: "print",
        identifiers: [["isbn", "9780441172719"]],
      }),
    ]);
    assert.deepEqual(book.editions?.[0], {
      format: "print",
      isbn: regular,
      imprint: "Press · English",
    });
    assert.deepEqual(book.printIsbns, [regular, library]);
  });

  it("caps distinct print candidates and still shows the sole library edition when necessary", async () => {
    const isbns = [
      "9780441172719",
      "9780306406157",
      "9780671461492",
      "9780345539786",
      "9780345539809",
      "9781444758993",
      "9780606394604",
    ];
    const only = edition(21, {
      media: "print",
      binding: "library",
      identifiers: [["isbn", isbns[6]]],
    });
    const one = await oneBook("Clock", [only]);
    assert.deepEqual(one.editions, [{ format: "print", isbn: isbns[6] }]);
    assert.equal(one.printIsbns, undefined);
    const many = await oneBook("Clock", [
      only,
      edition(22, { media: "print", identifiers: isbns.map((isbn) => ["isbn", isbn]) }),
    ]);
    assert.deepEqual(many.printIsbns, isbns.slice(0, 6));
  });

  it("offers up to three full-title audiobook ISBNs while keeping the recording intact", async () => {
    const cd = "9781664411425";
    const download = "9781470380281";
    const next = "9780261102217";
    const audio = (n: number, isbn: string, fields: Record<string, unknown> = {}) =>
      edition(n, { media: "audio", identifiers: [["isbn", isbn]], ...fields });
    const book = await oneBook("Clock", [
      audio(21, cd, { recording: { seconds: 600, narrators: [{ name: "A. Voice" }] } }),
      audio(22, "9780345539809", { title: "Clock: A Sequel" }),
      audio(23, "9780345539786", { translatedFrom: ["eng"], languages: ["ger"] }),
      audio(24, "9780345539780"),
      audio(25, download, {
        languages: ["eng"],
        recording: { seconds: 120, narrators: [{ name: "Other" }] },
      }),
      audio(26, cd),
      audio(27, next),
      audio(28, "9780306406157"),
    ]);
    assert.deepEqual(book.audioIsbns, [cd, download, next]);
    assert.deepEqual(book.editions, [{ format: "audio", isbn: cd }]);
    assert.deepEqual(book.narrators, ["A. Voice"]);
    assert.equal(book.minutes, 10);
  });

  it("does not offer store alternatives across ambiguous audio languages or an ASIN-only primary", async () => {
    const primary = { media: "audio", identifiers: [["isbn", "9781664411425"]] };
    const others = [
      edition(22, { media: "audio", languages: ["eng"], identifiers: [["isbn", "9781470380281"]] }),
      edition(23, { media: "audio", languages: ["ger"], identifiers: [["isbn", "9780261102217"]] }),
    ];
    const unclear = await oneBook("Clock", [edition(21, primary), ...others]);
    assert.equal(unclear.audioIsbns, undefined);
    const known = await oneBook("Clock", [
      edition(21, { ...primary, languages: ["eng"] }),
      ...others,
    ]);
    assert.deepEqual(known.audioIsbns, ["9781664411425", "9781470380281"]);
    const asin = await oneBook("Clock", [
      edition(21, { media: "audio", identifiers: [["asin", "B00AAAAAA1"]] }),
      ...others,
    ]);
    assert.equal(asin.audioIsbns, undefined);
    assert.deepEqual(asin.editions, [{ format: "audio", asin: "B00AAAAAA1" }]);
  });

  it("compares only compatible full-title ebook ISBNs, preserving the displayed edition", async () => {
    const primary = "9781101146460";
    const second = "9780345539793";
    const third = "9780441172719";
    const ebook = (n: number, isbn: string, fields: Record<string, unknown> = {}) =>
      edition(n, { media: "ebook", identifiers: [["isbn", isbn]], ...fields });
    const result = await oneBook("Clock", [
      ebook(21, primary, { languages: ["eng"], publishers: ["Digital Press"] }),
      ebook(22, "9780345539809", { title: "Clock: Part 2" }),
      ebook(23, "9780606394604", { translatedFrom: ["eng"] }),
      ebook(24, "9780306406157", { languages: ["ger"] }),
      ebook(25, "9780345539780"),
      ebook(26, primary),
      ebook(27, second, { languages: ["eng"] }),
      ebook(28, third),
      ebook(29, "9780671461492"),
      edition(30, { media: "audio", identifiers: [["isbn", "9781470380281"]] }),
    ]);
    assert.deepEqual(result.ebookIsbns, [primary, second, third]);
    assert.deepEqual(
      result.editions?.find((e) => e.format === "ebook"),
      { format: "ebook", isbn: primary, imprint: "Digital Press · English" },
    );
    assert.equal(result.audioIsbns, undefined);
    const editions = [
      ebook(22, second, { languages: ["ger"] }),
      ebook(23, third, { languages: ["eng"] }),
    ];
    assert.equal((await oneBook("Clock", [ebook(21, primary), ...editions])).ebookIsbns, undefined);
    const asin = edition(21, { media: "ebook", identifiers: [["asin", "B00AAAAAA1"]] });
    assert.equal((await oneBook("Clock", [asin, ...editions])).ebookIsbns, undefined);
  });

  it("does not compare prices across print languages even when both covers use the same title", async () => {
    const first = "9780345539809";
    const second = "9780345539786";
    const books = [
      edition(22, { media: "print", languages: ["ger"], identifiers: [["isbn", "9780606394604"]] }),
      edition(23, { media: "print", languages: ["eng"], identifiers: [["isbn", second]] }),
    ];
    const preferred = { media: "print", binding: "paperback", identifiers: [["isbn", first]] };
    const english = await oneBook("Clock", [
      edition(21, { ...preferred, languages: ["eng"] }),
      ...books,
    ]);
    assert.deepEqual(english.printIsbns, [first, second]);
    const unknown = await oneBook("Clock", [edition(21, preferred), ...books]);
    assert.equal(unknown.editions?.[0]?.isbn, first);
    assert.equal(unknown.printIsbns, undefined);
  });

  it("keeps an untyped edition separate from audio, print and ebook IDs", async () => {
    const title = "Red Rising";
    const row = edition(21, {
      title,
      identifiers: [["isbn", "9781473642409"]],
      languages: ["eng"],
    });
    const only = await oneBook(title, [row]);
    assert.deepEqual(only.unspecified, { isbn: "9781473642409", imprint: "English" });
    assert.equal(only.editions, undefined);
    const mixed = await oneBook(title, [row, edition(22, { title, media: "print" })]);
    assert.equal(mixed.unspecified, undefined);
    assert.deepEqual(mixed.editions, [{ format: "print" }]);
  });

  it("chooses the title’s own series, cover and description ahead of a translated imprint", async () => {
    const title = "The Hitchhiker's Guide to the Galaxy";
    const book = await oneBook(title, [
      edition(21, {
        title: "Guía del autoestopista galáctico",
        languages: ["spa"],
        translatedFrom: ["eng"],
        inSeries: [{ name: "Contraseñas", position: "47" }],
        covers: [7],
        media: "print",
        identifiers: [["isbn", "9788433912473"]],
      }),
      record(21, RECORD_KINDS.editionDescription, {
        text: "Translated description",
        source: "openlibrary",
      }),
      edition(22, {
        title: title.toLowerCase() + ".",
        languages: ["eng"],
        inSeries: [{ name: "New windmills" }],
        subtitle: "A novel",
      }),
      edition(23, {
        title,
        languages: ["eng"],
        inSeries: [{ name: "Hitchhiker’s trilogy", position: "1" }],
        covers: [8],
        media: "print",
        identifiers: [["isbn", "9780671461492"]],
      }),
      record(23, RECORD_KINDS.editionDescription, {
        text: "The original description",
        source: "openlibrary",
      }),
      edition(24, {
        title: "Guide du routard galactique",
        media: "ebook",
        identifiers: [["isbn", "9782207503409"]],
      }),
    ]);
    assert.deepEqual(book.series, [{ name: "Hitchhiker’s trilogy", place: "1" }]);
    assert.equal(book.coverId, 8);
    assert.equal(book.description, "The original description");
    assert.deepEqual(book.editions, [
      { format: "print", imprint: "English", isbn: "9780671461492" },
      { format: "ebook" },
    ]);
  });

  it("prefers corroborated cover art without changing the recording or using a translation", async () => {
    const title = "Distant Stars";
    const book = await oneBook(title, [
      edition(21, {
        title,
        languages: ["eng"],
        media: "audio",
        covers: [1],
        identifiers: [
          ["isbn", "9781664411425"],
          ["oclc", "1"],
          ["oclc", "2"],
          ["oclc", "3"],
        ],
      }),
      edition(22, {
        title,
        languages: ["eng"],
        media: "print",
        covers: [2],
        identifiers: [
          ["goodreads", "1"],
          ["librarything", "2"],
        ],
      }),
      edition(23, {
        title: "Otras estrellas",
        translatedFrom: ["eng"],
        languages: ["spa"],
        media: "print",
        covers: [3],
        identifiers: [
          ["goodreads", "1"],
          ["librarything", "2"],
          ["oclc", "3"],
        ],
      }),
    ]);
    assert.equal(book.coverId, 2);
    assert.equal(book.editions?.find((e) => e.format === "audio")?.isbn, "9781664411425");
  });

  it("keeps the work’s own facts and uses its stated language even for identical titles", async () => {
    const book = await oneBook("Luna", [
      record(1, RECORD_KINDS.workDescription, { text: "Una novela.", source: "openlibrary" }),
      record(1, RECORD_KINDS.workFacts, {
        qid: "Q1",
        languages: [{ qid: "Q2", label: "Spanish" }],
        authors: [],
        series: [{ qid: "Q3", label: "Los planetas", ordinal: "1" }],
        genres: [],
        awards: [],
      }),
      edition(21, {
        title: "Luna",
        languages: ["eng"],
        media: "print",
        covers: [1],
        identifiers: [["isbn", "9780671461492"]],
      }),
      edition(22, {
        title: "Luna",
        languages: ["spa"],
        media: "print",
        covers: [2],
        pages: 1,
        subtitle: "Un cuento.",
        inSeries: [{ name: "Edición escolar", position: "55" }],
      }),
    ]);
    assert.deepEqual(book.series, [{ name: "Los planetas", place: "1" }]);
    assert.equal(book.description, "Una novela.");
    assert.equal(book.coverId, 2);
    assert.deepEqual(book.editions, [{ format: "print", imprint: "1 page · Spanish" }]);
  });

  it("uses a same-language recording as a fallback without replacing the exact title’s artwork", async () => {
    const book = await oneBook("La nuit", [
      record(1, RECORD_KINDS.audioEdition, { audio: [["asin", "B00AAAAAA1"]] }, 21),
      edition(21, {
        title: "Les nuits",
        languages: ["fr-CA"],
        covers: [7],
        recording: { seconds: 120, narrators: [{ name: "Camille" }] },
      }),
      edition(22, { title: "La nuit : un conte", languages: ["fre"], covers: [8] }),
      // Earlier imports can have a confirmed link without the optional display data.
      record(23, RECORD_KINDS.edition, { work: id("work", 1), media: "ebook" }),
    ]);
    assert.equal(book.coverId, 8);
    assert.deepEqual(book.editions, [
      { format: "audio", asin: "B00AAAAAA1", imprint: "French" },
      { format: "ebook" },
    ]);
    assert.equal(book.minutes, 2);
    assert.deepEqual(book.narrators, ["Camille"]);
  });

  it("keeps the right number from a dual series statement and falls back to the edition subtitle", async () => {
    const book = await oneBook("Son of the Shadows", [
      edition(21, {
        title: "Son of the Shadows",
        media: "ebook",
        languages: ["bad!"],
        subtitle: "A paranormal romance",
        inSeries: [{ name: "Silhouette nocturne -- 46; The Gifted", position: "3" }],
      }),
    ]);
    assert.equal(book.description, "A paranormal romance");
    assert.deepEqual(book.series, [{ name: "The Gifted", place: "3" }]);
    assert.deepEqual(book.editions, [{ format: "ebook" }]);
  });

  it("uses the agreed store metadata for the selected recording and never guesses abridgement", async () => {
    for (const abridged of [true, false]) {
      const book = await oneBook("Voyage", [
        edition(21, {
          title: "Voyage",
          languages: ["eng"],
          media: "audio",
          subtitle: "Earlier",
          publishers: ["Earlier"],
        }),
        record(21, RECORD_KINDS.contributedEdition, {
          facts: {
            title: "Voyage",
            subtitle: "Le voyage",
            publisher: "Éditions du port",
            published: "2025",
            media: "audio",
            language: "fr-ca",
            abridged,
          },
          identifiers: [],
          sources: ["a", "b"],
        }),
      ]);
      assert.equal(book.description, "Le voyage");
      assert.equal(
        book.editions?.[0]?.imprint,
        "Éditions du port · 2025 · French · " + (abridged ? "Abridged" : "Unabridged"),
      );
    }
  });

  /**
   * Keep the record inside its own file, away from the first key. A read
   * exactly on a file boundary also checks the preceding file for matches.
   *
   * @param n - ID of the record under test.
   * @param rows - Record and any links stored under its key.
   * @returns The file containing the record.
   */
  function isolated(n: number, rows: NameEntry[]): NameFile {
    const lower = bytes(n);
    lower[15] = 0;
    const before = {
      ...record(0, RECORD_KINDS.person, { name: "Other" }),
      key: recordKey(lower),
      cid: lower,
    };
    const [file] = store("records", [before, ...rows], 100 + n);
    assert.ok(file);
    return file;
  }

  it("reads late ebooks without replacing the first choice, trusting foreign IDs or exceeding twelve reads", async () => {
    const work = id("work", 1);
    const keys = Array.from({ length: 15 }, (_, index) => 6 + index);
    const ebook = "9781101146460";
    // Edition 20 was reassigned to another work and 21 has no forward link.
    const owners = new Map<string, number>();
    const parts = [...keys, 21].map((n) => {
      const fields =
        n === 18
          ? { media: "audio", recording: { seconds: 660, narrators: [{ name: "The Reader" }] } }
          : n >= 19
            ? {
                media: "ebook",
                work: n === 20 ? id("work", 2) : work,
                identifiers: [["isbn", n === 19 ? ebook : "9780345539793"]],
              }
            : { media: "print" };
      const part = isolated(n, [edition(n, fields)]);
      owners.set(part.path, n);
      return part;
    });
    for (const audio of [false, true]) {
      const main = isolated(1, [
        record(1, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] }),
        ...keys.map((n) => record(1, RECORD_KINDS.editionOf, LINK_NAME, n)),
        ...(audio
          ? [record(1, RECORD_KINDS.audioEdition, { audio: [["asin", "B00AAAAAA1"]] }, 18)]
          : []),
      ]);
      const priority = vi.fn(async () => [21, 20, 19, 19, 6].map((n) => id("edition", n)));
      const inputs: BookFiles = {
        ...live(),
        manifest: { ...manifest, records: [main, ...parts] },
        priority,
      };
      const starts = vi.spyOn(inputs.footers, "get");
      const reply = await getBooks([work], inputs, true);
      const order = starts.mock.calls.flatMap(([path]) => owners.get(path) ?? []);
      starts.mockRestore();
      assert.deepEqual(priority.mock.calls, [[{ kind: "work", bytes: bytes(1) }]]);
      assert.equal(order.length, 12);
      assert.equal(new Set(order).size, 12);
      assert.deepEqual(order.slice(0, 3), [audio ? 18 : 6, 20, 19]);
      assert.ok(!order.includes(21));
      assert.ok(reply.ok && reply.value[0]);
      const book = reply.value[0];
      assert.deepEqual(
        book.editions?.find((e) => e.format === "ebook"),
        { format: "ebook", isbn: ebook },
      );
      assert.equal(book.ebookIsbns, undefined);
      if (audio) {
        assert.deepEqual(book.editions?.[0], { format: "audio", asin: "B00AAAAAA1" });
        assert.equal(book.minutes, 11);
      } else assert.equal(book.editions?.[0]?.format, "print");
    }
  });

  it("overlaps a cold priority page with the guaranteed recording and authors, then starts hinted formats first", async () => {
    const keys = Array.from({ length: 15 }, (_, i) => i + 6);
    const main = isolated(1, [
      record(1, RECORD_KINDS.work, { title: "Clock", authors: [id("person", 2)], subjects: [] }),
      record(1, RECORD_KINDS.audioEdition, { audio: [["isbn", "9780307969941"]] }, 6),
      ...keys.map((n) => record(1, RECORD_KINDS.editionOf, LINK_NAME, n)),
    ]);
    const author = isolated(2, [
      record(2, RECORD_KINDS.person, { name: "A. Writer", alternateNames: [] }),
    ]);
    const audio = isolated(6, [
      edition(6, { media: "audio", recording: { seconds: 120, narrators: [] } }),
    ]);
    const ebook = isolated(19, [
      edition(19, { media: "ebook", identifiers: [["isbn", "9781101146460"]] }),
    ]);
    const print = isolated(20, [
      edition(20, { media: "print", identifiers: [["isbn", "9780441569564"]] }),
    ]);
    const records = [
      main,
      author,
      audio,
      ...keys.slice(1, -2).map((n) => isolated(n, [edition(n, {})])),
      ebook,
      print,
    ];
    const priority = vi.fn(async () => {
      await new Promise((resolve) => setTimeout(resolve, 1400));
      return [19, 20, 6].map((n) => id("edition", n));
    });
    const delays = new Set([author.path, audio.path]);
    const files: BookFiles = {
      ...live(),
      priority,
      manifest: { ...manifest, records },
      readBlock: async (path, ...args) => {
        if (delays.delete(path)) await new Promise((resolve) => setTimeout(resolve, 2000));
        return readBlock(path, ...args);
      },
    };
    const starts = vi.spyOn(files.footers, "get");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const pending = getBooks([id("work", 1)], files);
      await vi.advanceTimersByTimeAsync(1);
      assert.equal(priority.mock.calls.length, 1);
      assert.deepEqual(
        starts.mock.calls.map(([path]) => path).sort(),
        [main.path, author.path, audio.path].sort(),
      );
      await vi.advanceTimersByTimeAsync(1400);
      // Neither the author nor recording has finished. Both new formats should already be in flight.
      assert.deepEqual(
        starts.mock.calls.slice(3, 5).map(([path]) => path),
        [ebook.path, print.path],
      );
      await vi.advanceTimersByTimeAsync(600);
      const reply = await pending;
      assert.ok(reply.ok && reply.value[0]);
      assert.deepEqual(reply.value[0].authors, ["A. Writer"]);
      assert.equal(reply.value[0].minutes, 2);
      assert.deepEqual(reply.value[0].editions, [
        { format: "audio", isbn: "9780307969941" },
        { format: "ebook", isbn: "9781101146460" },
        { format: "print", isbn: "9780441569564" },
      ]);
      assert.equal(starts.mock.calls.length, 14); // Work, author and twelve editions.
    } finally {
      starts.mockRestore();
      vi.useRealTimers();
    }
  });

  it("charges cold hints and stalled tail reads against the existing single-work window", async () => {
    const keys = Array.from({ length: 13 }, (_, i) => i + 6);
    const main = isolated(1, [
      record(1, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] }),
      ...keys.map((n) => record(1, RECORD_KINDS.editionOf, LINK_NAME, n)),
    ]);
    const records = [
      main,
      ...keys.map((n) => isolated(n, [edition(n, { media: "print", covers: [n] })])),
    ];
    const priority = vi.fn(() => new Promise<string[]>(() => {}));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      for (const [list, limit] of [
        [false, 5450],
        [true, 4150],
      ] as const) {
        const files: BookFiles = {
          ...live(),
          priority,
          manifest: { ...manifest, records },
          readBlock: (path, ...args) =>
            path === records[2]?.path ? new Promise(() => {}) : readBlock(path, ...args),
        };
        const done = vi.fn();
        const pending = getBooks([id("work", 1)], files, list);
        void pending.then(done);
        await vi.advanceTimersByTimeAsync(limit + 1);
        assert.equal(done.mock.calls.length, 1);
        const reply = await pending;
        assert.ok(reply.ok);
        assert.equal(reply.value[0]?.coverId, 6);
      }
      assert.equal(priority.mock.calls.length, 2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("falls back to the original sample when priorities are absent, damaged, unavailable or stale", async () => {
    const keys = Array.from({ length: 13 }, (_, i) => i + 6);
    const records = store(
      "records",
      [
        record(1, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] }),
        ...keys.map((n) => record(1, RECORD_KINDS.editionOf, LINK_NAME, n)),
        ...keys.map((n) => edition(n, { media: n === 18 ? "ebook" : "print", covers: [n] })),
      ],
      79,
    );
    const input: BookFiles = { ...live(), manifest: { ...manifest, records } };
    const ids = [id("work", 1)];
    const baseline = await getBooks(ids, input);
    assert.ok(baseline.ok && baseline.value[0]);
    assert.deepEqual(baseline.value[0].editions, [{ format: "print" }]);
    assert.equal(baseline.value[0].coverId, 6);
    const damaged = async (key: CatalogId) =>
      editionPriorities(async () => new Uint8Array(4096), key);
    for (const priority of [
      async () => [],
      damaged,
      async () => {
        throw Error("offline");
      },
      async () => [id("edition", 23)],
    ]) {
      const read = vi.fn(priority);
      assert.deepEqual(await getBooks(ids, { ...input, priority: read }), baseline);
      assert.equal(read.mock.calls.length, 1);
    }
    vi.useFakeTimers();
    try {
      const priority = vi.fn(() => new Promise<string[]>(() => {}));
      const stalled = getBooks(ids, { ...input, priority });
      await vi.advanceTimersByTimeAsync(2001);
      assert.equal(priority.mock.calls.length, 1);
      assert.deepEqual(await stalled, baseline);
    } finally {
      vi.useRealTimers();
    }
    const read = vi.fn(async () => [id("edition", 18)]);
    const result = await getBooks(ids, { ...input, priority: read });
    assert.ok(result.ok);
    assert.deepEqual(result.value[0]?.editions, [{ format: "print" }, { format: "ebook" }]);
    read.mockClear();
    await getBooks([...ids, id("work", 2)], { ...input, priority: read });
    await getBooks(ids, { ...live(), priority: read });
    assert.equal(read.mock.calls.length, 0);
  });

  it("reserves time for editions when the optional priority page stalls on a short list deadline", async () => {
    const keys = Array.from({ length: 13 }, (_, index) => index + 6);
    const main = isolated(1, [
      record(1, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] }),
      ...keys.map((n) => record(1, RECORD_KINDS.editionOf, LINK_NAME, n)),
    ]);
    const ebook = { format: "ebook", isbn: "9781101146460" };
    const records = [
      main,
      ...keys.map((n) =>
        isolated(n, [
          edition(
            n,
            n === 6
              ? { media: "ebook", identifiers: [["isbn", ebook.isbn]], covers: [42] }
              : { media: "print" },
          ),
        ]),
      ),
    ];
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      for (const purpose of ["recommend", "series"] as const) {
        const priority = vi.fn(() => new Promise<string[]>(() => {}));
        const files = { ...live(), manifest: { ...manifest, records }, priority };
        const starts = vi.spyOn(files.footers, "get");
        const pending = getBooks([id("work", 1)], files, true, purpose, Date.now() + 80);
        await vi.advanceTimersByTimeAsync(81);
        const reply = await pending;
        assert.equal(priority.mock.calls.length, 1);
        assert.ok(reply.ok);
        assert.equal(reply.value[0]?.coverId, 42);
        assert.deepEqual(reply.value[0]?.editions, [ebook, { format: "print" }]);
        assert.equal(starts.mock.calls.length, 13); // One work and twelve editions.
        starts.mockRestore();
      }
      // A timer can fire late. Keep a completed prefetch, but start no tail reads.
      const files = {
        ...live(),
        manifest: { ...manifest, records },
        priority: () => new Promise<string[]>(() => {}),
      };
      const starts = vi.spyOn(files.footers, "get");
      const until = Date.now() + 80;
      const late = getBooks([id("work", 1)], files, true, "recommend", until);
      await vi.advanceTimersByTimeAsync(1);
      vi.setSystemTime(until);
      await vi.advanceTimersByTimeAsync(81);
      const reply = await late;
      assert.ok(reply.ok);
      assert.deepEqual(reply.value[0]?.editions, [ebook]);
      assert.equal(reply.value[0]?.coverId, 42);
      assert.equal(starts.mock.calls.length, 2);
      starts.mockRestore();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shares 30 edition reads round-robin and reassigns slots from short works", async () => {
    const requests = [1, 2, 3, 4].map((n) => id("work", n));
    const owners = new Map<string, number>();
    const records: NameFile[] = [];
    const read = requests.map(() => new Set<string>());
    let next = 5;
    for (const [index, work] of requests.entries()) {
      const n = index + 1;
      const links = [record(n, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] })];
      for (let i = 0; i < (n === 1 ? 1 : 14); i++) {
        const key = next++;
        links.push(record(n, RECORD_KINDS.editionOf, LINK_NAME, key));
        const part = isolated(key, [edition(key, { work, media: "print" })]);
        owners.set(part.path, index);
        records.push(part);
      }
      records.push(isolated(n, links));
    }
    records.sort((a, b) => a.first.localeCompare(b.first));
    const bookFiles: BookFiles = {
      ...live(),
      manifest: { ...manifest, records },
      readBlock: async (path, ...args) => {
        const owner = owners.get(path);
        if (owner !== undefined) read[owner]?.add(path);
        return readBlock(path, ...args);
      },
    };
    const starts = vi.spyOn(bookFiles.footers, "get");
    const list = await getBooks([...requests, requests[0]!], bookFiles, true);
    assert.ok(list.ok);
    assert.deepEqual(
      list.value.map((b) => b.id),
      requests,
    );
    assert.deepEqual(
      read.map((s) => s.size),
      [1, 10, 10, 9],
    );
    // First choices follow work arrival. All later rounds follow request
    // order, including the two remaining slots in the final round.
    const order = starts.mock.calls.flatMap(([path]) => owners.get(path) ?? []);
    assert.deepEqual(order.slice(0, 4).sort(), [0, 1, 2, 3]);
    assert.deepEqual(order.slice(4), [...Array.from({ length: 8 }, () => [1, 2, 3]).flat(), 1, 2]);
    starts.mockRestore();
    for (const set of read) set.clear();
    await getBooks([requests[1]!], bookFiles);
    assert.deepEqual(
      read.map((s) => s.size),
      [0, 12, 0, 0],
    );
  });

  it("overlaps only guaranteed editions, reuses failures and ignores late works", async () => {
    const work = (n: number, keys: number[], title = "Clock") =>
      isolated(n, [
        record(n, RECORD_KINDS.work, { title, authors: [], subjects: [] }),
        ...keys.map((key) => record(n, RECORD_KINDS.editionOf, LINK_NAME, key)),
      ]);
    const jacket = (n: number, owner: number) =>
      isolated(n, [edition(n, { work: id("work", owner), media: "print", covers: [n] })]);
    const late = work(4, [26]);
    const preferred = jacket(21, 1);
    const failed = jacket(24, 3);
    const records = [
      work(1, [21, 22]),
      work(2, [21, 23]), // A duplicate link cannot lend the first work's jacket.
      work(3, [24, 25]),
      late,
      work(5, [27], ""),
      preferred,
      jacket(22, 1),
      jacket(23, 2),
      failed,
      jacket(25, 3),
      jacket(26, 4),
      jacket(27, 5),
    ];
    const waits = new Map([
      [late.path, 4000],
      [preferred.path, 4500],
    ]);
    const bookFiles: BookFiles = {
      ...live(),
      manifest: { ...manifest, records },
      readBlock: async (path, ...args) => {
        if (path === failed.path) throw new Error("Edition unavailable");
        const delay = waits.get(path);
        if (delay) {
          waits.delete(path);
          await new Promise((resolve) => setTimeout(resolve, delay));
        }
        return readBlock(path, ...args);
      },
    };
    const starts = vi.spyOn(bookFiles.footers, "get");
    const editions = () => starts.mock.calls.slice(5).map(([path]) => path);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const list = getBooks(
        [1, 2, 3, 4, 5, 1].map((n) => id("work", n)),
        bookFiles,
        true,
      );
      await vi.advanceTimersByTimeAsync(2999);
      assert.deepEqual(editions().sort(), [preferred.path, failed.path].sort());
      await vi.advanceTimersByTimeAsync(2);
      const expected = records
        .slice(5, 10)
        .map((file) => file.path)
        .sort();
      assert.deepEqual(editions().sort(), expected);
      // The first choice finishes last, after the 3 s work window but
      // within the following 3.2 s for editions. It still wins the tie.
      await vi.advanceTimersByTimeAsync(3200);
      const reply = await list;
      assert.ok(reply.ok);
      assert.deepEqual(
        reply.value.map((book) => book.coverId),
        [21, 23, 25],
      );
      assert.deepEqual(editions().sort(), expected);
    } finally {
      starts.mockRestore();
      vi.useRealTimers();
    }
  });

  it("retains completed list results when another work fails and one edition stalls", async () => {
    const first = store(
      "records",
      [
        record(1, RECORD_KINDS.work, { title: "Clock", authors: [], subjects: [] }),
        record(1, RECORD_KINDS.editionOf, LINK_NAME, 21),
        record(1, RECORD_KINDS.editionOf, LINK_NAME, 22),
      ],
      61,
    );
    const broken = store(
      "records",
      [record(2, RECORD_KINDS.work, { title: "Other", authors: [], subjects: [] })],
      62,
    );
    const fast = isolated(21, [edition(21, { media: "print", covers: [42] })]);
    const slow = isolated(22, [edition(22, { media: "audio" })]);
    let delayed: Promise<void> | undefined;
    const bookFiles: BookFiles = {
      ...live(),
      manifest: { ...manifest, records: [...first, ...broken, fast, slow] },
      readBlock: async (path, ...args) => {
        if (path === broken[0]?.path) throw new Error("Unavailable");
        if (path === slow.path)
          await (delayed ??= new Promise<void>((resolve) => setTimeout(resolve, 5000)));
        return readBlock(path, ...args);
      },
    };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const ids = [id("work", 1), id("work", 2)];
      const now = Date.now();
      const late = getBooks(ids, bookFiles, true, "recommend", now + 4000);
      const spare = getBooks(ids, bookFiles, true, "series", now + 6000);
      const expired = await getBooks(ids, bookFiles, true, "recommend", now);
      assert.deepEqual(expired, { ok: true, value: [] });
      const list = getBooks(ids, bookFiles, true);
      const recommendations = getBooks(ids, bookFiles, true, "recommend");
      const stuck = getBooks(
        ids,
        {
          ...bookFiles,
          footers: live().footers,
          readBlock: (path, ...args) =>
            path === slow.path ? new Promise<never>(() => {}) : bookFiles.readBlock(path, ...args),
        },
        true,
        "recommend",
      );
      await vi.advanceTimersByTimeAsync(3201);
      const reply = await list;
      assert.ok(reply.ok);
      assert.equal(reply.value.length, 1);
      assert.equal(reply.value[0]?.coverId, 42);
      assert.deepEqual(reply.value[0]?.editions, [{ format: "print" }]);
      await vi.advanceTimersByTimeAsync(800);
      assert.deepEqual(await late, reply);
      await vi.advanceTimersByTimeAsync(3000);
      const longer = await recommendations;
      assert.deepEqual(await spare, longer);
      assert.ok(longer.ok);
      assert.deepEqual(longer.value[0]?.editions?.map(({ format }) => format).sort(), [
        "audio",
        "print",
      ]);
      assert.deepEqual(reply.value[0]?.editions, [{ format: "print" }]);
      assert.deepEqual(await stuck, reply);
    } finally {
      vi.useRealTimers();
    }
  });

  it("groups confirmed formats without borrowing identifiers from other editions", async () => {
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

  it("exposes the optional edition range only on its matching catalog generation", async () => {
    const readRange = vi.fn(async () => new Uint8Array(4096));
    for (const [at, snapshot] of [PRIORITY_GENERATION, generation].entries()) {
      const body = JSON.stringify({
        version: 1,
        generation: snapshot,
        indexSizes: manifest.indexSizes,
      });
      const bucket = memoryBucket(new Map([[MANIFEST_KEY, new TextEncoder().encode(body)]]));
      const deps = { bucket, readRange, readBlock, now: () => 30_000 + at * 10_000 };
      const got = await withBookFiles(deps, async ({ priority }) => {
        if (priority) await priority({ kind: "work", bytes: bytes(1) });
        return { ok: true, value: !!priority };
      });
      assert.deepEqual(got, { ok: true, value: at === 0 });
    }
    assert.equal(readRange.mock.calls.length, 1);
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
