// Sealing a relayed authorization code to the library that will pick it up.
//
// The library registers an ECDH P-384 public key (raw, uncompressed, 97
// bytes) with its pickup session. The relay seals the callback to it with a
// fresh ephemeral key: P-384 key agreement, HKDF-SHA256 over the shared secret (salt = ephemeral public
// key || recipient public key, info = SEAL_INFO) for an AES-256-GCM key, and
// a random 96-bit nonce. The sealed text is base64url of
// `ephemeral public key (97) || nonce (12) || ciphertext and tag`. So a
// stored session leaks nothing, and only the library holding the private
// key can read the code (it still needs its PKCE verifier to redeem it).

import { decodeBase64Url, encodeBase64Url } from "./requests.ts";

/** HKDF info string; names the format so another use of the key cannot collide. */
export const SEAL_INFO = "bookclerk-link v1 pickup";

/** Bytes of a raw, uncompressed P-384 public key. */
export const KEY_BYTES = 97;

/** The key-agreement algorithm both sides use. */
const ECDH = { name: "ECDH", namedCurve: "P-384" } as const;

/** Bytes of an AES-GCM nonce. */
const NONCE_BYTES = 12;

/** What a pickup delivers, before sealing. */
export type PickupMessage =
  | {
      /** The person approved. */
      readonly code: string;
      /** The issuer Hardcover named. */
      readonly iss: string;
    }
  | {
      /** The OAuth error Hardcover returned. */
      readonly error: string;
    };

/**
 * Derives the AES-GCM key both sides compute.
 *
 * @param privateKey - This side's P-384 private key.
 * @param peer - The other side's public key, raw.
 * @param salt - Ephemeral public key followed by the recipient's public key.
 * @param usage - "encrypt" or "decrypt".
 * @returns The AES-256-GCM key.
 */
async function aesKey(
  privateKey: CryptoKey,
  peer: Uint8Array,
  salt: Uint8Array,
  usage: "encrypt" | "decrypt",
): Promise<CryptoKey> {
  const peerKey = await crypto.subtle.importKey("raw", peer, ECDH, false, []);
  // The Workers types spell the peer key `$public` (a C++ keyword escape);
  // the runtime reads the standard `public` property, as Web Crypto names it.
  const algorithm = { name: "ECDH", public: peerKey };
  const shared = await crypto.subtle.deriveBits(
    algorithm as unknown as SubtleCryptoDeriveKeyAlgorithm,
    privateKey,
    384,
  );
  const hkdf = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt, info: new TextEncoder().encode(SEAL_INFO) },
    hkdf,
    { name: "AES-GCM", length: 256 },
    false,
    [usage],
  );
}

/**
 * Concatenates byte arrays.
 *
 * @param parts - Arrays in order.
 * @returns One array.
 */
function concat(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, part) => n + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/**
 * Seals a pickup message to a library's public key.
 *
 * @param recipient - The library's P-384 public key, raw, 97 bytes.
 * @param message - What to deliver.
 * @returns The sealed message as base64url.
 * @throws {Error} When the key is not 97 bytes or not a point on the curve.
 */
export async function seal(recipient: Uint8Array, message: PickupMessage): Promise<string> {
  if (recipient.length !== KEY_BYTES) throw new Error("pickup key must be 97 bytes");
  const ephemeral = (await crypto.subtle.generateKey(ECDH, true, ["deriveBits"])) as CryptoKeyPair;
  const ephemeralPublic = new Uint8Array(
    (await crypto.subtle.exportKey("raw", ephemeral.publicKey)) as ArrayBuffer,
  );
  const key = await aesKey(
    ephemeral.privateKey,
    recipient,
    concat(ephemeralPublic, recipient),
    "encrypt",
  );
  const nonce = crypto.getRandomValues(new Uint8Array(NONCE_BYTES));
  const plaintext = new TextEncoder().encode(JSON.stringify(message));
  const ciphertext = new Uint8Array(
    await crypto.subtle.encrypt({ name: "AES-GCM", iv: nonce }, key, plaintext),
  );
  return encodeBase64Url(concat(ephemeralPublic, nonce, ciphertext));
}

/**
 * Opens a sealed message: what a library does with its private key. The
 * relay never calls it; it is here so the format has one definition and
 * the tests can check the round trip.
 *
 * @param privateKey - The library's P-384 private key.
 * @param publicKey - The matching public key, raw (97 bytes).
 * @param sealed - The sealed message as base64url.
 * @returns The message, or undefined when it does not open.
 */
export async function open(
  privateKey: CryptoKey,
  publicKey: Uint8Array,
  sealed: string,
): Promise<PickupMessage | undefined> {
  const bytes = decodeBase64Url(sealed);
  if (bytes === undefined || bytes.length < KEY_BYTES + NONCE_BYTES + 16) return undefined;
  const ephemeralPublic = bytes.slice(0, KEY_BYTES);
  const nonce = bytes.slice(KEY_BYTES, KEY_BYTES + NONCE_BYTES);
  try {
    const key = await aesKey(
      privateKey,
      ephemeralPublic,
      concat(ephemeralPublic, publicKey),
      "decrypt",
    );
    const plaintext = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: nonce },
      key,
      bytes.slice(KEY_BYTES + NONCE_BYTES),
    );
    return JSON.parse(new TextDecoder().decode(plaintext)) as PickupMessage;
  } catch {
    return undefined;
  }
}
