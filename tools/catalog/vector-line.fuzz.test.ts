// Embedding-job output lines: seed corpus replay and seeded mutation fuzzing.
//
// pack-vectors.ts reads lines an embedding job outside Cloudflare wrote,
// so they are untrusted input (fuzzing ADR decision 6). parseVectorLine
// must accept exactly the lines an independent validator accepts, return
// their key and values unchanged, and refuse anything else with a reason.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { quantize } from "./vector-files.ts";
import { parseVectorLine } from "./vector-pack.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Dimensions of the seed lines. */
const DIMS = 4;

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "1e400",
  "1e41",
  "1e-50",
  "-1e400",
  "NaN",
  "null",
  "true",
  '"1"',
  "0.5",
  '"id"',
  '"vector"',
  "A",
  "f",
];

/**
 * The independent check: a JSON object whose `id` is 32 characters of
 * 0-9 and a-f and whose `vector` is DIMS finite numbers with a 32-bit
 * scale that is neither 0 nor infinite (or all zeros); other fields are
 * ignored.
 *
 * @param line - The line.
 * @returns The key and values, or undefined when the line is invalid.
 */
function oracle(line: string): { key: string; values: number[] } | undefined {
  let v: unknown;
  try {
    v = JSON.parse(line);
  } catch {
    return undefined;
  }
  if (Object.prototype.toString.call(v) !== "[object Object]") return undefined;
  const { id, vector } = v as Record<string, unknown>;
  if (typeof id !== "string" || id.length !== 32) return undefined;
  for (const c of id) if (!"0123456789abcdef".includes(c)) return undefined;
  if (!Array.isArray(vector) || vector.length !== DIMS) return undefined;
  if (!vector.every((x) => typeof x === "number" && Number.isFinite(x))) return undefined;
  // A nonzero vector needs a 32-bit scale that is neither 0 nor infinite.
  const max = Math.max(...(vector as number[]).map(Math.abs));
  if (max > 0) {
    const scale = new Float32Array([max / 127])[0] ?? 0;
    if (scale === 0 || scale === Infinity) return undefined;
  }
  return { key: id, values: vector as number[] };
}

/**
 * Checks one line against the oracle, and that an accepted vector packs.
 *
 * @param line - The line.
 * @param label - Name for failures.
 */
function check(line: string, label: string): void {
  const got = parseVectorLine(line, DIMS);
  const want = oracle(line);
  if (want === undefined) {
    assert.equal(got.ok, false, `${label}: refused`);
    if (!got.ok) assert.ok(got.reason.length > 0, `${label}: reason`);
    return;
  }
  assert.ok(got.ok, `${label}: accepted`);
  assert.equal(got.key, want.key, `${label}: key`);
  assert.deepEqual(got.values, want.values, `${label}: values`);
  const { vector } = quantize(got.values);
  assert.ok(
    vector.every((b) => b >= -127 && b <= 127),
    `${label}: quantized in range`,
  );
}

describe("parseVectorLine fuzz", () => {
  it("replays the seed corpus", () => {
    // Seeds named refused-* are lines the packer must refuse.
    for (const [name, text] of seeds("vector_line")) {
      const accepted = !name.startsWith("refused-");
      assert.equal(
        parseVectorLine(text.trim(), DIMS).ok,
        accepted,
        `${name} accepted: ${accepted}`,
      );
      check(text.trim(), name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("vector_line");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text.trim(), FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
