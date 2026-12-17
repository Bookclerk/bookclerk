/**
 * Fuzzing for the readers of Chirp's personal-state answers, as the fuzzing
 * ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `chirp_personal`: the input is one GraphQL answer, as JSON text.
 * Both readers run on it: the aliased by-id answer (aliases `a0` to `a2`
 * for the product ids `100`, `200`, `300`) and the library page. What they
 * build becomes the patron's position, finished mark, rating and review in
 * the library, so each is checked against an independent oracle, a walk of
 * `JSON.parse`'s own tree:
 *
 * - a refusal is an `unavailable` plugin error, given exactly when the
 *   answer has no `data` object (by id) or no `currentUserAudiobooks` list
 *   (library); reading twice gives the same result;
 * - an entry exists for an alias only when its `currentUserUserAudiobook`
 *   is an object with a non-blank id, and each library product id at most
 *   once;
 * - an entry is finished exactly when `finishedAt` is a string;
 * - a position is the whole, in-range `currentOverallOffsetMs`, never 0
 *   without a recorded time; a runtime is a positive, in-range
 *   `durationMs`; a rating is the whole `rating` from 1 to 5;
 * - review text is non-blank, trimmed, within the host's byte bound and
 *   free of control characters other than line breaks and tabs;
 * - every time is a positive whole number of milliseconds.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { PersonalStateEntry } from "@bookclerk/plugin-sdk/workerd";

const { parseLibraryPersonalPage, parsePersonalAnswer } = await import("../src/personal.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0xc41c);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing; a batch answer is about 20 KiB. */
const MAX_INPUT_BYTES = 64 * 1024;
/** The ids the aliased reader is asked for. */
const IDS = ["100", "200", "300"];
/** 1,000 hours in milliseconds. */
const MAX_TIMELINE = 3_600_000_000;
/** The host's review text bound in bytes. */
const MAX_REVIEW_BYTES = 8192;

/** The host's headline bound, in UTF-8 bytes. */
const MAX_TITLE_BYTES = 256;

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
  const dir = new URL("../fuzz/chirp_personal/", import.meta.url);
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
 * Checks the invariants every entry holds against its `UserAudiobook`.
 *
 * @param entry - The entry.
 * @param ua - The `UserAudiobook` it was read from.
 * @param duration - The audiobook's `durationMs`.
 */
function checkEntry(
  entry: PersonalStateEntry,
  ua: Record<string, unknown>,
  duration: unknown,
): void {
  const time = (value: number | undefined): void => {
    if (value !== undefined) assert.ok(Number.isSafeInteger(value) && value > 0, "bad time");
  };
  assert.equal(entry.finished, typeof ua["finishedAt"] === "string" ? "finished" : "unfinished");
  time(entry.finishedChangedAtUnixMs);
  if (entry.positionMs !== undefined) {
    assert.equal(entry.positionMs, ua["currentOverallOffsetMs"], "position differs");
    assert.ok(Number.isSafeInteger(entry.positionMs) && entry.positionMs <= MAX_TIMELINE);
    assert.ok(entry.positionMs > 0 || entry.positionChangedAtUnixMs !== undefined, "bare 0");
  } else {
    assert.equal(entry.positionChangedAtUnixMs, undefined, "a time with no position");
  }
  time(entry.positionChangedAtUnixMs);
  if (entry.runtimeMs !== undefined) {
    assert.equal(entry.runtimeMs, duration, "runtime differs");
    assert.ok(Number.isSafeInteger(entry.runtimeMs) && entry.runtimeMs > 0);
    assert.ok(entry.runtimeMs <= MAX_TIMELINE);
  }
  const review = isObject(ua["userReview"]) ? ua["userReview"] : {};
  // One overall rating without dimensions travels in `ratingSteps`.
  assert.equal(entry.ratingOverall, undefined, "rating in ratingOverall");
  if (entry.ratingSteps !== undefined) {
    assert.equal(entry.ratingSteps, review["rating"], "rating differs");
    assert.ok(Number.isInteger(entry.ratingSteps));
    assert.ok(entry.ratingSteps >= 1 && entry.ratingSteps <= 5);
  } else {
    const r = review["rating"];
    assert.ok(!(Number.isInteger(r) && (r as number) >= 1 && (r as number) <= 5), "rating dropped");
    // No rating at all is reported as seen unrated; one out of range is
    // not reported.
    const none = r === null || r === undefined;
    assert.equal(entry.ratingsChangedAtUnixMs === 1, none, "unrated reported wrongly");
  }
  time(entry.ratingsChangedAtUnixMs);
  if (entry.reviewText !== undefined) {
    const text = entry.reviewText;
    assert.notEqual(text, "");
    assert.equal(text, oracleTrim(text), "review not trimmed");
    assert.ok(ENCODER.encode(text).length <= MAX_REVIEW_BYTES, "review too long");
    for (const ch of text) {
      const c = ch.codePointAt(0) ?? 0;
      const control = c < 0x20 || (c >= 0x7f && c <= 0x9f);
      assert.ok(!control || ch === "\n" || ch === "\r" || ch === "\t", "control character");
    }
    assert.equal(typeof review["review"], "string", "review from no text");
  }
  time(entry.reviewChangedAtUnixMs);
  if (entry.reviewTitle !== undefined) {
    // A headline is the review's lone first line, read back as posted.
    const title = entry.reviewTitle;
    assert.notEqual(entry.reviewText, undefined, "headline without a review");
    assert.notEqual(title, "");
    assert.equal(title, oracleTrim(title), "headline not trimmed");
    assert.ok(ENCODER.encode(title).length <= MAX_TITLE_BYTES, "headline too long");
    for (const ch of title) {
      const c = ch.codePointAt(0) ?? 0;
      assert.ok(!(c < 0x20 || (c >= 0x7f && c <= 0x9f)), "control character in headline");
    }
  }
}

/**
 * Rust's `White_Space` code points, listed here apart from the parser's own
 * table: JavaScript's `trim()` also strips U+FEFF and keeps U+0085.
 */
const ORACLE_WS = new Set([
  0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20, 0x85, 0xa0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004,
  0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000,
]);

/**
 * `text` without white space at either edge, by {@link ORACLE_WS}.
 *
 * @param text - The input.
 * @returns The trimmed text.
 */
function oracleTrim(text: string): string {
  const chars = [...text];
  const ws = (ch: string | undefined): boolean =>
    ch !== undefined && ORACLE_WS.has(ch.codePointAt(0) ?? -1);
  let start = 0;
  let end = chars.length;
  while (start < end && ws(chars[start])) start += 1;
  while (end > start && ws(chars[end - 1])) end -= 1;
  return chars.slice(start, end).join("");
}

/**
 * Whether a value is a `UserAudiobook` the readers must keep: an object
 * whose id is a non-blank string or a safe integer and whose fields have
 * the types Chirp's schema gives them (each may be null or absent).
 *
 * @param ua - The value.
 * @returns Whether it reads.
 */
function readable(ua: unknown): ua is Record<string, unknown> {
  if (!isObject(ua)) return false;
  const id = ua["id"];
  if (!((typeof id === "string" && oracleTrim(id) !== "") || Number.isSafeInteger(id)))
    return false;
  const absent = (v: unknown): boolean => v === null || v === undefined;
  const offset = ua["currentOverallOffsetMs"];
  if (!absent(offset)) {
    if (!Number.isSafeInteger(offset) || (offset as number) < 0) return false;
    if ((offset as number) > MAX_TIMELINE) return false;
  }
  if (!absent(ua["finishedAt"]) && typeof ua["finishedAt"] !== "string") return false;
  const review = ua["userReview"];
  if (absent(review)) return true;
  if (!isObject(review)) return false;
  if (!absent(review["rating"]) && !Number.isSafeInteger(review["rating"])) return false;
  return absent(review["review"]) || typeof review["review"] === "string";
}

/**
 * A library row's trimmed product id, when it is one the host can key by.
 *
 * @param item - The row.
 * @returns The id, or `undefined`.
 */
function rowId(item: unknown): string | undefined {
  const book = isObject(item) ? item["audiobook"] : undefined;
  const raw = isObject(book) ? book["id"] : undefined;
  const id =
    typeof raw === "string" ? oracleTrim(raw) : Number.isSafeInteger(raw) ? String(raw) : undefined;
  if (id === undefined || id === "" || ENCODER.encode(id).length > 256) return undefined;
  return /[\u0000-\u001f\u007f-\u009f]/.test(id) ? undefined : id;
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
  const data = isObject(answer) ? answer["data"] : undefined;

  const byId = guarded(() => parsePersonalAnswer(structuredClone(answer), IDS));
  assert.deepEqual(
    guarded(() => parsePersonalAnswer(structuredClone(answer), IDS)),
    byId,
    "by-id read not deterministic",
  );
  if ("error" in byId) {
    assert.ok(!isObject(data), "a refused answer with data");
  } else {
    assert.ok(isObject(data), "an answer without data read");
    IDS.forEach((id, i) => {
      const book = data[`a${i}`];
      const ua = isObject(book) ? book["currentUserUserAudiobook"] : undefined;
      const state = byId.get(id);
      assert.equal(state !== undefined, readable(ua), `alias a${i} read wrongly`);
      if (state === undefined || !readable(ua)) return;
      assert.equal(state.entry.productId, id);
      checkEntry(state.entry, ua, isObject(book) ? book["durationMs"] : undefined);
    });
  }

  const page = guarded(() => parseLibraryPersonalPage(structuredClone(answer)));
  const items = isObject(data) ? data["currentUserAudiobooks"] : undefined;
  if ("error" in page) {
    assert.ok(!Array.isArray(items), "a refused page with a list");
    return;
  }
  assert.ok(Array.isArray(items), "a page without a list read");
  assert.equal(page.rows, items.length);
  // The oracle's page: the first readable row of each product id, in order.
  const expected: [string, Record<string, unknown>][] = [];
  for (const item of items) {
    const id = rowId(item);
    if (id === undefined || !readable(item) || expected.some(([seen]) => seen === id)) continue;
    expected.push([id, item]);
  }
  assert.deepEqual(
    page.states.map((s) => s.entry.productId),
    expected.map(([id]) => id),
    "page products differ",
  );
  expected.forEach(([, row], i) => {
    const state = page.states[i];
    assert.ok(state !== undefined);
    checkEntry(state.entry, row, (row["audiobook"] as Record<string, unknown>)["durationMs"]);
  });
}

/** Replacement values the JSON mutator draws from. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -1,
  1,
  4,
  5,
  6,
  4.5,
  1e300,
  2 ** 53,
  3_600_000_001,
  "",
  "   ",
  "x",
  "100",
  "2026-12-01T10:00:00Z",
  "1969-12-31T23:59:59Z",
  "not a date",
  " text\u0000 with\u0085 controls\t",
  "\u00e9".repeat(5000),
  [],
  {},
  { id: "u" },
  { rating: 3, review: "ok", createdAt: "2026-01-01T00:00:00Z" },
];

/** Keys the mutator adds. */
const KEYS = [
  "id",
  "currentOverallOffsetMs",
  "currentOverallOffsetMsRecordedAt",
  "finishedAt",
  "userReview",
  "rating",
  "review",
  "createdAt",
  "durationMs",
  "currentUserUserAudiobook",
  "audiobook",
  "a0",
  "a1",
  "a2",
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

test("chirp_personal seeds and their mutations hold the oracle", () => {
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

test("named chirp_personal seeds keep their meaning", () => {
  const answer = (name: string): unknown =>
    JSON.parse(readFileSync(new URL(`../fuzz/chirp_personal/${name}`, import.meta.url), "utf8"));
  const full = parsePersonalAnswer(answer("aliased_full"), IDS);
  assert.equal(full.get("100")?.entry.positionMs, 125_000);
  assert.equal(full.get("100")?.entry.reviewText, "Loved it.");
  assert.equal(full.get("300")?.entry.finished, "finished");
  assert.equal(full.size, 2);
  assert.equal(parsePersonalAnswer(answer("aliased_restart"), IDS).get("100")?.entry.positionMs, 0);
  assert.equal(parseLibraryPersonalPage(answer("library_page")).states.length, 2);
  assert.throws(() => parsePersonalAnswer(answer("no_data"), IDS), PluginError);
});
