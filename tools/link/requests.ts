// Parsers for everything the relay reads from the network: a library's
// session registration, Hardcover's callback query, a library's pickup
// request with the finish code a person typed there, the pickup secret,
// and session ids in paths. They are sans-IO (strings in, typed values
// out) so the fuzz tests drive the same code the Worker runs.

/** Largest registration body accepted, in UTF-16 code units. */
export const MAX_REGISTRATION = 4096;

/** Largest callback query string accepted, in characters. */
export const MAX_CALLBACK_QUERY = 4096;

/** Largest authorization code or error text relayed, in characters. */
export const MAX_CODE = 1024;

/** Largest pickup request body accepted, in UTF-16 code units. */
export const MAX_PICKUP_REQUEST = 256;

/**
 * Letters of a finish code: consonants only, so a code spells no word and
 * has no letter a person reads as a digit (RFC 8628 section 6.1).
 */
export const FINISH_CODE_ALPHABET = "BCDFGHJKLMNPQRSTVWXZ";

/** Letters in a finish code: 8 of 20, about 34 bits. */
export const FINISH_CODE_LENGTH = 8;

/** Bytes of a pickup key: a raw uncompressed P-384 point (0x04 || x || y). */
export const PICKUP_KEY_BYTES = 97;

/** The one provider this relay serves today. */
export type Provider = "hardcover";

/** Scopes a Hardcover sign-in may ask for: the app's registered ceiling. */
export const HARDCOVER_SCOPES: readonly string[] = [
  "openid",
  "offline_access",
  "read:catalog",
  "read:library",
  "read:me",
  "write:library",
  "write:reviews",
];

/** A validated session registration. */
export interface Registration {
  /** Which provider the sign-in is for. */
  readonly provider: Provider;
  /** The PKCE S256 challenge: 43 base64url characters (32 bytes). */
  readonly challenge: string;
  /** Requested scopes, each from {@link HARDCOVER_SCOPES}, distinct, in the order given. */
  readonly scopes: readonly string[];
  /**
   * The ECDH P-384 public key the code is sealed to, raw uncompressed (97
   * bytes). Only the library holds the private half.
   */
  readonly pickupKey: Uint8Array;
}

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

/** Why a registration was refused. */
export type RegistrationRefusal =
  "too_long" | "json" | "shape" | "provider" | "challenge" | "scopes" | "pickup_key";

/** Base64url without padding, as RFC 7636 and RFC 4648 section 5 spell it. */
const BASE64URL = /^[A-Za-z0-9_-]*$/;

/**
 * Whether a string is base64url text of exactly `bytes` bytes, unpadded and
 * canonical (the unused low bits of the last character are zero).
 *
 * @param text - Candidate.
 * @param bytes - Expected decoded length.
 * @returns True for a canonical encoding of that many bytes.
 */
export function isBase64Url(text: string, bytes: number): boolean {
  if (text.length !== Math.ceil((bytes * 4) / 3) || !BASE64URL.test(text)) return false;
  const decoded = decodeBase64Url(text);
  return decoded !== undefined && decoded.length === bytes && encodeBase64Url(decoded) === text;
}

/**
 * Decodes unpadded base64url.
 *
 * @param text - Base64url text.
 * @returns The bytes, or undefined when the text is not base64url.
 */
export function decodeBase64Url(text: string): Uint8Array | undefined {
  if (!BASE64URL.test(text) || text.length % 4 === 1) return undefined;
  const standard = text.replaceAll("-", "+").replaceAll("_", "/");
  const padded = standard + "=".repeat((4 - (standard.length % 4)) % 4);
  // The alphabet and length checks above leave nothing atob refuses.
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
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
 * Whether a value is a plain JSON object (not an array or null).
 *
 * @param value - Parsed JSON.
 * @returns True for an object.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return Object.prototype.toString.call(value) === "[object Object]";
}

/**
 * Whether an object has exactly the given keys.
 *
 * @param value - The object.
 * @param keys - The keys, sorted.
 * @returns True when no key is missing and none is extra.
 */
function hasExactKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  const own = Object.keys(value).sort();
  return own.length === keys.length && own.every((key, i) => key === keys[i]);
}

/**
 * Parses a library's session registration.
 *
 * The body is a JSON object with exactly these keys: `provider`
 * (`"hardcover"`), `challenge` (the PKCE S256 challenge), `scopes` (one to
 * seven distinct allowed scopes) and `pickupKey` (a raw uncompressed P-384
 * public key, 97 bytes, base64url).
 *
 * @param body - The request body.
 * @returns The registration, or why it was refused.
 */
export function parseRegistration(body: string): Parsed<Registration, RegistrationRefusal> {
  if (body.length > MAX_REGISTRATION) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (!isObject(value)) return { ok: false, reason: "shape" };
  if (!hasExactKeys(value, ["challenge", "pickupKey", "provider", "scopes"]))
    return { ok: false, reason: "shape" };
  if (value["provider"] !== "hardcover") return { ok: false, reason: "provider" };
  const challenge = value["challenge"];
  if (typeof challenge !== "string" || !isBase64Url(challenge, 32))
    return { ok: false, reason: "challenge" };
  const scopes = value["scopes"];
  if (!Array.isArray(scopes) || scopes.length === 0 || scopes.length > HARDCOVER_SCOPES.length)
    return { ok: false, reason: "scopes" };
  const seen = new Set<string>();
  for (const scope of scopes) {
    if (typeof scope !== "string" || !HARDCOVER_SCOPES.includes(scope) || seen.has(scope))
      return { ok: false, reason: "scopes" };
    seen.add(scope);
  }
  const pickupKey = value["pickupKey"];
  const key =
    typeof pickupKey === "string" && isBase64Url(pickupKey, PICKUP_KEY_BYTES)
      ? decodeBase64Url(pickupKey)
      : undefined;
  if (key === undefined || key[0] !== 4) return { ok: false, reason: "pickup_key" };
  return {
    ok: true,
    value: { provider: "hardcover", challenge, scopes: [...seen], pickupKey: key },
  };
}

/** Why a pickup request was refused. */
export type PickupRefusal = "too_long" | "json" | "shape" | "code";

/**
 * Parses a library's pickup request: a JSON object whose one key, `code`,
 * is the finish code the person typed into the library, as
 * {@link FINISH_CODE_LENGTH} letters of {@link FINISH_CODE_ALPHABET}. The
 * library drops the hyphen and upper-cases what was typed.
 *
 * @param body - The request body.
 * @returns The finish code, or why the request was refused.
 */
export function parsePickupRequest(body: string): Parsed<string, PickupRefusal> {
  if (body.length > MAX_PICKUP_REQUEST) return { ok: false, reason: "too_long" };
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return { ok: false, reason: "json" };
  }
  if (!isObject(value) || !hasExactKeys(value, ["code"])) return { ok: false, reason: "shape" };
  const code = value["code"];
  if (
    typeof code !== "string" ||
    code.length !== FINISH_CODE_LENGTH ||
    [...code].some((letter) => !FINISH_CODE_ALPHABET.includes(letter))
  )
    return { ok: false, reason: "code" };
  return { ok: true, value: code };
}

/** What Hardcover sent back to the relay's redirect URI. */
export type Callback =
  | {
      /** The person approved. */
      readonly kind: "code";
      /** The authorization code. */
      readonly code: string;
      /** The state, which is the session id. */
      readonly state: string;
      /** The issuer Hardcover named (RFC 9207). */
      readonly iss: string;
    }
  | {
      /** The person denied, or Hardcover refused the request. */
      readonly kind: "error";
      /** The OAuth error code. */
      readonly error: string;
      /** The state, which is the session id. */
      readonly state: string;
    };

/** Why a callback was refused. */
export type CallbackRefusal = "too_long" | "shape" | "state";

/** Characters RFC 6749 allows in `code` and `error` (VSCHAR, %x20-7E). */
const VSCHAR = /^[\x20-\x7e]+$/;

/**
 * Parses the query string of Hardcover's callback.
 *
 * A success carries exactly `code`, `state` and `iss`; a failure carries
 * `error` and `state`, and may carry `error_description`, `error_uri` and
 * `iss`. Each key appears once; values are printable ASCII.
 *
 * @param search - The query string, with or without its leading `?`.
 * @returns The callback, or why it was refused.
 */
export function parseCallback(search: string): Parsed<Callback, CallbackRefusal> {
  if (search.length > MAX_CALLBACK_QUERY) return { ok: false, reason: "too_long" };
  // URLSearchParams drops one leading "?" itself.
  const params = new URLSearchParams(search);
  const values = new Map<string, string>();
  for (const [key, value] of params) {
    if (values.has(key)) return { ok: false, reason: "shape" };
    values.set(key, value);
  }
  const state = values.get("state");
  if (state === undefined || !isSessionId(state)) return { ok: false, reason: "state" };
  const printable = (value: string | undefined): value is string =>
    value !== undefined && value.length <= MAX_CODE && VSCHAR.test(value);
  if (values.has("error")) {
    const allowed = new Set(["error", "error_description", "error_uri", "iss", "state"]);
    const error = values.get("error");
    if ([...values.keys()].some((key) => !allowed.has(key)) || !printable(error))
      return { ok: false, reason: "shape" };
    return { ok: true, value: { kind: "error", error, state } };
  }
  const code = values.get("code");
  const iss = values.get("iss");
  if (values.size !== 3 || !printable(code) || !printable(iss))
    return { ok: false, reason: "shape" };
  return { ok: true, value: { kind: "code", code, state, iss } };
}

/**
 * Whether a string is a session id: 22 base64url characters (16 bytes).
 *
 * @param text - Candidate.
 * @returns True for a session id.
 */
export function isSessionId(text: string): boolean {
  return isBase64Url(text, 16);
}

/**
 * Reads the pickup secret from an `Authorization: Bearer` header.
 *
 * @param header - The header value, or null when absent.
 * @returns The secret (32 bytes as base64url), or undefined.
 */
export function parsePickupAuthorization(header: string | null): string | undefined {
  if (header === null || !header.startsWith("Bearer ")) return undefined;
  const secret = header.slice("Bearer ".length);
  return isBase64Url(secret, 32) ? secret : undefined;
}
