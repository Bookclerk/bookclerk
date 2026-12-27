// Sign-in: how a catalog plugin gets an access token
// (docs/adr/global-catalog.md#sign-in).
//
// A plugin makes an Ed25519 key pair and posts
//
//     {"v": 1, "key": "<public key>", "at": 1796800000, "nonce": 81234, "sig": "<signature>"}
//
// The signature covers one text (sessionText) that names the address the
// request is sent to, the key, the time and the nonce, and the SHA-256 of
// that same text must start with SESSION_WORK_BITS zero bits, so a token
// costs its asker about a second of hashing. The answer is an hour's token
// for the key. Nothing is stored: the same body sent again within the
// window only gets a token for the key that signed it.
//
// The body is untrusted input: parseSessionRequest turns it sans-IO into a
// validated SessionRequest or a reason, and session.fuzz.test.ts replays
// and mutates its seed corpus against an independent check.

/** Longest body accepted, in characters; a real one is about 230. */
export const MAX_SESSION_BODY = 1024;

/** Seconds a token from the sign-in route lasts. */
export const SESSION_SECONDS = 3600;

/** Seconds a request's time may differ from the Worker's, either way. */
export const SESSION_SKEW = 300;

/** Leading zero bits the request's hash needs: about 260,000 tries. */
export const SESSION_WORK_BITS = 18;

/** Bytes of an Ed25519 public key. */
export const PUBLIC_KEY_BYTES = 32;

/** Bytes of an Ed25519 signature. */
export const SIGNATURE_BYTES = 64;

/** A validated sign-in body. Its proof and signature are not checked yet. */
export interface SessionRequest {
  /** The plugin's public key as sent: 43 base64url characters. */
  readonly key: string;
  /** The key's 32 bytes. */
  readonly publicKey: Uint8Array<ArrayBuffer>;
  /** When the plugin signed, whole seconds since the Unix epoch. */
  readonly at: number;
  /** The number that gives the text's hash its zero bits. */
  readonly nonce: number;
  /** The signature's 64 bytes. */
  readonly signature: Uint8Array<ArrayBuffer>;
}

/** Why a body was refused. */
export type SessionRefusal = "too_long" | "json" | "shape" | "version" | "key" | "number" | "sig";

/** The outcome of parsing a body. */
export type SessionParse =
  | { readonly ok: true; readonly request: SessionRequest }
  | { readonly ok: false; readonly reason: SessionRefusal };

/** Why a well-formed request earns no token. */
export type SessionFailure = "stale" | "work" | "signature";

/**
 * Decodes base64url without padding, in its one canonical spelling.
 *
 * @param value - Untrusted JSON value.
 * @param length - Bytes it must hold.
 * @returns The bytes, or undefined when the value is anything else,
 *   including a spelling whose unused last bits are set.
 */
export function fixedBytes(value: unknown, length: number): Uint8Array<ArrayBuffer> | undefined {
  if (typeof value !== "string" || value.length !== Math.ceil((length * 4) / 3)) return undefined;
  if (!/^[A-Za-z0-9_-]+$/.test(value)) return undefined;
  const bytes = Uint8Array.from(atob(value.replaceAll("-", "+").replaceAll("_", "/")), (c) =>
    c.charCodeAt(0),
  );
  return base64Url(bytes) === value ? bytes : undefined;
}

/**
 * Bytes as base64url without padding.
 *
 * @param bytes - The bytes.
 * @returns The text.
 */
export function base64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

/**
 * Whether a value is a whole number from 0 to 2^53 - 1.
 *
 * @param value - Untrusted JSON value.
 * @returns True for such a number; negative zero is not one.
 */
export function isCount(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0 && !Object.is(value, -0);
}

/**
 * Parses a sign-in body.
 *
 * @param body - The request body as text.
 * @returns The request, or why it was refused.
 */
export function parseSessionRequest(body: string): SessionParse {
  if (body.length > MAX_SESSION_BODY) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value))
    return { ok: false, reason: "shape" };
  const fields = value as Record<string, unknown>;
  const names = ["v", "key", "at", "nonce", "sig"];
  if (Object.keys(fields).length !== names.length || !names.every((n) => Object.hasOwn(fields, n)))
    return { ok: false, reason: "shape" };
  if (fields["v"] !== 1) return { ok: false, reason: "version" };
  const key = fields["key"];
  const publicKey = fixedBytes(key, PUBLIC_KEY_BYTES);
  if (typeof key !== "string" || publicKey === undefined) return { ok: false, reason: "key" };
  const { at, nonce } = fields;
  if (!isCount(at) || !isCount(nonce)) return { ok: false, reason: "number" };
  const signature = fixedBytes(fields["sig"], SIGNATURE_BYTES);
  if (signature === undefined) return { ok: false, reason: "sig" };
  return { ok: true, request: { key, publicKey, at, nonce, signature } };
}

/**
 * The text a plugin hashes and signs. It names the address the request is
 * sent to, so a signature made for one catalog is worth nothing to another.
 *
 * @param url - The sign-in route's address, without query or fragment.
 * @param request - The request's key, time and nonce.
 * @returns The text.
 */
export function sessionText(
  url: string,
  request: Pick<SessionRequest, "key" | "at" | "nonce">,
): string {
  return `bookclerk-catalog-session:v1:${url}:${request.key}:${request.at}:${request.nonce}`;
}

/**
 * Leading zero bits of a byte string.
 *
 * @param bytes - The bytes.
 * @returns How many bits before the first one bit.
 */
export function leadingZeroBits(bytes: Uint8Array): number {
  let bits = 0;
  for (const byte of bytes) {
    if (byte !== 0) return bits + Math.clz32(byte) - 24;
    bits += 8;
  }
  return bits;
}

/**
 * Whether an Ed25519 signature over a text is the key's.
 *
 * @param publicKey - The 32 public key bytes.
 * @param signature - The 64 signature bytes.
 * @param text - The signed bytes.
 * @returns True for a valid signature; false also for 32 bytes that are
 *   not a point on the curve.
 */
export async function signedBy(
  publicKey: Uint8Array<ArrayBuffer>,
  signature: Uint8Array<ArrayBuffer>,
  text: Uint8Array<ArrayBuffer>,
): Promise<boolean> {
  try {
    const key = await crypto.subtle.importKey("raw", publicKey, { name: "Ed25519" }, false, [
      "verify",
    ]);
    return await crypto.subtle.verify({ name: "Ed25519" }, key, signature, text);
  } catch {
    return false;
  }
}

/**
 * Checks the time, work and signature of a request whose text is already
 * built, cheapest first. Sign-in and key registration (contributor.ts)
 * share it and differ in their text and in how much work they ask.
 *
 * @param text - The text the request hashed and signed.
 * @param request - The parsed request.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @param bits - Leading zero bits the text's SHA-256 needs.
 * @returns Why it is refused, or undefined when it passes.
 */
export async function proofFailure(
  text: string,
  request: SessionRequest,
  now: number,
  bits: number,
): Promise<SessionFailure | undefined> {
  if (Math.abs(now - request.at) > SESSION_SKEW) return "stale";
  const bytes = new TextEncoder().encode(text);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  if (leadingZeroBits(digest) < bits) return "work";
  return (await signedBy(request.publicKey, request.signature, bytes)) ? undefined : "signature";
}

/**
 * Checks a sign-in's time, work and signature, cheapest first.
 *
 * @param url - The address the request was sent to, without query or fragment.
 * @param request - The parsed request.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns Why it earns no token, or undefined when it does.
 */
export function sessionFailure(
  url: string,
  request: SessionRequest,
  now: number,
): Promise<SessionFailure | undefined> {
  return proofFailure(sessionText(url, request), request, now, SESSION_WORK_BITS);
}

/**
 * The key id a plugin's tokens carry: SHA-256 of its public key. The key
 * itself never shows in a token, and later standing attaches to this id.
 *
 * @param publicKey - The 32 public key bytes.
 * @returns 43 base64url characters.
 */
export async function sessionKeyId(publicKey: Uint8Array<ArrayBuffer>): Promise<string> {
  return base64Url(new Uint8Array(await crypto.subtle.digest("SHA-256", publicKey)));
}
