// Access tokens for the catalog (docs/adr/global-catalog.md#access-one-batching-worker).
//
// A catalog plugin sends a token with every request. The token names the
// plugin's key and its tier and expires; the Worker signs it with an
// HMAC-SHA256 secret, so checking one needs no storage. The tier picks the
// rate limit the request counts against.
//
// The header is untrusted input: verifyToken parses it sans-IO into a
// validated AccessToken or refuses it, and access.fuzz.test.ts replays and
// mutates its seed corpus against an independent signature check.

/** Access tiers, lowest first. */
export const TIERS = ["basic", "contributor", "steward"] as const;

/** One access tier. */
export type Tier = (typeof TIERS)[number];

/** A verified token's contents. */
export interface AccessToken {
  /** The catalog plugin's key id: 1 to 64 characters of [A-Za-z0-9_-]. */
  readonly key: string;
  /** Its tier. */
  readonly tier: Tier;
  /** Expiry, whole seconds since the Unix epoch. */
  readonly expires: number;
}

/** Version prefix of the token format. */
const VERSION = "v1";

/** Longest header accepted, in characters. */
export const MAX_HEADER = 512;

/** A key id. */
const KEY_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;

/** One base64url segment without padding. */
const SEGMENT_PATTERN = /^[A-Za-z0-9_-]+$/;

/**
 * Imports the signing secret.
 *
 * @param secret - The secret, at least 32 characters.
 * @returns The HMAC-SHA256 key.
 * @throws RangeError when the secret is shorter than 32 characters.
 */
export async function importSecret(secret: string): Promise<CryptoKey> {
  if (secret.length < 32) throw new RangeError("the token secret needs at least 32 characters");
  return crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign", "verify"],
  );
}

/**
 * Encodes bytes as base64url without padding.
 *
 * @param bytes - The bytes.
 * @returns The text.
 */
function toBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

/**
 * Decodes base64url without padding.
 *
 * @param text - The text, already matched against SEGMENT_PATTERN.
 * @returns The bytes, or undefined when the length cannot be base64.
 */
function fromBase64Url(text: string): Uint8Array | undefined {
  if (text.length % 4 === 1) return undefined;
  const binary = atob(text.replaceAll("-", "+").replaceAll("_", "/"));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

/**
 * Signs a token.
 *
 * @param secret - The signing key (importSecret).
 * @param token - What the token grants.
 * @returns The token text, sent as `Authorization: Bearer <text>`.
 * @throws RangeError when the key id or expiry is invalid.
 */
export async function signToken(secret: CryptoKey, token: AccessToken): Promise<string> {
  if (!KEY_PATTERN.test(token.key)) throw new RangeError("invalid key id");
  if (!Number.isSafeInteger(token.expires) || token.expires < 0)
    throw new RangeError("invalid expiry");
  const payload = toBase64Url(
    new TextEncoder().encode(JSON.stringify({ k: token.key, t: token.tier, e: token.expires })),
  );
  const signed = `${VERSION}.${payload}`;
  const mac = await crypto.subtle.sign("HMAC", secret, new TextEncoder().encode(signed));
  return `${signed}.${toBase64Url(new Uint8Array(mac))}`;
}

/**
 * Validates a decoded payload.
 *
 * @param value - The parsed JSON.
 * @returns The token, or undefined when any field is missing, extra or invalid.
 */
function payloadToken(value: unknown): AccessToken | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const fields = value as Record<string, unknown>;
  if (Object.keys(fields).length !== 3) return undefined;
  const { k: key, t: tier, e: expires } = fields;
  if (typeof key !== "string" || !KEY_PATTERN.test(key)) return undefined;
  if (typeof tier !== "string" || !(TIERS as readonly string[]).includes(tier)) return undefined;
  if (typeof expires !== "number" || !Number.isSafeInteger(expires) || expires < 0)
    return undefined;
  return { key, tier: tier as Tier, expires };
}

/**
 * Checks an Authorization header.
 *
 * @param secret - The signing key (importSecret).
 * @param header - The header's value, or null when absent.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns The token when the header is well formed, signed with the secret
 *   and not expired; otherwise undefined.
 */
export async function verifyToken(
  secret: CryptoKey,
  header: string | null,
  now: number,
): Promise<AccessToken | undefined> {
  if (header === null || header.length > MAX_HEADER) return undefined;
  // The auth scheme's name is case-insensitive (RFC 9110).
  if (header.slice(0, 7).toLowerCase() !== "bearer ") return undefined;
  const parts = header.slice("Bearer ".length).split(".");
  if (parts.length !== 3) return undefined;
  const [version, payload, mac] = parts as [string, string, string];
  if (version !== VERSION || !SEGMENT_PATTERN.test(payload) || !SEGMENT_PATTERN.test(mac))
    return undefined;
  const macBytes = fromBase64Url(mac);
  const payloadBytes = fromBase64Url(payload);
  if (macBytes === undefined || payloadBytes === undefined || macBytes.length !== 32)
    return undefined;
  // crypto.subtle.verify compares in constant time.
  const valid = await crypto.subtle.verify(
    "HMAC",
    secret,
    macBytes,
    new TextEncoder().encode(`${version}.${payload}`),
  );
  if (!valid) return undefined;
  let parsed: unknown;
  try {
    parsed = JSON.parse(
      new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(payloadBytes),
    );
  } catch {
    return undefined;
  }
  const token = payloadToken(parsed);
  if (token === undefined || token.expires <= now) return undefined;
  return token;
}
