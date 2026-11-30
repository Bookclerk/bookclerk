/**
 * Fuzzing for the reader of Chirp's title detail answers, as the fuzzing ADR
 * asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `chirp_catalog_detail`: the input is Chirp's answer to a detail
 * query (JSON text), which becomes the catalog record title dialogs show and
 * whose sample the host downloads. The seed corpus under `fuzz/` is carried
 * over from the Rust target the TypeScript guest replaces.
 *
 * Each seed is replayed, then seeded mutations of the seeds (byte edits and
 * edits to the parsed JSON tree) are checked against an independent oracle:
 *
 * - an answer whose `data.audiobook` is missing or null names no record;
 * - a record keeps the audiobook's `id` (a string) as its product id, which
 *   is not blank, and has a non-blank title;
 * - a record has a sample only when `sampleUrl` is a string, and then it is
 *   that string trimmed: an absolute `https` link with a host and no white
 *   space or control characters; such a string is always kept;
 * - any refusal is an `unavailable` plugin error, and reading the same
 *   answer twice gives the same result.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

const { audiobookDetailRecord } = await import("../src/catalog.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0xc41b);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** Largest input worth parsing; a detail answer is about 4 KiB. */
const MAX_INPUT_BYTES = 64 * 1024;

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
  const dir = new URL("../fuzz/chirp_catalog_detail/", import.meta.url);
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
 * The oracle's white space: Unicode `White_Space`, written out by code point.
 *
 * @param c - One code point.
 * @returns Whether it is white space.
 */
function isSpace(c: number): boolean {
  return (
    (c >= 0x09 && c <= 0x0d) ||
    c === 0x20 ||
    c === 0x85 ||
    c === 0xa0 ||
    c === 0x1680 ||
    (c >= 0x2000 && c <= 0x200a) ||
    c === 0x2028 ||
    c === 0x2029 ||
    c === 0x202f ||
    c === 0x205f ||
    c === 0x3000
  );
}

/**
 * The oracle's trim: white space off both ends.
 *
 * @param text - The text.
 * @returns The trimmed text.
 */
function oracleTrim(text: string): string {
  const points = [...text];
  let start = 0;
  let end = points.length;
  while (start < end && isSpace(points[start]?.codePointAt(0) ?? 0)) start++;
  while (end > start && isSpace(points[end - 1]?.codePointAt(0) ?? 0)) end--;
  return points.slice(start, end).join("");
}

/**
 * Whether `raw`, trimmed, is a sample link a record may carry.
 *
 * @param raw - The `sampleUrl` text.
 * @returns Whether it is usable.
 */
function usableSample(raw: string): boolean {
  const url = oracleTrim(raw);
  if (!url.startsWith("https://")) return false;
  const rest = url.slice("https://".length);
  let host = rest;
  for (const stop of ["/", "?", "#"]) {
    const at = host.indexOf(stop);
    if (at >= 0) host = host.slice(0, at);
  }
  const dirty = [...url].some((ch) => {
    const c = ch.codePointAt(0) ?? 0;
    return isSpace(c) || c < 0x20 || (c >= 0x7f && c <= 0x9f);
  });
  return host !== "" && !dirty;
}

/**
 * Reads an answer, or the error the reader threw (which must be a refusal).
 *
 * @param answer - The parsed answer.
 * @returns The record, `null`, or `{ error }`.
 */
function read(answer: unknown): ReturnType<typeof audiobookDetailRecord> | { error: string } {
  try {
    return audiobookDetailRecord(structuredClone(answer));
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
 * Checks every invariant on one input.
 *
 * @param bytes - The input; anything but JSON text is skipped (the network
 *   path parses JSON first).
 */
function check(bytes: Uint8Array): void {
  if (bytes.length > MAX_INPUT_BYTES) return;
  let answer: unknown;
  try {
    answer = JSON.parse(UTF8.decode(bytes)) as unknown;
  } catch {
    return;
  }
  const record = read(answer);
  assert.deepEqual(read(answer), record, "detail not deterministic");
  const data = isObject(answer) ? answer["data"] : undefined;
  const book = isObject(data) ? data["audiobook"] : undefined;
  if (book === undefined || book === null) {
    assert.equal(record, null, "a record from an answer naming no audiobook");
    return;
  }
  if (record === null || "error" in record) {
    const id = isObject(book) ? book["id"] : undefined;
    assert.ok(
      typeof id !== "string" || oracleTrim(id) === "" || (record !== null && "error" in record),
      "an audiobook with an id read as no record",
    );
    return;
  }
  assert.ok(isObject(book));
  assert.equal(record.productId, book["id"], "product id differs from the audiobook's id");
  assert.notEqual(oracleTrim(record.productId), "", "blank product id");
  assert.notEqual(record.title, "", "blank title");
  const raw = typeof book["sampleUrl"] === "string" ? book["sampleUrl"] : undefined;
  if (record.sampleUrl !== undefined) {
    assert.ok(raw !== undefined, `a sample without sampleUrl: ${record.sampleUrl}`);
    assert.equal(record.sampleUrl, oracleTrim(raw), "sample differs from sampleUrl");
    assert.ok(usableSample(record.sampleUrl), `unusable sample ${record.sampleUrl}`);
  } else if (raw !== undefined) {
    assert.ok(!usableSample(raw), `usable sampleUrl dropped: ${raw}`);
  }
}

/** Replacement values the JSON mutator draws from. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -1,
  4,
  1e300,
  "",
  "   ",
  " ",
  "x",
  "287595",
  "https://audio.example/a.m4a",
  "  https://audio.example/a.m4a\t",
  "https://",
  "https:///path",
  "https://a b/",
  "https://host/\u0007",
  "https://host/\u0085",
  "https://host/﻿",
  "http://audio.example/a.m4a",
  [],
  {},
  { id: "1" },
  { id: "1", displayTitle: "T", sampleUrl: "https://s.example/x" },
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
      } else if (roll < 0.25 && isObject(parent)) {
        parent[
          pick(["id", "displayTitle", "sampleUrl", "promotedTags", "seriesAudiobook", "durationMs"])
        ] = structuredClone(pick(VALUES));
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

test("chirp_catalog_detail seeds and their mutations hold the oracle", () => {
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

test("named chirp_catalog_detail seeds keep their meaning", () => {
  const answer = (name: string): unknown =>
    JSON.parse(
      readFileSync(new URL(`../fuzz/chirp_catalog_detail/${name}`, import.meta.url), "utf8"),
    );
  const dune = audiobookDetailRecord(answer("detail_live_dune"));
  assert.equal(dune?.productId, "287595");
  assert.equal(dune?.title, "Dune");
  assert.ok(dune?.sampleUrl?.startsWith("https://"));
  assert.equal(
    audiobookDetailRecord(answer("detail_sample_padded"))?.sampleUrl,
    "https://audio.example/a.m4a?Expires=1&Signature=x",
  );
  assert.equal(audiobookDetailRecord(answer("detail_sample_plain_http"))?.sampleUrl, undefined);
  const spaced = audiobookDetailRecord(answer("detail_sample_space_no_title"));
  assert.equal(spaced?.sampleUrl, undefined);
  assert.equal(spaced?.title, "3");
  assert.equal(audiobookDetailRecord(answer("detail_no_audiobook")), null);
  assert.equal(audiobookDetailRecord(answer("detail_not_found")), null);
  for (const refused of [
    "detail_audiobook_string",
    "detail_numeric_id",
    "detail_wrong_types",
    "regression_blank_id",
    "regression_whitespace_id",
  ]) {
    assert.throws(() => audiobookDetailRecord(answer(refused)), { code: "unavailable" }, refused);
  }
});
