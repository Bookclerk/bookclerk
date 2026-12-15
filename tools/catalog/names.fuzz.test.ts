// Name normalization: seed corpus replay and seeded mutation fuzzing.
//
// Names arrive from the Open Library dump and later from nodes' searches,
// so normalizeName is an untrusted-input boundary (fuzzing ADR decision
// 6). Its output is checked against independent properties rather than a
// second implementation: only letters, digits and single spaces, no
// combining marks, lowercase, at most MAX_NAME long, and a fixed point.
// The phonetic form keeps the word count and codes ASCII words in a small
// alphabet. kindName's person and series spellings keep the same charset
// and length, and a person's spelling leaves no single-letter words side
// by side (initials are joined). seriesPart's name is a piece of the input
// that still normalizes, and its place is a plain number the input wrote
// in digits or as a word.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { kindName, MAX_NAME, normalizeName, phoneticName, seriesPart } from "./names.ts";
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
  ",",
  ", 1900-1980",
  " ; v. 3",
  "J. ",
  "٣",
];

/**
 * Checks one normalization against the independent properties.
 *
 * @param raw - Input.
 * @param label - Name for failure messages.
 */
function check(raw: string, label: string): void {
  checkSeries(raw, label);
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
  for (const kind of ["person", "series"] as const) {
    const k = kindName(kind, raw);
    if (k === undefined) continue;
    assert.ok(k.length > 0 && k.length <= MAX_NAME, `${label}: ${kind} length`);
    assert.ok(/^[\p{L}\p{N}]+( [\p{L}\p{N}]+)*$/u.test(k), `${label}: ${kind} charset`);
    assert.equal(k.toLowerCase(), k, `${label}: ${kind} lowercase`);
    if (kind === "person")
      assert.ok(!/(^| )[a-z] [a-z]( |$)/.test(k), `${label}: initials joined in ${k}`);
  }
}

/** Places a series statement may write as words, by their number. */
const WORDS = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];

/**
 * Checks a series statement's split against independent properties.
 *
 * @param raw - Input.
 * @param label - Name for failure messages.
 */
function checkSeries(raw: string, label: string): void {
  const part = seriesPart(raw);
  if (part === undefined) return;
  assert.ok(raw.includes(part.name), `${label}: series name is part of the input`);
  assert.notEqual(normalizeName(part.name), undefined, `${label}: series name normalizes`);
  assert.equal(part.name, part.name.trim(), `${label}: series name trimmed`);
  assert.ok(!/[;,:#(-]$/.test(part.name), `${label}: no separator left on ${part.name}`);
  if (part.position === undefined) return;
  assert.match(part.position, /^\d{1,6}(\.\d{1,3})?[a-z]?$/, `${label}: place is a number`);
  const word = WORDS[Number(part.position) - 1];
  assert.ok(
    raw.toLowerCase().includes(part.position) ||
      (word !== undefined && raw.toLowerCase().includes(word)) ||
      Number(part.position) > 10,
    `${label}: place ${part.position} comes from the input`,
  );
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
