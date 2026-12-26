// Contributor keys: seed corpus replay and seeded mutation fuzzing of key
// registration and of the signing headers.
//
// Both are untrusted input (fuzzing ADR decision 6) read before anything
// vouches for the sender. A registration must pass exactly when an
// independent computation (node:crypto) reproduces its hash and signature
// over the registration text; signing headers must parse exactly when an
// independent reading accepts them, and vouch for a body exactly when
// node:crypto verifies the signature over the signed text. The seeds were
// signed outside this code.

import assert from "node:assert/strict";
import { createHash, createPublicKey, verify } from "node:crypto";
import { describe, it } from "vitest";

import {
  parseSignedHeaders,
  REGISTRATION_WORK_BITS,
  registrationFailure,
  signedFailure,
  type SignedHeaders,
} from "./contributor.ts";
import { parseSessionRequest, SESSION_SKEW } from "./session.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** The address the registration seeds were signed for. */
const REGISTER_URL = "https://api.bookclerk.app/catalog/v1/keys";

/** The address a signed seed names when it names none. */
const OFFER_URL = "https://api.bookclerk.app/catalog/v1/fingerprints/offer";

/** The time the seeds were signed at. */
const NOW = 1_796_800_000;

/** Fragments the mutator splices in. */
const FRAGMENTS = ['"', ",", "{", "}", ":", "0", "-", "_", "A", "=", ".5", "e3", "null", " ", "+"];

/**
 * Whether node:crypto verifies an Ed25519 signature.
 *
 * @param key - The public key, base64url.
 * @param signature - The signature bytes.
 * @param text - The signed bytes.
 * @returns True for a valid signature.
 */
function verified(key: string, signature: Uint8Array, text: Buffer): boolean {
  try {
    const jwk = { kty: "OKP", crv: "Ed25519", x: key };
    return verify(null, text, createPublicKey({ key: jwk, format: "jwk" }), signature);
  } catch {
    return false;
  }
}

/**
 * Checks one registration body against node:crypto.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 * @returns Whether it registers its key at NOW.
 */
async function checkRegistration(body: string, label: string): Promise<boolean> {
  const parsed = parseSessionRequest(body);
  if (!parsed.ok) return false;
  const { key, at, nonce, signature } = parsed.request;
  const failure = await registrationFailure(REGISTER_URL, parsed.request, NOW);
  const text = Buffer.from(`bookclerk-catalog-register:v1:${REGISTER_URL}:${key}:${at}:${nonce}`);
  // 24 zero bits: six zero digits.
  const worked = createHash("sha256").update(text).digest("hex").startsWith("000000");
  const granted = Math.abs(NOW - at) <= SESSION_SKEW && worked && verified(key, signature, text);
  assert.equal(failure === undefined, granted, `${label}: ${failure ?? "registered"}`);
  return granted;
}

/** A signed-headers seed: the headers, the body they cover and its address. */
interface SignedSeed extends SignedHeaders {
  /** The body's text, or `hex:` and its bytes in hex. */
  readonly body: string;
  /** The address signed for; the offer route's when absent. */
  readonly url?: string;
}

/**
 * The bytes a seed's body spells.
 *
 * @param body - The seed's body field.
 * @returns The bytes.
 */
function bodyBytes(body: string): Buffer {
  return body.startsWith("hex:") ? Buffer.from(body.slice(4), "hex") : Buffer.from(body);
}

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
 * Checks one set of headers against the oracle.
 *
 * @param headers - The headers.
 * @param body - The body they are sent with.
 * @param url - The address they are sent to.
 * @param label - Name for failure messages.
 * @returns Whether they vouch for the body at NOW.
 */
async function checkSigned(
  headers: SignedHeaders,
  body: Buffer,
  url: string,
  label: string,
): Promise<boolean> {
  const parsed = parseSignedHeaders(headers);
  const { key, at, signature } = headers;
  const wellFormed =
    spells(key, 32) &&
    spells(signature, 64) &&
    typeof at === "string" &&
    /^\d{1,16}$/.test(at) &&
    String(BigInt(at)) === at &&
    BigInt(at) <= 2n ** 53n - 1n;
  assert.equal(parsed.ok, wellFormed, `${label}: parsed`);
  if (!parsed.ok) return false;
  assert.equal(String(parsed.request.at), at, `${label}: time`);
  assert.equal(Buffer.from(parsed.request.publicKey).toString("base64url"), key, `${label}: key`);
  const digest = createHash("sha256").update(body).digest();
  const failure = await signedFailure(url, parsed.request, digest, NOW);
  const text = Buffer.from(
    `bookclerk-catalog-signed:v1:${url}:${String(key)}:${String(at)}:${digest.toString("base64url")}`,
  );
  const granted =
    Math.abs(NOW - parsed.request.at) <= SESSION_SKEW &&
    verified(String(key), parsed.request.signature, text);
  assert.equal(failure === undefined, granted, `${label}: ${failure ?? "vouched"}`);
  return granted;
}

describe("registration fuzz", () => {
  it("replays the seed corpus", async () => {
    for (const [name, text] of seeds("register_request"))
      assert.equal(await checkRegistration(text, name), name.startsWith("registered"), name);
  });

  it("survives seeded mutations", async () => {
    const corpus = seeds("register_request");
    let granted = 0;
    let parsed = 0;
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const body = mutate(rand, text, FRAGMENTS);
      if (parseSessionRequest(body).ok) parsed++;
      if (await checkRegistration(body, `${name} seed ${s}`)) granted++;
    }
    assert.ok(parsed > 0 && granted < parsed, `${granted} registered of ${parsed} parsed`);
  });

  it("asks more work than a sign-in and another text", async () => {
    assert.equal(REGISTRATION_WORK_BITS, 24);
    const parsed = parseSessionRequest(seed("register_request", "registered.json"));
    assert.ok(parsed.ok);
    assert.equal(await registrationFailure(REGISTER_URL, parsed.request, NOW), undefined);
    assert.equal(
      await registrationFailure(REGISTER_URL, parsed.request, NOW + SESSION_SKEW + 1),
      "stale",
    );
    assert.equal(
      await registrationFailure("https://catalog.example/catalog/v1/keys", parsed.request, NOW),
      "work",
    );
    assert.equal(
      await checkRegistration(seed("register_request", "wrong_signature.json"), "wrong"),
      false,
    );
  });
});

describe("signed headers fuzz", () => {
  it("replays the seed corpus", async () => {
    for (const [name, text] of seeds("signed_headers")) {
      const { body, url, ...headers } = JSON.parse(text) as SignedSeed;
      const granted = await checkSigned(headers, bodyBytes(body), url ?? OFFER_URL, name);
      assert.equal(granted, name.startsWith("signed"), name);
    }
  });

  it("survives seeded mutations of each header and of the body", async () => {
    const corpus = seeds("signed_headers");
    let granted = 0;
    let parsed = 0;
    for (let s = 1; s <= 4000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const { body, url, ...headers } = JSON.parse(text) as SignedSeed;
      const field = choose(rand, ["key", "at", "signature", "body", "none"] as const);
      const changed = {
        key: headers.key,
        at: headers.at,
        signature: headers.signature,
        body,
      };
      if (field !== "none") changed[field] = mutate(rand, changed[field] ?? "", FRAGMENTS);
      if (parseSignedHeaders(changed).ok) parsed++;
      const sent = bodyBytes(changed.body);
      if (await checkSigned(changed, sent, url ?? OFFER_URL, `${name} seed ${s}`)) granted++;
    }
    assert.ok(granted > 0 && granted < parsed, `${granted} vouched of ${parsed} parsed`);
  });

  it("names why headers are refused and holds for one address", async () => {
    const { body, url, ...good } = JSON.parse(seed("signed_headers", "signed.json")) as SignedSeed;
    assert.equal(url, undefined);
    const reason = (headers: SignedHeaders): string => {
      const parsed = parseSignedHeaders(headers);
      return parsed.ok ? "ok" : parsed.reason;
    };
    assert.equal(reason(good), "ok");
    assert.equal(reason({ ...good, key: null }), "key");
    assert.equal(reason({ ...good, key: "short" }), "key");
    assert.equal(reason({ ...good, at: null }), "number");
    assert.equal(reason({ ...good, at: "1e9" }), "number");
    assert.equal(reason({ ...good, at: "9007199254740993" }), "number");
    assert.equal(reason({ ...good, signature: "+".repeat(86) }), "sig");
    const parsed = parseSignedHeaders(good);
    assert.ok(parsed.ok);
    const digest = createHash("sha256").update(body).digest();
    assert.equal(await signedFailure(OFFER_URL, parsed.request, digest, NOW), undefined);
    assert.equal(
      await signedFailure(OFFER_URL, parsed.request, digest, NOW - SESSION_SKEW - 1),
      "stale",
    );
    assert.equal(
      await signedFailure(`${OFFER_URL}/`, parsed.request, digest, NOW),
      "signature",
      "another address",
    );
  });
});
