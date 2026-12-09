// Name normalization: seed corpus replay and seeded mutation fuzzing.
//
// Names arrive from the Open Library dump and later from nodes' searches,
// so normalizeName is an untrusted-input boundary (fuzzing ADR decision
// 6). Its output is checked against independent properties rather than a
// second implementation: only letters, digits and single spaces, no
// combining marks, lowercase, at most MAX_NAME long, and a fixed point.
// The phonetic form keeps the word count and codes ASCII words in a small
// alphabet.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { MAX_NAME, normalizeName, phoneticName } from "./names.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  " ",
  "  ",
  "&",
  "-",
  "'",
  "The ",
  "a ",
  "ß",
  "Æ",
  "ς",
  "İ",
  "́",
  "‍",
  "😀",
  "\ud83d",
  "ﬁ",
  "①",
  "٣",
];

/**
 * Checks one normalization against the independent properties.
 *
 * @param raw - Input.
 * @param label - Name for failure messages.
 */
function check(raw: string, label: string): void {
  const n = normalizeName(raw);
  if (n === undefined) return;
  assert.ok(n.length > 0 && n.length <= MAX_NAME, `${label}: length ${n.length}`);
  assert.ok(
    /^[\p{L}\p{N}]+( [\p{L}\p{N}]+)*$/u.test(n),
    `${label}: charset of ${JSON.stringify(n)}`,
  );
  assert.ok(!/\p{M}/u.test(n), `${label}: no marks`);
  assert.equal(n.toLowerCase(), n, `${label}: lowercase`);
  assert.equal(normalizeName(n), n, `${label}: fixed point`);
  const words = n.split(" ");
  const codes = phoneticName(n).split(" ");
  assert.equal(codes.length, words.length, `${label}: phonetic word count`);
  words.forEach((word, i) => {
    if (/^[a-z]+$/.test(word))
      assert.ok(/^[a-z0X]+$/.test(codes[i] ?? ""), `${label}: code of ${word}`);
    else assert.equal(codes[i], word, `${label}: ${word} kept`);
  });
}

describe("normalizeName fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("names")) {
      assert.ok(normalizeName(text) !== undefined, `${name} normalizes`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("names");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });

  it("caps long input", () => {
    check("word ".repeat(2000), "long words");
    check("😀".repeat(600), "long astral");
    check("ß".repeat(600), "long expanding");
  });
});
