/** Exercise the real export, binary rows and reader with a synthetic model. */
import assert from "node:assert/strict";
import { it, vi } from "vitest";
import { FieldMaps } from "./field-search.ts";
import { unifiedSearch } from "./unified-search.ts";
import { plotDocument, plotReach } from "./scripts/plot-pack.ts";
import { combinePlots, searchPlots, type PlotLayout } from "./plot-search.ts";
import { SearchRows, writeCenters, writeSearchRow, rowBytes } from "./search-files.ts";
import { foundBooks, type RangeReader } from "./search.ts";

it("embeds only a usable synopsis, excluding identity, subjects and markup", () => {
  const work = {
    id: "a".repeat(32),
    title: "On the Shore",
    authors: ["A Writer"],
    series: [],
    genres: ["Romance"],
    description: "<b>Three</b> lifeguards save a drowning swimmer and discover a reef.",
  };
  const row = plotDocument(JSON.stringify(work));
  assert.equal(row?.text, "Three lifeguards save a drowning swimmer and discover a reef.");
  for (const fields of [{ description: "Short" }, { authors: [] }, { title: "" }])
    assert.equal(plotDocument(JSON.stringify({ ...work, ...fields })), undefined);
  assert.throws(() => plotDocument("{}"));
});

it("bounds aggregate influence with saturation, discarding individual ratings", () => {
  assert.equal(plotReach([0, 0, 0, 0]), 0);
  assert.equal(plotReach([2500, 0, 0, 0]), plotReach([0, 0, 0, 90000]));
  assert(plotReach([20, 0, 0, 0]) < plotReach([21, 0, 0, 0]));
  assert.throws(() => plotReach([-1, 2, 3, 4]));
  assert.throws(() => plotReach([1, 2]));
});

/** First sample row has the largest popularity but points in the opposite direction. */
function fixture(prefix = "") {
  const layout: PlotLayout = {
    path: "plots",
    works: 3,
    head: 2,
    clusters: 2,
    dims: 2,
    revision: "test",
  };
  const vector = { revision: "test", vector: Float32Array.of(1, 0) };
  const centers = writeCenters({
    starts: Uint32Array.of(0, 2, 3),
    centers: Int8Array.of(1, 0, 0, 1),
    centerUnits: Float32Array.of(1, 1),
    sample: new Int8Array(),
    sampleUnits: new Float32Array(),
  });
  const rows = (seq: number[]) =>
    seq.map((i) => {
      const row = new Uint8Array(rowBytes(2));
      writeSearchRow(
        {
          id: new Uint8Array(16).fill(i),
          authors: ["Author"],
          title: prefix + "Row " + i,
          vector: [Int8Array.of(-1, 0), Int8Array.of(1, 2), Int8Array.of(9, 1)][i]!,
          recommended: i === 0 ? 255 : 0,
        },
        row,
      );
      return row;
    });
  const bytes = Buffer.concat([centers, ...rows([0, 1, 2, 0, 1])]);
  const read: RangeReader = async (path, offset, length, size) => {
    assert.equal(path, layout.path);
    assert.equal(size, bytes.length);
    assert(offset >= 0 && offset + length <= bytes.length);
    return bytes.subarray(offset, offset + length);
  };
  return { layout, vector, read, bytes };
}

it("finds a low-activity paraphrase, keeps the stronger work first and collapses copies", async () => {
  const { layout, vector, read } = fixture();
  const found = await searchPlots(vector, read, layout);
  assert.deepEqual(
    found.map((b) => b.title),
    ["Row 2", "Row 1"],
  );
  const [lead, next] = found;
  assert(lead!.score > next!.score);
  const exact = [{ ...next!, score: 1 }];
  assert.deepEqual(combinePlots(exact, found, 2), exact);
  const alternate = { ...next!, id: "alias", score: 0.1 };
  const merged = combinePlots([alternate, lead!], found, 5);
  assert.equal(merged.length, 2);
  assert(merged[0]!.score > lead!.score);
  assert.equal(combinePlots([], found, 1).length, 1);
});

it("keeps completed plot evidence when the sample or a partition misses the deadline", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  try {
    const { layout, vector, read, bytes } = fixture();
    const start = bytes.length - 5 * rowBytes(2);
    const story = "strangers trapped inside a floating house chase an escaping bird";
    const ordinary = { id: "ordinary", title: "Literal", authors: ["Name"], score: 0.1 };
    for (const [stalled, titles] of [
      [
        [0, 4],
        ["Row 2", "Literal"],
      ],
      [
        [2, 4],
        ["Row 1", "Literal"],
      ],
      [[4], ["Row 2", "Row 1", "Literal"]],
      [[0, 2, 4], ["Literal"]],
    ] as const) {
      const pending = unifiedSearch(story, 4, [], {
        fields: undefined,
        maps: new FieldMaps(),
        vector: async () => vector,
        read: async (...args) => {
          if (stalled.some((first) => args[1] === start + first * rowBytes(2)))
            return new Promise<Uint8Array>(() => {});
          return read(...args);
        },
        retrieve: async () => ({ meaning: true, books: [ordinary] }),
        plot: (query, range) => searchPlots(query, range, layout),
      });
      await vi.advanceTimersByTimeAsync(2600);
      assert.deepEqual(
        (await pending)?.books.map((book) => book.title),
        titles,
      );
    }
  } finally {
    vi.useRealTimers();
  }
});

it("uses whole-title keys when the visible prefixes end before a multibyte character", async () => {
  const prefix = "x".repeat(157);
  const { layout, vector, read } = fixture(prefix + "📖");
  const plots = await searchPlots(vector, read, layout);
  assert.deepEqual(
    plots.map((b) => b.title),
    [prefix, prefix],
  );
  const regular = [1, 3].map((i) => {
    const bytes = new Uint8Array(rowBytes(2));
    writeSearchRow(
      {
        id: new Uint8Array(16).fill(i + 5),
        title: prefix + "📖Row " + i,
        authors: ["Author"],
        vector: Int8Array.of(1, 0),
      },
      bytes,
    );
    return { rows: new SearchRows(0, bytes, 2), at: 0, set: 0, fit: 0, cosine: 1, score: 0.52 };
  });
  const ordinary = foundBooks(regular, 5, true).books;
  const merged = combinePlots(ordinary, plots, 5);
  // The first plot and both ordinary titles are distinct. Row 1 is a copy.
  assert.deepEqual(
    merged.map((b) => b.id),
    [plots[0]!.id, ordinary[0]!.id, ordinary[1]!.id],
  );
  assert.deepEqual(JSON.parse(JSON.stringify(merged)), merged);
});

it("rejects mismatched vectors, corrupted directories, and partial rows", async () => {
  const { layout, vector, read, bytes } = fixture();
  const unexpected = async () => assert.fail("unexpected read");
  for (const invalid of [
    { revision: "old" },
    { vector: Float32Array.of(1) },
    { vector: Float32Array.of(0, NaN) },
  ])
    assert.deepEqual(await searchPlots({ ...vector, ...invalid }, unexpected, layout), []);
  await assert.rejects(
    searchPlots(vector, async () => new Uint8Array(), layout),
    /Incomplete/,
  );
  bytes[0] = 1;
  assert.deepEqual(await searchPlots(vector, read, layout), []);
});

it("caps skewed clusters without skipping the closest group", async () => {
  const { layout, vector } = fixture();
  const directory = writeCenters({
    starts: Uint32Array.of(0, 3000, 6000),
    centers: Int8Array.of(1, 0, 0, 1),
    centerUnits: Float32Array.of(1, 1),
    sample: new Int8Array(),
    sampleUnits: new Float32Array(),
  });
  const ranges: number[][] = [];
  const width = rowBytes(2);
  const read: RangeReader = async (_path, offset, length) => {
    if (!offset) return directory;
    ranges.push([(offset - directory.length) / width, length / width]);
    return new Uint8Array(length);
  };
  assert.deepEqual(await searchPlots(vector, read, { ...layout, works: 6000 }), []);
  assert.deepEqual(ranges, [
    [0, 2],
    [2, 1200],
    [3002, 1200],
  ]);
});
