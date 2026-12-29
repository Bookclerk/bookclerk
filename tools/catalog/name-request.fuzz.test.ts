// Autocomplete bodies: seed corpus replay and seeded mutation fuzzing.
//
// The body of an autocomplete request is untrusted input (fuzzing ADR
// decision 6). parseNameRequest must accept exactly the bodies an
// independent validator accepts, and its key must be a prefix spelling the
// files can hold: within the cap, letters, digits and single spaces for
// the spelling set, and the phonetic alphabet for ASCII words of the sound
// set.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { MAX_NAME, NAME_KINDS } from "./names.ts";
import {
  DEFAULT_NAME_RESULTS,
  MAX_NAME_BODY,
  MAX_NAME_RESULTS,
  MAX_PREFIX,
  parseNameRequest,
} from "./name-request.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  ":",
  " ",
  '"kind"',
  '"person"',
  '"podcast"',
  '"match"',
  '"sound"',
  '"limit"',
  "0",
  "-1",
  "1e3",
  "null",
  "!!",
  "x".repeat(250),
];

/** What the oracle expects of an accepted body. */
interface Expected {
  /** The set. */
  readonly set: "names" | "sounds";
  /** Kind code, when the body names one. */
  readonly kind?: number;
  /** The limit. */
  readonly limit: number;
}

/**
 * The independent check: a JSON object with only the four known fields, a
 * prefix string within MAX_PREFIX that has a letter, a digit or "&", an optional
 * known kind and match, and an optional whole positive limit.
 *
 * @param body - The body.
 * @returns What an accepted body asks for, or undefined when it is invalid.
 */
function oracle(body: string): Expected | undefined {
  if (body.length > MAX_NAME_BODY) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const o = value as Record<string, unknown>;
  for (const k of Object.keys(o))
    if (!["prefix", "kind", "match", "limit"].includes(k)) return undefined;
  const { prefix, kind, match, limit } = o;
  if (typeof prefix !== "string" || prefix.length > MAX_PREFIX) return undefined;
  if (kind !== undefined && !["title", "person", "series", "podcast"].includes(kind as string))
    return undefined;
  if (match !== undefined && match !== "spelling" && match !== "sound") return undefined;
  if (limit !== undefined && !(typeof limit === "number" && Number.isInteger(limit) && limit >= 1))
    return undefined;
  // "&" folds to "and", so it counts as a letter.
  if (!/[\p{L}\p{N}&]/u.test(prefix)) return undefined;
  return {
    set: match === "sound" ? "sounds" : "names",
    ...(kind === undefined ? {} : { kind: NAME_KINDS[kind as keyof typeof NAME_KINDS] }),
    limit: limit === undefined ? DEFAULT_NAME_RESULTS : Math.min(limit as number, MAX_NAME_RESULTS),
  };
}

/**
 * Checks one body against the oracle.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 */
function check(body: string, label: string): void {
  const parsed = parseNameRequest(body);
  const expected = oracle(body);
  if (expected === undefined) {
    assert.equal(parsed.ok, false, `${label}: refused`);
    return;
  }
  assert.ok(parsed.ok, `${label}: accepted`);
  const { set, keys, kind, limit } = parsed.request;
  // A sound match falls back to spelling when too little is typed.
  const wanted = set === "names" && expected.set === "sounds" ? { ...expected, set } : expected;
  assert.deepEqual({ set, ...(kind === undefined ? {} : { kind }), limit }, wanted, label);
  assert.ok(keys.length > 0 && new Set(keys).size === keys.length, `${label}: keys`);
  for (const key of keys) {
    assert.ok(key.length > 0 && key.length <= MAX_NAME, `${label}: key length`);
    // Sound keys may end in one space: the next word is still to come.
    assert.ok(/^[\p{L}\p{N}]+( [\p{L}\p{N}]+)* ?$/u.test(key), `${label}: key charset`);
    if (set === "sounds")
      for (const word of key.trim().split(" "))
        if (/^[\x00-\x7f]+$/.test(word))
          assert.ok(/^[a-z0X0-9]+$/.test(word), `${label}: phonetic ${word}`);
  }
}

describe("parseNameRequest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("name_request")) {
      assert.ok(parseNameRequest(text).ok, `${name} is accepted`);
      check(text, name);
    }
  });

  it("gives a reason for each kind of refusal", () => {
    const refuse = (body: string, reason: string): void =>
      assert.deepEqual(parseNameRequest(body), { ok: false, reason }, body.slice(0, 40));
    refuse("x".repeat(MAX_NAME_BODY + 1), "too_long");
    refuse("{", "json");
    refuse("[]", "shape");
    refuse('{"prefix":"a","x":1}', "shape");
    refuse('{"prefix":3}', "prefix");
    refuse('{"prefix":"!!"}', "prefix");
    refuse(`{"prefix":"${"a".repeat(MAX_PREFIX + 1)}"}`, "prefix");
    refuse('{"prefix":"a","kind":"book"}', "kind");
    refuse('{"prefix":"a","match":"fuzzy"}', "match");
    refuse('{"prefix":"a","limit":0}', "limit");
    refuse('{"prefix":"a","limit":1.5}', "limit");
  });

  it("keys a prefix as its kind's names are keyed", () => {
    const person = parseNameRequest('{"prefix":"J. R. R. Tolk","kind":"person"}');
    assert.ok(person.ok);
    assert.deepEqual(person.request.keys, ["j r r tolk", "jrr tolk"]);
    const initials = parseNameRequest('{"prefix":"J.R.R. T"}');
    assert.ok(initials.ok);
    assert.deepEqual(initials.request.keys, ["j r r t", "jrrt", "jrr t"]);
    const milne = parseNameRequest('{"prefix":"A. A. Mil","kind":"person"}');
    assert.ok(milne.ok);
    assert.deepEqual(milne.request.keys, ["a a mil", "aa mil"]);
    const series = parseNameRequest('{"prefix":"39","kind":"series"}');
    assert.ok(series.ok);
    assert.deepEqual(series.request.keys, ["39"]);
    const word = parseNameRequest('{"prefix":"Discworld series","kind":"series"}');
    assert.ok(word.ok);
    assert.deepEqual(word.request.keys, ["discworld series", "discworld"]);
    const amp = parseNameRequest('{"prefix":"&"}');
    assert.ok(amp.ok);
    assert.equal(amp.request.keys[0], "and");
    const sound = parseNameRequest('{"prefix":"Tolkein","match":"sound","limit":500}');
    assert.ok(sound.ok);
    assert.deepEqual(sound.request, {
      set: "sounds",
      keys: ["tlkn", "tolkein"],
      limit: MAX_NAME_RESULTS,
    });
    const short = parseNameRequest('{"prefix":"Th","match":"sound","kind":"title"}');
    assert.ok(short.ok);
    assert.deepEqual(short.request, {
      set: "names",
      keys: ["th"],
      kind: NAME_KINDS.title,
      limit: 20,
    });
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("name_request");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
