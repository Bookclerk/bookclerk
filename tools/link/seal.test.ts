// Sealing: a sealed pickup message opens only with the library's key.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { encodeBase64Url } from "./requests.ts";
import { KEY_BYTES, open, seal } from "./seal.ts";

/**
 * A fresh P-384 key pair with its raw public key.
 *
 * @returns The pair and the raw public key.
 */
async function keyPair(): Promise<{ privateKey: CryptoKey; publicKey: Uint8Array }> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-384" }, true, [
    "deriveBits",
  ])) as CryptoKeyPair;
  const raw = new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer);
  return { privateKey: pair.privateKey, publicKey: raw };
}

describe("seal", () => {
  it("round-trips a code and an error", async () => {
    const library = await keyPair();
    assert.equal(library.publicKey.length, KEY_BYTES);
    const sealed = await seal(library.publicKey, {
      code: "hc_ac_x",
      iss: "https://api.hardcover.app",
    });
    assert.deepEqual(await open(library.privateKey, library.publicKey, sealed), {
      code: "hc_ac_x",
      iss: "https://api.hardcover.app",
    });
    const denied = await seal(library.publicKey, { error: "access_denied" });
    assert.deepEqual(await open(library.privateKey, library.publicKey, denied), {
      error: "access_denied",
    });
  });

  it("uses a fresh key and nonce every time", async () => {
    const library = await keyPair();
    const a = await seal(library.publicKey, { code: "c", iss: "i" });
    const b = await seal(library.publicKey, { code: "c", iss: "i" });
    assert.notEqual(a, b);
  });

  it("does not open with another key or after tampering", async () => {
    const library = await keyPair();
    const other = await keyPair();
    const sealed = await seal(library.publicKey, { code: "c", iss: "i" });
    assert.equal(await open(other.privateKey, other.publicKey, sealed), undefined);
    const flipped = sealed.slice(0, -2) + (sealed.endsWith("AA") ? "BA" : "AA");
    assert.equal(await open(library.privateKey, library.publicKey, flipped), undefined);
    assert.equal(await open(library.privateKey, library.publicKey, "short"), undefined);
    assert.equal(await open(library.privateKey, library.publicKey, "!!"), undefined);
  });

  it("refuses a key of the wrong size or off the curve", async () => {
    await assert.rejects(seal(new Uint8Array(32), { code: "c", iss: "i" }), /97 bytes/);
    const offCurve = new Uint8Array(KEY_BYTES);
    offCurve[0] = 4;
    await assert.rejects(seal(offCurve, { code: "c", iss: "i" }));
    assert.equal(encodeBase64Url(new Uint8Array([251, 255])), "-_8");
  });
});
