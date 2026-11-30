/**
 * Digests the destination needs: SHA-256 for object checksums, request
 * signatures and the S3 secret derived from a minted token, HMAC-SHA256 for
 * the signing key, and a streaming SHA-256 over an upload's parts.
 *
 * One-shot digests use Web Crypto. The streaming digest uses workerd's
 * `crypto.DigestStream`, so a large upload is hashed as it is read rather
 * than held in memory.
 *
 * The R2 and S3 guests carry byte-identical copies of this module; the S3
 * guest's tests check that they stay so.
 */

/** Lower-case hex digits. */
const HEX_DIGITS = "0123456789abcdef";

/** Shared encoder for text input. */
const ENCODER = new TextEncoder();

/**
 * Lower-case hex of `bytes`.
 *
 * @param bytes - Any bytes.
 * @returns Two hex digits per byte.
 */
export function hex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) {
    out += HEX_DIGITS.charAt(byte >> 4) + HEX_DIGITS.charAt(byte & 15);
  }
  return out;
}

/**
 * The 64-bit FNV-1a hash of `text`'s UTF-8 bytes, for naming state by a
 * bounded key. Not a cryptographic digest: callers use it only where the
 * inputs are their own configuration.
 *
 * @param text - Any text.
 * @returns 16 lower-case hex digits.
 */
export function fnv1a64Hex(text: string): string {
  const prime = 0x100000001b3n;
  const mask = 0xffffffffffffffffn;
  let hash = 0xcbf29ce484222325n;
  for (const byte of ENCODER.encode(text)) {
    hash = ((hash ^ BigInt(byte)) * prime) & mask;
  }
  return hash.toString(16).padStart(16, "0");
}

/**
 * Reads 64 hex digits (either case, surrounding spaces ignored) as a
 * SHA-256 digest.
 *
 * @param text - The hex text.
 * @returns The 32 digest bytes, or `null` when `text` is not one.
 */
export function parseSha256Hex(text: string): Uint8Array | null {
  const trimmed = text.trim();
  if (!/^[0-9a-fA-F]{64}$/.test(trimmed)) return null;
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = Number.parseInt(trimmed.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

/**
 * The input as a fresh `ArrayBuffer`-backed view Web Crypto accepts.
 *
 * @param input - Text (hashed as UTF-8) or bytes.
 * @returns The bytes.
 */
function bytesOf(input: string | Uint8Array): Uint8Array<ArrayBuffer> {
  if (typeof input === "string") return ENCODER.encode(input);
  const copy = new Uint8Array(input.length);
  copy.set(input);
  return copy;
}

/**
 * SHA-256 of `input`, as lower-case hex.
 *
 * @param input - Text (hashed as UTF-8) or bytes.
 * @returns 64 hex digits.
 */
export async function sha256Hex(input: string | Uint8Array): Promise<string> {
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytesOf(input))));
}

/**
 * HMAC-SHA256 of `message` under `key`.
 *
 * @param key - The key bytes.
 * @param message - Text (signed as UTF-8).
 * @returns The 32 MAC bytes.
 */
export async function hmacSha256(key: Uint8Array, message: string): Promise<Uint8Array> {
  const imported = await crypto.subtle.importKey(
    "raw",
    bytesOf(key),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  return new Uint8Array(await crypto.subtle.sign("HMAC", imported, bytesOf(message)));
}

/** The part of workerd's `crypto.DigestStream` this module uses. */
interface DigestStreamLike extends WritableStream<Uint8Array> {
  /** Resolves with the digest once the stream is closed. */
  readonly digest: Promise<ArrayBuffer>;
}

/** Constructor of {@link DigestStreamLike}. */
type DigestStreamConstructor = new (algorithm: string) => DigestStreamLike;

/**
 * An incremental SHA-256 over bytes fed in order.
 *
 * @throws {Error} From the constructor when the runtime has no
 *   `crypto.DigestStream`.
 */
export class Sha256Stream {
  /** The digest stream's writer. */
  readonly #writer: WritableStreamDefaultWriter<Uint8Array>;
  /** The digest, once the stream closes. */
  readonly #digest: Promise<ArrayBuffer>;

  /** Opens a digest. */
  constructor() {
    const Digest = (crypto as unknown as { DigestStream?: DigestStreamConstructor }).DigestStream;
    if (Digest === undefined) throw new Error("crypto.DigestStream is not available");
    const stream = new Digest("SHA-256");
    this.#writer = stream.getWriter();
    this.#digest = stream.digest;
  }

  /**
   * Feeds the next bytes.
   *
   * @param bytes - The bytes, in order.
   * @returns Resolves once they are taken.
   */
  async update(bytes: Uint8Array): Promise<void> {
    if (bytes.length > 0) await this.#writer.write(bytes);
  }

  /**
   * Ends the input.
   *
   * @returns The digest, as lower-case hex.
   */
  async finish(): Promise<string> {
    await this.#writer.close();
    return hex(new Uint8Array(await this.#digest));
  }
}
