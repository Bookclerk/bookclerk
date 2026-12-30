// The manifest of the content vectors: seed corpus replay and seeded
// mutation fuzzing.
//
// content-vectors/manifest.json is written by the content fold and read
// back from the bucket, so the Worker treats it as store metadata it did
// not just produce (fuzzing ADR decision 6). parseContentManifest must
// accept exactly the documents an independent validator accepts, never let
// the fold delete a file in use, and read back what contentManifestBytes
// writes.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  contentManifestBytes,
  MAX_CONTENT_SETS,
  parseContentManifest,
  type ContentManifest,
} from "./content-files.ts";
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
  "f",
  ".",
  "-1",
  "1.5",
  "9007199254740992",
  "null",
  "../",
  '"12"',
  '"size": 0',
  '"at": 7',
  '"extra": 1,',
  '"files": [],',
  '{ "path": "content-vectors/files-0a-15.parquet", "at": 5 },',
];

/**
 * A whole number JSON keeps exactly.
 *
 * @param v - The value.
 * @returns True for one from 0.
 */
const whole = (v: unknown): boolean =>
  Number.isSafeInteger(v) && Number(v) >= 0 && !Object.is(v, -0);

/**
 * Whether a text is only characters of a set.
 *
 * @param text - The text.
 * @param from - The characters allowed.
 * @returns True when it is, and is not empty.
 */
const only = (text: string, from: string): boolean =>
  text !== "" && [...text].every((c) => from.includes(c));

/**
 * The set and shard a file name says, read without a pattern.
 *
 * @param path - The object key.
 * @returns The two, or undefined for another kind of name.
 */
function placeOf(path: unknown): { set: string; shard: string } | undefined {
  if (typeof path !== "string") return undefined;
  if (!path.startsWith("content-vectors/") || !path.endsWith(".parquet")) return undefined;
  const parts = path.slice("content-vectors/".length, -".parquet".length).split("-");
  const run = parts.pop() ?? "";
  const shard = parts.pop() ?? "";
  const set = parts.join("-");
  if (!only(run, "0123456789") || run.length > 15) return undefined;
  if (!only(shard, "0123456789abcdef") || shard.length !== 2) return undefined;
  if (set !== "files") {
    const [model = "", format = "", ...more] = set.split(".");
    if (more.length > 0 || model.startsWith("-") || model.length > 40) return undefined;
    if (!only(model, "abcdefghijklmnopqrstuvwxyz0123456789-")) return undefined;
    if (!only(format, "0123456789") || format.startsWith("0") || format.length > 5)
      return undefined;
  }
  return { set, shard };
}

/**
 * Whether an independent reading accepts a document.
 *
 * @param value - The parsed JSON.
 * @returns True when it is a manifest.
 */
function valid(value: unknown): boolean {
  if (typeof value !== "object" || value === null) return false;
  const { version, sequence, sets, retired } = value as Record<string, unknown>;
  if (version !== 1 || !whole(sequence)) return false;
  if (typeof sets !== "object" || sets === null || Array.isArray(sets)) return false;
  const names = Object.keys(sets);
  if (names.length > MAX_CONTENT_SETS) return false;
  const live: unknown[] = [];
  for (const name of names) {
    const list = (sets as Record<string, unknown>)[name];
    if (!Array.isArray(list) || list.length === 0) return false;
    const shards: string[] = [];
    for (const item of list as unknown[]) {
      if (typeof item !== "object" || item === null) return false;
      const { path, first, size } = item as Record<string, unknown>;
      const place = placeOf(path);
      if (place?.set !== name || place.shard !== first) return false;
      if (!whole(size) || size === 0) return false;
      shards.push(place.shard);
      live.push(path);
    }
    if (shards.join() !== [...new Set(shards)].sort().join()) return false;
  }
  return (
    Array.isArray(retired) &&
    (retired as unknown[]).every((item) => {
      if (typeof item !== "object" || item === null) return false;
      const { path, at } = item as Record<string, unknown>;
      return placeOf(path) !== undefined && whole(at) && !live.includes(path);
    })
  );
}

/**
 * Checks one document against the oracle.
 *
 * @param text - The document.
 * @param label - Name for failure messages.
 * @returns The manifest, when it is one.
 */
function check(text: string, label: string): ContentManifest | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  const parsed = parseContentManifest(value);
  assert.equal(parsed !== undefined, valid(value), label);
  if (parsed !== undefined)
    assert.deepEqual(
      parseContentManifest(JSON.parse(new TextDecoder().decode(contentManifestBytes(parsed)))),
      parsed,
      `${label}: reads back`,
    );
  return parsed;
}

describe("content manifest fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("content_manifest")
      .filter(([name, text]) => check(text, name) !== undefined)
      .map(([name]) => name);
    assert.deepEqual(accepted, ["empty.json", "two_sets.json"]);
  });

  it("agrees with the oracle on seeded mutations", () => {
    const corpus = seeds("content_manifest");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      if (check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`) !== undefined) accepted++;
    }
    assert.ok(accepted > 0 && accepted < 2500, `${accepted} accepted`);
  });

  it("bounds how many sets and replaced files it reads", () => {
    const sets = Object.fromEntries(
      Array.from({ length: MAX_CONTENT_SETS + 1 }, (_, i) => {
        const path = `content-vectors/m${i}.1-00-1.parquet`;
        return [`m${i}.1`, [{ path, first: "00", size: 1 }]];
      }),
    );
    const doc = { version: 1, sequence: 1, retired: [] };
    assert.equal(parseContentManifest({ ...doc, sets }), undefined);
    const { "m0.1": _, ...fewer } = sets;
    assert.notEqual(parseContentManifest({ ...doc, sets: fewer }), undefined);
  });
});
