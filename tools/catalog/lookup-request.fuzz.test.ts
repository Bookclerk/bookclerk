// Lookup bodies: seed corpus replay and seeded mutation fuzzing.
//
// The body of a lookup is untrusted input (fuzzing ADR decision 6).
// parseLookupRequest must accept exactly the bodies an independent
// validator accepts, and return their distinct prefixes in order.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { formatPrefix, MAX_BODY, MAX_LOOKUPS, parseLookupRequest } from "./lookup-request.ts";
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
  "f",
  "0",
  "A",
  "prefixes",
  '"12345"',
  "null",
  " ",
];

/**
 * The prefixes an independent check expects from a body: a JSON object
 * with only a `prefixes` list of 1 to 50 strings, each five characters
 * from 0-9 and a-f.
 *
 * @param body - The body.
 * @returns The distinct prefixes in order, or undefined when the body is invalid.
 */
function oracle(body: string): number[] | undefined {
  if (body.length > MAX_BODY) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const object = value as Record<string, unknown>;
  const keys = Object.keys(object);
  if (keys.length !== 1 || keys[0] !== "prefixes") return undefined;
  const list = object["prefixes"];
  if (!Array.isArray(list) || list.length < 1 || list.length > MAX_LOOKUPS) return undefined;
  const out = new Set<number>();
  for (const item of list) {
    if (typeof item !== "string" || item.length !== 5) return undefined;
    for (let i = 0; i < 5; i++) {
      const c = item.charCodeAt(i);
      if (!((c >= 48 && c <= 57) || (c >= 97 && c <= 102))) return undefined;
    }
    out.add(Number.parseInt(item, 16));
  }
  return [...out];
}

/**
 * Checks one body against the oracle.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 */
function check(body: string, label: string): void {
  const parsed = parseLookupRequest(body);
  const expected = oracle(body);
  if (expected === undefined) {
    assert.equal(parsed.ok, false, `${label}: refused`);
    return;
  }
  assert.ok(parsed.ok, `${label}: accepted`);
  assert.deepEqual(parsed.request.prefixes, expected, `${label}: prefixes`);
  for (const prefix of parsed.request.prefixes)
    assert.equal(Number.parseInt(formatPrefix(prefix), 16), prefix, `${label}: round trip`);
}

describe("parseLookupRequest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("lookup_request")) {
      assert.ok(parseLookupRequest(text).ok, `${name} is accepted`);
      check(text, name);
    }
  });

  it("gives a reason for each kind of refusal", () => {
    assert.deepEqual(parseLookupRequest("x".repeat(MAX_BODY + 1)), {
      ok: false,
      reason: "too_long",
    });
    assert.deepEqual(parseLookupRequest("{"), { ok: false, reason: "json" });
    assert.deepEqual(parseLookupRequest("[]"), { ok: false, reason: "shape" });
    assert.deepEqual(parseLookupRequest('{"prefixes":[],"x":1}'), { ok: false, reason: "shape" });
    assert.deepEqual(parseLookupRequest('{"prefixes":[]}'), { ok: false, reason: "count" });
    assert.deepEqual(parseLookupRequest('{"prefixes":["ABCDE"]}'), { ok: false, reason: "prefix" });
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("lookup_request");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
