// Access tokens: seed corpus replay and seeded mutation fuzzing.
//
// The Authorization header is untrusted input (fuzzing ADR decision 6).
// Every header verifyToken accepts must carry an HMAC-SHA256 that an
// independent computation over its signed part reproduces, and a payload
// whose JSON holds exactly the fields returned. The seeds were signed
// outside this code (node:crypto) with FUZZ_SECRET.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { importSecret, signToken, verifyToken, type AccessToken } from "./access.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** The secret the seed tokens were signed with. */
const FUZZ_SECRET = "fuzz-secret-".padEnd(40, "x");

/** A time before every seed's expiry. */
const NOW = 1_796_800_000;

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  ".",
  "Bearer ",
  "bearer ",
  "B",
  "b",
  "v1",
  "v2",
  "=",
  "-",
  "_",
  "A",
  "eyJ",
  "%",
  " ",
];

/**
 * Decodes base64url, independently of access.ts.
 *
 * @param text - The text.
 * @returns The bytes.
 */
function decode(text: string): Uint8Array {
  const padded = text.replaceAll("-", "+").replaceAll("_", "/");
  const binary = atob(padded + "=".repeat((4 - (padded.length % 4)) % 4));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

/**
 * Checks one header against the independent oracle.
 *
 * @param header - The header.
 * @param label - Name for failure messages.
 * @returns The verified token, if any.
 */
async function check(header: string, label: string): Promise<AccessToken | undefined> {
  const secret = await importSecret(FUZZ_SECRET);
  const token = await verifyToken(secret, header, NOW);
  if (token === undefined) return undefined;
  assert.equal(header.slice(0, 7).toLowerCase(), "bearer ", `${label}: scheme`);
  const [version, payload, mac] = header.slice("Bearer ".length).split(".") as [
    string,
    string,
    string,
  ];
  const raw = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(FUZZ_SECRET),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const expected = new Uint8Array(
    await crypto.subtle.sign("HMAC", raw, new TextEncoder().encode(`${version}.${payload}`)),
  );
  assert.deepEqual(decode(mac), expected, `${label}: MAC reproduces`);
  const fields = JSON.parse(new TextDecoder().decode(decode(payload))) as Record<string, unknown>;
  assert.deepEqual(fields, { k: token.key, t: token.tier, e: token.expires }, `${label}: payload`);
  assert.ok(token.expires > NOW, `${label}: not expired`);
  return token;
}

describe("verifyToken fuzz", () => {
  it("replays the seed corpus", async () => {
    for (const [name, text] of seeds("access_token")) {
      assert.ok((await check(text.trim(), name)) !== undefined, `${name} is accepted`);
    }
  });

  it("refuses expired, wrongly signed and oversized tokens", async () => {
    const secret = await importSecret(FUZZ_SECRET);
    const other = await importSecret("o".repeat(40));
    const token = { key: "plugin-1", tier: "basic", expires: NOW + 10 } as const;
    assert.ok(
      (await verifyToken(secret, `Bearer ${await signToken(secret, token)}`, NOW)) !== undefined,
    );
    assert.equal(
      await verifyToken(secret, `Bearer ${await signToken(secret, token)}`, NOW + 10),
      undefined,
    );
    assert.equal(
      await verifyToken(secret, `Bearer ${await signToken(other, token)}`, NOW),
      undefined,
    );
    assert.equal(await verifyToken(secret, null, NOW), undefined);
    assert.equal(await verifyToken(secret, `Bearer ${"a".repeat(600)}`, NOW), undefined);
    await assert.rejects(signToken(secret, { ...token, key: "bad key" }), RangeError);
    await assert.rejects(signToken(secret, { ...token, expires: -1 }), RangeError);
    await assert.rejects(importSecret("short"), RangeError);
  });

  it("survives seeded mutations", async () => {
    const corpus = seeds("access_token");
    let accepted = 0;
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      if ((await check(mutate(rand, text.trim(), FRAGMENTS), `${name} seed ${s}`)) !== undefined)
        accepted++;
    }
    // A mutation can only survive by leaving the signed text intact.
    assert.ok(accepted < 3000);
  });
});
