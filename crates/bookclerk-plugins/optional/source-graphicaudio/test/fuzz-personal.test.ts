/**
 * Fuzzing for the readers of GraphicAudio's bookmark answers and running
 * times, as the fuzzing ADR asks of boundaries outside the Rust workspace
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
 * Target `graphicaudio_running_time`: the input is the text of one
 * products-list `Running Time`. The host lets a position cross only when
 * the runtime read from it matches the copy's, so it is checked against an
 * oracle that matches the whole text to one pattern per form and counts in
 * `BigInt`:
 *
 * - reading never throws, and reading twice gives the same result;
 * - the seconds are the oracle's, and the minutes are those, floored;
 * - the entry carries them in milliseconds when they are above 0 and at
 *   most 1,000 hours, and no runtime otherwise.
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
const { runningTimeMinutes, runningTimeSeconds } = await import("../src/library.ts");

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
 * Every seed of a target, by name.
 *
 * @param target - The target.
 * @returns Name and bytes, sorted by name.
 */
function seeds(target: string): [string, Uint8Array][] {
  const dir = new URL(`../fuzz/${target}/`, import.meta.url);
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
  const corpus = seeds("graphicaudio_personal");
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

/** A signed number of 1 to 9 digits that is a word's whole text, in one group. */
const WORD = "(?:.*\\s)?([+-]?[0-9]{1,9})\\s*";
/** `10 hrs 30 mins`: the first `hr`, with its number. */
const HOURS_FORM = new RegExp(`^(?:(?!hr)${WORD})hr`, "s");
/** The first `min`, with its number. */
const MINUTES_FORM = new RegExp(`^(?:(?!min)${WORD})min`, "s");
/** `4:29:11` and `10:30`: hours, minutes, and whatever a third part holds. */
const CLOCK_FORM = /^\s*([+-]?[0-9]{1,9})\s*:\s*([+-]?[0-9]{1,9})\s*(?::([^:]*))?(?::.*)?$/s;

/**
 * The oracle's running time.
 *
 * @param text - The running time.
 * @returns The seconds, or `undefined` when no form matches.
 */
function oracleSeconds(text: string): number | undefined {
  const lower = text.replace(/[A-Z]/g, (c) => c.toLowerCase());
  const before = (unit: string, form: RegExp): string | undefined =>
    form.exec(lower.slice(0, lower.indexOf(unit) + unit.length))?.[1];
  let minutes: bigint | undefined;
  let seconds = 0n;
  if (lower.includes("hr")) {
    const hours = before("hr", HOURS_FORM);
    const extra = lower.includes("min") ? before("min", MINUTES_FORM) : undefined;
    if (hours !== undefined) minutes = big(hours) * 60n + big(extra ?? "0");
  } else if (lower.includes(":")) {
    const clock = CLOCK_FORM.exec(lower);
    if (clock !== null) {
      minutes = big(clock[1] as string) * 60n + big(clock[2] as string);
      const third = /^\s*([0-9]{1,2})\s*$/.exec(clock[3] ?? "")?.[1];
      if (third !== undefined && big(third) < 60n) seconds = big(third);
    }
  } else {
    const whole = /^\s*([+-]?[0-9]{1,9})\s*$/.exec(lower)?.[1];
    if (whole !== undefined) minutes = big(whole);
  }
  if (minutes === undefined || minutes < 0n || minutes >= 2n ** 32n) return undefined;
  return Number(minutes * 60n + seconds);
}

/**
 * A signed decimal as a `BigInt`, which takes no `+`.
 *
 * @param digits - The number's text.
 * @returns The number.
 */
function big(digits: string): bigint {
  return BigInt(digits.replace("+", ""));
}

/**
 * Checks every running-time invariant on one input.
 *
 * @param text - The running time.
 */
function checkRunningTime(text: string): void {
  const seconds = runningTimeSeconds(text);
  assert.equal(seconds, oracleSeconds(text), "seconds");
  assert.equal(runningTimeSeconds(text), seconds, "not deterministic");
  const minutes = seconds === undefined ? undefined : (seconds - (seconds % 60)) / 60;
  assert.equal(runningTimeMinutes(text), minutes, "minutes");
  const ms = (seconds ?? 0) * 1000;
  const entry = entryFor("1", undefined, { id: "1", runningTime: text }, FIELDS);
  assert.equal(entry.runtimeMs, ms > 0 && ms <= MAX_TIMELINE ? ms : undefined, "runtime");
}

/** Text the running-time mutator puts in. */
const PIECES = [
  ":",
  " ",
  "hr",
  "HRS",
  "min",
  "-",
  "+",
  "0",
  "7",
  "59",
  "60",
  "999999999",
  "x",
  ".",
];

test("graphicaudio_running_time seeds and their mutations hold the oracle", () => {
  const corpus = seeds("graphicaudio_running_time").map(([name, bytes]): [string, string] => [
    name,
    UTF8.decode(bytes),
  ]);
  assert.ok(corpus.length >= 15, "the seed corpus is present");
  for (const [name, text] of corpus) {
    try {
      checkRunningTime(text);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  const below = (n: number): number => Math.floor(random() * n);
  for (let i = 0; i < ITERATIONS * 5; i++) {
    const [name, seed] = corpus[below(corpus.length)] as [string, string];
    let text = seed;
    for (let edits = 1 + below(3); edits > 0; edits--) {
      const at = below(text.length + 1);
      const piece = random() < 0.7 ? PIECES[below(PIECES.length)] : "";
      text = text.slice(0, at) + piece + text.slice(at + below(3));
    }
    try {
      checkRunningTime(text);
    } catch (err) {
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(text)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named graphicaudio_running_time seeds keep their meaning", () => {
  const held = new Map(seeds("graphicaudio_running_time"));
  const read = (name: string): number | undefined =>
    runningTimeSeconds(UTF8.decode(held.get(name)));
  assert.equal(read("hms_live_shape"), 16_151);
  assert.equal(read("hms_short"), 2_759);
  assert.equal(read("hms_seconds_60"), 3_720);
  assert.equal(read("hm"), 37_800);
  assert.equal(read("words"), 37_800);
  assert.equal(read("words_no_number"), undefined);
});
