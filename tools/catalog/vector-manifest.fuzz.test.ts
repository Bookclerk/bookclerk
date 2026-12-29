// Vector manifests: seed corpus replay and seeded mutation fuzzing.
//
// vectors/manifest.json is published by an operator from an embedding job
// that ran outside Cloudflare, so the Worker treats it as untrusted
// metadata (fuzzing ADR decision 6). parseVectorManifest must accept
// exactly the documents an independent validator accepts and return the
// same generation, models and files.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseVectorManifest, type VectorManifest } from "./vector-files.ts";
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
  "0",
  "-1",
  "15",
  "4097",
  "1.5",
  "null",
  '"A"',
  '"_"',
  "../",
  "vectors/",
  "000-000.parquet",
  '"size": 0',
  '"text_format": 65536,',
  '"revision": "F",',
  '"first": "~"',
  "x".repeat(65),
];

/** What the oracle expects of an accepted manifest. */
interface Expected {
  /** The generation. */
  readonly generation: string;
  /** Each model's dimensions, stated origin and files, in document order. */
  readonly models: Record<
    string,
    {
      dims: number;
      textFormat: number | undefined;
      revision: string | undefined;
      files: { path: string; first: string; size: number }[];
    }
  >;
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

/** Lowercase letters and digits. */
const ALNUM = "abcdefghijklmnopqrstuvwxyz0123456789";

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
  if (!only(generation, ALNUM + "-")) return undefined;
  if (!isObject(value.models)) return undefined;
  const names = Object.keys(value.models);
  if (names.length > 8) return undefined;
  const models: Expected["models"] = {};
  for (const name of names) {
    if (name.length < 1 || name.length > 40 || !only(name, ALNUM + "-")) return undefined;
    if (!ALNUM.includes(name[0] ?? "-")) return undefined;
    const spec = value.models[name];
    if (!isObject(spec)) return undefined;
    const dims = spec.dims;
    if (typeof dims !== "number" || dims % 1 !== 0 || dims < 16 || dims > 4096) return undefined;
    const { text_format: textFormat, revision } = spec;
    if (textFormat !== undefined) {
      if (typeof textFormat !== "number" || textFormat % 1 !== 0) return undefined;
      if (textFormat <= 0 || textFormat >= 65_536) return undefined;
    }
    if (revision !== undefined) {
      if (typeof revision !== "string" || revision.length !== 32) return undefined;
      if (!only(revision, "0123456789abcdef")) return undefined;
    }
    if (!Array.isArray(spec.files)) return undefined;
    const files: Expected["models"][string]["files"] = [];
    let previous = "";
    for (const item of spec.files as unknown[]) {
      if (!isObject(item)) return undefined;
      const { path, first, size } = item;
      const folder = "vectors/" + generation + "/" + name + "/";
      if (typeof path !== "string" || path.slice(0, folder.length) !== folder) return undefined;
      const rest = path.slice(folder.length);
      if (rest.length !== 15 || rest[3] !== "-" || rest.slice(7) !== ".parquet") return undefined;
      if (!only(rest.slice(0, 3) + rest.slice(4, 7), "0123456789")) return undefined;
      if (typeof first !== "string" || first.length > 64) return undefined;
      // Code-unit order, as the files are sorted.
      if (first !== previous && [previous, first].sort()[0] !== previous) return undefined;
      if (typeof size !== "number" || size % 1 !== 0 || size < 1 || size > Number.MAX_SAFE_INTEGER)
        return undefined;
      previous = first;
      files.push({ path, first, size });
    }
    models[name] = { dims, textFormat, revision, files };
  }
  return { generation, models };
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
  const got: VectorManifest | undefined = parseVectorManifest(value);
  const want = oracle(value);
  if (want === undefined) {
    assert.equal(got, undefined, `${label}: refused`);
    return;
  }
  assert.ok(got !== undefined, `${label}: accepted`);
  assert.equal(got.generation, want.generation, `${label}: generation`);
  assert.deepEqual(Object.keys(got.models), Object.keys(want.models), `${label}: model names`);
  for (const [name, spec] of Object.entries(want.models)) {
    const g: VectorManifest["models"][string] | undefined = got.models[name];
    assert.ok(g !== undefined, `${label}: ${name}`);
    assert.equal(g.dims, spec.dims, `${label}: ${name} dims`);
    assert.equal(g.textFormat, spec.textFormat, `${label}: ${name} text format`);
    assert.equal(g.revision, spec.revision, `${label}: ${name} revision`);
    assert.deepEqual(
      g.files.map((f) => ({ path: f.path, first: f.first, size: f.size })),
      spec.files,
      `${label}: ${name} files`,
    );
  }
}

describe("parseVectorManifest fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("vector_manifest")) {
      assert.ok(parseVectorManifest(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("vector_manifest");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
