// The search over described works, its files and their build.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { EditionNames } from "./edition-names.ts";
import { formatId } from "./ids.ts";
import { keyBytes } from "./records.ts";
import {
  BOOK_READS,
  CenterCache,
  weighSets,
  searchBooks,
  type Found,
  type SearchSet,
} from "./search.ts";
import {
  COMMON_SHARE,
  groupVectors,
  parseSearchLine,
  seededRandom,
  WordIndex,
  wordText,
} from "./search-build.ts";
import {
  addPostings,
  findTerm,
  PAGE_ENTRIES,
  readCenters,
  rowBytes,
  searchFilePath,
  SearchRows,
  TERM_PAGE,
  termPage,
  vectorUnit,
  writeCenters,
  writePostings,
  writeSearchRow,
  TermFile,
  type TermEntry,
} from "./search-files.ts";
import { searchTerms, termHash, type TermHash } from "./search-terms.ts";
import { memoryRanges } from "./test-support/memory-bucket.ts";
import {
  DIMS,
  keyOf,
  REVISION,
  searchSet,
  vectorOf,
  type TestWork,
} from "./test-support/search-set.ts";

/**
 * A work's catalog id.
 *
 * @param n - The test work's number.
 * @returns The id in text form.
 */
function idOf(n: number): string {
  return formatId({ kind: "work", bytes: keyBytes(keyOf(n)) });
}

/** Works about nothing in particular, each along its own mix of dimensions. */
const FILLER: TestWork[] = Array.from({ length: 200 }, (_, i) => ({
  n: 1000 + i,
  title: `Volume ${i}`,
  description: `A report ${i % 2 === 0 ? "from the shelf" : "numbered"}`,
  near: { [8 + (i % 8)]: 1, [8 + ((i * 3 + 1) % 8)]: 0.5 },
}));

/** Dimension 0 is grief, 1 is the sea. */
const WORKS: TestWork[] = [
  {
    n: 1,
    title: "The Keeper",
    authors: ["Ann Ito", "Bo Lind"],
    description: "A lighthouse keeper mourns by the <b>sea</b>; grief comes with the tide.",
    near: { 0: 1, 1: 1 },
  },
  { n: 2, title: "Letting Go", description: "A widow learns to live alone.", near: { 0: 1 } },
  { n: 3, title: "Tax Grief", description: "Forms and how to fill them in.", near: { 9: 1 } },
  { n: 4, title: "the keeper!", authors: ["Ann Ito"], description: "Grief.", near: { 0: 1, 1: 1 } },
  ...FILLER,
];

/**
 * A set as a search reads it.
 *
 * @param works - Its works.
 * @returns The set and its files.
 */
function live(works: readonly TestWork[] = WORKS): SearchSet & { files: Map<string, Uint8Array> } {
  const { files, manifest } = searchSet(works);
  return { files, manifest, readRange: memoryRanges(files), centers: new CenterCache() };
}

/**
 * Searches with a vector.
 *
 * @param text - The search.
 * @param near - Its vector, by dimension; none searches by words alone.
 * @param set - The set.
 * @param limit - Most works wanted.
 * @returns What was found.
 */
function find(
  text: string,
  near: Readonly<Record<number, number>> | undefined,
  set: SearchSet,
  limit = 10,
): Promise<Found> {
  const vector = near && { revision: REVISION, vector: vectorOf(near) };
  return searchBooks(text, limit, Promise.resolve(vector), set);
}

describe("searchBooks", () => {
  it("puts a work that fits by words and meaning before one that fits by either", async () => {
    const got = await find("grief by the sea", { 0: 1, 1: 0.6 }, live());
    assert.equal(got.meaning, true);
    const ids = got.books.map((b) => b.id);
    // One copy of The Keeper: the other reads the same.
    assert.ok(ids[0] === idOf(1));
    assert.ok(!ids.includes(idOf(4)));
    assert.ok(ids.includes(idOf(2)), "by meaning alone");
    assert.ok(ids.includes(idOf(3)), "by a word alone");
    assert.deepEqual(got.books[0]?.title, "The Keeper");
    assert.deepEqual(got.books[0]?.authors, ["Ann Ito", "Bo Lind"]);
    const scores = got.books.map((b) => b.score);
    assert.deepEqual(
      scores,
      scores.toSorted((a, b) => b - a),
    );
    assert.ok(scores.every((s) => s > 0 && s <= 1));
  });

  it("goes by words alone without a vector or with another model's", async () => {
    const set = live();
    const other = { revision: "r2", vector: vectorOf({ 0: 1 }) };
    const short = { revision: REVISION, vector: new Float32Array(3) };
    for (const vector of [undefined, other, short]) {
      const got = await searchBooks("grief", 10, Promise.resolve(vector), set);
      assert.equal(got.meaning, false);
      assert.deepEqual(
        new Set(got.books.map((b) => b.id)),
        new Set([idOf(4), idOf(3), idOf(1)].slice(0, 2)),
      );
    }
  });

  it("finds by meaning when no word of the search tells works apart", async () => {
    // "report" is in nearly every work, "zebra" in none.
    for (const text of ["report", "zebra"]) {
      const got = await find(text, { 0: 1 }, live());
      assert.equal(got.books[0]?.id, idOf(2), text);
    }
    assert.deepEqual((await find("zebra report", undefined, live())).books, []);
  });

  it("tells apart works whose titles or first authors only differ where a row cuts them", async () => {
    const long = "The Grief Chronicles ".repeat(10);
    const huge = "Grief ".repeat(100);
    const by = "Committee ".repeat(10);
    const { files, manifest } = searchSet([
      { n: 1, title: `${long}Volume 1`, authors: ["Ann Ito"], near: { 0: 1 } },
      { n: 2, title: `${long}Volume 2`, authors: ["Ann Ito"], near: { 0: 1 } },
      { n: 3, title: `${long.toUpperCase()}Volume 2!`, authors: ["Ann Ito"], near: { 0: 1 } },
      { n: 4, title: `${huge}1`, near: { 0: 1 } },
      { n: 5, title: `${huge}2`, near: { 0: 1 } },
      // The first half of these two hashes is the same.
      { n: 8, title: "harbor mystery 50295", authors: ["Ann Ito"], near: { 0: 1 } },
      { n: 9, title: "harbor mystery 142828", authors: ["Ann Ito"], near: { 0: 1 } },
      { n: 6, title: "Report", authors: [`${by}One`], near: { 0: 1 } },
      { n: 7, title: "Report", authors: [`${by}Two`], near: { 0: 1 } },
      ...Array.from({ length: 60 }, (_, i) => ({ n: 10 + i, title: `V ${i}`, near: { 5: 1 } })),
    ]);
    const set = { manifest, readRange: memoryRanges(files), centers: new CenterCache() };
    const got = await find("sorrow", { 0: 1 }, set);
    const ids = got.books.map((b) => b.id);
    assert.deepEqual(new Set(ids), new Set([1, 2, 4, 5, 6, 7, 8, 9].map(idOf)));
  });

  it("puts the nearest first among works that all count in full", async () => {
    // So few near ones among so many are all past where the scale ends.
    const few: TestWork[] = [0.3, 0.1, 0, 0.2].map((off, i) => ({
      n: i + 1,
      title: `Near ${i}`,
      near: { 0: 1, 1: off },
    }));
    const far = Array.from({ length: 1000 }, (_, i) => ({
      n: 1000 + i,
      title: `Far ${i}`,
      near: { [8 + (i % 8)]: 1 },
    }));
    const { books } = await find("zebra", { 0: 1 }, live([...few, ...far]), 3);
    assert.deepEqual(
      books.map(({ id, score }) => [id, score]),
      [3, 2, 4].map((n) => [idOf(n), 0.5]),
    );
  });

  it("answers no more than asked, and holds a limit to its bounds", async () => {
    const set = live();
    for (const [limit, most] of [
      [1, 1],
      [0, 1],
      [1000, 50],
      [Number.NaN, 10],
    ] as const) {
      const got = await find("shelf", undefined, set, limit);
      assert.equal(got.books.length, most, `${limit}`);
    }
  });

  it("reads the centers once, and again after a failed read or a new set", async () => {
    const { files, manifest } = searchSet(WORKS);
    const ranges = memoryRanges(files);
    let reads = 0;
    let broken = true;
    const set: SearchSet = {
      manifest,
      centers: new CenterCache(),
      readRange: (path, offset, length) => {
        if (path.endsWith("centers.bin")) {
          reads++;
          if (broken) return Promise.reject(new Error("down"));
        }
        return ranges(path, offset, length);
      },
    };
    assert.equal((await find("grief", undefined, set)).meaning, false);
    assert.equal(
      (
        await searchBooks(
          "grief",
          5,
          Promise.resolve({ revision: "wrong", vector: vectorOf({ 0: 1 }) }),
          set,
        )
      ).meaning,
      false,
    );
    assert.equal(reads, 0);
    await assert.rejects(find("grief", { 0: 1 }, set), /down/);
    broken = false;
    await find("grief", { 0: 1 }, set);
    await find("sea", { 1: 1 }, set);
    assert.equal(reads, 2);
    const next = searchSet(WORKS, "s2");
    const nextRanges = memoryRanges(next.files);
    await find("grief", { 0: 1 }, { ...set, manifest: next.manifest, readRange: nextRanges });
    assert.ok((await find("grief", { 0: 1 }, set)).meaning);
    assert.equal(reads, 3);
  });

  it("goes by words alone when the centers are damaged", async () => {
    const set = live();
    set.files.get(searchFilePath("s1", "centers"))?.fill(255);
    const got = await find("grief", { 0: 1 }, set);
    assert.equal(got.meaning, false);
    assert.ok(got.books.length > 0);
  });
});

describe("search words", () => {
  it("fold case, accents, apostrophes and endings", () => {
    assert.deepEqual(searchTerms("Don't MOURN: mourning, Mourned — Élan"), [
      "dont",
      "mourn",
      "mourn",
      "mourn",
      "elan",
    ]);
    assert.deepEqual(searchTerms("Straße Łódź Ærø"), searchTerms("strasse lodz aero"));
    assert.deepEqual(searchTerms("море и 1984"), ["море", "и", "1984"]);
    assert.deepEqual(searchTerms(`… !? ${"x".repeat(41)}`), []);
  });
});

describe("search files", () => {
  it("round-trip a row, cutting between characters and whole authors", () => {
    const vector = Int8Array.from({ length: DIMS }, (_, i) => i - 8);
    const bytes = new Uint8Array(rowBytes(DIMS));
    writeSearchRow(
      {
        id: keyBytes(keyOf(7)),
        vector,
        title: "é".repeat(90),
        authors: ["Line\nBreak", "B".repeat(70), "C"],
      },
      bytes,
    );
    const rows = new SearchRows(3, bytes, DIMS);
    const { copyKey, ...work } = rows.work(0) ?? {};
    assert.equal(typeof copyKey, "bigint");
    assert.deepEqual(work, { id: idOf(7), title: "é".repeat(80), authors: ["Line Break"] });
    assert.equal(rows.work(1), undefined);
    assert.equal(rows.work(-1), undefined);
    const query = Float32Array.from(vector, (v) => v * vectorUnit(vector));
    assert.ok(Math.abs((rows.closeness(query)[0] ?? 0) - 1) < 1e-6);
    // Text lengths past the row and a scale that is no number are damage.
    bytes[20] = 255;
    assert.equal(rows.work(0), undefined);
    bytes.fill(255, 16, 20);
    assert.equal(rows.closeness(query)[0], 0);
  });

  it("round-trip every stem of a table that needs more pages than first tried", () => {
    // Hashes that pile onto a few pages make the first size too small.
    const terms = Array.from({ length: 3 * PAGE_ENTRIES }, (_, i): [TermHash, TermEntry] => [
      [i % 3 === 0 ? i * 5 : i, i],
      { works: i + 1, offset: i * 10, length: 10 },
    ]);
    const table = new TermFile();
    for (const [hash, entry] of terms) table.add(hash, entry);
    const file = table.bytes();
    const size = terms.length * 10;
    for (const [hash, entry] of terms) {
      const page = termPage(hash, file.length / TERM_PAGE) * TERM_PAGE;
      const bytes = file.subarray(page, page + TERM_PAGE);
      assert.deepEqual(findTerm(bytes, hash, size), entry);
      assert.equal(findTerm(bytes, [hash[0], hash[1] + 1], size), undefined);
    }
    const [hash, entry] = terms[4] as [TermHash, TermEntry];
    const page = termPage(hash, file.length / TERM_PAGE) * TERM_PAGE;
    // A list past the end of the postings, and a page cut short.
    assert.equal(
      findTerm(file.subarray(page, page + TERM_PAGE), hash, entry.offset + 9),
      undefined,
    );
    assert.equal(findTerm(file.subarray(page, page + 100), hash, size), undefined);
  });

  it("refuses centers that do not cover the works in order", () => {
    const manifest = { ...searchSet(WORKS).manifest, clusters: 2, sample: 1, works: 9 };
    const centers = {
      starts: Uint32Array.of(0, 4, 9),
      centers: new Int8Array(2 * DIMS).fill(3),
      centerUnits: Float32Array.of(0.5, 0.25),
      sample: new Int8Array(DIMS).fill(-1),
      sampleUnits: Float32Array.of(1),
    };
    assert.deepEqual(readCenters(writeCenters(centers), manifest), centers);
    for (const starts of [
      [1, 4, 9],
      [0, 4, 8],
      [0, 10, 9],
    ])
      assert.equal(
        readCenters(writeCenters({ ...centers, starts: Uint32Array.from(starts) }), manifest),
        undefined,
      );
    const units = { ...centers, centerUnits: Float32Array.of(Number.NaN, 1) };
    assert.equal(readCenters(writeCenters(units), manifest), undefined);
    assert.equal(readCenters(writeCenters(centers).subarray(1), manifest), undefined);
  });
});

describe("the build", () => {
  it("groups near vectors, keeps every work once, and repeats for a seed", () => {
    const random = seededRandom(5);
    const works = 600;
    const bytes = new Int8Array(works * DIMS);
    for (let i = 0; i < works; i++) {
      bytes[i * DIMS + (i % 6)] = 120;
      for (let d = 6; d < DIMS; d++) bytes[i * DIMS + d] = Math.floor(random() * 20);
    }
    const options = { clusters: 9, sample: 50, seed: 3 };
    const { order, centers } = groupVectors({ bytes, dims: DIMS }, options);
    assert.deepEqual(
      Array.from(order).sort((a, b) => a - b),
      Array.from({ length: works }, (_, i) => i),
    );
    assert.equal(centers.sampleUnits.length, 50);
    // Six kinds of work: how many share their cluster with most of its kind.
    let together = 0;
    for (let c = 0; c < centers.centerUnits.length; c++) {
      const kinds = new Uint32Array(6);
      for (const work of order.subarray(centers.starts[c], centers.starts[c + 1]))
        kinds[work % 6]!++;
      together += Math.max(...kinds);
    }
    assert.ok(together > 0.6 * works, `${together} of ${works}`);
    assert.deepEqual(groupVectors({ bytes, dims: DIMS }, options).order, order);
  });

  it("copes with works that are all alike or have no direction", () => {
    for (const value of [0, 50]) {
      const bytes = new Int8Array(40 * DIMS).fill(value);
      const { order, centers } = groupVectors({ bytes, dims: DIMS }, { clusters: 4 });
      assert.equal(new Set(order).size, 40);
      assert.equal(centers.starts.at(-1), 40);
      assert.ok(centers.centers.every((v) => Number.isFinite(v)));
    }
  });

  it("weighs a word by its repeats and the text's length, and leaves out common ones", () => {
    const words = new WordIndex();
    const add = (text: string): void => words.add({ terms: searchTerms(text) });
    add("whale whale whale ship");
    add(`whale ${"filler ".repeat(300)}`);
    for (let i = 0; i < 20; i++) add(`ship ${i}`);
    const order = Uint32Array.from({ length: 22 }, (_, i) => 21 - i);
    const lists = [...words.lists(order)];
    const of = (word: string): (typeof lists)[number] | undefined =>
      lists.find((l) => l.hash.join() === termHash(word).join());
    const whale = new Float32Array(22);
    addPostings(Uint8Array.from(of("whale")?.list ?? []), 1, whale);
    // Rows are reversed, so the first work is the last row.
    assert.equal(of("whale")?.works, 2);
    assert.ok((whale[21] ?? 0) > 0.7 && (whale[20] ?? 1) < 0.2);
    assert.equal(whale.filter((v) => v > 0).length, 2);
    assert.ok(21 / 22 > COMMON_SHARE);
    assert.deepEqual(of("ship"), { hash: termHash("ship"), works: 21, list: [] });
  });

  it("round-trips row numbers of any size", () => {
    const rows = [0, 1, 127, 128, 129, 16_512, 2_113_664, 3_999_999];
    const totals = new Float32Array(4_000_000);
    addPostings(
      Uint8Array.from(writePostings(rows.map((row) => ({ row, weight: 255 })))),
      2,
      totals,
    );
    assert.deepEqual(
      rows.map((row) => totals[row]),
      rows.map(() => 2),
    );
    assert.equal(
      totals.reduce((sum, v) => sum + v, 0),
      2 * rows.length,
    );
  });

  it("reads the export's lines and refuses others", () => {
    const line = {
      id: keyOf(5),
      title: "T",
      authors: ["A"],
      series: ["S"],
      genres: ["G"],
      description: "<p>One &amp; two</p>",
    };
    const work = parseSearchLine(JSON.stringify(line));
    assert.equal(work.key, keyOf(5));
    assert.equal(wordText(work), "T\nA\nS\nG\nOne & two");
    for (const bad of [{ id: "5" }, { title: 1 }, { authors: "A" }, { genres: [1] }])
      assert.throws(() => parseSearchLine(JSON.stringify({ ...line, ...bad })), SyntaxError);
  });
});

it("reuses one final cluster range without scoring its tail or exceeding the extra byte cap", async () => {
  const { manifest, files } = searchSet(WORKS);
  const bytes = files.get(searchFilePath(manifest.generation, "works"));
  assert.ok(bytes);
  const stride = rowBytes(DIMS);
  const ranges: number[] = [];
  const run = async (total: number, nearWorks: number, alignClusters: boolean) => {
    const axis = Int8Array.from(vectorOf({ 0: 1 }));
    const result = await weighSets(
      "",
      10,
      Promise.resolve({ revision: REVISION, vector: vectorOf({ 0: 1 }) }),
      [
        {
          manifest: { ...manifest, works: total },
          alignClusters,
          read: async (file, offset, length) => {
            assert.equal(file, "works");
            ranges.push(length);
            return bytes.slice(offset, offset + length);
          },
          centers: async () => ({
            starts: Uint32Array.of(0, total),
            centers: axis,
            centerUnits: Float32Array.of(1),
            sample: Int8Array.from([...axis, ...new Int8Array(DIMS * 7)]),
            sampleUnits: Float32Array.of(1, 0, 0, 0, 0, 0, 0, 0),
          }),
        },
      ],
      { ...BOOK_READS, nearWorks },
    );
    assert.ok(result.meaning);
    assert.ok(result.candidates.length);
    assert.ok(result.candidates.every((c) => c.rows.count === nearWorks));
    return result.candidates.map((c) => c.rows.key(c.at));
  };
  const plain = await run(WORKS.length, 100, false);
  assert.deepEqual(await run(WORKS.length, 100, true), plain);
  await run(WORKS.length, 101, true);
  await run(100 + Math.ceil((512 * 1024) / stride) + 1, 100, true);
  assert.deepEqual(ranges, [
    100 * stride,
    WORKS.length * stride,
    WORKS.length * stride,
    100 * stride,
  ]);
});

it("ranks edition names, author forms and series above incidental mentions", async () => {
  const names = new EditionNames();
  const work = idOf(1);
  names.want(work);
  for (let i = 0; i < 12; i++)
    names.add({
      work,
      title: i === 0 ? "Unrelated" : "The English Name",
      series: ["Moon Cycle #2"],
    });
  names.add({ work: idOf(3), title: "Other", series: [] });
  assert.equal(names.of(work).editions, 12);
  const set = live([
    { n: 1, title: "El nombre", authors: ["J. R. Green"], names: names.of(work) },
    { n: 2, title: "The English Name", names: names.of(idOf(2)) },
    { n: 3, title: "Review", description: "English name Green Moon Cycle" },
    ...Array.from({ length: 50 }, (_, i) => ({ n: 10 + i, title: "Volume", near: { 3: 1 } })),
  ]);
  for (const text of [
    "English Name",
    "English Name by JR Green",
    "Moon Cycle series",
    "El nombre Green",
  ]) {
    for (const vector of [undefined, { 3: 1 }])
      assert.equal((await find(text, vector, set)).books[0]?.id, work, text);
  }
  assert.deepEqual((await find("Unrelated", undefined, set)).books, []);
});

it("reserves alternate-title promotions for distinct works before copy grouping", async () => {
  const set = live([
    ...[1, 2, 3, 4].map((n) => ({
      n,
      title: n === 4 ? "Distant coast" : "Ocean voyage",
      authors: ["Ann Ito"],
      names: {
        editions: n === 4 ? 3 : 10,
        titles: [["Overseas", n === 4 ? 3 : 10] as [string, number]],
        series: [],
      },
    })),
    ...FILLER,
  ]);
  const result = await find("Overseas", undefined, set);
  assert.deepEqual(
    result.books.map((b) => b.title),
    ["Ocean voyage", "Distant coast"],
  );
});

it("prefers the credited author to repeated description mentions even in saved sets", async () => {
  for (const names of [undefined, { editions: 1, titles: [], series: [] }]) {
    const set = live([
      {
        n: 1,
        title: "A voyage",
        authors: ["Jeanne Kelly"],
        description: "Paola Renzi Paola Renzi",
        ...(names ? { names } : {}),
      },
      {
        n: 2,
        title: "The coast",
        authors: ["Paola Renzi"],
        description: "A dangerous ocean crossing",
        ...(names ? { names } : {}),
      },
      ...FILLER,
    ]);
    assert.equal((await find("Paola Renzi", undefined, set)).books[0]?.id, idOf(2));
  }
});

it("charges every ranked title posting against the shared list allowance", async () => {
  const { manifest, files } = searchSet([
    { n: 1, title: "Thistle", names: { editions: 2, titles: [], series: [] } },
    ...FILLER,
  ]);
  const requested = async (postingBytes: number) => {
    const sizes: number[] = [];
    await weighSets(
      "Thistle",
      10,
      Promise.resolve(undefined),
      [
        {
          manifest,
          titles: "ranked",
          centers: async () => undefined,
          read: async (file, start, length) => {
            if (file === "postings") sizes.push(length);
            return files
              .get(searchFilePath(manifest.generation, file))!
              .slice(start, start + length);
          },
        },
      ],
      { ...BOOK_READS, postingBytes },
    );
    return sizes;
  };
  const both = await requested(BOOK_READS.postingBytes);
  assert.equal(both.length, 2);
  assert.deepEqual(await requested(both[0]!), [both[0]]);
  assert.deepEqual(await requested(0), []);
});

it("removes one article from edition-only series names, both with and without a suffix", async () => {
  for (const name of ["The A-List", "The A-List series"]) {
    const set = live([
      { n: 1, title: "A Hidden Volume", names: { editions: 10, titles: [], series: [[name, 10]] } },
      ...FILLER,
    ]);
    assert.equal((await find("The A-List series", undefined, set)).books[0]?.id, idOf(1));
    assert.ok(!(await find("List", undefined, set)).books.some((book) => book.id === idOf(1)));
  }
});

it("does not add up title levels across overlapping aliases", async () => {
  for (const alias of [false, true]) {
    const set = live([
      {
        n: 1,
        title: "Harbor series",
        authors: ["A"],
        names: { editions: 10, titles: alias ? [["Harbor", 10]] : [], series: [] },
      },
      {
        n: 2,
        title: "Harbor series",
        authors: ["B"],
        names: { editions: 50, titles: [], series: [] },
      },
      ...FILLER,
    ]);
    const result = await find("Harbor series", undefined, set);
    assert.deepEqual(
      result.books.slice(0, 2).map((b) => b.id),
      [idOf(2), idOf(1)],
    );
  }
});

it("orders author credits before maximum-weight incidental postings even at the score ceiling", async () => {
  // Whole terms produce the same 255 posting weights as a saturated description.
  const set = live([
    {
      n: 1,
      title: "Other",
      authors: ["Someone Else"],
      description: "Paola Renzi ".repeat(255),
      whole: ["paola", "renzi"],
    },
    { n: 2, title: "Sea Voyage", authors: ["Paola Renzi"] },
    ...FILLER,
  ]);
  const { books } = await find("Paola Renzi", undefined, set);
  assert.deepEqual(
    books.slice(0, 2).map(({ id, score }) => [id, score]),
    [
      [idOf(2), 1],
      [idOf(1), 1],
    ],
  );
});

it("keeps lexical alternatives when many highly ranked titles are copies", async () => {
  const set = live([
    ...Array.from({ length: 60 }, (_, i) => ({
      n: i + 1,
      title: "Harbor",
      authors: ["A. Moss"],
      names: { editions: 40, titles: [], series: [] },
      description: "A voyage across the ocean. ".repeat(30),
    })),
    { n: 99, title: "Other harbor", authors: ["B. Bush"] },
    ...FILLER,
  ]);
  const result = await find("Harbor", undefined, set);
  assert.deepEqual(
    result.books.map((book) => book.title),
    ["Harbor", "Other harbor"],
  );
});

it("replaces removed ranked titles even when ordinary lexical hits fill a page", async () => {
  const { files, manifest } = searchSet([
    ...Array.from({ length: 9 }, (_, i) => ({
      n: i + 1,
      title: "Harbor",
      authors: ["Writer " + i],
      names: { editions: i === 8 ? 5 : 80, titles: [], series: [] },
    })),
    ...Array.from({ length: 80 }, (_, i) => ({ n: 100 + i, title: "Other harbor " + i })),
    ...FILLER,
  ]);
  const removed = new Set(Array.from({ length: 8 }, (_, i) => keyOf(i + 1)));
  let count = 0;
  const result = await weighSets(
    "Harbor",
    1,
    Promise.resolve(undefined),
    [
      {
        manifest,
        titles: "ranked",
        centers: async () => undefined,
        gone: async () => (key) => removed.has(key),
        read: async (file, start, length) => {
          if (file === "works") count += length / rowBytes(manifest.dims);
          return files.get(searchFilePath(manifest.generation, file))!.slice(start, start + length);
        },
      },
    ],
    BOOK_READS,
  );
  const winner = result.candidates[0]!;
  assert.equal(winner.rows.key(winner.at), keyOf(9));
  assert.ok(count <= 4 + 8 + 512);
});

it("refills a full page of duplicate aliases before ordinary word hits", async () => {
  const set = live([
    ...Array.from({ length: 10 }, (_, i) => ({
      n: i + 1,
      title: i === 9 ? "Distant coast" : "Ocean voyage",
      authors: ["Ann Ito"],
      names: {
        editions: i === 9 ? 10 : 50,
        titles: [["Overseas", i === 9 ? 10 : 50] as [string, number]],
        series: [],
      },
    })),
    ...Array.from({ length: 40 }, (_, i) => ({ n: 100 + i, title: "Other overseas " + i })),
    ...FILLER,
  ]);
  const result = await find("Overseas", undefined, set);
  assert.deepEqual(
    result.books.slice(0, 2).map((book) => book.title),
    ["Ocean voyage", "Distant coast"],
  );
  assert.equal(result.books.length, 10);
});

it("reads only the vacancy after discovering a duplicate among short title hits", async () => {
  const set = live([
    {
      n: 1,
      title: "Harbor",
      authors: ["A. Moss"],
      names: { editions: 10, titles: [], series: [] },
    },
    { n: 2, title: "Harbor", authors: ["A. Moss"], names: { editions: 8, titles: [], series: [] } },
    ...Array.from({ length: 80 }, (_, i) => ({ n: 100 + i, title: "Other harbor " + i })),
    ...FILLER,
  ]);
  let rows = 0;
  const result = await find("Harbor", undefined, {
    ...set,
    readRange: async (path, offset, length) => {
      if (path.endsWith("/works.bin")) rows += length / rowBytes(set.manifest.dims);
      return set.readRange(path, offset, length);
    },
  });
  assert.equal(rows, 2 + 40 + 1);
  assert.equal(result.books.length, 10);
});
