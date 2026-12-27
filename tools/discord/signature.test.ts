// Discord's signature: only its own, recent, over exactly these bytes.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { decodeHex, isFromDiscord, MAX_SKEW_SECONDS } from "./signature.ts";
import { PUBLIC_KEY, sign } from "./test-support/bot.ts";

/** The moment the tests sign at. */
const NOW = 1_798_300_000_000;

/** A body. */
const BODY = '{"type":1}';

/**
 * Checks a request.
 *
 * @param headers - Its signature headers.
 * @param body - Its body.
 * @param now - The clock.
 * @param key - The public key.
 * @returns The verdict.
 */
function check(
  headers: Record<string, string>,
  body = BODY,
  now = NOW,
  key = PUBLIC_KEY,
): Promise<boolean> {
  return isFromDiscord(
    key,
    {
      signature: headers["X-Signature-Ed25519"] ?? null,
      timestamp: headers["X-Signature-Timestamp"] ?? null,
    },
    new TextEncoder().encode(body),
    now,
  );
}

describe("isFromDiscord", () => {
  it("accepts Discord's signature and nothing else", async () => {
    const headers = await sign(BODY, String(NOW / 1000));
    assert.equal(await check(headers), true);
    assert.equal(await check(headers, BODY + " "), false);
    assert.equal(await check(headers, BODY, NOW, "00".repeat(32)), false);
    assert.equal(await check(headers, BODY, NOW, "short"), false);
    const later = { ...headers, "X-Signature-Timestamp": String(NOW / 1000 + 1) };
    assert.equal(await check(later), false);
    const flipped = headers["X-Signature-Ed25519"]?.replace(/^./, (c) => (c === "0" ? "1" : "0"));
    assert.equal(await check({ ...headers, "X-Signature-Ed25519": flipped ?? "" }), false);
  });

  it("refuses missing and malformed headers", async () => {
    const headers = await sign(BODY, String(NOW / 1000));
    assert.equal(await check({}), false);
    assert.equal(await check({ ...headers, "X-Signature-Ed25519": "zz" }), false);
    assert.equal(await check({ ...headers, "X-Signature-Timestamp": "1e9" }), false);
    assert.equal(await check({ ...headers, "X-Signature-Timestamp": "" }), false);
  });

  it("refuses an old or future timestamp, though the signature is good", async () => {
    const headers = await sign(BODY, String(NOW / 1000));
    const skew = MAX_SKEW_SECONDS * 1000;
    assert.equal(await check(headers, BODY, NOW + skew), true);
    assert.equal(await check(headers, BODY, NOW + skew + 1000), false);
    assert.equal(await check(headers, BODY, NOW - skew - 1000), false);
  });

  it("decodes hex of one length", () => {
    assert.deepEqual(decodeHex("00fF", 2), new Uint8Array([0, 255]));
    assert.equal(decodeHex("00f", 2), undefined);
    assert.equal(decodeHex("00fg", 2), undefined);
  });
});
