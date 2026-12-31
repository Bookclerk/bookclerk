// Wikidata facts manifests: seed corpus replay and seeded mutation fuzzing.
//
// wikidata/manifest.json is published by the Wikidata import job, which
// runs outside the Worker, so the Worker treats it as untrusted metadata
// (fuzzing ADR decision 6). parseFactManifest must accept exactly the
// documents an independent validator accepts and return the same
// generation and files.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { parseFactManifest, type FactManifest } from "./wikidata-facts.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "0",
  "-1",
  "1.5",
  "null",
  '"A"',
  '"é"',
  '"😀"',
  '"￿"',
  "../",
  "wikidata/",
  "records/",
  '"records": null',
  "000-000.parquet",
  '"size": 0',
  '"first": "~"',
  "x".repeat(65),
];

/** What the oracle expects of an accepted manifest. */
interface Expected {
  /** The generation. */
  readonly generation: string;
  /** The files, in document order. */
  readonly files: { path: string; first: string; size: number }[];
  /** The record files, in document order. */
  readonly records: { path: string; first: string; size: number }[];
  /** The catalog files joined, when stated. */
  readonly joined?: string;
}

/**
 * Whether every character of a string is in an allowed set.
 *
 * @param text - The string.
 * @param allowed - The allowed characters.
 * @returns True when all are allowed.
 */
function only(text: string, allowed: string): boolean {
  for (const c of text) if (!allowed.includes(c)) return false;
  return true;
}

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
 * The independent check, written without the parser's patterns.
 *
 * @param value - The parsed JSON.
 * @returns What an accepted manifest yields, or undefined when it is invalid.
 */
function oracle(value: unknown): Expected | undefined {
  if (!isObject(value) || value.version !== 1) return undefined;
  const generation = value.generation;
  if (typeof generation !== "string" || generation.length < 1 || generation.length > 40)
    return undefined;
  if (!only(generation, "abcdefghijklmnopqrstuvwxyz0123456789-")) return undefined;
  const files = listOracle(value.files, "wikidata/" + generation + "/");
  const records = listOracle(
    value.records === undefined || value.records === null ? [] : value.records,
    "wikidata/" + generation + "/records/",
  );
  if (files === undefined || records === undefined) return undefined;
  const { joined } = value;
  if (joined === undefined) return { generation, files, records };
  if (typeof joined !== "string") return undefined;
  const names = joined.split("+");
  if (names.length > 2) return undefined;
  for (const name of names)
    if (name.length < 1 || name.length > 40 || !only(name, "abcdefghijklmnopqrstuvwxyz0123456789-"))
      return undefined;
  return { generation, files, records, joined };
}

/**
 * The independent check of one list of files.
 *
 * @param list - The parsed JSON list.
 * @param folder - The folder its files must sit in.
 * @returns The files, or undefined when the list is invalid.
 */
function listOracle(list: unknown, folder: string): Expected["files"] | undefined {
  if (!Array.isArray(list) || list.length > 100_000) return undefined;
  const files: Expected["files"] = [];
  let previous: Buffer | undefined;
  for (const item of list as unknown[]) {
    if (!isObject(item)) return undefined;
    const { path, first, size } = item;
    if (typeof path !== "string" || path.slice(0, folder.length) !== folder) return undefined;
    const rest = path.slice(folder.length);
    if (rest.length !== 15 || rest[3] !== "-" || rest.slice(7) !== ".parquet") return undefined;
    if (!only(rest.slice(0, 3) + rest.slice(4, 7), "0123456789")) return undefined;
    if (typeof first !== "string" || first.length > 64) return undefined;
    // UTF-8 byte order, as the files are sorted.
    const bytes = Buffer.from(first, "utf8");
    if (previous !== undefined && Buffer.compare(previous, bytes) > 0) return undefined;
    if (typeof size !== "number" || size % 1 !== 0 || size < 1 || size > Number.MAX_SAFE_INTEGER)
      return undefined;
    previous = bytes;
    files.push({ path, first, size });
  }
  return files;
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
  const got: FactManifest | undefined = parseFactManifest(value);
  const want = oracle(value);
  if (want === undefined) {
    assert.equal(got, undefined, `${label}: refused`);
    return;
  }
  assert.ok(got !== undefined, `${label}: accepted`);
  assert.equal(got.generation, want.generation, `${label}: generation`);
  assert.deepEqual(
    got.files.map((f) => ({ path: f.path, first: f.first, size: f.size })),
    want.files,
    `${label}: files`,
  );
  assert.deepEqual(
    got.records.map((f) => ({ path: f.path, first: f.first, size: f.size })),
    want.records,
    `${label}: records`,
  );
}

describe("parseFactManifest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("wikidata_manifest")) {
      assert.ok(parseFactManifest(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("wikidata_manifest");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
