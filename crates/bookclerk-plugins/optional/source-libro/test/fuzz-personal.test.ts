/**
 * Fuzzing for the readers of Libro.fm's personal-state answers, as the
 * fuzzing ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `libro_personal`: the input is one answer, as JSON text. Both
 * readers run on it: a `users/metadata/by_isbn` answer (mapped to an entry
 * against tracks of 10, 20 and 30 seconds) and a `sync_library` answer.
 * What they build becomes the patron's position and finished mark in the
 * library, and which writes count as taken. Each is checked against an
 * independent oracle, a walk of `JSON.parse`'s own tree:
 *
 * - a refusal is an `unavailable` plugin error, given exactly when the
 *   answer is not an object (or `updated_isbns` is present, not null and
 *   not a list); reading twice gives the same result;
 * - metadata reads exactly when `user_metadata` is an object whose
 *   `finished` and `hidden` are booleans (or null or absent) and whose
 *   track (in `audiobook` when that is present and not null, v13, else at
 *   the top, v12) is a whole, non-negative index and a finite,
 *   non-negative number of seconds (each may be null or absent);
 * - the entry is finished exactly when `finished` is true; a position is
 *   the tracks before the index plus the seconds (rounded to milliseconds,
 *   at most the track), only for an index the book has and never 0; the
 *   runtime is the tracks' sum whenever the position is asked;
 * - the taken ISBNs are exactly the positive whole numbers, and the strings
 *   of 1 to 13 digits, of `updated_isbns`, as their numbers' digits.
 *
 * The track arithmetic is also checked on its own: a position placed on
 * random tracks reads back as itself (or the book's end).
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { PersonalFields } from "@bookclerk/plugin-sdk/workerd";

const { entryFor, parseMetadataAnswer, parseSyncAnswer, positionFromTrack, trackFromPosition } =
  await import("../src/personal.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x11b1);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing; a metadata answer is under 4 KiB. */
const MAX_INPUT_BYTES = 64 * 1024;
/** The tracks every metadata answer is mapped against. */
const LENGTHS = [10_000, 20_000, 30_000];
/** Position and finished asked. */
const FIELDS: PersonalFields = {
  position: true,
  finished: true,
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
  const dir = new URL("../fuzz/libro_personal/", import.meta.url);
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
 * Runs a reader, or returns the error it threw (which must be a refusal).
 *
 * @param read - The reader.
 * @returns Its result, or `{ error }`.
 */
function guarded<T>(read: () => T): T | { error: string } {
  try {
    return read();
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
 * Whether a value is null or absent.
 *
 * @param value - The value.
 * @returns Whether it is.
 */
function absent(value: unknown): boolean {
  return value === null || value === undefined;
}

/**
 * The oracle's reading of `user_metadata`: its flags and track, or
 * `undefined` when it does not read.
 *
 * @param value - The field.
 * @returns What it says.
 */
function oracleMetadata(
  value: unknown,
): { finished: boolean; index: number; seconds: number } | undefined {
  if (!isObject(value)) return undefined;
  for (const key of ["finished", "hidden"]) {
    if (!absent(value[key]) && typeof value[key] !== "boolean") return undefined;
  }
  let index = 0;
  let seconds = 0;
  const nested = value["audiobook"];
  const book = absent(nested) ? value : nested;
  if (!isObject(book)) return undefined;
  const i = book["track_index"];
  if (!absent(i)) {
    if (!Number.isSafeInteger(i) || (i as number) < 0) return undefined;
    index = i as number;
  }
  const s = book["track_seconds"];
  if (!absent(s)) {
    if (typeof s !== "number" || !Number.isFinite(s) || s < 0) return undefined;
    seconds = s;
  }
  return { finished: value["finished"] === true, index, seconds };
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

  const meta = guarded(() => parseMetadataAnswer(structuredClone(answer)));
  assert.deepEqual(
    guarded(() => parseMetadataAnswer(structuredClone(answer))),
    meta,
  );
  if (meta !== undefined && "error" in meta) {
    // Refused: not an object, or a `user_metadata` present in another shape.
    assert.ok(
      !isObject(answer) ||
        (!absent(answer["user_metadata"]) && oracleMetadata(answer["user_metadata"]) === undefined),
      "a readable answer refused",
    );
  } else {
    assert.ok(isObject(answer), "a non-object answer read");
    const expected = oracleMetadata(answer["user_metadata"]);
    assert.equal(meta === undefined, expected === undefined, "metadata read wrongly");
    if (meta === undefined) assert.ok(absent(answer["user_metadata"]), "a bad shape read as none");
    if (meta !== undefined && expected !== undefined) {
      const entry = entryFor("9781111111111", meta, LENGTHS, FIELDS);
      assert.equal(entry.finished, expected.finished ? "finished" : "unfinished");
      const placed =
        expected.index < LENGTHS.length || (expected.index === 0 && expected.seconds === 0);
      assert.equal(entry.runtimeMs, placed ? 60_000 : undefined, "runtime for an unseen place");
      let position: number | undefined;
      if (expected.index < LENGTHS.length) {
        const before = LENGTHS.slice(0, expected.index).reduce((a, b) => a + b, 0);
        const into = Math.min(Math.round(expected.seconds * 1000), LENGTHS[expected.index] ?? 0);
        position = before + into;
      }
      assert.equal(entry.positionMs, position === 0 ? undefined : position, "position differs");
      if (entry.positionMs === undefined) {
        assert.equal(entry.positionChangedAtUnixMs === undefined, placed, "an unseen place");
      }
      for (const at of [entry.positionChangedAtUnixMs, entry.finishedChangedAtUnixMs]) {
        if (at !== undefined) assert.ok(Number.isSafeInteger(at) && at > 0, "bad time");
      }
    }
  }

  const taken = guarded(() => parseSyncAnswer(structuredClone(answer)));
  const list = isObject(answer) ? answer["updated_isbns"] : undefined;
  if ("error" in taken) {
    assert.ok(!isObject(answer) || !(absent(list) || Array.isArray(list)), "sync refused");
    return;
  }
  assert.ok(isObject(answer) && (absent(list) || Array.isArray(list)), "sync read");
  const want = new Set<string>();
  for (const item of Array.isArray(list) ? list : []) {
    if (typeof item === "number" && Number.isSafeInteger(item) && item > 0) want.add(String(item));
    if (typeof item === "string" && /^[0-9]{1,13}$/.test(item)) {
      want.add(item.replace(/^0+(?=.)/, ""));
    }
  }
  assert.deepEqual([...taken].sort(), [...want].sort(), "taken ISBNs differ");
}

/** Replacement values the JSON mutator draws from. */
const VALUES: unknown[] = [
  null,
  true,
  false,
  0,
  -1,
  1,
  2,
  3,
  1.5,
  5.5,
  29.9999,
  99.25,
  1e300,
  2 ** 53,
  "",
  "true",
  "x",
  "9781111111111",
  "0123456789",
  "99999999999999",
  "2026-12-01T10:00:00.000Z",
  "not a date",
  [],
  {},
  { track_index: 2, track_seconds: 29.9995 },
  [9781111111111, "9782222222222"],
];

/** Keys the mutator adds. */
const KEYS = [
  "user_metadata",
  "finished",
  "hidden",
  "changed_at",
  "last_touched_at",
  "audiobook",
  "track_index",
  "track_seconds",
  "updated_isbns",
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
  if (value !== undefined && random() < 0.7) {
    const nodes: [Record<string, unknown> | unknown[], string | number][] = [];
    const walk = (node: unknown): void => {
      if (Array.isArray(node)) {
        node.forEach((child, at) => {
          nodes.push([node, at]);
          walk(child);
        });
      } else if (isObject(node)) {
        for (const key of Object.keys(node)) {
          nodes.push([node, key]);
          walk(node[key]);
        }
      }
    };
    walk(value);
    if (nodes.length > 0) {
      const [parent, slot] = pick(nodes);
      const roll = random();
      if (roll < 0.15) {
        if (Array.isArray(parent)) parent.splice(slot as number, 1);
        else delete parent[slot as string];
      } else if (roll < 0.3 && isObject(parent)) {
        parent[pick(KEYS)] = structuredClone(pick(VALUES));
      } else {
        (parent as Record<string | number, unknown>)[slot] = structuredClone(pick(VALUES));
      }
    }
    return ENCODER.encode(JSON.stringify(value));
  }
  const out = new Uint8Array(seed);
  if (out.length > 0) out[Math.floor(random() * out.length)] = Math.floor(random() * 256);
  return out;
}

test("libro_personal seeds and their mutations hold the oracle", () => {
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

test("a position placed on random tracks reads back", () => {
  const random = prng(SEED ^ 0x5a5a);
  for (let i = 0; i < ITERATIONS; i++) {
    const lengths = Array.from(
      { length: 1 + Math.floor(random() * 40) },
      () => 1 + Math.floor(random() * 4_000_000),
    );
    const total = lengths.reduce((a, b) => a + b, 0);
    const position = Math.floor(random() * total * 1.1);
    const { trackIndex, trackSeconds } = trackFromPosition(position, lengths);
    assert.ok(trackIndex >= 0 && trackIndex < lengths.length, "track out of range");
    assert.ok(trackSeconds >= 0 && trackSeconds * 1000 <= (lengths[trackIndex] ?? 0) + 1e-6);
    assert.equal(
      positionFromTrack(trackIndex, trackSeconds, lengths),
      Math.min(position, total),
      `FUZZ_SEED=${SEED} iteration ${i}: ${position} on ${JSON.stringify(lengths)}`,
    );
  }
});

test("named libro_personal seeds keep their meaning", () => {
  const answer = (name: string): unknown =>
    JSON.parse(readFileSync(new URL(`../fuzz/libro_personal/${name}`, import.meta.url), "utf8"));
  const v13 = parseMetadataAnswer(answer("metadata_v13_shape"));
  assert.ok(v13 !== undefined);
  assert.equal(entryFor("1", v13, LENGTHS, FIELDS).positionMs, 15_500);
  // As the live v12 API answered: 31.573 s into track 2, held to its 30 s.
  const v12 = parseMetadataAnswer(answer("metadata_v12_live_shape"));
  assert.ok(v12 !== undefined);
  assert.equal(entryFor("1", v12, LENGTHS, FIELDS).positionMs, 30_000 + 30_000);
  assert.equal(parseMetadataAnswer(answer("metadata_null")), undefined);
  assert.deepEqual([...parseSyncAnswer(answer("sync_updated"))].sort(), [
    "123456789",
    "9781111111111",
    "9782222222222",
  ]);
  assert.throws(() => parseSyncAnswer(answer("sync_not_list")), PluginError);
});
