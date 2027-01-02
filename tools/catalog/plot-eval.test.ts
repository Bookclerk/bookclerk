/** Every plot contributes to the denominator, including misses and alternate records. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { parseId } from "./ids.ts";
import { plotScore } from "./scripts/plot-score.ts";

it("counts one-based hits at each cutoff and gives misses zero reciprocal rank", () => {
  assert.deepEqual(plotScore([1, 2, 5, 6, 25, 26, 0]), {
    queries: 7,
    first: 1,
    top5: 3,
    top25: 5,
    mrr5: 1.7 / 7,
  });
  assert.equal(plotScore([0, 0]).mrr5, 0);
  for (const invalid of [[], [-1], [NaN], [1.5]]) assert.throws(() => plotScore(invalid));
});

it("replays 25 distinct low-activity descriptions and target work IDs", () => {
  const fixtures = import.meta.glob<string>("./scripts/book-plots-low.json", {
    eager: true,
    query: "?raw",
    import: "default",
  });
  const pairs = JSON.parse(fixtures["./scripts/book-plots-low.json"]!) as [string, string][];
  assert.equal(pairs.length, 25);
  assert.equal(new Set(pairs.map(([q]) => q)).size, pairs.length);
  assert.equal(new Set(pairs.map(([, id]) => id)).size, pairs.length);
  for (const [q, id] of pairs) {
    assert.equal(parseId(id)?.kind, "work");
    assert.ok(q.trim() && q.length <= 500);
  }
});

it("keeps the unverified target in the 40 memory questions as an automatic miss", () => {
  const fixtures = import.meta.glob<string>("./scripts/book-plots-memory.json", {
    eager: true,
    query: "?raw",
    import: "default",
  });
  const pairs = JSON.parse(fixtures["./scripts/book-plots-memory.json"]!) as [string, string[]][];
  assert.equal(pairs.length, 40);
  assert.equal(new Set(pairs.map(([q]) => q)).size, pairs.length);
  assert.equal(pairs.filter(([, ids]) => ids.length === 0).length, 1);
  for (const [q, ids] of pairs) {
    assert.ok(q.trim() && q.length <= 500);
    assert.equal(new Set(ids).size, ids.length);
    for (const id of ids) assert.equal(parseId(id)?.kind, "work");
  }
});
