// Search files: seed corpus replay and seeded damage.
//
// The files under search/ are published by an operator from a build that ran
// outside Cloudflare, so the Worker treats their bytes as untrusted
// (fuzzing ADR decision 6). Whatever they hold, a search must end, stay
// within the set's works, and answer well-formed books. Posting lists are
// checked against a decoder written differently.
//
// A corpus file is a posting list in hex.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseId } from "./ids.ts";
import { CenterCache, searchBooks } from "./search.ts";
import { addPostings, ROW_TEXT, SEARCH_FILES, searchFilePath } from "./search-files.ts";
import { choose, rng, seeds } from "./test-support/fuzz.ts";
import { memoryRanges } from "./test-support/memory-bucket.ts";
import { REVISION, searchSet, vectorOf } from "./test-support/search-set.ts";

/** Works a fuzzed list may name. */
const WORKS = 20_000;

/**
 * Decodes a posting list by value, not by bits.
 *
 * @param list - The list.
 * @returns Weight by row, up to the first damage.
 */
function oracle(list: readonly number[]): Map<number, number> {
  const out = new Map<number, number>();
  let rest = [...list];
  let next = 0;
  while (rest.length > 0) {
    const end = rest.findIndex((b) => b < 128);
    if (end === -1 || end > 3) break;
    const gap = rest.slice(0, end + 1).reduce((sum, b, i) => sum + (b % 128) * 128 ** i, 0);
    const weight = rest[end + 1];
    if (weight === undefined || next + gap >= WORKS) break;
    out.set(next + gap, weight);
    next += gap + 1;
    rest = rest.slice(end + 2);
  }
  return out;
}

/**
 * Checks one list against the oracle.
 *
 * @param list - The list.
 * @param label - Name for failures.
 */
function check(list: readonly number[], label: string): void {
  const totals = new Float32Array(WORKS);
  addPostings(Uint8Array.from(list), 255, totals);
  const got = new Map([...totals.entries()].filter(([, v]) => v > 0));
  assert.deepEqual(got, new Map([...oracle(list)].filter(([, v]) => v > 0)), label);
}

/** The seed lists. */
const LISTS = seeds("search_files").map(([name, text]): [string, number[]] => [
  name,
  (text.match(/[0-9a-f]{2}/g) ?? []).map((pair) => Number.parseInt(pair, 16)),
]);

describe("search files fuzz", () => {
  it("replays the seed lists", () => {
    for (const [name, list] of LISTS) check(list, name);
  });

  it("reads mutated lists as the oracle does", () => {
    for (let s = 1; s <= 1500; s++) {
      const rand = rng(s);
      const [name, list] = choose(rand, LISTS);
      const out = [...list];
      for (let k = 1 + Math.floor(rand() * 4); k > 0; k--)
        out.splice(
          Math.floor(rand() * (out.length + 1)),
          Math.floor(rand() * 2),
          ...Array.from({ length: Math.floor(rand() * 3) }, () => Math.floor(rand() * 256)),
        );
      check(out, `${name} seed ${s}`);
    }
  });

  it("answers well-formed books from damaged files", async () => {
    const { files, manifest } = searchSet(
      Array.from({ length: 60 }, (_, i) => ({
        n: i + 1,
        title: `Tide ${i}`,
        authors: [`Author ${i}`],
        description: i % 3 === 0 ? "grief" : "harbor lights",
        near: { [i % 16]: 1 },
      })),
      "s1",
      0.9,
    );
    for (let s = 1; s <= 400; s++) {
      const rand = rng(s);
      const damaged = new Map(files);
      for (const file of SEARCH_FILES) {
        const path = searchFilePath("s1", file);
        const bytes = (files.get(path) as Uint8Array).slice();
        for (let k = Math.floor(rand() * 12); k > 0; k--)
          bytes[Math.floor(rand() * bytes.length)] = Math.floor(rand() * 256);
        damaged.set(path, rand() < 0.1 ? bytes.slice(0, rand() * bytes.length) : bytes);
      }
      const found = await searchBooks(
        "grief harbor tide",
        20,
        Promise.resolve({ revision: REVISION, vector: vectorOf({ [s % 16]: 1 }) }),
        { manifest, readRange: memoryRanges(damaged), centers: new CenterCache() },
      );
      assert.ok(found.books.length <= 20, `seed ${s}`);
      for (const book of found.books) {
        assert.equal(parseId(book.id)?.kind, "work", `seed ${s}`);
        assert.ok(book.title.length > 0 && book.title.length <= ROW_TEXT, `seed ${s}`);
        assert.ok(book.score >= 0 && book.score <= 1, `seed ${s}: ${book.score}`);
      }
    }
  });
});
