// Contributor keys: how a catalog plugin earns the right to contribute and
// signs what it sends (docs/adr/global-catalog.md#fingerprint-intake).
//
// Reading the catalog needs only a passing key (session.ts). Contributing
// needs a lasting one, registered once with a body of the sign-in's shape,
//
//     {"v": 1, "key": "<public key>", "at": 1796800000, "nonce": 81234, "sig": "<signature>"}
//
// whose text (registrationText) must hash to REGISTRATION_WORK_BITS zero
// bits: about a minute of hashing, so keys are dear to mint in bulk.
//
// Every contribution is then signed by that key. The signature travels in
// three headers, so a body can be JSON or a print's bytes alike, and covers
// one text (signedText) naming the address, the key, the time and the
// SHA-256 of the body.
//
// The headers are untrusted input: parseSignedHeaders turns them sans-IO
// into a validated SignedRequest or a reason, and contributor.fuzz.test.ts
// replays and mutates its seed corpus against an independent check.

import {
  base64Url,
  fixedBytes,
  proofFailure,
  PUBLIC_KEY_BYTES,
  SESSION_SKEW,
  SIGNATURE_BYTES,
  signedBy,
  type SessionFailure,
  type SessionRequest,
} from "./session.ts";

/** Leading zero bits a registration's hash needs: about 17 million tries. */
export const REGISTRATION_WORK_BITS = 24;

/** Header naming the signing key: 43 base64url characters. */
export const KEY_HEADER = "x-catalog-key";

/** Header naming when the request was signed, whole seconds since the Unix epoch. */
export const TIME_HEADER = "x-catalog-at";

/** Header carrying the signature: 86 base64url characters. */
export const SIGNATURE_HEADER = "x-catalog-signature";

/** The three signing headers as a request carries them; null when absent. */
export interface SignedHeaders {
  /** KEY_HEADER's value. */
  readonly key: string | null;
  /** TIME_HEADER's value. */
  readonly at: string | null;
  /** SIGNATURE_HEADER's value. */
  readonly signature: string | null;
}

/** Validated signing headers. The signature is not checked yet. */
export interface SignedRequest {
  /** The public key as sent: 43 base64url characters. */
  readonly key: string;
  /** The key's 32 bytes. */
  readonly publicKey: Uint8Array<ArrayBuffer>;
  /** When the plugin signed, whole seconds since the Unix epoch. */
  readonly at: number;
  /** The signature's 64 bytes. */
  readonly signature: Uint8Array<ArrayBuffer>;
}

/** Why signing headers were refused. */
export type SignedRefusal = "key" | "number" | "sig";

/** The outcome of parsing signing headers. */
export type SignedParse =
  | { readonly ok: true; readonly request: SignedRequest }
  | { readonly ok: false; readonly reason: SignedRefusal };

/** Why well-formed signing headers do not vouch for a body. */
export type SignedFailure = "stale" | "signature";

/**
 * The text a plugin hashes and signs to register its key. It names the
 * address, so a registration made for one catalog is worth nothing to
 * another, and differs from a sign-in's text, so neither passes as the other.
 *
 * @param url - The registration route's address, without query or fragment.
 * @param request - The request's key, time and nonce.
 * @returns The text.
 */
export function registrationText(
  url: string,
  request: Pick<SessionRequest, "key" | "at" | "nonce">,
): string {
  return `bookclerk-catalog-register:v1:${url}:${request.key}:${request.at}:${request.nonce}`;
}

/**
 * Checks a registration's time, work and signature, cheapest first.
 *
 * @param url - The address the request was sent to, without query or fragment.
 * @param request - The parsed body (parseSessionRequest reads it).
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns Why the key is not registered, or undefined when it is.
 */
export function registrationFailure(
  url: string,
  request: SessionRequest,
  now: number,
): Promise<SessionFailure | undefined> {
  return proofFailure(registrationText(url, request), request, now, REGISTRATION_WORK_BITS);
}

/**
 * Parses the signing headers of a contribution.
 *
 * @param headers - The three header values.
 * @returns The request, or why it was refused: a key or signature that is
 *   not canonical base64url of its length, or a time that is not a whole
 *   number written in plain digits.
 */
export function parseSignedHeaders(headers: SignedHeaders): SignedParse {
  const publicKey = fixedBytes(headers.key, PUBLIC_KEY_BYTES);
  if (headers.key === null || publicKey === undefined) return { ok: false, reason: "key" };
  // Plain digits without a leading zero, at most 2^53 - 1.
  if (headers.at === null || !/^(0|[1-9][0-9]{0,15})$/.test(headers.at))
    return { ok: false, reason: "number" };
  const at = Number(headers.at);
  if (!Number.isSafeInteger(at)) return { ok: false, reason: "number" };
  const signature = fixedBytes(headers.signature, SIGNATURE_BYTES);
  if (signature === undefined) return { ok: false, reason: "sig" };
  return { ok: true, request: { key: headers.key, publicKey, at, signature } };
}

/**
 * The text a plugin signs for one contribution.
 *
 * @param url - The address the request is sent to, without query or fragment.
 * @param request - The request's key and time.
 * @param bodyDigest - SHA-256 of the body's bytes.
 * @returns The text.
 */
export function signedText(
  url: string,
  request: Pick<SignedRequest, "key" | "at">,
  bodyDigest: Uint8Array,
): string {
  return `bookclerk-catalog-signed:v1:${url}:${request.key}:${request.at}:${base64Url(bodyDigest)}`;
}

/**
 * Checks a contribution's time and signature.
 *
 * @param url - The address the request was sent to, without query or fragment.
 * @param request - The parsed headers.
 * @param bodyDigest - SHA-256 of the body's bytes as received.
 * @param now - Current time, whole seconds since the Unix epoch.
 * @returns Why the headers do not vouch for the body, or undefined when
 *   they do.
 */
export async function signedFailure(
  url: string,
  request: SignedRequest,
  bodyDigest: Uint8Array,
  now: number,
): Promise<SignedFailure | undefined> {
  if (Math.abs(now - request.at) > SESSION_SKEW) return "stale";
  const text = new TextEncoder().encode(signedText(url, request, bodyDigest));
  return (await signedBy(request.publicKey, request.signature, text)) ? undefined : "signature";
}
