// Fingerprint manifests: seed corpus replay and seeded mutation fuzzing.
//
// fingerprints/manifest.json is written by the fold and read back from the
// bucket by the fold and by every lookup and match, so the Worker treats it
// as store metadata it did not just produce (fuzzing ADR decision 6).
// parseFingerprintManifest must accept exactly the documents an independent
// validator accepts and return the same sequence and layers, and
// fingerprintManifestBytes must spell an accepted manifest so that it reads
// back the same.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  fingerprintManifestBytes,
  parseFingerprintManifest,
  type FingerprintManifest,
} from "./fingerprint-files.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "0",
  "-1",
  "1.5",
  "13",
  "17",
  "2147483648",
  "9007199254740992",
  "null",
  '"L1"',
  '"l00000003"',
  '"bits": 3',
  '"bits": 0',
  '"sequence": 1',
  '"shards": [1, 2]',
  ', { "name": "a", "printsSize": 1, "prints": 1, "bits": 1, "shards": [0, 0] }',
  "x".repeat(41),
];

/** What the oracle expects of an accepted manifest. */
interface Expected {
  /** How many layers were ever published. */
  readonly sequence: number;
  /** The layers, in document order. */
  readonly layers: {
    name: string;
    printsSize: number;
    prints: number;
    bits: number;
    shards: number[];
  }[];
}

/** The characters of a layer name. */
const NAME = "abcdefghijklmnopqrstuvwxyz0123456789-";

/**
 * Whether a value is a plain JSON object.
 *
 * @param v - The value.
 * @returns True for an object that is not an array or null.
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return Object.prototype.toString.call(v) === "[object Object]";
}

/**
 * Whether a value is a whole number in a range.
 *
 * @param v - The value.
 * @param low - The least allowed.
 * @param high - The greatest allowed.
 * @returns True for a whole number from low to high.
 */
function whole(v: unknown, low: number, high: number): v is number {
  return typeof v === "number" && v % 1 === 0 && v >= low && v <= high;
}

/**
 * The independent check, written without the parser's pattern or helpers.
 *
 * @param value - The parsed JSON.
 * @returns What an accepted manifest yields, or undefined when it is invalid.
 */
function oracle(value: unknown): Expected | undefined {
  if (!isObject(value) || value.version !== 1) return undefined;
  const { sequence, layers } = value;
  if (!Array.isArray(layers) || layers.length > 16) return undefined;
  // Every layer took a number, so the count ever published is at least the count kept.
  if (!whole(sequence, layers.length, 2 ** 53 - 1)) return undefined;
  const out: Expected["layers"] = [];
  const seen = new Set<string>();
  for (const item of layers as unknown[]) {
    if (!isObject(item)) return undefined;
    const { name, printsSize, prints, bits, shards } = item;
    if (typeof name !== "string" || name.length < 1 || name.length > 40) return undefined;
    for (const c of name) if (!NAME.includes(c)) return undefined;
    if (seen.has(name)) return undefined;
    seen.add(name);
    if (!whole(printsSize, 1, 2 ** 53 - 1) || !whole(prints, 1, 2 ** 31 - 1)) return undefined;
    if (!whole(bits, 1, 12)) return undefined;
    if (!Array.isArray(shards) || shards.length !== 2 ** bits) return undefined;
    const sizes: number[] = [];
    for (const size of shards as unknown[]) {
      if (!whole(size, 0, 2 ** 53 - 1)) return undefined;
      sizes.push(size);
    }
    out.push({ name, printsSize, prints, bits, shards: sizes });
  }
  return { sequence, layers: out };
}

/**
 * Checks one document against the oracle.
 *
 * @param text - The document.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  const got: FingerprintManifest | undefined = parseFingerprintManifest(value);
  const want = oracle(value);
  if (want === undefined) {
    assert.equal(got, undefined, `${label}: refused`);
    return;
  }
  assert.ok(got !== undefined, `${label}: accepted`);
  assert.deepEqual(
    { sequence: got.sequence, layers: got.layers.map((layer) => ({ ...layer })) },
    want,
    `${label}: content`,
  );
  // What the fold would write for it reads back the same.
  const written: unknown = JSON.parse(new TextDecoder().decode(fingerprintManifestBytes(got)));
  assert.deepEqual(parseFingerprintManifest(written), got, `${label}: round trip`);
}

describe("parseFingerprintManifest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("fingerprint_manifest")) {
      assert.ok(parseFingerprintManifest(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("fingerprint_manifest");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const mutated = mutate(rand, text, FRAGMENTS);
      check(mutated, `${name} seed ${s}`);
      try {
        if (parseFingerprintManifest(JSON.parse(mutated)) !== undefined) accepted++;
      } catch {
        // Not JSON: nothing reaches the parser.
      }
    }
    // The mutator reaches both answers, so the comparison is not one-sided.
    assert.ok(accepted > 0 && accepted < 5000, `${accepted} accepted`);
  });
});
