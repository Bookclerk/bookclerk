// Requests for the podcasts like one: seed corpus replay and seeded
// mutation fuzzing, against a check written apart from the parser.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseSimilarRequest } from "./podcast-similar.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = ['"show":', '"key":', '"limit":', "0", "-1", "1.5", "51", "null", "{", "}", ","];

/**
 * Checks the parser on one body.
 *
 * @param text - The body.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  let value: Record<string, unknown> = { wrong: true };
  try {
    const read: unknown = JSON.parse(text);
    if (typeof read === "object" && read !== null) value = read as Record<string, unknown>;
  } catch {
    // Stays wrong.
  }
  const names = Object.keys(value).sort().join();
  const within = (n: unknown, most: number): boolean =>
    typeof n === "number" && n >= 1 && n <= most && Math.floor(n) === n;
  const digits = (key: unknown): boolean =>
    typeof key === "string" &&
    key.length === 32 &&
    [...key].every((c) => "0123456789abcdef".includes(c));
  const good =
    !Array.isArray(value) &&
    ((/^(?:limit,)?show$/.test(names) && within(value["show"], Number.MAX_SAFE_INTEGER)) ||
      (/^key(?:,limit)?$/.test(names) && digits(value["key"]))) &&
    (!names.includes("limit") || within(value["limit"], 50));
  const parsed = parseSimilarRequest(text);
  assert.equal(parsed !== undefined, good, label);
  if (parsed === undefined) return;
  const { limit = 10, ...of } = value;
  assert.deepEqual(parsed, { of, limit }, label);
}

describe("similar podcasts request fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("similar_request")) check(text, name);
    assert.deepEqual(parseSimilarRequest(seed("similar_request", "number.json")), {
      of: { show: 920_666 },
      limit: 12,
    });
    assert.equal(parseSimilarRequest(seed("similar_request", "both.json")), undefined);
  });

  it("survives seeded mutations", () => {
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, seeds("similar_request"));
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
