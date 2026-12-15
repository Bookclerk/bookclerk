/**
 * Fuzzing for the token replies the cloud destinations read, as the fuzzing
 * ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6). The readers live in
 * `@bookclerk/cloud-telemetry/oauth`, shared with the Azure Monitor guest;
 * this guest's suite fuzzes them.
 *
 * One target, `oauth_token_reply`, with its seed corpus under `fuzz/`: an
 * even byte 0 reads the rest as a successful token reply
 * (`parseTokenReply`), an odd one as a failed reply whose error is shown to
 * the operator (`tokenErrorText`).
 *
 * Each seed is replayed, then seeded mutations of the seeds (edits to the
 * parsed JSON tree, byte edits and splices) are checked against independent
 * restatements of both readers. `FUZZ_SEED` and `FUZZ_ITERATIONS` pick
 * another run; a failure prints the seed, iteration and input that
 * reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import "./sdk.ts";

const {
  DEFAULT_EXPIRES_IN_SECONDS,
  MAX_ACCESS_TOKEN_CHARS,
  MAX_ERROR_TEXT_CHARS,
  MAX_EXPIRES_IN_SECONDS,
  MAX_TOKEN_REPLY_BYTES,
  TokenReplyError,
  parseTokenReply,
  tokenErrorText,
} = await import("@bookclerk/cloud-telemetry/oauth");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x6f61);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);
/** The clock the replies are read at. */
const NOW_MS = 1_765_000_000_000;
/** The target's name and corpus directory. */
const TARGET = "oauth_token_reply";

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
 * Parses JSON from text, or `undefined`.
 *
 * @param text - The text.
 * @returns The value.
 */
function parse(text: string): unknown {
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * Whether every UTF-16 unit of `text` lies in `[low, high]`.
 *
 * @param text - The text.
 * @param low - Lowest unit allowed.
 * @param high - Highest unit allowed.
 * @returns Whether it does.
 */
function unitsWithin(text: string, low: number, high: number): boolean {
  for (let at = 0; at < text.length; at++) {
    const unit = text.charCodeAt(at);
    if (unit < low || unit > high) return false;
  }
  return true;
}

/**
 * The token reply oracle: what `parseTokenReply` must give, or `null` when
 * it must refuse.
 *
 * @param bytes - The reply.
 * @returns The token and its expiry.
 */
function expectedToken(bytes: Uint8Array): { value: string; expiresAtMs: number } | null {
  if (bytes.length > MAX_TOKEN_REPLY_BYTES) return null;
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
  const reply = parse(text);
  if (!isObject(reply)) return null;
  const token = reply["access_token"];
  if (typeof token !== "string") return null;
  if (token.length < 1 || token.length > MAX_ACCESS_TOKEN_CHARS) return null;
  if (!unitsWithin(token, 0x21, 0x7e)) return null;
  const type = reply["token_type"];
  if (!(type === undefined || (typeof type === "string" && /^bearer$/i.test(type)))) return null;
  const lifetime = reply["expires_in"];
  let seconds: number;
  if (lifetime === undefined) seconds = DEFAULT_EXPIRES_IN_SECONDS;
  else if (typeof lifetime === "number") seconds = lifetime;
  else if (
    typeof lifetime === "string" &&
    lifetime.length >= 1 &&
    lifetime.length <= 12 &&
    unitsWithin(lifetime, 0x30, 0x39)
  ) {
    seconds = parseInt(lifetime, 10);
  } else return null;
  if (!Number.isInteger(seconds) || seconds < 1 || seconds > Number.MAX_SAFE_INTEGER) return null;
  return { value: token, expiresAtMs: NOW_MS + Math.min(seconds, MAX_EXPIRES_IN_SECONDS) * 1000 };
}

/**
 * The error text oracle: what `tokenErrorText` must give.
 *
 * @param bytes - The reply.
 * @returns The cleaned text, or `""`.
 */
function expectedErrorText(bytes: Uint8Array): string {
  if (bytes.length > MAX_TOKEN_REPLY_BYTES) return "";
  const reply = parse(new TextDecoder("utf-8").decode(bytes));
  if (!isObject(reply)) return "";
  const error = reply["error"];
  const named = typeof error === "string" ? error : isObject(error) ? error["message"] : undefined;
  const parts: string[] = [];
  for (const part of [named, reply["error_description"]]) {
    if (typeof part === "string" && part.trim().length > 0) parts.push(part);
  }
  let cleaned = "";
  for (const unit of parts.join(": ")) {
    // Iterates code points: a pair outside ASCII stands for two units.
    const code = unit.codePointAt(0) ?? 0;
    if (code >= 0x20 && code <= 0x7e) cleaned += unit;
    else cleaned += " ".repeat(unit.length);
  }
  cleaned = cleaned.replace(/^ +| +$/g, "");
  return cleaned.length > MAX_ERROR_TEXT_CHARS
    ? `${cleaned.slice(0, MAX_ERROR_TEXT_CHARS - 1)}…`
    : cleaned;
}

/**
 * Checks one input against the oracles.
 *
 * @param data - Selector byte and reply.
 */
function check(data: Uint8Array): void {
  const reply = data.subarray(1);
  if ((data[0] ?? 0) % 2 === 0) {
    const expected = expectedToken(reply);
    let got: { value: string; expiresAtMs: number } | null;
    try {
      got = parseTokenReply(reply, NOW_MS);
    } catch (err) {
      assert.ok(err instanceof TokenReplyError, `unexpected error: ${String(err)}`);
      got = null;
    }
    assert.deepEqual(got, expected);
    if (got !== null) {
      assert.ok(got.expiresAtMs > NOW_MS);
      assert.ok(got.expiresAtMs <= NOW_MS + MAX_EXPIRES_IN_SECONDS * 1000);
    }
  } else {
    const text = tokenErrorText(reply);
    assert.equal(text, expectedErrorText(reply));
    assert.ok(text.length <= MAX_ERROR_TEXT_CHARS);
    assert.ok(unitsWithin(text.replace(/…$/, ""), 0x20, 0x7e), "error text is printable ASCII");
  }
}

/** Values swapped into JSON trees. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -1,
  1.5,
  59,
  2 ** 53,
  1e300,
  "",
  " ",
  "3600",
  "0",
  "0003600",
  "9999999999999",
  "-5",
  "Bearer",
  "BEARER",
  "mac",
  "ya29.token",
  "tok en",
  "tök",
  "\u0000\u001b[31m",
  "x".repeat(MAX_ACCESS_TOKEN_CHARS),
  "x".repeat(MAX_ACCESS_TOKEN_CHARS + 1),
  "😀 emoji",
  "\ud800 lone",
  { message: "nested" },
  { message: 5 },
  [],
  {},
];

/** Fields added to JSON objects. */
const FIELDS = ["access_token", "expires_in", "token_type", "error", "error_description"];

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
 * splice, and sometimes a flipped selector.
 *
 * @param seed - Selector byte and reply.
 * @param other - Another seed, for splices.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, other: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  const head = random() < 0.1 ? (seed[0] ?? 0) ^ 1 : (seed[0] ?? 0);
  const body = seed.subarray(1);
  const frame = (bytes: Uint8Array): Uint8Array => {
    const out = new Uint8Array(1 + bytes.length);
    out[0] = head;
    out.set(bytes, 1);
    return out;
  };
  const value = parse(new TextDecoder("utf-8").decode(body));
  if (isObject(value) && random() < 0.7) {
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
    const roll = random();
    if (roll < 0.2 || nodes.length === 0) {
      value[pick(FIELDS)] = structuredClone(pick(VALUES));
    } else {
      const [parent, slot] = pick(nodes);
      if (roll < 0.35) {
        if (Array.isArray(parent)) parent.splice(slot as number, 1);
        else delete parent[slot as string];
      } else {
        (parent as Record<string | number, unknown>)[slot] = structuredClone(pick(VALUES));
      }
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
    const from = other.subarray(1);
    const at = Math.floor(random() * (from.length + 1));
    out.splice(Math.floor(random() * (out.length + 1)), 0, ...from.subarray(at));
  }
  return frame(Uint8Array.from(out));
}

test("oauth_token_reply: seeds and mutations match the oracles", () => {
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

test("oauth_token_reply: the seeds cover both readers' answers", () => {
  const read = (name: string): Uint8Array =>
    new Uint8Array(readFileSync(new URL(`../fuzz/${TARGET}/${name}`, import.meta.url))).subarray(1);
  for (const name of ["google_reply", "entra_reply", "imds_reply", "no_expiry"]) {
    assert.notEqual(expectedToken(read(name)), null, `${name} is a token`);
  }
  for (const name of ["zero_expiry", "wrong_type", "bad_token", "not_object", "bad_utf8"]) {
    assert.equal(expectedToken(read(name)), null, `${name} is refused`);
  }
  assert.equal(expectedToken(read("huge_expiry")), null, "an infinite lifetime is refused");
  for (const name of ["google_error", "entra_error", "nested_error"]) {
    assert.notEqual(expectedErrorText(read(name)), "", `${name} names an error`);
  }
  for (const name of ["html_error", "truncated_error"]) {
    assert.equal(expectedErrorText(read(name)), "", `${name} names none`);
  }
});

test("oauth_token_reply: an oversized reply is refused by both readers", () => {
  const big = ENCODER.encode(
    JSON.stringify({ access_token: "t", error: "e", pad: "x".repeat(MAX_TOKEN_REPLY_BYTES) }),
  );
  assert.throws(() => parseTokenReply(big, NOW_MS), TokenReplyError);
  assert.equal(tokenErrorText(big), "");
});
