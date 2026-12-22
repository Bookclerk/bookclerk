/**
 * The `chirp_mutation` fuzz target: Chirp's answers to the personal-state
 * mutations (position, finished, review post and delete), read by
 * `readMutationReply`, which decides whether a change was saved.
 *
 * Every seed under `fuzz/chirp_mutation/` and a few thousand mutations of
 * them are read for each of the four mutation fields, and the result is
 * checked against an oracle written apart from the reader: a payload that
 * lists a non-empty error message refuses; otherwise a field whose
 * `data.<field>` is not a JSON object is missing (never saved); and only an
 * object there is saved. Set `FUZZ_SEED` and `FUZZ_ITERATIONS` to explore
 * further.
 */

import "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

const { readMutationReply } = await import("../src/personal.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0xc41d);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** The fields the guest's mutations answer under. */
const FIELDS = [
  "updateUserAudiobookPosition",
  "markAudiobookFinished",
  "markAudiobookUnfinished",
  "postUserReview",
  "deleteUserReview",
];
/** Keys a structural mutation may add. */
const KEYS = ["data", "errors", "message", ...FIELDS];
/** Values a structural mutation may put in place. */
const VALUES: unknown[] = [
  null,
  0,
  "",
  " ",
  "Review too short",
  [],
  [""],
  ["no"],
  [{ message: "no" }],
  [{ message: "" }],
  {},
  { errors: [] },
  { errors: ["no"] },
  true,
];

/**
 * Every seed, by name.
 *
 * @returns Name and bytes, sorted by name.
 */
function seeds(): [string, Uint8Array][] {
  const dir = new URL("../fuzz/chirp_mutation/", import.meta.url);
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
 * The oracle: what an answer says about one mutation field.
 *
 * @param answer - The parsed answer.
 * @param field - The mutation field.
 * @returns The expected reply kind.
 */
function expected(answer: unknown, field: string): "saved" | "refused" | "missing" {
  const data = isObject(answer) ? answer["data"] : undefined;
  const result = isObject(data) ? data[field] : undefined;
  const errors = isObject(result) ? result["errors"] : undefined;
  if (Array.isArray(errors)) {
    const listed = errors.some(
      (e) =>
        (typeof e === "string" && e.length > 0) ||
        (isObject(e) && typeof e["message"] === "string" && e["message"].length > 0),
    );
    if (listed) return "refused";
  }
  return isObject(result) ? "saved" : "missing";
}

/**
 * Reads one input for every field and checks the oracle.
 *
 * @param bytes - The input.
 */
function check(bytes: Uint8Array): void {
  let answer: unknown;
  try {
    answer = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    // The client refuses an answer that is not JSON before this reader.
    return;
  }
  for (const field of FIELDS) {
    const reply = readMutationReply(answer, field);
    assert.equal(reply.kind, expected(answer, field), `${field}: wrong reply`);
    if (reply.kind === "refused") assert.notEqual(reply.message, "", "a refusal says why");
  }
}

/**
 * One mutation of a seed: a structural change to its JSON when it parses,
 * else a flipped byte.
 *
 * @param seed - The input to change.
 * @param random - The PRNG.
 * @returns The changed input.
 */
function mutate(seed: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(list: readonly T[]): T => list[Math.floor(random() * list.length)] as T;
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder().decode(seed));
  } catch {
    value = undefined;
  }
  if (value !== undefined && random() < 0.9) {
    const nodes: (Record<string, unknown> | unknown[])[] = [];
    const walk = (node: unknown): void => {
      if (Array.isArray(node)) {
        nodes.push(node);
        node.forEach(walk);
      } else if (isObject(node)) {
        nodes.push(node);
        Object.values(node).forEach(walk);
      }
    };
    walk(value);
    if (nodes.length === 0) return new TextEncoder().encode(JSON.stringify(pick(VALUES)));
    const parent = pick(nodes);
    const slots: (string | number)[] = Array.isArray(parent)
      ? parent.map((_, i) => i)
      : Object.keys(parent);
    const roll = random();
    if (slots.length > 0 && roll < 0.2) {
      const slot = pick(slots);
      if (Array.isArray(parent)) parent.splice(slot as number, 1);
      else delete parent[slot as string];
    } else if (roll < 0.5 && isObject(parent)) {
      parent[pick(KEYS)] = structuredClone(pick(VALUES));
    } else if (slots.length > 0) {
      (parent as Record<string | number, unknown>)[pick(slots)] = structuredClone(pick(VALUES));
    }
    return new TextEncoder().encode(JSON.stringify(value));
  }
  const out = new Uint8Array(seed);
  if (out.length > 0) out[Math.floor(random() * out.length)] = Math.floor(random() * 256);
  return out;
}

test("chirp_mutation seeds and their mutations hold the oracle", () => {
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

test("named chirp_mutation seeds keep their meaning", () => {
  const answer = (name: string): unknown =>
    JSON.parse(readFileSync(new URL(`../fuzz/chirp_mutation/${name}`, import.meta.url), "utf8"));
  assert.equal(readMutationReply(answer("review_saved"), "postUserReview").kind, "saved");
  assert.deepEqual(readMutationReply(answer("review_errors"), "postUserReview"), {
    kind: "refused",
    message: "Review too short; Rating out of range",
  });
  assert.equal(
    readMutationReply(answer("position_null"), "updateUserAudiobookPosition").kind,
    "missing",
  );
  assert.equal(readMutationReply(answer("data_empty"), "markAudiobookFinished").kind, "missing");
});
