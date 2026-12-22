/**
 * Fuzzing for the reader of GraphicAudio's bookmark answers, as the fuzzing
 * ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `graphicaudio_personal`: the input is one `api/bookmark` answer,
 * as JSON text. The bookmark becomes the patron's listening position in the
 * library, so the reader is checked against an independent oracle, a walk
 * of `JSON.parse`'s own tree:
 *
 * - a refusal is an `unavailable` plugin error, given exactly when the
 *   answer is not an object; reading twice gives the same result;
 * - a bookmark reads exactly when `bookmark` is a whole number from 0 to
 *   1,000 hours in milliseconds, sent as a JSON number or as a string of
 *   1 to 16 digits (as the live API sends it), and keeps it;
 * - its time is `timestamp` seconds in milliseconds when that is a whole
 *   number (either form) from 1 to the year 9999, and 0 otherwise;
 * - the entry carries the position only when it is above 0, and its time
 *   only with it.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { PersonalFields } from "@bookclerk/plugin-sdk/workerd";

const { bookmarkUnread, entryFor, parseBookmark } = await import("../src/personal.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x6a01);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing; a bookmark answer is tens of bytes. */
const MAX_INPUT_BYTES = 16 * 1024;
/** 1,000 hours in milliseconds. */
const MAX_TIMELINE = 3_600_000_000;
/** The last second of the year 9999. */
const MAX_SECONDS = 253_402_300_799;
/** Only the position asked. */
const FIELDS: PersonalFields = {
  position: true,
  finished: false,
  ratings: false,
  review: false,
  readingStatus: false,
  readingDates: false,
};

/** Strict UTF-8 decoding: invalid bytes throw. */
const UTF8 = new TextDecoder("utf-8", { fatal: true });
/** UTF-8 encoding. */
const ENCODER = new TextEncoder();

/**
 * Every seed, by name.
 *
 * @returns Name and bytes, sorted by name.
 */
function seeds(): [string, Uint8Array][] {
  const dir = new URL("../fuzz/graphicaudio_personal/", import.meta.url);
  return readdirSync(dir)
    .sort()
    .map((name) => [name, new Uint8Array(readFileSync(new URL(name, dir)))]);
}

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * True for a JSON object.
 *
 * @param value - Any value.
 * @returns Whether it is a plain object.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Reads an answer, or returns the error it threw (which must be a refusal).
 *
 * @param answer - The parsed answer.
 * @returns The bookmark, `undefined`, or `{ error }`.
 */
function read(answer: unknown): ReturnType<typeof parseBookmark> | { error: string } {
  try {
    return parseBookmark(structuredClone(answer));
  } catch (err) {
    assert.ok(
      err instanceof PluginError,
      `unexpected error: ${err instanceof Error ? err.stack : String(err)}`,
    );
    assert.equal(err.code, "unavailable");
    return { error: err.message };
  }
}

/**
 * The oracle's whole number: a JSON number that is an exact integer, or a
 * string of 1 to 16 ASCII digits, read through `BigInt`.
 *
 * @param value - The field.
 * @returns The number, or `undefined`.
 */
function oracleWhole(value: unknown): number | undefined {
  if (typeof value === "number") {
    return Number.isInteger(value) && Math.abs(value) <= Number.MAX_SAFE_INTEGER
      ? value
      : undefined;
  }
  if (typeof value !== "string" || value.length < 1 || value.length > 16) return undefined;
  for (const c of value) if (c < "0" || c > "9") return undefined;
  const big = BigInt(value);
  return big <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(big) : undefined;
}

/**
 * Checks every invariant on one input.
 *
 * @param bytes - The input; anything but JSON text is skipped (the client
 *   parses JSON first).
 */
function check(bytes: Uint8Array): void {
  if (bytes.length > MAX_INPUT_BYTES) return;
  let answer: unknown;
  try {
    answer = JSON.parse(UTF8.decode(bytes)) as unknown;
  } catch {
    return;
  }
  const mark = read(answer);
  assert.deepEqual(read(answer), mark, "not deterministic");
  if (mark !== undefined && "error" in mark) {
    assert.ok(!isObject(answer), "an object answer refused");
    return;
  }
  assert.ok(isObject(answer), "a non-object answer read");
  const position = oracleWhole(answer["bookmark"]);
  const usable = position !== undefined && position >= 0 && position <= MAX_TIMELINE;
  assert.equal(mark !== undefined, usable, "bookmark read wrongly");
  const held = answer["bookmark"] !== undefined && answer["bookmark"] !== null;
  assert.equal(bookmarkUnread(answer, mark), held && !usable, "an unread bookmark");
  if (mark === undefined) return;
  assert.equal(mark.positionMs, position);
  const stamp = oracleWhole(answer["timestamp"]);
  const at = stamp !== undefined && stamp >= 1 && stamp <= MAX_SECONDS ? stamp * 1000 : 0;
  assert.equal(mark.atMs, at, "time differs");
  const entry = entryFor("1", mark, undefined, FIELDS);
  // A 0 counts only with its time: a restart.
  const told = mark.positionMs > 0 || at > 0;
  assert.equal(entry.positionMs, told ? mark.positionMs : undefined);
  assert.equal(entry.positionChangedAtUnixMs, at > 0 ? at : undefined);
  assert.equal(entry.finished, "unknown");
}

/** Replacement values the JSON mutator draws from. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -1,
  1,
  12.5,
  3_600_000_000,
  3_600_000_001,
  1_765_000_000,
  MAX_SECONDS,
  MAX_SECONDS + 1,
  2 ** 53,
  1e300,
  "",
  "9000",
  "0300000",
  "-5",
  "1e3",
  "99999999999999999",
  [],
  {},
];

/**
 * One mutation of a seed.
 *
 * @param seed - The seed.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  let value: unknown;
  try {
    value = JSON.parse(UTF8.decode(seed)) as unknown;
  } catch {
    value = undefined;
  }
  if (isObject(value) && random() < 0.7) {
    const roll = random();
    const key = pick(["bookmark", "timestamp", "Bookmark", "extra"]);
    if (roll < 0.2) delete value[key];
    else value[key] = structuredClone(pick(VALUES));
    return ENCODER.encode(JSON.stringify(value));
  }
  const out = new Uint8Array(seed);
  if (out.length > 0) out[Math.floor(random() * out.length)] = Math.floor(random() * 256);
  return out;
}

test("graphicaudio_personal seeds and their mutations hold the oracle", () => {
  const corpus = seeds();
  assert.ok(corpus.length >= 10, "the seed corpus is present");
  for (const [name, bytes] of corpus) {
    try {
      check(bytes);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    let input = mutate(seed, random);
    if (random() < 0.3) input = mutate(input, random);
    try {
      check(input);
    } catch (err) {
      const text = new TextDecoder().decode(input);
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(text)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named graphicaudio_personal seeds keep their meaning", () => {
  const answer = (name: string): unknown =>
    JSON.parse(
      readFileSync(new URL(`../fuzz/graphicaudio_personal/${name}`, import.meta.url), "utf8"),
    );
  // As the live API answered after a write: digits in strings.
  assert.deepEqual(parseBookmark(answer("bookmark_live_shape")), {
    positionMs: 300_000,
    atMs: 1_797_477_249_000,
  });
  assert.deepEqual(parseBookmark(answer("bookmark_numbers")), {
    positionMs: 90_000,
    atMs: 1_765_000_000_000,
  });
  assert.deepEqual(parseBookmark(answer("bookmark_strings")), {
    positionMs: 9_000,
    atMs: 1_765_000_000_000,
  });
  assert.throws(() => parseBookmark(answer("array_answer")), PluginError);
});
