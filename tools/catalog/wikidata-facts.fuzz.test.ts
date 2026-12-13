// Wikidata facts entries read back from the facts files: seed corpus
// replay and seeded mutation fuzzing.
//
// The facts files are written by the Wikidata import job outside the
// Worker, so factAnswers treats each entry's key, kind and facts JSON as
// untrusted (fuzzing ADR decision 6). It must keep exactly the entries an
// independent check keeps, with the same key, type and facts, and never
// throw. Each seed is a JSON array of {key, kind, name} entries.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { factAnswers } from "./wikidata-facts.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  '\\"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "0",
  "4",
  "-1",
  "1.5",
  "null",
  '"qid"',
  "\\\\u0000",
  "A",
  "g",
  "ff",
];

/** Entry as the oracle reads it. */
interface Entry {
  /** Key. */
  key: string;
  /** Kind code. */
  kind: number;
  /** Payload. */
  name: string;
}

/** Types by kind code, written out separately from the parser's table. */
const TYPES = ["", "edition", "work", "person"];

/**
 * The independent check.
 *
 * @param entries - Entries.
 * @returns The answers the parser must give.
 */
function oracle(entries: readonly Entry[]): { key: string; type: string; facts: unknown }[] {
  const out: { key: string; type: string; facts: unknown }[] = [];
  for (const e of entries) {
    if (![1, 2, 3].includes(e.kind)) continue;
    if (e.key.length !== 32 || [...e.key].some((c) => !"0123456789abcdef".includes(c))) continue;
    let facts: unknown;
    try {
      facts = JSON.parse(e.name);
    } catch {
      continue;
    }
    if (Object.prototype.toString.call(facts) !== "[object Object]") continue;
    if (typeof (facts as { qid?: unknown }).qid !== "string") continue;
    out.push({ key: e.key, type: TYPES[e.kind] ?? "", facts });
  }
  return out;
}

/**
 * Checks one seed text against the oracle.
 *
 * @param text - A JSON array of entries.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  if (!Array.isArray(value)) return;
  const entries: Entry[] = [];
  for (const item of value as unknown[]) {
    if (typeof item !== "object" || item === null) continue;
    const { key, kind, name } = item as Record<string, unknown>;
    if (typeof key !== "string" || typeof kind !== "number" || typeof name !== "string") continue;
    entries.push({ key, kind, name });
  }
  assert.deepEqual(factAnswers(entries), oracle(entries), label);
}

describe("factAnswers fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("wikidata_facts")) {
      const entries = JSON.parse(text) as Entry[];
      assert.equal(factAnswers(entries).length, entries.length, `${name} is kept whole`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("wikidata_facts");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
