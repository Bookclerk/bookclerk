/** Exercise the real export, binary rows and reader with a synthetic model. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { plotDocument, plotReach } from "./scripts/plot-pack.ts";
import { combinePlots, searchPlots, type PlotLayout } from "./plot-search.ts";
import { writeCenters, writeSearchRow, rowBytes } from "./search-files.ts";
import type { RangeReader } from "./search.ts";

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
function fixture() {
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
          title: "Row " + i,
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
