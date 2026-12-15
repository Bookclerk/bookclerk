// Parsers for everything the relay reads from the network: a library's
// session registration, the return URL inside it, Hardcover's callback
// query, the pickup secret, and session ids in paths. They are sans-IO
// (strings in, typed values out) so the fuzz tests drive the same code the
// Worker runs.

/** Largest registration body accepted, in UTF-16 code units. */
export const MAX_REGISTRATION = 4096;

/** Largest return URL accepted, in characters. */
export const MAX_RETURN_URL = 2048;

/** Largest callback query string accepted, in characters. */
export const MAX_CALLBACK_QUERY = 4096;

/** Largest authorization code or error text relayed, in characters. */
export const MAX_CODE = 1024;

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

/** How the authorization code reaches the library that asked for it. */
export type Mode =
  | {
      /** The browser is sent back to the library. */
      readonly kind: "redirect";
      /** Where the browser goes, a canonical URL that passed {@link parseReturnUrl}. */
      readonly returnUrl: string;
    }
  | {
      /** The relay keeps the code, sealed, for the library to fetch. */
      readonly kind: "pickup";
      /** The library's ECDH P-384 public key, raw uncompressed (97 bytes). */
      readonly pickupKey: Uint8Array;
    };

/** A validated session registration. */
export interface Registration {
  /** Which provider the sign-in is for. */
  readonly provider: Provider;
  /** The PKCE S256 challenge: 43 base64url characters (32 bytes). */
  readonly challenge: string;
  /** Requested scopes, each from {@link HARDCOVER_SCOPES}, distinct, in the order given. */
  readonly scopes: readonly string[];
  /** Delivery mode. */
  readonly mode: Mode;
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
  | "too_long"
  | "json"
  | "shape"
  | "provider"
  | "challenge"
  | "scopes"
  | "mode"
  | "return_url"
  | "pickup_key";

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
 * Parses a library's session registration.
 *
 * The body is a JSON object with exactly these keys: `provider`
 * (`"hardcover"`), `challenge` (the PKCE S256 challenge), `scopes` (one to
 * seven distinct allowed scopes) and `mode`, plus `returnUrl` when `mode` is
 * `"redirect"` or `pickupKey` (a raw uncompressed P-384 public key, 97
 * bytes, base64url) when it is `"pickup"`.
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
  const mode = value["mode"];
  const expected =
    mode === "redirect"
      ? ["challenge", "mode", "provider", "returnUrl", "scopes"]
      : mode === "pickup"
        ? ["challenge", "mode", "pickupKey", "provider", "scopes"]
        : undefined;
  if (expected === undefined) return { ok: false, reason: "mode" };
  const keys = Object.keys(value).sort();
  if (keys.length !== expected.length || keys.some((key, i) => key !== expected[i]))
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
  if (mode === "redirect") {
    const returnUrl = value["returnUrl"];
    const parsed = typeof returnUrl === "string" ? parseReturnUrl(returnUrl) : undefined;
    if (parsed === undefined || !parsed.ok) return { ok: false, reason: "return_url" };
    return {
      ok: true,
      value: {
        provider: "hardcover",
        challenge,
        scopes: [...seen],
        mode: { kind: "redirect", returnUrl: parsed.value.href },
      },
    };
  }
  const pickupKey = value["pickupKey"];
  const key =
    typeof pickupKey === "string" && isBase64Url(pickupKey, PICKUP_KEY_BYTES)
      ? decodeBase64Url(pickupKey)
      : undefined;
  if (key === undefined || key[0] !== 4) return { ok: false, reason: "pickup_key" };
  return {
    ok: true,
    value: {
      provider: "hardcover",
      challenge,
      scopes: [...seen],
      mode: { kind: "pickup", pickupKey: key },
    },
  };
}

/** Why a return URL was refused. */
export type ReturnUrlRefusal = "too_long" | "url" | "not_canonical" | "scheme" | "path";

/** A validated return URL. */
export interface ReturnUrl {
  /** The URL, exactly as given (it is canonical). */
  readonly href: string;
  /** Its host (with port), for the confirm page. */
  readonly host: string;
}

/**
 * The path a return URL must end in: the library's sign-in route
 * (`/api/portal/sign-in/<32 hex token>`), optionally under a path prefix
 * (a library served below a reverse proxy's sub-path), then optionally more
 * of the guest's own sign-in path.
 */
const SIGN_IN_PATH =
  /^(?:\/[A-Za-z0-9._~-]+)*\/api\/portal\/sign-in\/[0-9a-f]{32}(?:\/[A-Za-z0-9._~-]*)*$/;

/**
 * A host name or IPv4 address as the URL parser prints it: dot-separated
 * labels of lowercase letters, digits and hyphens. The URL Standard also
 * lets through characters DNS never resolves (`,`, `_`, `*` and others);
 * those are refused.
 */
const HOST_NAME = /^[a-z0-9-]+(?:\.[a-z0-9-]+)*$/;

/** IPv4 dotted quad. */
const IPV4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/;

/** Host name suffixes that only resolve inside a private network. */
const PRIVATE_SUFFIXES = [".local", ".internal", ".lan", ".home.arpa", ".localhost"];

/**
 * Whether a URL host (as `URL.hostname` spells it) names a machine only a
 * nearby browser can reach: loopback, a private or link-local address, or
 * a private-network name. Plain http is allowed only to such hosts.
 *
 * @param hostname - The hostname, IPv6 in brackets.
 * @returns True for a private host.
 */
export function isPrivateHost(hostname: string): boolean {
  if (hostname === "localhost" || PRIVATE_SUFFIXES.some((s) => hostname.endsWith(s))) return true;
  const v4 = IPV4.exec(hostname);
  if (v4 !== null) {
    const a = Number(v4[1]);
    const b = Number(v4[2]);
    return (
      a === 127 ||
      a === 10 ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      (a === 169 && b === 254) ||
      (a === 100 && b >= 64 && b <= 127)
    );
  }
  if (hostname.startsWith("[") && hostname.endsWith("]")) {
    const v6 = hostname.slice(1, -1);
    return v6 === "::1" || /^f[cd][0-9a-f]{0,2}:/.test(v6) || /^fe[89ab][0-9a-f]?:/.test(v6);
  }
  return false;
}

/**
 * Parses the URL a library asks the browser to be sent back to.
 *
 * It must be canonical (equal to its own WHATWG serialization), carry no
 * user, password, query or fragment, name a DNS host or an IP address, use
 * https (or http to a private host,
 * {@link isPrivateHost}), and point at the library's sign-in route.
 *
 * @param text - The URL as the library sent it.
 * @returns The URL, or why it was refused.
 */
export function parseReturnUrl(text: string): Parsed<ReturnUrl, ReturnUrlRefusal> {
  if (text.length > MAX_RETURN_URL) return { ok: false, reason: "too_long" };
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return { ok: false, reason: "url" };
  }
  if (url.href !== text) return { ok: false, reason: "not_canonical" };
  // An empty query or fragment ("…/callback?") leaves `search` and `hash`
  // empty but stays in `href`, so look for the characters themselves.
  if (url.username !== "" || url.password !== "" || text.includes("?") || text.includes("#"))
    return { ok: false, reason: "url" };
  if (!(url.protocol === "https:" || (url.protocol === "http:" && isPrivateHost(url.hostname))))
    return { ok: false, reason: "scheme" };
  if (!HOST_NAME.test(url.hostname) && !url.hostname.startsWith("["))
    return { ok: false, reason: "url" };
  if (!SIGN_IN_PATH.test(url.pathname)) return { ok: false, reason: "path" };
  return { ok: true, value: { href: url.href, host: url.host } };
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
