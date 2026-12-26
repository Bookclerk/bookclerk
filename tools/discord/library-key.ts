// How a library proves itself to a Worker it dials out to. Nothing here is
// about Discord: another Worker that libraries connect to can use the same
// ids, secrets and checks.
//
// The library makes its own 32-byte secret and registers only the secret's
// SHA-256. The Worker answers with a random library id. From then on the
// library signs in with `Authorization: Bearer <id>.<secret>`, and the
// Worker compares hashes, so what the Worker stores cannot sign anyone in.
//
// The parsers are sans-IO (strings in, typed values out), so the fuzz tests
// drive the same code the Worker runs.

/** Bytes of a library id. */
export const LIBRARY_ID_BYTES = 16;

/** Bytes of a library's secret, and of its SHA-256. */
export const SECRET_BYTES = 32;

/** Longest library name accepted, in UTF-16 code units. */
export const MAX_LIBRARY_NAME = 80;

/** Largest registration body accepted, in bytes. */
export const MAX_REGISTRATION = 1024;

/** Base64url without padding, as RFC 4648 section 5 spells it. */
const BASE64URL = /^[A-Za-z0-9_-]*$/;

/** Control characters, line separators and bidirectional overrides. */
const UNPRINTABLE = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Cs}]/u;

/** A parse result: the value, or the reason it was refused. */
export type Parsed<T, R extends string> =
  | {
      /** Accepted. */
      readonly ok: true;
      /** The parsed value. */
      readonly value: T;
    }
  | {
      /** Refused. */
      readonly ok: false;
      /** Why, as a short machine-readable word. */
      readonly reason: R;
    };

/** A library's registration. */
export interface Registration {
  /** The name people see, one printable line. */
  readonly name: string;
  /** SHA-256 of the library's secret, base64url. */
  readonly secretHash: string;
}

/** Why a registration was refused. */
export type RegistrationRefusal = "json" | "shape" | "name" | "secret_hash";

/** What a library presents to sign in. */
export interface Credential {
  /** The library id. */
  readonly id: string;
  /** The library's secret, base64url. Never stored or logged. */
  readonly secret: string;
}

/**
 * Encodes bytes as unpadded base64url.
 *
 * @param bytes - Bytes.
 * @returns Base64url text.
 */
export function encodeBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

/**
 * Whether text is canonical, unpadded base64url of exactly `bytes` bytes
 * (the unused low bits of the last character are zero).
 *
 * @param text - Candidate.
 * @param bytes - Expected decoded length.
 * @returns True for the canonical encoding of that many bytes.
 */
export function isBase64Url(text: string, bytes: number): boolean {
  if (text.length !== Math.ceil((bytes * 4) / 3) || !BASE64URL.test(text)) return false;
  const standard = text.replaceAll("-", "+").replaceAll("_", "/");
  const binary = atob(standard + "=".repeat((4 - (standard.length % 4)) % 4));
  return encodeBase64Url(Uint8Array.from(binary, (ch) => ch.charCodeAt(0))) === text;
}

/**
 * Whether text is a library id.
 *
 * @param text - Candidate.
 * @returns True for 16 bytes of canonical base64url.
 */
export function isLibraryId(text: string): boolean {
  return isBase64Url(text, LIBRARY_ID_BYTES);
}

/**
 * Whether a value is a plain JSON object (not an array or null).
 *
 * @param value - Parsed JSON.
 * @returns True for an object.
 */
export function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Checks a library's name: one line, trimmed, printable, no overrides that
 * could reorder the text around it.
 *
 * @param value - Candidate.
 * @returns The name, or undefined.
 */
export function parseLibraryName(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > MAX_LIBRARY_NAME) return undefined;
  if (value === "" || value !== value.trim() || UNPRINTABLE.test(value)) return undefined;
  return value;
}

/**
 * Parses a registration body.
 *
 * @param body - The JSON text, at most {@link MAX_REGISTRATION} bytes.
 * @returns The registration, or why it was refused.
 */
export function parseRegistration(body: string): Parsed<Registration, RegistrationRefusal> {
  let json: unknown;
  try {
    json = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (!isObject(json)) return { ok: false, reason: "shape" };
  if (Object.keys(json).some((key) => key !== "name" && key !== "secretHash"))
    return { ok: false, reason: "shape" };
  const name = parseLibraryName(json["name"]);
  if (name === undefined) return { ok: false, reason: "name" };
  const secretHash = json["secretHash"];
  if (typeof secretHash !== "string" || !isBase64Url(secretHash, SECRET_BYTES))
    return { ok: false, reason: "secret_hash" };
  return { ok: true, value: { name, secretHash } };
}

/**
 * Parses the `Authorization` header a library signs in with.
 *
 * @param header - The header's value, or null when absent.
 * @returns The id and secret, or undefined.
 */
export function parseCredential(header: string | null): Credential | undefined {
  if (header === null || !header.startsWith("Bearer ")) return undefined;
  const [id, secret, rest] = header.slice("Bearer ".length).split(".");
  if (id === undefined || secret === undefined || rest !== undefined) return undefined;
  if (!isLibraryId(id) || !isBase64Url(secret, SECRET_BYTES)) return undefined;
  return { id, secret };
}

/**
 * SHA-256 of a string's UTF-8 bytes, as base64url. A library hashes the
 * base64url text of its secret, not the decoded bytes.
 *
 * @param text - Input.
 * @returns The digest.
 */
export async function sha256(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return encodeBase64Url(new Uint8Array(digest));
}

/**
 * Whether a presented secret is the registered one.
 *
 * @param secret - The presented secret, base64url.
 * @param secretHash - The stored hash, base64url.
 * @returns True when the hashes are equal, in constant time.
 */
export async function secretMatches(secret: string, secretHash: string): Promise<boolean> {
  const encoder = new TextEncoder();
  const presented = encoder.encode(await sha256(secret));
  const stored = encoder.encode(secretHash);
  return presented.length === stored.length && crypto.subtle.timingSafeEqual(presented, stored);
}

/**
 * A new random library id.
 *
 * @returns The id.
 */
export function newLibraryId(): string {
  return encodeBase64Url(crypto.getRandomValues(new Uint8Array(LIBRARY_ID_BYTES)));
}
