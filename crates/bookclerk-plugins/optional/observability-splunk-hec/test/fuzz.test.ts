/**
 * Fuzzing for the collector's answers, as the fuzzing ADR asks of
 * boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * One target, `hec_answer`, with its seed corpus under `fuzz/`: byte 0
 * picks the status, byte 1 the batch size less one, and the rest is the
 * answer's body. Each seed is replayed, then seeded mutations (edits to
 * the parsed JSON tree, byte edits and splices) are checked against an
 * independent restatement of `hecOutcome` and the invariants every
 * outcome keeps. `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a
 * failure prints the seed, iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import "./sdk.ts";

const { hecOutcome } = await import("../src/hec.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x4845);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);
/** The target's name and corpus directory. */
const TARGET = "hec_answer";
/** Statuses byte 0 picks from. */
const STATUSES = [200, 400, 403, 429, 500, 503, 404, 302];
/** The clock answers are read at. */
const NOW_MS = 1_765_000_000_000;
/** The ABI's longest outcome message, in bytes. */
const MAX_MESSAGE_BYTES = 1024;
/** UTF-8 encoding. */
const ENCODER = new TextEncoder();

/**
 * Every seed, by name.
 *
 * @returns Name and bytes, sorted by name.
 */
function seeds(): [string, Uint8Array][] {
  const dir = new URL(`../fuzz/${TARGET}/`, import.meta.url);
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
 * Parses JSON from bytes, or `undefined`.
 *
 * @param bytes - The bytes.
 * @returns The value.
 */
function parse(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder("utf-8").decode(bytes)) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * The oracle: which outcome kind `hecOutcome` must give, and for a partial
 * success how many records it refused.
 *
 * @param status - The HTTP status.
 * @param count - Events in the batch.
 * @param body - The answer's body.
 * @returns The kind and, for `partial`, the refused count.
 */
function expected(status: number, count: number, body: Uint8Array): [string, number?] {
  const reply = parse(body);
  const fields = isObject(reply) ? reply : {};
  const whole = (value: unknown): number | undefined =>
    typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
  const invalid = whole(fields["invalid-event-number"]);
  if (status === 400 && invalid !== undefined && invalid >= 1 && invalid < count) {
    return ["partial", count - invalid];
  }
  const code = whole(fields["code"]);
  if ((code === 9 || code === 23) && status >= 400) return ["retry"];
  if (status >= 200 && status < 300) return ["ok"];
  if ([408, 429, 500, 502, 503, 504].includes(status)) return ["retry"];
  return ["failed"];
}

/**
 * Checks one input against the oracle and the invariants.
 *
 * @param data - Status byte, count byte and body.
 */
function check(data: Uint8Array): void {
  const status = STATUSES[(data[0] ?? 0) % STATUSES.length] ?? 200;
  const count = (data[1] ?? 0) + 1;
  const body = data.subarray(2);
  const outcome = hecOutcome(
    { status, retryAfter: null, contentType: "application/json", bytes: body, complete: true },
    count,
    NOW_MS,
  );
  const [kind, rejected] = expected(status, count, body);
  assert.equal(outcome.kind, kind);
  const message =
    outcome.kind === "failed"
      ? outcome.value
      : outcome.kind === "retry"
        ? (outcome.value.message ?? "")
        : outcome.kind === "partial"
          ? (outcome.value.message ?? "")
          : "";
  assert.ok(ENCODER.encode(message).length <= MAX_MESSAGE_BYTES, "the message fits the ABI");
  if (outcome.kind === "partial") {
    assert.equal(outcome.value.rejectedRecords, rejected);
    assert.ok(outcome.value.rejectedRecords >= 1 && outcome.value.rejectedRecords < count);
  }
  if (outcome.kind === "failed" || outcome.kind === "retry") {
    // oxlint-disable-next-line no-control-regex
    assert.ok(!/[\x00-\x1f\x7f-\x9f]/u.test(message), "the message is one line of text");
    assert.match(message, new RegExp(`^HTTP ${status}`));
  }
}

/** Values swapped into JSON trees. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  1,
  -1,
  1.5,
  9,
  23,
  2 ** 53,
  1e300,
  "",
  "9",
  "Server is busy",
  "\u0000\u001b[31m",
  "x".repeat(2000),
  "😀 emoji",
  "\ud800 lone",
  [],
  {},
];

/** Fields added to JSON objects. */
const FIELDS = ["text", "code", "invalid-event-number", "ackId"];

/**
 * Hex of an input, for a reproducible failure message.
 *
 * @param bytes - The input.
 * @returns Its hex.
 */
function hexOf(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * Mutates one seed: an edit to its JSON tree, a byte edit, a cut or a
 * splice, and sometimes another status or count.
 *
 * @param seed - Status, count and body.
 * @param other - Another seed, for splices.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, other: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  const status = random() < 0.15 ? Math.floor(random() * 256) : (seed[0] ?? 0);
  const count = random() < 0.15 ? Math.floor(random() * 256) : (seed[1] ?? 0);
  const body = seed.subarray(2);
  const frame = (bytes: Uint8Array): Uint8Array => {
    const out = new Uint8Array(2 + bytes.length);
    out[0] = status;
    out[1] = count;
    out.set(bytes, 2);
    return out;
  };
  const value = parse(body);
  if (isObject(value) && random() < 0.7) {
    if (random() < 0.4 || Object.keys(value).length === 0) {
      value[pick(FIELDS)] = structuredClone(pick(VALUES));
    } else {
      const key = pick(Object.keys(value));
      if (random() < 0.3) delete value[key];
      else value[key] = structuredClone(pick(VALUES));
    }
    return frame(ENCODER.encode(JSON.stringify(value)));
  }
  const out = Array.from(body);
  const roll = random();
  if (roll < 0.3 && out.length > 0) {
    out[Math.floor(random() * out.length)] = Math.floor(random() * 256);
  } else if (roll < 0.5) {
    out.splice(Math.floor(random() * (out.length + 1)), 0, Math.floor(random() * 256));
  } else if (roll < 0.7 && out.length > 0) {
    out.splice(Math.floor(random() * out.length), 1 + Math.floor(random() * 8));
  } else if (roll < 0.85) {
    out.length = Math.floor(random() * (out.length + 1));
  } else {
    const from = other.subarray(2);
    const at = Math.floor(random() * (from.length + 1));
    out.splice(Math.floor(random() * (out.length + 1)), 0, ...from.subarray(at));
  }
  return frame(Uint8Array.from(out));
}

test("hec_answer: seeds and mutations match the oracle", () => {
  const corpus = seeds();
  assert.ok(corpus.length > 0, "the corpus has seeds");
  for (const [name, data] of corpus) {
    try {
      check(data);
    } catch (err) {
      assert.fail(`${TARGET}/${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let iteration = 0; iteration < ITERATIONS; iteration++) {
    const [, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    const [, other] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    const input = mutate(seed, other, random);
    try {
      check(input);
    } catch (err) {
      assert.fail(
        `${TARGET}: FUZZ_SEED=${SEED} iteration ${iteration} input ${hexOf(input)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("hec_answer: the seeds cover every outcome", () => {
  const kinds = new Set(
    seeds().map(([, data]) => {
      const status = STATUSES[(data[0] ?? 0) % STATUSES.length] ?? 200;
      return expected(status, (data[1] ?? 0) + 1, data.subarray(2))[0];
    }),
  );
  assert.deepEqual([...kinds].sort(), ["failed", "ok", "partial", "retry"]);
});

test("hec_answer: a cut-off answer is judged by its status alone", () => {
  const body = ENCODER.encode(JSON.stringify({ code: 6, "invalid-event-number": 2 }));
  const cut = { status: 400, retryAfter: null, contentType: null, bytes: body, complete: false };
  assert.equal(hecOutcome(cut, 5, NOW_MS).kind, "failed");
  assert.equal(hecOutcome({ ...cut, complete: true }, 5, NOW_MS).kind, "partial");
});
