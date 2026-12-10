// Vector bodies: seed corpus replay and seeded mutation fuzzing.
//
// The body of a vector read is untrusted input (fuzzing ADR decision 6).
// parseVectorRequest must accept exactly the bodies an independent
// validator accepts, and return their model and distinct prefixes in order.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { formatPrefix } from "./lookup-request.ts";
import { MAX_VECTOR_BODY, MAX_VECTOR_PREFIXES, parseVectorRequest } from "./vector-request.ts";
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
  "-",
  "_",
  "model",
  "prefixes",
  '"12345"',
  "null",
  " ",
  "x".repeat(41),
];

/** What the oracle expects of an accepted body. */
interface Expected {
  /** The model. */
  readonly model: string;
  /** Distinct prefixes in order. */
  readonly prefixes: number[];
}

/**
 * The independent check: a JSON object with exactly `model` and
 * `prefixes`; the model 1 to 40 characters of a-z, 0-9 and "-", not
 * starting with "-"; 1 to 8 prefixes of five characters from 0-9 and a-f.
 *
 * @param body - The body.
 * @returns What an accepted body asks for, or undefined when it is invalid.
 */
function oracle(body: string): Expected | undefined {
  if (body.length > MAX_VECTOR_BODY) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const object = value as Record<string, unknown>;
  const keys = Object.keys(object).sort();
  if (keys.length !== 2 || keys[0] !== "model" || keys[1] !== "prefixes") return undefined;
  const { model, prefixes: list } = object;
  if (typeof model !== "string" || model.length < 1 || model.length > 40) return undefined;
  for (let i = 0; i < model.length; i++) {
    const c = model.charCodeAt(i);
    const ok = (c >= 48 && c <= 57) || (c >= 97 && c <= 122) || (c === 45 && i > 0);
    if (!ok) return undefined;
  }
  if (!Array.isArray(list) || list.length < 1 || list.length > MAX_VECTOR_PREFIXES)
    return undefined;
  const out = new Set<number>();
  for (const item of list) {
    if (typeof item !== "string" || item.length !== 5) return undefined;
    for (let i = 0; i < 5; i++) {
      const c = item.charCodeAt(i);
      if (!((c >= 48 && c <= 57) || (c >= 97 && c <= 102))) return undefined;
    }
    out.add(Number.parseInt(item, 16));
  }
  return { model, prefixes: [...out] };
}

/**
 * Checks one body against the oracle.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 */
function check(body: string, label: string): void {
  const parsed = parseVectorRequest(body);
  const expected = oracle(body);
  if (expected === undefined) {
    assert.equal(parsed.ok, false, `${label}: refused`);
    return;
  }
  assert.ok(parsed.ok, `${label}: accepted`);
  assert.deepEqual(parsed.request, expected, `${label}: request`);
  for (const prefix of parsed.request.prefixes)
    assert.equal(Number.parseInt(formatPrefix(prefix), 16), prefix, `${label}: round trip`);
}

describe("parseVectorRequest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("vector_request")) {
      assert.ok(parseVectorRequest(text).ok, `${name} is accepted`);
      check(text, name);
    }
  });

  it("gives a reason for each kind of refusal", () => {
    const reason = (body: string): string | undefined => {
      const parsed = parseVectorRequest(body);
      return parsed.ok ? undefined : parsed.reason;
    };
    assert.equal(reason("x".repeat(MAX_VECTOR_BODY + 1)), "too_long");
    assert.equal(reason("{"), "json");
    assert.equal(reason("[]"), "shape");
    assert.equal(reason('{"prefixes":["00000"]}'), "shape");
    assert.equal(reason('{"model":"-x","prefixes":["00000"]}'), "model");
    assert.equal(reason('{"model":"x","prefixes":[]}'), "count");
    assert.equal(reason('{"model":"x","prefixes":["ABCDE"]}'), "prefix");
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("vector_request");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
