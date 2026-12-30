// The cleanup's notes: seed corpus replay and seeded mutation fuzzing.
//
// maintenance/cleanup.json decides when files may be deleted. parseUnused
// must accept exactly the documents an independent validator accepts and
// return the same times, so no document can name a folder outside the sets
// the cleanup covers.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseUnused } from "./cleanup.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  "0",
  "-1",
  "1.5",
  "1e300",
  "null",
  "/",
  "../",
  "inbox/",
  "contributed/",
  "fingerprints/",
  "constructor/a",
  "vectors/",
  "A",
  "\\n",
  '"since": 5',
  '"version": 2',
  '{ "folder": "search/s-1", "since": 7 }',
  "x".repeat(41),
];

/** The sets the cleanup may delete from, written out on their own. */
const ALLOWED = "index names records import wikidata librivox search vectors".split(" ");

/**
 * Whether a value is a JSON object or array.
 *
 * @param v - The value.
 * @returns True for anything with properties.
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null;
}

/**
 * The independent check, written without the parser's pattern.
 *
 * @param value - The parsed JSON.
 * @returns The times by folder, or undefined when the document is invalid.
 */
function oracle(value: unknown): [string, number][] | undefined {
  if (!isObject(value) || value["version"] !== 1) return undefined;
  const list = value["unused"];
  if (!Array.isArray(list) || list.length > 1000) return undefined;
  const out: [string, number][] = [];
  for (const item of list as unknown[]) {
    if (!isObject(item)) return undefined;
    const { folder, since } = item;
    if (typeof folder !== "string" || typeof since !== "number") return undefined;
    const [set, generation, ...rest] = folder.split("/");
    if (set === undefined || generation === undefined || rest.length > 0) return undefined;
    if (!ALLOWED.includes(set) || generation.length < 1 || generation.length > 40) return undefined;
    for (const c of generation)
      if (!"abcdefghijklmnopqrstuvwxyz0123456789-".includes(c)) return undefined;
    if (since % 1 !== 0 || since < 0 || since > Number.MAX_SAFE_INTEGER) return undefined;
    if (out.some(([known]) => known === folder)) return undefined;
    out.push([folder, since]);
  }
  return out;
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
  const parsed = parseUnused(value);
  assert.deepEqual(parsed === undefined ? undefined : [...parsed], oracle(value), label);
}

describe("parseUnused fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("cleanup")) {
      assert.ok(parseUnused(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("cleanup");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
