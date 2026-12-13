// Content-Range headers of range responses (the dump and the B2 bucket): seed corpus replay
// and seeded mutation fuzzing.
//
// The header comes from the dump's host or B2, outside the project (fuzzing ADR
// decision 6). contentRangeStart must accept exactly the headers an
// independent reading accepts, and return their first byte.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { contentRangeStart } from "./bucket.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = ["bytes", " ", "-", "/", "*", "0", "9", "1234567890123456", "=", ","];

/**
 * The first byte an independent reading expects: `bytes A-B/N` with A, B
 * and N runs of 1 to 15 ASCII digits (N may be `*`) and A at most B.
 *
 * @param header - The header.
 * @returns The first byte, or undefined when the header is invalid.
 */
function oracle(header: string): number | undefined {
  if (!header.startsWith("bytes ")) return undefined;
  const rest = header.slice(6);
  const dash = rest.indexOf("-");
  const slash = rest.indexOf("/");
  if (dash < 0 || slash < dash) return undefined;
  const digits = (s: string): boolean =>
    s.length >= 1 && s.length <= 15 && [...s].every((c) => c >= "0" && c <= "9");
  const a = rest.slice(0, dash);
  const b = rest.slice(dash + 1, slash);
  const n = rest.slice(slash + 1);
  if (!digits(a) || !digits(b) || !(n === "*" || digits(n))) return undefined;
  return Number(a) <= Number(b) ? Number(a) : undefined;
}

describe("contentRangeStart fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("content_range")) {
      assert.notEqual(contentRangeStart(text), undefined, `${name} is accepted`);
      assert.equal(contentRangeStart(text), oracle(text), name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("content_range");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const header = mutate(rand, text, FRAGMENTS);
      assert.equal(
        contentRangeStart(header),
        oracle(header),
        `${name} seed ${s}: ${JSON.stringify(header)}`,
      );
    }
  });
});
