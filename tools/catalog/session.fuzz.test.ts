// Sign-in requests: seed corpus replay and seeded mutation fuzzing.
//
// The body is untrusted input (fuzzing ADR decision 6) and the only one the
// Worker reads without a token. parseSessionRequest must accept exactly the
// bodies an independent validator accepts, and sessionFailure must grant
// exactly those whose hash and signature an independent computation
// (node:crypto) reproduces. The seeds were signed outside this code.

import assert from "node:assert/strict";
import { createHash, createPublicKey, verify } from "node:crypto";
import { describe, it } from "vitest";

import {
  leadingZeroBits,
  MAX_SESSION_BODY,
  parseSessionRequest,
  SESSION_SKEW,
  sessionFailure,
  type SessionRequest,
} from "./session.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** The address the seeds were signed for. */
const URL_SIGNED = "https://api.bookclerk.app/catalog/v1/session";

/** The time the seeds were signed at. */
const NOW = 1_796_800_000;

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  ":",
  "0",
  "-",
  "_",
  "A",
  "=",
  ".5",
  "e3",
  "null",
  '"v":2',
  '"x":1,',
  '"nonce"',
  " ",
];

/**
 * Whether a value is a string of base64url digits that spells exactly
 * `bytes` bytes, compared through node's own codec.
 *
 * @param value - The value.
 * @param bytes - Expected length.
 * @returns True for the canonical spelling.
 */
function spells(value: unknown, bytes: number): value is string {
  if (typeof value !== "string") return false;
  const decoded = Buffer.from(value, "base64url");
  return decoded.length === bytes && decoded.toString("base64url") === value;
}

/**
 * The fields an independent reading of a body gives.
 *
 * @param body - The body.
 * @returns The fields, or undefined when the body is not a sign-in.
 */
function oracle(body: string): { key: string; at: number; nonce: number; sig: string } | undefined {
  if (body.length > MAX_SESSION_BODY) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const o = value as Record<string, unknown>;
  if (Object.keys(o).sort().join() !== "at,key,nonce,sig,v" || o["v"] !== 1) return undefined;
  const { key, at, nonce, sig } = o;
  if (!spells(key, 32) || !spells(sig, 64)) return undefined;
  for (const n of [at, nonce])
    if (
      typeof n !== "number" ||
      !/^\d{1,16}$/.test(String(n)) ||
      Object.is(n, -0) ||
      n > 2 ** 53 - 1
    )
      return undefined;
  return { key, at: at as number, nonce: nonce as number, sig };
}

/**
 * Checks one body against the oracle.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 * @returns Whether it earns a token at NOW.
 */
async function check(body: string, label: string): Promise<boolean> {
  const parsed = parseSessionRequest(body);
  const expected = oracle(body);
  if (expected === undefined) {
    assert.equal(parsed.ok, false, `${label}: refused`);
    return false;
  }
  assert.ok(parsed.ok, `${label}: accepted`);
  const { key, at, nonce, publicKey, signature } = parsed.request;
  assert.deepEqual(
    { key, at, nonce, sig: Buffer.from(signature).toString("base64url") },
    expected,
    `${label}: fields`,
  );
  assert.equal(Buffer.from(publicKey).toString("base64url"), key, `${label}: key bytes`);
  const failure = await sessionFailure(URL_SIGNED, parsed.request, NOW);
  const text = Buffer.from(`bookclerk-catalog-session:v1:${URL_SIGNED}:${key}:${at}:${nonce}`);
  const bits = createHash("sha256").update(text).digest("hex").padStart(64, "0");
  // 18 zero bits: four zero digits, then a digit below 4.
  const worked = bits.startsWith("0000") && Number.parseInt(bits.charAt(4), 16) < 4;
  let signed = false;
  try {
    const jwk = { kty: "OKP", crv: "Ed25519", x: key };
    signed = verify(null, text, createPublicKey({ key: jwk, format: "jwk" }), signature);
  } catch {
    signed = false;
  }
  const granted = Math.abs(NOW - at) <= SESSION_SKEW && worked && signed;
  assert.equal(failure === undefined, granted, `${label}: ${failure ?? "granted"}`);
  return granted;
}

describe("session request fuzz", () => {
  it("replays the seed corpus", async () => {
    for (const [name, text] of seeds("session_request"))
      assert.equal(await check(text, name), name.startsWith("signed"), name);
  });

  it("survives seeded mutations", async () => {
    const corpus = seeds("session_request");
    let granted = 0;
    let parsed = 0;
    for (let s = 1; s <= 4000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const body = mutate(rand, text, FRAGMENTS);
      if (parseSessionRequest(body).ok) parsed++;
      if (await check(body, `${name} seed ${s}`)) granted++;
    }
    // Only edits to the white space around the fields keep a request good.
    assert.ok(parsed > 0 && granted < parsed, `${granted} granted of ${parsed} parsed`);
  });
});

describe("session requests", () => {
  /**
   * The good seed, parsed.
   *
   * @returns The request.
   */
  function signed(): SessionRequest {
    const parsed = parseSessionRequest(seed("session_request", "signed.json"));
    assert.ok(parsed.ok);
    return parsed.request;
  }

  it("holds for five minutes either way and for one address", async () => {
    const request = signed();
    for (const [now, failure] of [
      [NOW - SESSION_SKEW, undefined],
      [NOW + SESSION_SKEW, undefined],
      [NOW - SESSION_SKEW - 1, "stale"],
      [NOW + SESSION_SKEW + 1, "stale"],
    ] as const)
      assert.equal(await sessionFailure(URL_SIGNED, request, now), failure);
    // Another address changes the text, so its hash no longer fits.
    assert.equal(
      await sessionFailure("https://catalog.example/catalog/v1/session", request, NOW),
      "work",
    );
    // Bytes no key can be made of earn no token rather than an error.
    assert.equal(
      await sessionFailure(URL_SIGNED, { ...request, publicKey: new Uint8Array(31) }, NOW),
      "signature",
    );
  });

  it("names why a body is refused", () => {
    const good = JSON.parse(seed("session_request", "signed.json")) as Record<string, unknown>;
    const reason = (body: string): string => {
      const parsed = parseSessionRequest(body);
      return parsed.ok ? "ok" : parsed.reason;
    };
    const change = (fields: Record<string, unknown>): string =>
      reason(JSON.stringify({ ...good, ...fields }));
    assert.equal(reason(" ".repeat(MAX_SESSION_BODY + 1)), "too_long");
    assert.equal(reason("{"), "json");
    assert.equal(reason("[]"), "shape");
    assert.equal(change({ extra: 1 }), "shape");
    assert.equal(change({ v: 2 }), "version");
    assert.equal(change({ key: "short" }), "key");
    assert.equal(change({ key: `${"A".repeat(42)}B` }), "key", "unused bits are set");
    assert.equal(change({ at: -1 }), "number");
    assert.equal(change({ nonce: 1.5 }), "number");
    assert.equal(change({ sig: "+".repeat(86) }), "sig");
  });

  it("counts zero bits", () => {
    assert.equal(leadingZeroBits(Uint8Array.of(0x80)), 0);
    assert.equal(leadingZeroBits(Uint8Array.of(0, 0, 0x3f)), 18);
    assert.equal(leadingZeroBits(Uint8Array.of(0, 0)), 16);
  });
});
