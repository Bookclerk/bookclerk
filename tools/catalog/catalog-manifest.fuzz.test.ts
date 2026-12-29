// The catalog's manifest: seed corpus replay and seeded fuzzing.
//
// manifest.json is written by the Open Library import and read back from
// the bucket by it and by every lookup, so the Worker treats it as store
// metadata it did not just produce (fuzzing ADR decision 6). Its list of
// replaced generations decides which files retireStep deletes, so
// parseManifest must accept exactly the documents an independent validator
// accepts, and never a list that names a live generation or another folder.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { INDEX_SHARDS } from "./identifiers.ts";
import { MAX_RETIRED, parseManifest, type Manifest } from "./storage.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  "0",
  "a",
  "-",
  "-1",
  "1.5",
  "9007199254740992",
  "null",
  "../",
  "/",
  '"ol-a"',
  '"ol-b"',
  '"size": 0,',
  '"at": 7,',
  '"extra": 1,',
  '"retired": [],',
  '{ "generation": "ol-b", "at": 5 },',
  '{ "generation": "ol-a", "at": 5 },',
  '{ "generation": "ol-d", "at": 5 },',
];

/** What stands for a full list of index sizes, which is too long to mutate. */
const SIZES = "SIZES";

/**
 * Reads a document, putting a full list of sizes where SIZES stands.
 *
 * @param text - The document.
 * @returns The value, or undefined when it is not JSON.
 */
function read(text: string): unknown {
  try {
    return JSON.parse(text, (key, value: unknown) =>
      key === "indexSizes" && value === SIZES ? new Array<number>(INDEX_SHARDS).fill(1) : value,
    );
  } catch {
    return undefined;
  }
}

/**
 * Whether a value is a JSON object.
 *
 * @param v - The value.
 * @returns True for an object that is not a list.
 */
const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/**
 * A whole number JSON keeps exactly.
 *
 * @param v - The value.
 * @returns True for one from 0.
 */
const whole = (v: unknown): boolean => Number.isSafeInteger(v) && Number(v) >= 0;

/**
 * Whether a value names a generation, read without a pattern.
 *
 * @param v - The value.
 * @returns True for 1 to 40 lowercase letters, digits and dashes.
 */
const isName = (v: unknown): v is string =>
  typeof v === "string" &&
  v.length >= 1 &&
  v.length <= 40 &&
  v.split("").every((c) => "abcdefghijklmnopqrstuvwxyz0123456789-".includes(c));

/**
 * Whether a text sorts after another by code points, as UTF-8 bytes do;
 * half a surrogate pair is written as U+FFFD.
 *
 * @param a - One text.
 * @param b - The other.
 * @returns True when `a` is after `b`.
 */
function after(a: string, b: string): boolean {
  const [x, y] = [a, b].map((s) =>
    Array.from(s, (c) => {
      const code = c.codePointAt(0) ?? 0;
      return code >= 0xd800 && code <= 0xdfff ? 0xfffd : code;
    }),
  );
  if (x === undefined || y === undefined) return false;
  const at = x.findIndex((c, i) => c !== y[i]);
  if (at === -1) return false;
  return at >= y.length || (x[at] ?? 0) > (y[at] ?? 0);
}

/**
 * Whether a list of files is valid for a folder.
 *
 * @param list - The list; one left out is an empty one.
 * @param folder - The folder's segments.
 * @returns True when every file is in the folder and first keys do not fall.
 */
function filesValid(list: unknown, folder: readonly string[]): boolean {
  if (list === undefined) return true;
  if (!Array.isArray(list)) return false;
  const items = list as unknown[];
  return items.every((item, i) => {
    if (!isObject(item)) return false;
    const { path, first, size } = item;
    if (typeof path !== "string" || typeof first !== "string" || first.length > 4096) return false;
    const parts = path.split("/");
    const file = parts.pop() ?? "";
    const digits = [...file.slice(0, 3), ...file.slice(4, 7)];
    const before = items[i - 1] as { first: string } | undefined;
    return (
      parts.join("/") === folder.join("/") &&
      file.length === "000-000.parquet".length &&
      file[3] === "-" &&
      file.endsWith(".parquet") &&
      digits.every((c) => "0123456789".includes(c)) &&
      whole(size) &&
      size !== 0 &&
      (before === undefined || !after(before.first, first))
    );
  });
}

/**
 * Whether a value holds one generation's files.
 *
 * @param g - The value.
 * @returns True when it does.
 */
function generationValid(g: unknown): g is Record<string, unknown> & { generation: string } {
  if (!isObject(g) || !isName(g["generation"])) return false;
  const { generation, indexSizes, names = {}, records } = g;
  return (
    Array.isArray(indexSizes) &&
    indexSizes.length === INDEX_SHARDS &&
    indexSizes.every(whole) &&
    isObject(names) &&
    filesValid(names["names"], ["names", generation, "names"]) &&
    filesValid(names["sounds"], ["names", generation, "sounds"]) &&
    filesValid(records, ["records", generation])
  );
}

/**
 * Whether an independent reading accepts a document.
 *
 * @param m - The value.
 * @returns True when it is a manifest.
 */
function valid(m: unknown): boolean {
  if (!generationValid(m) || m["version"] !== 1) return false;
  const { changes, retired } = m;
  const live = new Set([m.generation]);
  if (changes !== undefined) {
    if (!generationValid(changes)) return false;
    live.add(changes.generation);
    if (live.size !== 2) return false;
  }
  if (retired === undefined) return true;
  return (
    Array.isArray(retired) &&
    retired.length <= MAX_RETIRED &&
    (retired as unknown[]).every(
      (old) =>
        isObject(old) &&
        isName(old["generation"]) &&
        !live.has(old["generation"]) &&
        whole(old["at"]),
    )
  );
}

/**
 * Checks one document against the oracle.
 *
 * @param value - The parsed JSON.
 * @param label - Name for failure messages.
 * @returns The manifest, when it is one.
 */
function check(value: unknown, label: string): Manifest | undefined {
  const parsed = parseManifest(value);
  assert.equal(parsed !== undefined, valid(value), label);
  if (parsed === undefined) return undefined;
  const given = value as Record<string, unknown>;
  const retired = given["retired"] as { generation: string; at: number }[] | undefined;
  assert.deepEqual(
    parsed.retired,
    retired?.map(({ generation, at }) => ({ generation, at })),
    `${label}: retired`,
  );
  const again: unknown = JSON.parse(JSON.stringify({ version: 1, ...parsed }));
  assert.deepEqual(parseManifest(again), parsed, `${label}: reads back`);
  return parsed;
}

describe("catalog manifest fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("catalog_manifest")
      .filter(([name, text]) => check(read(text), name) !== undefined)
      .map(([name]) => name);
    assert.deepEqual(accepted, ["base.json", "with_changes.json"]);
  });

  it("agrees with the oracle on seeded mutations", () => {
    const corpus = seeds("catalog_manifest");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const value = read(mutate(rand, text, FRAGMENTS));
      if (check(value, `${name} seed ${s}`) !== undefined) accepted++;
    }
    assert.ok(accepted > 0 && accepted < 2500, `${accepted} accepted`);
  });

  it("agrees with the oracle on manifests made of a few names", () => {
    const names = [
      "ol-a",
      "ol-b",
      "ol-c",
      "ol-d",
      "ol-e",
      "",
      "a/b",
      "OL",
      "x".repeat(41),
      7,
      null,
    ];
    const times = [0, 1, 1_000, 5, -1, 1.5, "5", null];
    const lengths = [0, 1, 2, 3, MAX_RETIRED, MAX_RETIRED + 1];
    /** Mostly one of the first few, now and then any. */
    const pick = <T>(rand: () => number, list: readonly T[], usual: number): T =>
      choose(rand, rand() < 0.97 ? list.slice(0, usual) : list);
    let accepted = 0;
    for (let s = 1; s <= 2000; s++) {
      const rand = rng(s);
      const files = (): Record<string, unknown> => ({
        generation: pick(rand, names, 5),
        indexSizes: new Array<number>(INDEX_SHARDS - (rand() < 0.03 ? 1 : 0)).fill(0),
      });
      const value = {
        version: 1,
        ...files(),
        ...(rand() < 0.5 ? { changes: files() } : {}),
        retired: Array.from({ length: pick(rand, lengths, 4) }, () => ({
          generation: pick(rand, names, 5),
          at: pick(rand, times, 4),
        })),
      };
      if (check(value, `seed ${s}`) !== undefined) accepted++;
    }
    assert.ok(accepted > 200 && accepted < 1800, `${accepted} accepted`);
  });
});
