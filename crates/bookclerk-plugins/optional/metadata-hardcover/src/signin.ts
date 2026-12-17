/**
 * Sans-IO pieces of the Hardcover sign-in: the credential blob the host
 * seals, PKCE, and parsers for everything the relay, the browser and
 * Hardcover send back. `link.ts` does the network calls around them.
 *
 * Every parser takes text or parsed JSON the plugin did not produce and
 * returns a validated value or `undefined`; `test/fuzz.test.ts` replays the
 * seeds in `fuzz/` against independent oracles.
 */

/** The sign-in relay (`tools/link`), Bookclerk's one registered redirect URI. */
export const RELAY_ORIGIN = "https://link.bookclerk.app";

/** Hardcover's OAuth issuer, which a callback must name (RFC 9207). */
export const ISSUER = "https://api.hardcover.app";

/** Hardcover's token endpoint. */
export const TOKEN_URL = "https://api.hardcover.app/oauth2/token";

/**
 * Scopes a linked account asks for: the catalog, who the account is, the
 * account's own shelves, ratings and reviews (read and written by store
 * sync), and a refresh token so the link outlives the week an access token
 * lasts. Every scope here must be one the sign-in relay allows.
 */
export const SCOPES: readonly string[] = [
  "read:catalog",
  "read:me",
  "read:library",
  "write:library",
  "write:reviews",
  "offline_access",
];

/** Path, under the host's sign-in route, the relay sends the browser back to. */
export const CALLBACK_SEGMENT = "/callback";

/** Longest text field accepted from the relay or Hardcover. */
export const MAX_FIELD = 4096;

/** Longest a pickup may be waited for: the relay forgets a sign-in after ten minutes. */
export const PICKUP_WAIT_MS = 10 * 60 * 1000;

/** Least time between two pickup polls (the relay refuses faster ones). */
export const PICKUP_POLL_MS = 2000;

/** Bytes of a raw uncompressed P-384 public key. */
export const PICKUP_KEY_BYTES = 97;

/** Bytes of an AES-GCM nonce in a sealed pickup. */
const NONCE_BYTES = 12;

/** HKDF info string of the relay's pickup sealing. */
const SEAL_INFO = "bookclerk-link v1 pickup";

/** Version of the credential blob. */
const CREDENTIALS_VERSION = 1;

/** The sign-in the host seals for one Hardcover account. */
export interface Credentials {
  /** Bearer token for the GraphQL API. */
  readonly accessToken: string;
  /** Refresh token; Hardcover rotates it on every use. */
  readonly refreshToken: string;
  /** When the access token expires, UTC Unix milliseconds. */
  readonly expiresAtMs: number;
  /** The relay's client id the tokens were issued to (needed to refresh). */
  readonly clientId: string;
}

/**
 * Whether `value` is a non-empty string of visible ASCII no longer than
 * {@link MAX_FIELD}: what a token, code or id may be.
 *
 * @param value - Candidate.
 * @returns True for a usable token.
 */
export function isToken(value: unknown): value is string {
  return typeof value === "string" && /^[!-~]+$/.test(value) && value.length <= MAX_FIELD;
}

/**
 * Whether `value` is a plain JSON object.
 *
 * @param value - Candidate.
 * @returns True for an object that is not an array.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Encodes credentials as the blob the host seals.
 *
 * @param credentials - The sign-in.
 * @returns UTF-8 JSON bytes.
 */
export function encodeCredentials(credentials: Credentials): Uint8Array {
  return new TextEncoder().encode(JSON.stringify({ v: CREDENTIALS_VERSION, ...credentials }));
}

/**
 * Reads the blob the host hands back on a call.
 *
 * @param bytes - The sealed blob, decrypted by the host.
 * @returns The sign-in, or `undefined` when the blob is empty or not one.
 */
export function decodeCredentials(bytes: Uint8Array): Credentials | undefined {
  if (bytes.length === 0 || bytes.length > 4 * MAX_FIELD) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    return undefined;
  }
  if (!isObject(value) || value["v"] !== CREDENTIALS_VERSION) return undefined;
  const { accessToken, refreshToken, expiresAtMs, clientId } = value;
  if (!isToken(accessToken) || !isToken(refreshToken) || !isToken(clientId)) return undefined;
  if (typeof expiresAtMs !== "number" || !Number.isSafeInteger(expiresAtMs) || expiresAtMs < 0)
    return undefined;
  return { accessToken, refreshToken, expiresAtMs, clientId };
}

/**
 * Encodes bytes as unpadded base64url.
 *
 * @param bytes - Bytes.
 * @returns Base64url text.
 */
export function base64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

/**
 * Decodes unpadded base64url.
 *
 * @param text - Base64url text.
 * @returns The bytes, or `undefined` when the text is not base64url.
 */
export function fromBase64Url(text: string): Uint8Array | undefined {
  if (!/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) return undefined;
  const standard = text.replaceAll("-", "+").replaceAll("_", "/");
  const binary = atob(standard + "=".repeat((4 - (standard.length % 4)) % 4));
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

/** A PKCE pair (RFC 7636, S256). */
export interface Pkce {
  /** The secret the token request proves: 43 base64url characters. */
  readonly verifier: string;
  /** Its SHA-256, base64url: what the relay and Hardcover see. */
  readonly challenge: string;
}

/**
 * Makes a fresh PKCE pair.
 *
 * @returns Verifier and S256 challenge.
 */
export async function pkce(): Promise<Pkce> {
  const verifier = base64Url(crypto.getRandomValues(new Uint8Array(32)));
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  return { verifier, challenge: base64Url(new Uint8Array(digest)) };
}

/** What the relay answers a registration with. */
export interface RelaySession {
  /** Session id, also the OAuth `state`. */
  readonly session: string;
  /** Where the person's browser goes: the relay's confirm screen. */
  readonly startUrl: string;
  /** The client id the relay's app is registered under. */
  readonly clientId: string;
  /** The redirect URI the token request repeats. */
  readonly redirectUri: string;
  /** The pickup URL and its bearer secret, in pickup mode. */
  readonly pickup?: { readonly url: string; readonly secret: string };
}

/**
 * Whether `text` is an `https` URL on the relay's origin.
 *
 * @param text - Candidate.
 * @returns True for a URL the plugin may follow.
 */
function onRelay(text: unknown): text is string {
  if (typeof text !== "string" || text.length > MAX_FIELD) return false;
  try {
    return new URL(text).origin === RELAY_ORIGIN;
  } catch {
    return false;
  }
}

/**
 * Reads the relay's answer to `POST /v1/sessions`.
 *
 * @param value - Parsed JSON body.
 * @param pickup - Whether the registration asked for pickup mode.
 * @returns The session, or `undefined` when the answer is not one: a
 *   `state` other than the session id, a start or pickup URL off the relay,
 *   a redirect URI other than the relay's Hardcover callback, or a missing
 *   field.
 */
export function parseRelaySession(value: unknown, pickup: boolean): RelaySession | undefined {
  if (!isObject(value)) return undefined;
  const { session, state, startUrl, clientId, redirectUri, issuer } = value;
  if (!isToken(session) || !/^[A-Za-z0-9_-]{16,128}$/.test(session) || state !== session)
    return undefined;
  if (!onRelay(startUrl) || !isToken(clientId)) return undefined;
  if (redirectUri !== `${RELAY_ORIGIN}/v1/hardcover` || issuer !== ISSUER) return undefined;
  if (!pickup) return { session, startUrl, clientId, redirectUri };
  const { pickupUrl, pickupSecret } = value;
  if (!onRelay(pickupUrl) || !isToken(pickupSecret)) return undefined;
  return {
    session,
    startUrl,
    clientId,
    redirectUri,
    pickup: { url: pickupUrl, secret: pickupSecret },
  };
}

/** What a finished sign-in delivered: a code, or the provider's refusal. */
export type Callback =
  | {
      /** The person approved. */
      readonly kind: "code";
      /** The authorization code. */
      readonly code: string;
    }
  | {
      /** The person declined, or Hardcover refused. */
      readonly kind: "error";
      /** The OAuth error code. */
      readonly error: string;
    };

/**
 * Reads the query the relay sends the browser back with (redirect mode).
 *
 * @param target - The request target, path and query.
 * @param path - The host's sign-in path for this session.
 * @param state - The session's `state`.
 * @returns The callback, or `undefined` when the target is not this
 *   session's callback or names another issuer.
 */
export function parseCallbackTarget(
  target: string,
  path: string,
  state: string,
): Callback | undefined {
  if (target.length > 2 * MAX_FIELD) return undefined;
  const at = target.indexOf("?");
  if (at < 0 || target.slice(0, at) !== path + CALLBACK_SEGMENT) return undefined;
  const query = new URLSearchParams(target.slice(at + 1));
  if (query.get("state") !== state) return undefined;
  const error = query.get("error");
  if (error !== null) return isToken(error) ? { kind: "error", error } : undefined;
  const code = query.get("code");
  if (!isToken(code) || query.get("iss") !== ISSUER) return undefined;
  return { kind: "code", code };
}

/**
 * Reads an opened pickup message.
 *
 * @param value - Parsed JSON plaintext.
 * @returns The callback, or `undefined` when it is not one or names
 *   another issuer.
 */
export function parsePickupMessage(value: unknown): Callback | undefined {
  if (!isObject(value)) return undefined;
  if ("error" in value)
    return isToken(value["error"]) ? { kind: "error", error: value["error"] } : undefined;
  const { code, iss } = value;
  return isToken(code) && iss === ISSUER ? { kind: "code", code } : undefined;
}

/** A P-384 key pair for one pickup. */
export interface PickupKey {
  /** The private half; never leaves the isolate. */
  readonly privateKey: CryptoKey;
  /** The public half, raw uncompressed, as the relay takes it. */
  readonly publicKey: Uint8Array;
}

/** The key-agreement algorithm the relay seals with. */
const ECDH = { name: "ECDH", namedCurve: "P-384" } as const;

/**
 * Makes a fresh pickup key pair.
 *
 * @returns The pair.
 */
export async function pickupKey(): Promise<PickupKey> {
  const pair = (await crypto.subtle.generateKey(ECDH, false, ["deriveBits"])) as CryptoKeyPair;
  const raw = (await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer;
  return { privateKey: pair.privateKey, publicKey: new Uint8Array(raw) };
}

/**
 * Opens a sealed pickup the way the relay's `seal.ts` sealed it: ECDH
 * P-384 with the ephemeral key in front, HKDF-SHA256 (salt = ephemeral
 * public key then ours), AES-256-GCM.
 *
 * @param key - This sign-in's pickup key.
 * @param sealed - The sealed message, base64url.
 * @returns The callback, or `undefined` when it does not open or is not one.
 */
export async function openPickup(key: PickupKey, sealed: string): Promise<Callback | undefined> {
  if (sealed.length > 2 * MAX_FIELD) return undefined;
  const bytes = fromBase64Url(sealed);
  if (bytes === undefined || bytes.length < PICKUP_KEY_BYTES + NONCE_BYTES + 16) return undefined;
  const ephemeral = bytes.slice(0, PICKUP_KEY_BYTES);
  try {
    const peer = await crypto.subtle.importKey("raw", ephemeral, ECDH, false, []);
    const shared = await crypto.subtle.deriveBits(
      { name: "ECDH", public: peer },
      key.privateKey,
      384,
    );
    const hkdf = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
    const salt = new Uint8Array(PICKUP_KEY_BYTES * 2);
    salt.set(ephemeral, 0);
    salt.set(key.publicKey, PICKUP_KEY_BYTES);
    const aes = await crypto.subtle.deriveKey(
      { name: "HKDF", hash: "SHA-256", salt, info: new TextEncoder().encode(SEAL_INFO) },
      hkdf,
      { name: "AES-GCM", length: 256 },
      false,
      ["decrypt"],
    );
    const plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: bytes.slice(PICKUP_KEY_BYTES, PICKUP_KEY_BYTES + NONCE_BYTES) },
      aes,
      bytes.slice(PICKUP_KEY_BYTES + NONCE_BYTES),
    );
    return parsePickupMessage(JSON.parse(new TextDecoder().decode(plain)) as unknown);
  } catch {
    return undefined;
  }
}

/**
 * Reads Hardcover's token answer (authorization code or refresh grant).
 *
 * @param value - Parsed JSON body.
 * @param clientId - The client id the request was made as.
 * @param nowMs - The current time, UTC Unix milliseconds.
 * @param previousRefresh - The refresh token sent, kept when Hardcover
 *   returns none.
 * @returns The new sign-in, or `undefined` when the answer is not a bearer
 *   token with a lifetime.
 */
export function parseTokenReply(
  value: unknown,
  clientId: string,
  nowMs: number,
  previousRefresh?: string,
): Credentials | undefined {
  if (!isObject(value)) return undefined;
  const { access_token, refresh_token, expires_in, token_type } = value;
  if (!isToken(access_token) || typeof token_type !== "string") return undefined;
  if (token_type.toLowerCase() !== "bearer") return undefined;
  if (typeof expires_in !== "number" || !Number.isFinite(expires_in) || expires_in <= 0)
    return undefined;
  const refreshToken = refresh_token === undefined ? previousRefresh : refresh_token;
  if (!isToken(refreshToken)) return undefined;
  const lifetime = Math.min(Math.floor(expires_in), 366 * 24 * 3600) * 1000;
  return { accessToken: access_token, refreshToken, expiresAtMs: nowMs + lifetime, clientId };
}

/** Who a sign-in belongs to. */
export interface Me {
  /** Hardcover's user id, as text: the account id. */
  readonly id: string;
  /** The username, the account's label. */
  readonly username: string;
}

/**
 * Reads the answer to `query { me { id username } }`. Hasura answers `me`
 * as a list of one.
 *
 * @param value - Parsed JSON body.
 * @returns Who signed in, or `undefined` when the answer names no one.
 */
export function parseMe(value: unknown): Me | undefined {
  if (!isObject(value) || !isObject(value["data"])) return undefined;
  const raw = value["data"]["me"];
  const me = Array.isArray(raw) ? raw[0] : raw;
  if (!isObject(me)) return undefined;
  const { id, username } = me;
  if (typeof id !== "number" || !Number.isSafeInteger(id) || id <= 0) return undefined;
  const name = typeof username === "string" && username.length <= 256 ? username : "";
  return { id: String(id), username: name };
}
