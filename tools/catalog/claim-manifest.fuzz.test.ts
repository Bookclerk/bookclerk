// The manifest of contributed files: seed corpus replay and seeded mutation
// fuzzing.
//
// contributed/manifest.json is written by the claims fold and read back from
// the bucket by it and by every lookup, so the Worker treats it as store
// metadata it did not just produce (fuzzing ADR decision 6).
// parseClaimManifest must accept exactly the documents an independent
// validator accepts, never let the fold delete a file in use, and read back
// what claimManifestBytes writes.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { claimManifestBytes, parseClaimManifest, type ClaimManifest } from "./claim-files.ts";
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
  "-1",
  "1.5",
  "9007199254740992",
  "null",
  "../",
  '"12"',
  '"size": 0',
  '"at": 7',
  '"extra": 1,',
  '{ "path": "contributed/r-0a-15.parquet", "at": 5 },',
];

/**
 * A whole number JSON keeps exactly.
 *
 * @param v - The value.
 * @returns True for one from 0.
 */
const whole = (v: unknown): boolean => Number.isSafeInteger(v) && Number(v) >= 0;

/**
 * The shard and set a file name says, read without a pattern.
 *
 * @param path - The object key.
 * @returns `<set><shard>`, or undefined for another kind of name.
 */
function placeOf(path: unknown): string | undefined {
  if (typeof path !== "string") return undefined;
  const [folder, file, ...more] = path.split("/");
  const [name = "", extension, ...dots] = (file ?? "").split(".");
  const [set = "", shard = "", run = "", ...dashes] = name.split("-");
  const plain =
    folder === "contributed" &&
    extension === "parquet" &&
    more.length + dots.length + dashes.length === 0 &&
    (set === "r" || set === "i") &&
    shard.length === 2 &&
    [...shard].every((c) => "0123456789abcdef".includes(c)) &&
    run.length >= 1 &&
    run.length <= 15 &&
    [...run].every((c) => "0123456789".includes(c));
  return plain ? set + shard : undefined;
}

/**
 * Reads one set's files independently.
 *
 * @param list - The list.
 * @param set - `r` or `i`.
 * @param length - Digits in a first key.
 * @returns Whether the list is valid.
 */
function filesValid(list: unknown, set: string, length: number): boolean {
  if (!Array.isArray(list)) return false;
  const places = (list as unknown[]).map((item) => {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, first, size } = item as Record<string, unknown>;
    const place = placeOf(path);
    const good =
      place?.[0] === set &&
      typeof first === "string" &&
      first.length === length &&
      [...first].every((c) => "0123456789abcdef".includes(c)) &&
      first.slice(0, 2) === place.slice(1) &&
      whole(size) &&
      size !== 0;
    return good ? place : undefined;
  });
  return (
    !places.includes(undefined) &&
    places.every((place, i) => i === 0 || String(places[i - 1]) < String(place))
  );
}

/**
 * Whether an independent reading accepts a document.
 *
 * @param value - The parsed JSON.
 * @returns True when it is a manifest.
 */
function valid(value: unknown): boolean {
  if (typeof value !== "object" || value === null) return false;
  const m = value as Record<string, unknown>;
  if (m["version"] !== 1 || !whole(m["sequence"])) return false;
  if (!filesValid(m["records"], "r", 32) || !filesValid(m["index"], "i", 2)) return false;
  const live = [...(m["records"] as { path: string }[]), ...(m["index"] as { path: string }[])];
  return (
    Array.isArray(m["retired"]) &&
    (m["retired"] as unknown[]).every((item) => {
      if (typeof item !== "object" || item === null) return false;
      const { path, at } = item as Record<string, unknown>;
      return placeOf(path) !== undefined && whole(at) && live.every((file) => file.path !== path);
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
function check(text: string, label: string): ClaimManifest | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  const parsed = parseClaimManifest(value);
  assert.equal(parsed !== undefined, valid(value), label);
  if (parsed !== undefined)
    assert.deepEqual(
      parseClaimManifest(JSON.parse(new TextDecoder().decode(claimManifestBytes(parsed)))),
      parsed,
      `${label}: reads back`,
    );
  return parsed;
}

describe("claim manifest fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("claim_manifest")
      .filter(([name, text]) => check(text, name) !== undefined)
      .map(([name]) => name);
    assert.deepEqual(accepted, ["empty.json", "two_sets.json"]);
  });

  it("agrees with the oracle on seeded mutations", () => {
    const corpus = seeds("claim_manifest");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      if (check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`) !== undefined) accepted++;
    }
    assert.ok(accepted > 0 && accepted < 2500, `${accepted} accepted`);
  });
});
