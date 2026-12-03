/**
 * GitHub Actions identity for the sealed-report routes (sealed-reports.ts).
 *
 * A workflow job asks GitHub for an OpenID Connect token whose audience is
 * this collector's origin and sends it as `Authorization: Bearer <token>`.
 * The token is an RS256 JSON Web Token signed by GitHub; its claims name the
 * repository, the workflow file and ref the job ran from, and the run. The
 * collector checks the signature against GitHub's published keys and the
 * claims against this repository, so no shared secret is needed
 * (docs/adr/sealed-ci-reports.md).
 *
 * The readers here are sans-IO (text in, a value or a refusal out), so the
 * fuzz tests (ci-identity.fuzz.test.ts) drive the same code requests do.
 * Only {@link verifyCiToken} touches the network, for the key set.
 */

import { isObject, isSafeInteger, type JsonObject } from "./json.ts";

/** The issuer GitHub puts in every Actions token. */
export const ACTIONS_ISSUER = "https://token.actions.githubusercontent.com";

/** Where GitHub publishes the keys that sign Actions tokens. */
export const ACTIONS_JWKS_URL = `${ACTIONS_ISSUER}/.well-known/jwks`;

/** Longest token accepted, in characters. Real tokens are about 1.5 KiB. */
export const MAX_TOKEN_CHARS = 8192;

/** Longest key set accepted, in characters. GitHub's is about 2 KiB. */
export const MAX_JWKS_CHARS = 64 * 1024;

/** Clock skew allowed on `iat` and `nbf`, in seconds. */
export const CLOCK_SKEW_SECONDS = 60;

/** How long a fetched key set is reused, in milliseconds. */
const JWKS_TTL_MS = 10 * 60_000;

/**
 * Shortest gap between refetches for an unknown key ID, in milliseconds, so
 * tokens with made-up key IDs cannot make every request fetch the key set.
 */
const JWKS_REFRESH_GAP_MS = 60_000;

/** Timeout for the key set request, in milliseconds. */
const JWKS_TIMEOUT_MS = 10_000;

/** One base64url segment: no padding, no other characters. */
const B64URL = /^[A-Za-z0-9_-]+$/;

/** A key ID: what GitHub uses, with room to spare. */
const KID = /^[A-Za-z0-9._-]{1,128}$/;

/** The workflow file and ref a job ran, from `workflow_ref`. */
const WORKFLOW_REF =
  /^([A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100})\/(\.github\/workflows\/[A-Za-z0-9_.-]{1,100}\.ya?ml)@(refs\/heads\/[A-Za-z0-9._/-]{1,200})$/;

/** A run ID or attempt: a positive decimal with no leading zero. */
const POSITIVE_DECIMAL = /^[1-9][0-9]{0,15}$/;

/** A commit: 40 lowercase hex digits. */
const SHA = /^[0-9a-f]{40}$/;

/** The parts of a compact JWT the verifier needs. */
export type ParsedJwt = {
  /** The key ID from the header. */
  kid: string;
  /** The claims. */
  claims: JsonObject;
  /** `<header>.<payload>`, the bytes the signature covers. */
  signingInput: string;
  /** The signature bytes. */
  signature: Uint8Array;
};

/** Who a verified token says sent the request. */
export type CiIdentity = {
  /** `owner/name`, as the token spells it. */
  repository: string;
  /** The workflow file, such as `.github/workflows/cflite-batch.yml`. */
  workflow: string;
  /** The branch ref the workflow file was read from (`refs/heads/...`). */
  ref: string;
  /** The commit the job ran. */
  sha: string;
  /** The workflow run. */
  runId: number;
  /** The run's attempt, from 1. */
  runAttempt: number;
};

/** What a token must match besides GitHub's signature. */
export type IdentityPolicy = {
  /** The audience the job asked for: this collector's origin. */
  audience: string;
  /** `owner/name` of the repository allowed to send reports. */
  repository: string;
  /** Current time, Unix ms. */
  now: number;
};

/**
 * Decodes base64url text to bytes.
 *
 * @param text - Unpadded base64url.
 * @returns The bytes, or null when the text is not base64url or has an
 *   impossible length.
 */
export function base64urlBytes(text: string): Uint8Array | null {
  if (!B64URL.test(text) || text.length % 4 === 1) return null;
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4);
  let bin: string;
  try {
    bin = atob(b64);
  } catch {
    return null;
  }
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/**
 * Decodes one base64url segment holding a JSON object.
 *
 * @param segment - The segment.
 * @returns The object, or null when it is not base64url, not UTF-8 or not a
 *   JSON object.
 */
function jsonSegment(segment: string): JsonObject | null {
  const bytes = base64urlBytes(segment);
  if (bytes === null) return null;
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(bytes));
  } catch {
    return null;
  }
  return isObject(value) ? value : null;
}

/**
 * Splits a compact JWS into what the verifier needs (sans-IO).
 *
 * @param token - The token, as sent after `Bearer `.
 * @returns The parts, or null unless the token is at most
 *   `MAX_TOKEN_CHARS` characters in three base64url segments, the header is a
 *   JSON object with `alg: "RS256"` and a string `kid` matching `KID`, any
 *   `typ` is `"JWT"`, there is no `crit`, the payload is a JSON object, and
 *   the signature decodes to 256 bytes (a 2048-bit RSA signature) or 512
 *   (4096-bit).
 */
export function parseJwt(token: unknown): ParsedJwt | null {
  if (typeof token !== "string" || token.length > MAX_TOKEN_CHARS) return null;
  const parts = token.split(".");
  if (parts.length !== 3) return null;
  const [h = "", p = "", s = ""] = parts;
  const header = jsonSegment(h);
  if (header === null || header.alg !== "RS256" || "crit" in header) return null;
  if (header.typ !== undefined && header.typ !== "JWT") return null;
  if (typeof header.kid !== "string" || !KID.test(header.kid)) return null;
  const claims = jsonSegment(p);
  if (claims === null) return null;
  const signature = base64urlBytes(s);
  if (signature === null || (signature.length !== 256 && signature.length !== 512)) return null;
  return { kid: header.kid, claims, signingInput: `${h}.${p}`, signature };
}

/**
 * Reads GitHub's key set into the RSA signing keys by key ID (sans-IO).
 *
 * @param text - The `/.well-known/jwks` body.
 * @returns Keys by `kid`: each entry of `keys` that is an object with
 *   `kty: "RSA"`, a `kid` matching `KID`, base64url `n` (2048 to 4096 bits)
 *   and `e` (at most 4 bytes), and no `use` other than `"sig"` or `alg`
 *   other than `"RS256"`. Other entries are skipped; a key ID listed twice
 *   keeps neither. Null when the text is longer than `MAX_JWKS_CHARS` or is
 *   not a JSON object with a `keys` array.
 */
export function parseJwks(text: unknown): Map<string, JsonWebKey> | null {
  if (typeof text !== "string" || text.length > MAX_JWKS_CHARS) return null;
  let doc: unknown;
  try {
    doc = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isObject(doc) || !Array.isArray(doc.keys)) return null;
  const keys = new Map<string, JsonWebKey>();
  const twice = new Set<string>();
  for (const entry of doc.keys) {
    if (!isObject(entry) || entry.kty !== "RSA") continue;
    const { kid, n, e, use, alg } = entry;
    if (typeof kid !== "string" || !KID.test(kid)) continue;
    if (use !== undefined && use !== "sig") continue;
    if (alg !== undefined && alg !== "RS256") continue;
    if (typeof n !== "string" || typeof e !== "string") continue;
    const modulus = base64urlBytes(n);
    const exponent = base64urlBytes(e);
    if (modulus === null || exponent === null) continue;
    if (modulus.length < 256 || modulus.length > 512 || modulus[0] === 0) continue;
    if (exponent.length < 1 || exponent.length > 4 || exponent[0] === 0) continue;
    if (keys.has(kid)) twice.add(kid);
    keys.set(kid, { kty: "RSA", n, e, alg: "RS256", ext: true });
  }
  for (const kid of twice) keys.delete(kid);
  return keys;
}

/**
 * Checks a token's claims and reads who sent it (sans-IO).
 *
 * @param claims - The verified token's payload.
 * @param policy - Audience, repository and time to check against.
 * @returns The identity, or a short reason when any check fails: the issuer
 *   is GitHub Actions'; the audience is exactly `policy.audience`; `exp` is a
 *   whole number of seconds after now; `iat` and any `nbf` are whole numbers
 *   no more than `CLOCK_SKEW_SECONDS` in the future; `repository` equals
 *   `policy.repository` ignoring case; `workflow_ref` (present for every
 *   job) names a workflow file of that same repository at a branch ref,
 *   `ref` is that ref, and any `job_workflow_ref` (set when the job runs a
 *   reusable workflow) equals `workflow_ref`, so a job inside a reusable
 *   workflow can't upload under its caller's name;
 *   `sha` is a commit; `run_id` and `run_attempt` are positive decimals.
 */
export function ciIdentity(claims: JsonObject, policy: IdentityPolicy): CiIdentity | string {
  const nowSeconds = Math.floor(policy.now / 1000);
  if (claims.iss !== ACTIONS_ISSUER) return "issuer";
  if (typeof claims.aud !== "string" || claims.aud !== policy.audience) return "audience";
  if (!isSafeInteger(claims.exp) || claims.exp <= nowSeconds) return "expired";
  if (!isSafeInteger(claims.iat) || claims.iat > nowSeconds + CLOCK_SKEW_SECONDS) return "issued";
  if (
    claims.nbf !== undefined &&
    (!isSafeInteger(claims.nbf) || claims.nbf > nowSeconds + CLOCK_SKEW_SECONDS)
  )
    return "not yet valid";
  const repository = claims.repository;
  if (
    typeof repository !== "string" ||
    repository.toLowerCase() !== policy.repository.toLowerCase()
  )
    return "repository";
  const wf =
    typeof claims.workflow_ref === "string" ? WORKFLOW_REF.exec(claims.workflow_ref) : null;
  if (wf === null) return "workflow";
  if (claims.job_workflow_ref !== undefined && claims.job_workflow_ref !== claims.workflow_ref)
    return "workflow";
  const [, wfRepo = "", workflow = "", ref = ""] = wf;
  if (wfRepo.toLowerCase() !== repository.toLowerCase() || ref.includes("..")) return "workflow";
  if (claims.ref !== ref) return "ref";
  if (typeof claims.sha !== "string" || !SHA.test(claims.sha)) return "sha";
  const runId = claims.run_id;
  const attempt = claims.run_attempt;
  if (typeof runId !== "string" || !POSITIVE_DECIMAL.test(runId)) return "run";
  if (typeof attempt !== "string" || !POSITIVE_DECIMAL.test(attempt)) return "run";
  const run = Number(runId);
  const runAttempt = Number(attempt);
  if (!isSafeInteger(run) || !isSafeInteger(runAttempt)) return "run";
  return { repository, workflow, ref, sha: claims.sha, runId: run, runAttempt };
}

/**
 * Reads the bearer token of an `Authorization` header (sans-IO).
 *
 * @param header - The header value, or null when absent.
 * @returns The token after `Bearer `, trimmed; null when the header is
 *   absent, uses another scheme or carries no token.
 */
export function bearerToken(header: string | null): string | null {
  if (header === null || !header.startsWith("Bearer ")) return null;
  const token = header.slice("Bearer ".length).trim();
  return token === "" ? null : token;
}

/** A fetched key set and when it was fetched. */
let cachedKeys: { keys: Map<string, JsonWebKey>; at: number } | null = null;

/**
 * Forgets the cached key set (tests).
 */
export function forgetKeys(): void {
  cachedKeys = null;
}

/**
 * GitHub's signing keys, from the cache or the network.
 *
 * @param now - Current time, Unix ms.
 * @param refresh - True to fetch even when the cache is fresh (an unknown
 *   key ID may mean GitHub rotated its keys).
 * @returns Keys by ID.
 * @throws {Error} When the key set cannot be fetched or read.
 */
async function signingKeys(now: number, refresh: boolean): Promise<Map<string, JsonWebKey>> {
  if (!refresh && cachedKeys !== null && now - cachedKeys.at < JWKS_TTL_MS) return cachedKeys.keys;
  const res = await fetch(ACTIONS_JWKS_URL, {
    headers: { Accept: "application/json", "User-Agent": "bookclerk-diagnostics-worker" },
    signal: AbortSignal.timeout(JWKS_TIMEOUT_MS),
  });
  if (!res.ok) throw new Error(`key set fetch failed: HTTP ${res.status}`);
  const keys = parseJwks(await res.text());
  if (keys === null) throw new Error("key set unreadable");
  cachedKeys = { keys, at: now };
  return keys;
}

/**
 * Verifies an Actions token and reads who sent it.
 *
 * @param token - The bearer token.
 * @param policy - Audience, repository and time.
 * @returns The identity, or a short reason the token was refused.
 * @throws {Error} When GitHub's key set cannot be fetched, so an outage is
 *   not reported as a bad token.
 */
export async function verifyCiToken(
  token: string,
  policy: IdentityPolicy,
): Promise<CiIdentity | string> {
  const jwt = parseJwt(token);
  if (jwt === null) return "malformed";
  let keys = await signingKeys(policy.now, false);
  const fetchedAt = cachedKeys?.at ?? policy.now;
  if (!keys.has(jwt.kid) && policy.now - fetchedAt >= JWKS_REFRESH_GAP_MS)
    keys = await signingKeys(policy.now, true);
  const jwk = keys.get(jwt.kid);
  if (jwk === undefined) return "unknown key";
  const key = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
    false,
    ["verify"],
  );
  const ok = await crypto.subtle.verify(
    "RSASSA-PKCS1-v1_5",
    key,
    jwt.signature,
    new TextEncoder().encode(jwt.signingInput),
  );
  if (!ok) return "signature";
  return ciIdentity(jwt.claims, policy);
}
