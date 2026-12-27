// Search bodies: seed corpus replay and seeded mutation fuzzing.
//
// POST /catalog/v1/search takes what a person typed, from any client with a
// token. parseSearchRequest must accept exactly the bodies an independent
// check accepts and pass their text through unchanged.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { checkToolCall } from "./mcp-tools.ts";
import { parseSearchRequest } from "./search-request.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  ":",
  "0",
  "-1",
  "51",
  "1.5",
  "1e1",
  "null",
  '"limit"',
  '"text"',
  '"__proto__":1,',
  "\\u0000",
  "\u0301",
  "é",
  "書",
  "'",
  "x".repeat(1601),
];

/**
 * Whether a text holds a word of at most 40 characters once accents are
 * dropped, checked character by character.
 *
 * @param text - The text.
 * @returns True when it does.
 */
function hasWord(text: string): boolean {
  let run = 0;
  for (const c of [...text.normalize("NFKD").toLowerCase(), " "]) {
    if (/\p{M}|'|’/u.test(c)) continue;
    if (/\p{L}|\p{N}/u.test(c))
      run += c === "æ" || c === "œ" || c === "ß" || c === "þ" ? 2 : c.length;
    else {
      if (run > 0 && run <= 40) return true;
      run = 0;
    }
  }
  return false;
}

/**
 * The independent check.
 *
 * @param value - The parsed JSON.
 * @returns The search it should yield, or undefined when refused.
 */
function oracle(value: unknown): { text: string; limit: number } | undefined {
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const fields = new Map(Object.entries(value as object));
  const text: unknown = fields.get("text");
  const limit: unknown = fields.has("limit") ? fields.get("limit") : 10;
  if ([...fields.keys()].some((k) => k !== "text" && k !== "limit")) return undefined;
  if (typeof text !== "string" || text.length > 1600 || !hasWord(text)) return undefined;
  if (typeof limit !== "number" || limit % 1 !== 0 || !(limit > 0 && limit < 51)) return undefined;
  return { text, limit };
}

/**
 * Checks one body against the oracle, as a REST body and as a tool's
 * arguments.
 *
 * @param text - The body.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  const got = parseSearchRequest(text);
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    assert.deepEqual(got, { ok: false, reason: "json" }, label);
    return;
  }
  const want = oracle(value);
  assert.deepEqual(got.ok ? got.request : undefined, want, label);
  if (typeof value !== "object" || value === null || Array.isArray(value)) return;
  const call = checkToolCall("search_books", value as Record<string, unknown>);
  assert.deepEqual(
    call !== undefined && "tool" in call ? call : undefined,
    want === undefined ? undefined : { tool: "search_books", request: want },
    `${label}: tool`,
  );
}

describe("parseSearchRequest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("search_request")) check(text, name);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("search_request");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
