// Identifier normalization: seed corpus replay and seeded mutation fuzzing.
//
// Identifiers arrive from the Open Library dump and later from nodes, so
// normalize is an untrusted-input boundary (fuzzing ADR decision 6). Every
// accepted value must be a fixed point (normalizing it again changes
// nothing) and must pass an independent check of its scheme: ISBN-13s
// recompute their check digit by the weighted sum, the rest match their
// published patterns.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { KNOWN_LABELS, normalize, SCHEMES } from "./identifiers.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "-",
  " ",
  "X",
  "x",
  "0",
  "9",
  "/",
  "(OCoLC)",
  "ocn",
  "978",
  "979",
  "OL",
  "M",
  "٠",
];

/**
 * True when 13 digits carry a valid ISBN-13 check digit.
 *
 * @param s - Candidate.
 * @returns Whether it is a valid ISBN-13.
 */
function validIsbn13(s: string): boolean {
  if (!/^97[89]\d{10}$/.test(s)) return false;
  const sum = [...s].reduce((acc, c, i) => acc + Number(c) * (i % 2 === 0 ? 1 : 3), 0);
  return sum % 10 === 0;
}

/** Independent pattern for each scheme's normalized form. */
const PATTERN: Readonly<Record<string, (v: string) => boolean>> = {
  isbn: validIsbn13,
  oclc: (v) => /^[1-9]\d{0,11}$/.test(v),
  lccn: (v) => /^[a-z]{0,3}\d{8,10}$/.test(v),
  olid: (v) => /^OL[1-9]\d{0,9}[MWA]$/.test(v),
  asin: (v) => /^[A-Z0-9]{10}$/.test(v),
  librivox: (v) => /^[1-9][0-9]{0,11}$/.test(v),
  gutenberg: (v) => /^[1-9][0-9]{0,11}$/.test(v),
  goodreads: (v) => /^[1-9][0-9]{0,11}$/.test(v),
  librarything: (v) => /^[1-9][0-9]{0,11}$/.test(v),
  hardcover: (v) => /^[1-9][0-9]{0,11}$/.test(v),
};

/** A label no import knows, whose ids are only trimmed and capped. */
const OPEN = "some-store_2";

/**
 * Whether text is a source id kept as it was written.
 *
 * @param value - The kept id.
 * @param raw - The input.
 * @returns True when it is the trimmed, composed input, short and well formed.
 */
function plain(value: string, raw: string): boolean {
  return (
    value === raw.normalize("NFC").trim() &&
    value.length > 0 &&
    new TextEncoder().encode(value).length <= 128 &&
    new TextDecoder().decode(new TextEncoder().encode(value)) === value &&
    [...value].every((c) => (c.codePointAt(0) ?? 0) > 0x1f && !/[\u007f-\u009f]/.test(c))
  );
}

/**
 * Checks one normalization.
 *
 * @param scheme - Scheme.
 * @param raw - Input.
 * @param label - Name for failure messages.
 */
function check(scheme: string, raw: string, label: string): void {
  const id = normalize(scheme, raw);
  if (id === undefined) return;
  assert.ok(
    PATTERN[scheme]?.(id.value) ?? plain(id.value, raw),
    `${label}: ${id.value} matches ${scheme}`,
  );
  assert.deepEqual(normalize(scheme, id.value), id, `${label}: fixed point`);
}

describe("normalize fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("identifiers")) {
      const [scheme, raw = ""] = text.split("\t") as [string, string];
      assert.ok(scheme in SCHEMES || scheme in PATTERN || scheme === OPEN, name);
      assert.ok(normalize(scheme, raw) !== undefined, `${name} is valid`);
      check(scheme, raw, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("identifiers");
    const schemes = [...Object.keys(SCHEMES), ...KNOWN_LABELS, OPEN];
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const raw = text.split("\t")[1] ?? "";
      check(choose(rand, schemes), mutate(rand, raw, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
