// MCP tool arguments: seed corpus replay and seeded mutation fuzzing.
//
// The arguments of a tools/call are untrusted input (fuzzing ADR decision
// 6). checkToolCall must never throw, must refuse with a message whatever
// an independent reading refuses, and must accept exactly the calls that
// reading accepts with the same values. The reading checks each tool's
// argument names, types and lengths itself and catalog ids by their own
// alphabet; identifier values and name requests go to normalize and
// parseNameRequest, which have fuzz targets and oracles of their own.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { normalize } from "./identifiers.ts";
import { formatId } from "./ids.ts";
import { checkToolCall } from "./mcp-tools.ts";
import { parseNameRequest } from "./name-request.ts";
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
  "null",
  "-0",
  "4294967296",
  '"hashes"',
  '"identify_audio"',
  "7",
  "1e3",
  '"isbn"',
  '"asin"',
  '"doi"',
  '"librivox"',
  '"level"',
  '"work"',
  '"scheme"',
  '"value"',
  '"text"',
  '"ids"',
  '"limit"',
  '"toString"',
  '"__proto__"',
  "I",
  "O",
  "z",
  "8",
  "x".repeat(65),
];

/** Schemes every source shares, which take no level. */
const SHARED = ["isbn", "oclc", "lccn", "olid", "asin"];

/**
 * Whether text can be a scheme or a source's label.
 *
 * @param text - The text.
 * @returns True for 1 to 64 of the allowed characters, the first a letter or digit.
 */
function isLabel(text: string): boolean {
  if (text.length < 1 || text.length > 64 || "-_".includes(text[0] ?? "-")) return false;
  for (const c of text) if (!"abcdefghijklmnopqrstuvwxyz0123456789-_".includes(c)) return false;
  return true;
}

/** Crockford base32 digits of a catalog id's body. */
const DIGITS = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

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
 * Whether text is a catalog id, read independently: a type letter, then
 * 26 base32 digits whose first is below 4 (130 bits hold 128).
 *
 * @param text - The text.
 * @returns True when it is one.
 */
function isId(text: string): boolean {
  if (text.length !== 27) return false;
  for (const c of text) if (c.charCodeAt(0) > 0x7e || c.charCodeAt(0) < 0x21) return false;
  const upper = text.toUpperCase();
  if (!"WXEPS".includes(upper[0] ?? "")) return false;
  for (const c of upper.slice(1)) if (!DIGITS.includes(c)) return false;
  return DIGITS.indexOf(upper[1] ?? "") < 4;
}

/** What the oracle expects. */
type Expected =
  | { kind: "unknown" }
  | { kind: "error" }
  | { kind: "call"; check: (got: NonNullable<ReturnType<typeof checkToolCall>>) => void };

/**
 * The independent reading.
 *
 * @param name - The tool's name.
 * @param args - Its arguments.
 * @returns The expected outcome.
 */
function oracle(name: string, args: Record<string, unknown>): Expected {
  const keys = Object.keys(args);
  const onlyKeys = (allowed: string[]): boolean => keys.every((k) => allowed.includes(k));
  if (name === "lookup_identifier") {
    if (!onlyKeys(["scheme", "value", "level"])) return { kind: "error" };
    const { scheme, value, level } = args;
    if (typeof scheme !== "string" || !isLabel(scheme)) return { kind: "error" };
    if (
      level !== undefined &&
      (SHARED.includes(scheme) || !["work", "edition"].includes(level as string))
    )
      return { kind: "error" };
    if (typeof value !== "string" || value.length > (SHARED.includes(scheme) ? 64 : 512))
      return { kind: "error" };
    const plain = normalize(scheme, value);
    if (plain === undefined) return { kind: "error" };
    const identifier = level === undefined ? plain : { ...plain, level };
    return {
      kind: "call",
      check: (got) => assert.deepEqual(got, { tool: "lookup_identifier", identifier }),
    };
  }
  if (name === "search_names") {
    if (!onlyKeys(["text", "kind", "match", "limit"])) return { kind: "error" };
    const body: Record<string, unknown> = {};
    if ("text" in args) body["prefix"] = args["text"];
    for (const k of ["kind", "match", "limit"]) if (k in args) body[k] = args[k];
    const parsed = parseNameRequest(JSON.stringify(body));
    if (!parsed.ok) return { kind: "error" };
    return {
      kind: "call",
      check: (got) => assert.deepEqual(got, { tool: "search_names", request: parsed.request }),
    };
  }
  if (name === "get_records") {
    if (!onlyKeys(["ids"])) return { kind: "error" };
    const { ids } = args;
    if (!Array.isArray(ids) || ids.length < 1 || ids.length > 20) return { kind: "error" };
    if (!ids.every((t) => typeof t === "string" && isId(t))) return { kind: "error" };
    return {
      kind: "call",
      check: (got) => {
        assert.ok("tool" in got && got.tool === "get_records");
        assert.deepEqual(
          got.ids.map(formatId),
          (ids as string[]).map((t) => t.toUpperCase()),
        );
      },
    };
  }
  if (name === "identify_audio") {
    if (!onlyKeys(["hashes"])) return { kind: "error" };
    const { hashes } = args;
    if (!Array.isArray(hashes) || hashes.length < 60 || hashes.length > 600)
      return { kind: "error" };
    // A hash is a JSON number that is its own unsigned 32-bit value.
    if (!hashes.every((h) => typeof h === "number" && h >>> 0 === h)) return { kind: "error" };
    return {
      kind: "call",
      check: (got) => {
        assert.ok("tool" in got && got.tool === "identify_audio");
        assert.deepEqual(
          [...got.clip],
          (hashes as number[]).map((h) => h >>> 0),
        );
      },
    };
  }
  return { kind: "unknown" };
}

/**
 * Checks one tools/call against the oracle.
 *
 * @param text - JSON with the tool's name and arguments.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return;
  }
  // The transport only passes a string name and object arguments.
  if (!isObject(v) || typeof v["name"] !== "string" || !isObject(v["arguments"])) return;
  const got = checkToolCall(v["name"], v["arguments"]);
  const want = oracle(v["name"], v["arguments"]);
  switch (want.kind) {
    case "unknown":
      assert.equal(got, undefined, `${label}: unknown tool`);
      return;
    case "error":
      assert.ok(got !== undefined && "error" in got, `${label}: refused`);
      assert.ok(got.error.length > 0 && got.error.length < 200, `${label}: message`);
      return;
    case "call":
      assert.ok(got !== undefined && !("error" in got), `${label}: accepted`);
      want.check(got);
  }
}

describe("checkToolCall fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("mcp_tool_call")) {
      const v = JSON.parse(text) as { name: string; arguments: Record<string, unknown> };
      const got = checkToolCall(v.name, v.arguments);
      assert.ok(got !== undefined && !("error" in got), `${name} is accepted`);
      check(text, name);
    }
  });

  it("refuses non-string ids without converting them", () => {
    const got = checkToolCall("get_records", { ids: [{ toString: null }] });
    assert.deepEqual(got, { error: "Every id must be a string." });
  });

  it("bounds a clip's length and every hash", () => {
    const clip = (hashes: unknown[]): string =>
      JSON.stringify({ name: "identify_audio", arguments: { hashes } });
    for (const [label, hashes] of [
      ["shortest", new Array<number>(60).fill(0)],
      ["longest", new Array<number>(600).fill(4294967295)],
      ["too short", new Array<number>(59).fill(1)],
      ["too long", new Array<number>(601).fill(1)],
      ["negative", new Array<number>(60).fill(-1)],
      ["past 32 bits", new Array<number>(60).fill(4294967296)],
      ["fraction", new Array<number>(60).fill(1.5)],
      ["text", new Array<string>(60).fill("1")],
    ] as const)
      check(clip([...hashes]), label);
    assert.deepEqual(checkToolCall("identify_audio", { hashes: "x", more: 1 }), {
      error: "Only hashes is accepted.",
    });
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("mcp_tool_call");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text.trim(), FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
