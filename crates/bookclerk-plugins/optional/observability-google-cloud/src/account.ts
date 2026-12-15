/**
 * Google sign-in: a service account's JSON key, exchanged for an access
 * token through a signed JWT, or the Compute Engine metadata server's
 * token for the instance's own service account.
 *
 * {@link parseServiceAccountKey} is sans-IO over the key's text (an
 * operator secret, checked before use); {@link signedAssertion} signs with
 * WebCrypto, so the private key never leaves the isolate's crypto.
 *
 * @module
 */

import { requestToken, type AccessToken } from "@bookclerk/cloud-telemetry/oauth";
import type { Fetcher } from "@bookclerk/cloud-telemetry/send";

/** Google's OAuth token endpoint, the only one a key may name. */
export const TOKEN_URI = "https://oauth2.googleapis.com/token";

/** The scope asked for: every API the account's roles allow. */
export const SCOPE = "https://www.googleapis.com/auth/cloud-platform";

/** The metadata server's token URL for the instance's service account. */
export const METADATA_TOKEN_URL =
  "http://169.254.169.254/computeMetadata/v1/instance/service-accounts/default/token";

/** Largest key accepted, in characters; real ones are about 2.3 KiB. */
export const MAX_KEY_CHARS = 16_384;

/** How long a signed assertion is good for, in seconds (Google's maximum). */
const ASSERTION_LIFETIME_SECONDS = 3_600;

/** A key the operator must replace. */
export class KeyError extends Error {
  override readonly name = "KeyError";
}

/** The parts of a service account key this plugin uses. */
export interface ServiceAccountKey {
  /** `client_email`: the account, the assertion's issuer. */
  clientEmail: string;
  /** `private_key_id`: names the key in the assertion's header. */
  privateKeyId: string;
  /** `private_key`: the PKCS #8 key, DER-encoded. */
  privateKey: Uint8Array<ArrayBuffer>;
  /** `project_id`: the account's project. */
  projectId: string;
}

/** A project ID: 6 to 30 lower-case letters, digits and hyphens. */
export const PROJECT_ID = /^[a-z][a-z0-9-]{4,28}[a-z0-9]$/;

/**
 * Reads one string field of the key.
 *
 * @param fields - The key's fields.
 * @param name - The field.
 * @returns Its value.
 * @throws {KeyError} When it is missing or not a string.
 */
function field(fields: Record<string, unknown>, name: string): string {
  const value = fields[name];
  if (typeof value !== "string" || value.trim() === "") {
    throw new KeyError(`the service account key has no ${name}`);
  }
  return value.trim();
}

/**
 * Reads a service account key.
 *
 * @param text - The key file's text.
 * @returns The parts used.
 * @throws {KeyError} When it is not a service account key, names a token
 *   endpoint other than Google's, or its private key is not PEM PKCS #8.
 *   The message never repeats the key.
 */
export function parseServiceAccountKey(text: string): ServiceAccountKey {
  if (text.length > MAX_KEY_CHARS) throw new KeyError("the service account key is too long");
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new KeyError("the service account key is not JSON; paste the whole key file");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new KeyError("the service account key is not a JSON object");
  }
  const fields = parsed as Record<string, unknown>;
  if (fields["type"] !== "service_account") {
    throw new KeyError("the key is not a service account key (type service_account)");
  }
  const tokenUri = fields["token_uri"];
  if (tokenUri !== undefined && tokenUri !== TOKEN_URI) {
    throw new KeyError(`the key's token_uri must be ${TOKEN_URI}`);
  }
  const clientEmail = field(fields, "client_email");
  if (!/^[\x21-\x7e]{1,256}$/.test(clientEmail) || !clientEmail.includes("@")) {
    throw new KeyError("the key's client_email is not an account");
  }
  const privateKeyId = field(fields, "private_key_id");
  if (!/^[A-Za-z0-9]{1,128}$/.test(privateKeyId)) {
    throw new KeyError("the key's private_key_id is malformed");
  }
  const projectId = field(fields, "project_id");
  if (!PROJECT_ID.test(projectId)) throw new KeyError("the key's project_id is malformed");
  return {
    clientEmail,
    privateKeyId,
    privateKey: pemToDer(field(fields, "private_key")),
    projectId,
  };
}

/**
 * Decodes a PEM `PRIVATE KEY` block.
 *
 * @param pem - The PEM text.
 * @returns The DER bytes.
 * @throws {KeyError} When it is not one PKCS #8 block of base64.
 */
function pemToDer(pem: string): Uint8Array<ArrayBuffer> {
  const match = /^-----BEGIN PRIVATE KEY-----([A-Za-z0-9+/=\s]+)-----END PRIVATE KEY-----$/.exec(
    pem.trim(),
  );
  if (match === null) throw new KeyError("the key's private_key is not a PEM PRIVATE KEY");
  let binary: string;
  try {
    binary = atob((match[1] ?? "").replace(/\s+/g, ""));
  } catch {
    throw new KeyError("the key's private_key is not base64");
  }
  const der = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) der[i] = binary.charCodeAt(i);
  return der;
}

/**
 * Base64url without padding.
 *
 * @param bytes - The bytes.
 * @returns The text.
 */
function base64url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/**
 * Imports a key's private key for RS256 signing; the health check uses it
 * too, so a key WebCrypto refuses is found without a request.
 *
 * @param key - The service account key.
 * @returns The signing key.
 * @throws {KeyError} When WebCrypto refuses the private key.
 */
export async function importSigner(key: ServiceAccountKey): Promise<CryptoKey> {
  try {
    return await crypto.subtle.importKey(
      "pkcs8",
      key.privateKey,
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      false,
      ["sign"],
    );
  } catch {
    throw new KeyError("the key's private_key is not an RSA key");
  }
}

/**
 * Builds and signs the JWT a key exchanges for a token (RFC 7523).
 *
 * @param key - The service account key.
 * @param nowMs - The clock.
 * @returns The compact JWT.
 * @throws {KeyError} When WebCrypto refuses the private key.
 */
export async function signedAssertion(key: ServiceAccountKey, nowMs: number): Promise<string> {
  const encoder = new TextEncoder();
  const iat = Math.floor(nowMs / 1000);
  const header = { alg: "RS256", typ: "JWT", kid: key.privateKeyId };
  const claims = {
    iss: key.clientEmail,
    scope: SCOPE,
    aud: TOKEN_URI,
    iat,
    exp: iat + ASSERTION_LIFETIME_SECONDS,
  };
  const unsigned = `${base64url(encoder.encode(JSON.stringify(header)))}.${base64url(
    encoder.encode(JSON.stringify(claims)),
  )}`;
  const signer = await importSigner(key);
  const signature = await crypto.subtle.sign("RSASSA-PKCS1-v1_5", signer, encoder.encode(unsigned));
  return `${unsigned}.${base64url(new Uint8Array(signature))}`;
}

/**
 * Exchanges a key for an access token.
 *
 * @param key - The service account key.
 * @param fetcher - Sends the request.
 * @param now - The clock.
 * @returns The token.
 * @throws {TokenError} When Google refuses or cannot be reached.
 * @throws {KeyError} When the private key is unusable.
 */
export async function keyToken(
  key: ServiceAccountKey,
  fetcher: Fetcher,
  now: () => number = Date.now,
): Promise<AccessToken> {
  const body = new URLSearchParams({
    grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer",
    assertion: await signedAssertion(key, now()),
  });
  return requestToken(
    fetcher,
    TOKEN_URI,
    {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: body.toString(),
    },
    "Google token",
    now,
  );
}

/**
 * Asks the metadata server for the instance's service account token.
 *
 * @param fetcher - Sends the request.
 * @param now - The clock.
 * @returns The token.
 * @throws {TokenError} When the server refuses or cannot be reached (off
 *   Google Cloud, the request fails and is reported as retryable).
 */
export function metadataToken(
  fetcher: Fetcher,
  now: () => number = Date.now,
): Promise<AccessToken> {
  return requestToken(
    fetcher,
    METADATA_TOKEN_URL,
    { method: "GET", headers: { "metadata-flavor": "Google" } },
    "Compute Engine metadata token",
    now,
  );
}
