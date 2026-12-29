// Search manifests: seed corpus replay and seeded mutation fuzzing.
//
// search/manifest.json is published by an operator from a build that ran
// outside Cloudflare, so the Worker treats it as untrusted metadata
// (fuzzing ADR decision 6). parseSearchManifest must accept exactly the
// documents an independent check accepts: what it accepts decides how much
// a search reads and keeps in memory.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseSearchManifest } from "./search-files.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  ":",
  "0",
  "1",
  "-",
  "4096",
  "e3",
  ".5",
  "null",
  "../",
  " ",
  "é",
];

/**
 * The independent check.
 *
 * @param value - The parsed JSON.
 * @returns True when the manifest should be accepted.
 */
function accepts(value: unknown): boolean {
  const object = (v: unknown): v is Record<string, unknown> =>
    Object.prototype.toString.call(v) === "[object Object]";
  if (!object(value) || !object(value["sizes"]) || value["version"] !== 1) return false;
  const n = (from: Record<string, unknown>, key: string, min: number, max: number): number => {
    const v = from[key];
    return typeof v === "number" && v % 1 === 0 && v >= min && v <= max ? v : NaN;
  };
  const chars = (key: string, max: number, allowed: (c: string) => boolean): boolean => {
    const v = value[key];
    return typeof v === "string" && v.length > 0 && v.length <= max && v.split("").every(allowed);
  };
  const name = (c: string): boolean => "abcdefghijklmnopqrstuvwxyz0123456789-".includes(c);
  if (!chars("generation", 40, name) || !chars("model", 40, name)) return false;
  if ((value["model"] as string).startsWith("-")) return false;
  if (!chars("revision", 200, (c) => c > " " && c < "\x7f")) return false;
  const dims = n(value, "dims", 16, 4096);
  const works = n(value, "works", 1, 4e6);
  const clusters = n(value, "clusters", 1, 8192);
  const sample = n(value, "sample", 1, 4096);
  const sizes = value["sizes"];
  return (
    sizes["works"] === works * (dims + 256) &&
    sizes["centers"] === 4 + clusters * (8 + dims) + sample * (4 + dims) &&
    n(sizes, "terms", 4096, 4294967296) % 4096 === 0 &&
    n(sizes, "postings", 0, 4294967295) >= 0
  );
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
  const got = parseSearchManifest(value);
  assert.equal(got !== undefined, accepts(value), label);
  if (got === undefined) return;
  const source = value as Record<string, unknown>;
  for (const [key, field] of Object.entries(got))
    if (key !== "sizes") assert.equal(field, source[key], `${label}: ${key}`);
}

describe("parseSearchManifest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("search_manifest")) {
      assert.ok(parseSearchManifest(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("search_manifest");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
