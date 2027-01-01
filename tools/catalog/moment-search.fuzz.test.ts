// Replay and seeded mutation of the opt-in release and its packed rows.
// The centers file shares the search-files.ts reader and its own fuzz tests.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { emptySearch, type EpisodeSet } from "./episode-sets.ts";
import { parseMomentManifest, readMoment, searchMoments } from "./moment-search.ts";
import { writeCenters } from "./search-files.ts";
import { bucketRanges } from "./storage.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** The release has to name both these episodes' sets in order. */
const SETS: EpisodeSet[] = [
  { name: "seed-00", gone: 0, about: 0, search: emptySearch("first") },
  { name: "2026-12", gone: 1, about: 0, search: emptySearch("month") },
  { name: "shows", gone: 0, about: 0, search: emptySearch("today") },
];

/**
 * Checks a manifest's counts and each identifier from its characters.
 *
 * @param text - One candidate document.
 * @param label - Name of a failure.
 */
function checkManifest(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  const v = (value ?? {}) as Record<string, unknown>;
  const inside = (n: unknown, a: number, b: number): boolean =>
    typeof n === "number" && n % 1 === 0 && n >= a && n <= b;
  const chars = (s: unknown, alphabet: string, a: number, b: number): boolean =>
    typeof s === "string" && inside(s.length, a, b) && [...s].every((c) => alphabet.includes(c));
  const ok =
    v["version"] === 1 &&
    v["sample"] === 0 &&
    chars(v["generation"], "0123456789abcdefghijklmnopqrstuvwxyz-", 1, 40) &&
    chars(v["revision"], "0123456789abcdef", 32, 32) &&
    inside(v["dims"], 16, 512) &&
    inside(v["works"], 1, 4_000_000) &&
    inside(v["clusters"], 1, Math.min(8192, v["works"] as number)) &&
    JSON.stringify(v["sources"]) === '["seed-00/first","2026-12/month"]';
  assert.equal(parseMomentManifest(value, SETS) !== undefined, ok, label);
}

/**
 * Reads a whole row with integer arithmetic and a dot product by hand.
 *
 * @param bytes - Packed input, possibly damaged or short.
 * @param label - Failure label.
 */
function checkRow(bytes: Uint8Array, label: string): void {
  const query = Float32Array.from({ length: 16 }, (_, i) => (i === 0 ? 1 : 0));
  const got = readMoment(bytes, query);
  const unsigned = (part: Uint8Array): number => part.reduce((a, b) => 256 * a + b, 0);
  const show = unsigned(bytes.slice(0, 8));
  const id = Array.from(bytes.slice(8, 16), (x) => x.toString(16).padStart(2, "0")).join("");
  const start = unsigned(bytes.slice(16, 20).reverse());
  const vector = Array.from(bytes.slice(20), (x) => (x < 128 ? x : x - 256));
  const score = (vector[0] ?? 0) / Math.hypot(...vector);
  const ok =
    bytes.length === 36 &&
    show > 0 &&
    show <= 2 ** 53 - 1 &&
    id !== "0".repeat(16) &&
    (start <= 86_400_000 || start === 2 ** 32 - 1) &&
    score > 0;
  assert.equal(got !== undefined, ok, label);
  if (got === undefined) return;
  assert.deepEqual(
    [got.show, got.id, got.startMs],
    [show, id, start === 2 ** 32 - 1 ? undefined : start],
    label,
  );
  assert.ok(Math.abs(got.score - score) < 1e-8, label);
}

describe("the passage snapshot", () => {
  it("accepts only compatible, bounded releases and matching episode generations", () => {
    const corpus = seeds("moment_manifest");
    for (const [name, text] of corpus) {
      assert.ok(parseMomentManifest(JSON.parse(text), SETS), name);
      checkManifest(text, name);
    }
    const edits = [
      "../",
      "-",
      "0",
      "1",
      "4000001",
      "8193",
      "-15",
      "1.3",
      "[]",
      "{}",
      "null",
      "2026-12",
      "seed-00",
      "shows",
    ];
    for (let n = 1; n <= 6000; n++) {
      const random = rng(n);
      const [name, text] = choose(random, corpus);
      checkManifest(mutate(random, text, edits), name + " " + n);
    }
  });

  it("decodes only complete rows with a real episode key, a legal offset and a positive cosine", () => {
    for (const [name, hex] of seeds("moment_row")) {
      const row = Uint8Array.from(hex.trim().match(/../g) ?? [], (p) => parseInt(p, 16));
      assert.equal(row.length, 36);
      checkRow(row, name);
      for (let n = 1; n <= 2500; n++) {
        const random = rng(n);
        const bytes = row.slice();
        for (let i = 0; i < 4; i++) bytes[Math.floor(random() * bytes.length)] = random() * 256;
        checkRow(bytes, name + " " + n);
        checkRow(bytes.subarray(0, Math.floor(random() * bytes.length)), name + " short " + n);
      }
    }
  });

  it("uses whole downloads for centers and single-group rows, and ranges for individual groups", async () => {
    for (const clusters of [1, 2]) {
      const manifest = parseMomentManifest(
        {
          ...JSON.parse(seeds("moment_manifest")[0]?.[1] ?? ""),
          generation: "small-" + String(clusters),
          works: 2,
          clusters,
        },
        SETS,
      );
      assert.ok(manifest);
      const centers = writeCenters({
        starts: new Uint32Array(clusters === 1 ? [0, 2] : [0, 1, 2]),
        centers: new Int8Array(clusters * 16).fill(1),
        centerUnits: new Float32Array(clusters).fill(0.25),
        sample: new Int8Array(),
        sampleUnits: new Float32Array(),
      });
      const root = "podcasts/moments/" + manifest.generation;
      const inner = memoryBucket(
        new Map([
          [root + "/centers.bin", centers],
          [root + "/rows.bin", new Uint8Array(72)],
        ]),
      );
      const calls: unknown[] = [];
      const read = bucketRanges(
        {
          ...inner,
          get(path, range) {
            calls.push(range);
            return inner.get(path, range);
          },
        },
        caches.default,
      );
      const vector = { revision: manifest.revision, vector: new Float32Array(16).fill(1) };
      assert.deepEqual(await searchMoments(manifest, vector, 1, read), []);
      assert.deepEqual(
        calls,
        clusters === 1
          ? [undefined, undefined]
          : [undefined, { offset: 0, length: 36 }, { offset: 36, length: 36 }],
      );
    }
  });

  it("caps requests and bytes even if the nearest groups are large", async () => {
    const count = 64;
    const starts = Uint32Array.from({ length: count + 1 }, (_, i) => i * 650);
    const centers = writeCenters({
      starts,
      centers: new Int8Array(count * 16).fill(1),
      centerUnits: new Float32Array(count).fill(0.25),
      sample: new Int8Array(),
      sampleUnits: new Float32Array(),
    });
    const manifest = parseMomentManifest(
      {
        ...JSON.parse(seeds("moment_manifest")[0]?.[1] ?? ""),
        works: count * 650,
        clusters: count,
      },
      SETS,
    );
    assert.ok(manifest);
    const vector = { revision: manifest.revision, vector: new Float32Array(16).fill(1) };
    const calls: number[] = [];
    const rows = await searchMoments(manifest, vector, 10, async (path, _at, n) => {
      if (path.endsWith("/centers.bin")) return centers;
      calls.push(n);
      return new Uint8Array(n);
    });
    assert.deepEqual(rows, []);
    assert.ok(calls.length <= 40);
    assert.equal(
      calls.reduce((a, b) => a + b),
      20480 * 36,
    );
    assert.equal(await searchMoments(manifest, vector, 1, async () => new Uint8Array()), undefined);
    assert.equal(
      await searchMoments(manifest, vector, 1, async (path) =>
        path.endsWith("/centers.bin") ? centers : new Uint8Array(),
      ),
      undefined,
    );
  });
});
