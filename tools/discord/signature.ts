// Discord's signature on an interaction. Discord signs the timestamp header
// followed by the raw body with the application's Ed25519 key, and sends
// badly signed requests on purpose to check that they are refused.

/** The farthest a signed timestamp may be from now, in seconds. */
export const MAX_SKEW_SECONDS = 300;

/** What a request carries to prove it came from Discord. */
export interface SignatureHeaders {
  /** `X-Signature-Ed25519`: 64 bytes as hex, or null when absent. */
  readonly signature: string | null;
  /** `X-Signature-Timestamp`: Unix seconds, or null when absent. */
  readonly timestamp: string | null;
}

/**
 * Decodes hex of an exact length.
 *
 * @param text - Hex digits, either case.
 * @param bytes - Expected decoded length.
 * @returns The bytes, or undefined.
 */
export function decodeHex(text: string, bytes: number): Uint8Array | undefined {
  if (text.length !== bytes * 2 || !/^[0-9a-fA-F]*$/.test(text)) return undefined;
  const out = new Uint8Array(bytes);
  for (let i = 0; i < bytes; i++) out[i] = Number.parseInt(text.slice(i * 2, i * 2 + 2), 16);
  return out;
}

/**
 * Whether Discord signed this body recently.
 *
 * @param publicKey - The application's public key, 32 bytes as hex.
 * @param headers - The two signature headers.
 * @param body - The raw body, exactly as received.
 * @param now - Current time in Unix milliseconds.
 * @returns True only for a valid signature over a timestamp within
 *   {@link MAX_SKEW_SECONDS} of now.
 */
export async function isFromDiscord(
  publicKey: string,
  headers: SignatureHeaders,
  body: Uint8Array,
  now: number,
): Promise<boolean> {
  const { signature, timestamp } = headers;
  if (signature === null || timestamp === null || !/^[0-9]{1,12}$/.test(timestamp)) return false;
  if (Math.abs(now / 1000 - Number(timestamp)) > MAX_SKEW_SECONDS) return false;
  const key = decodeHex(publicKey, 32);
  const signed = decodeHex(signature, 64);
  if (key === undefined || signed === undefined) return false;
  const prefix = new TextEncoder().encode(timestamp);
  const message = new Uint8Array(prefix.length + body.length);
  message.set(prefix);
  message.set(body, prefix.length);
  const imported = await crypto.subtle.importKey("raw", key, "Ed25519", false, ["verify"]);
  return crypto.subtle.verify("Ed25519", imported, signed, message);
}
