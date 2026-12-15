/**
 * OAuth 2.0 access tokens for the cloud destinations: requesting one,
 * reading the reply, and keeping it in the isolate until shortly before it
 * expires.
 *
 * Google's token endpoint and metadata server, Microsoft Entra ID and the
 * Azure instance metadata service all answer a token request with the same
 * JSON object (`access_token`, `expires_in`, `token_type`), and their
 * errors with `error` and `error_description`. The readers here are
 * sans-IO: {@link parseTokenReply} and {@link tokenErrorText} take the
 * reply's bytes, so the fuzz target and the tests drive the code the
 * plugins run. A reply is untrusted input: it is bounded, and nothing of it
 * but a checked token and a cleaned, clipped error text goes further.
 *
 * Tokens are cached in memory only, never in KV: a bearer token must not
 * rest in the library database. A plugin that sleeps asks for a new one
 * when it wakes.
 *
 * @module
 */

import type { ObservabilityOutcome } from "@bookclerk/plugin-sdk/workerd";

import type { Fetcher } from "./send.ts";

/** Largest token reply read, in bytes; real ones are a few KiB. */
export const MAX_TOKEN_REPLY_BYTES = 65_536;

/** Longest access token accepted, in characters. */
export const MAX_ACCESS_TOKEN_CHARS = 16_384;

/** Longest error text passed on, in characters. */
export const MAX_ERROR_TEXT_CHARS = 200;

/** Longest lifetime believed, in seconds (a day); longer is clipped. */
export const MAX_EXPIRES_IN_SECONDS = 86_400;

/** Lifetime assumed when a reply names none, in seconds. */
export const DEFAULT_EXPIRES_IN_SECONDS = 3_600;

/** How long before expiry a token is replaced, at most, in milliseconds. */
export const REFRESH_BEFORE_MS = 5 * 60 * 1000;

/** Longest one token request may take, in milliseconds. */
export const TOKEN_TIMEOUT_MS = 10_000;

/** A bearer token and when it stops working. */
export interface AccessToken {
  /** The token, sent as `Authorization: Bearer <value>`. */
  value: string;
  /** When it expires, in milliseconds since the epoch. */
  expiresAtMs: number;
}

/** A token reply that cannot be used. */
export class TokenReplyError extends Error {
  override readonly name = "TokenReplyError";
}

/**
 * Getting a token failed. `retry` says whether trying again later may
 * work (a network failure, throttling, a server error) or the settings or
 * the grant must change first.
 */
export class TokenError extends Error {
  override readonly name = "TokenError";
  /** Whether a later attempt may succeed. */
  readonly retry: boolean;

  /**
   * @param message - What failed, for the operator; never a secret.
   * @param retry - Whether a later attempt may succeed.
   */
  constructor(message: string, retry: boolean) {
    super(message);
    this.retry = retry;
  }
}

/** Visible ASCII: what a bearer token may hold. */
const TOKEN_CHARS = /^[\x21-\x7e]+$/;

/**
 * Reads a token reply.
 *
 * @param bytes - The reply's body.
 * @param nowMs - The clock, in milliseconds since the epoch.
 * @returns The token and its expiry. `expires_in` may be a number or a
 *   decimal string (the Azure metadata service sends strings); absent, an
 *   hour is assumed; it is clipped to a day.
 * @throws {TokenReplyError} When the body is too large, not a JSON
 *   object, has no usable `access_token`, names a token type other than
 *   Bearer, or has an `expires_in` that is not a positive whole number.
 */
export function parseTokenReply(bytes: Uint8Array, nowMs: number): AccessToken {
  if (bytes.length > MAX_TOKEN_REPLY_BYTES) throw new TokenReplyError("reply is too large");
  let reply: unknown;
  try {
    reply = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw new TokenReplyError("reply is not JSON");
  }
  if (typeof reply !== "object" || reply === null || Array.isArray(reply)) {
    throw new TokenReplyError("reply is not a JSON object");
  }
  const fields = reply as Record<string, unknown>;
  const token = fields["access_token"];
  if (typeof token !== "string" || token === "") {
    throw new TokenReplyError("reply has no access_token");
  }
  if (token.length > MAX_ACCESS_TOKEN_CHARS || !TOKEN_CHARS.test(token)) {
    throw new TokenReplyError("access_token is not a bearer token");
  }
  const type = fields["token_type"];
  if (type !== undefined && (typeof type !== "string" || type.toLowerCase() !== "bearer")) {
    throw new TokenReplyError("token_type is not Bearer");
  }
  return { value: token, expiresAtMs: nowMs + expiresIn(fields["expires_in"]) * 1000 };
}

/**
 * Reads `expires_in`.
 *
 * @param value - The field.
 * @returns The lifetime in seconds, clipped to {@link MAX_EXPIRES_IN_SECONDS}.
 * @throws {TokenReplyError} When it is not a positive whole number.
 */
function expiresIn(value: unknown): number {
  if (value === undefined) return DEFAULT_EXPIRES_IN_SECONDS;
  let seconds: number;
  if (typeof value === "number") seconds = value;
  else if (typeof value === "string" && /^[0-9]{1,12}$/.test(value)) seconds = Number(value);
  else throw new TokenReplyError("expires_in is not a number");
  if (!Number.isSafeInteger(seconds) || seconds <= 0) {
    throw new TokenReplyError("expires_in is not a positive whole number");
  }
  return Math.min(seconds, MAX_EXPIRES_IN_SECONDS);
}

/**
 * The error a failed token reply names, cleaned for a message.
 *
 * @param bytes - The reply's body.
 * @returns `error: error_description` (or either alone) with control and
 *   non-ASCII characters replaced and the text clipped to
 *   {@link MAX_ERROR_TEXT_CHARS}; empty when the reply names nothing.
 */
export function tokenErrorText(bytes: Uint8Array): string {
  if (bytes.length > MAX_TOKEN_REPLY_BYTES) return "";
  let reply: unknown;
  try {
    reply = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return "";
  }
  if (typeof reply !== "object" || reply === null || Array.isArray(reply)) return "";
  const fields = reply as Record<string, unknown>;
  // Google's APIs nest the error: {"error": {"message": ...}}.
  const nested =
    typeof fields["error"] === "object" && fields["error"] !== null
      ? (fields["error"] as Record<string, unknown>)["message"]
      : undefined;
  const parts = [
    typeof fields["error"] === "string" ? fields["error"] : nested,
    fields["error_description"],
  ].filter((part): part is string => typeof part === "string" && part.trim() !== "");
  return clean(parts.join(": "));
}

/**
 * Makes untrusted text safe to show: visible ASCII and spaces only,
 * clipped.
 *
 * @param text - The text.
 * @returns The cleaned text.
 */
function clean(text: string): string {
  const visible = text.replace(/[^\x20-\x7e]/g, " ").trim();
  return visible.length > MAX_ERROR_TEXT_CHARS
    ? `${visible.slice(0, MAX_ERROR_TEXT_CHARS - 1)}…`
    : visible;
}

/**
 * Reads at most `limit` bytes of a reply.
 *
 * @param response - The reply.
 * @param limit - The most bytes kept.
 * @returns The body, or `null` when it is longer than `limit` (the rest is
 *   cancelled).
 */
export async function readBounded(
  response: Response,
  limit: number,
): Promise<Uint8Array<ArrayBuffer> | null> {
  if (response.body === null) return new Uint8Array();
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}

/**
 * Requests a token and reads the reply.
 *
 * @param fetcher - Sends the request.
 * @param url - The token endpoint.
 * @param init - Method, headers and body; the timeout and `redirect:
 *   "manual"` are added.
 * @param what - Names the endpoint in errors, such as `Entra ID token`.
 * @param nowMs - The clock.
 * @returns The token.
 * @throws {TokenError} Retryable for a network failure, timeout, `408`,
 *   `429` or `5xx`; otherwise not, with the reply's error text.
 */
export async function requestToken(
  fetcher: Fetcher,
  url: string,
  init: RequestInit,
  what: string,
  nowMs: () => number = Date.now,
): Promise<AccessToken> {
  let response: Response;
  let bytes: Uint8Array | null;
  try {
    response = await fetcher(url, {
      ...init,
      redirect: "manual",
      signal: AbortSignal.timeout(TOKEN_TIMEOUT_MS),
    });
    bytes = await readBounded(response, MAX_TOKEN_REPLY_BYTES);
  } catch (err) {
    throw new TokenError(
      `${what}: ${err instanceof Error ? clean(err.message) : "network failure"}`,
      true,
    );
  }
  const { status } = response;
  if (status >= 200 && status < 300) {
    if (bytes === null) throw new TokenError(`${what}: reply is too large`, false);
    try {
      return parseTokenReply(bytes, nowMs());
    } catch (err) {
      if (err instanceof TokenReplyError) throw new TokenError(`${what}: ${err.message}`, false);
      throw err;
    }
  }
  const detail = bytes === null ? "" : tokenErrorText(bytes);
  const retry = status === 408 || status === 429 || status >= 500;
  throw new TokenError(`${what}: HTTP ${status}${detail === "" ? "" : ` (${detail})`}`, retry);
}

/**
 * One token source with its cached token. Concurrent callers share one
 * request; a token is replaced {@link REFRESH_BEFORE_MS} (or half its
 * lifetime, if shorter) before it expires.
 */
export class TokenCache {
  /** The cached token. */
  #token: AccessToken | null = null;
  /** The request in flight, shared by concurrent callers. */
  #pending: Promise<AccessToken> | null = null;
  /** When the cached token was fetched. */
  #fetchedAtMs = 0;
  /** Requests a new token. */
  readonly #fetchToken: () => Promise<AccessToken>;
  /** The clock. */
  readonly #now: () => number;

  /**
   * @param fetchToken - Requests a new token.
   * @param now - The clock.
   */
  constructor(fetchToken: () => Promise<AccessToken>, now: () => number = Date.now) {
    this.#fetchToken = fetchToken;
    this.#now = now;
  }

  /**
   * A token that is good for a while yet.
   *
   * @returns The token's value.
   * @throws {TokenError} When a new token is needed and cannot be had.
   */
  async get(): Promise<string> {
    return (await this.take()).value;
  }

  /**
   * A token that is good for a while yet, and whether it was fetched for
   * this call (or a concurrent one it joined) rather than taken from the
   * cache.
   *
   * @returns The token's value and whether it is fresh.
   * @throws {TokenError} When a new token is needed and cannot be had.
   */
  async take(): Promise<TokenLease> {
    const token = this.#token;
    if (token !== null) {
      const margin = Math.min(REFRESH_BEFORE_MS, (token.expiresAtMs - this.#fetchedAtMs) / 2);
      if (token.expiresAtMs - margin > this.#now()) return { value: token.value, fresh: false };
    }
    this.#pending ??= (async () => {
      const startedAt = this.#now();
      try {
        const fresh = await this.#fetchToken();
        this.#token = fresh;
        this.#fetchedAtMs = startedAt;
        return fresh;
      } finally {
        this.#pending = null;
      }
    })();
    return { value: (await this.#pending).value, fresh: true };
  }

  /**
   * Forgets the cached token, after a receiver refused it.
   *
   * @param value - The refused token; a newer one cached since is kept.
   *   Omitted, the cached token is dropped whatever it is.
   */
  clear(value?: string): void {
    if (value === undefined || this.#token?.value === value) this.#token = null;
  }
}

/** A token handed to one send. */
export interface TokenLease {
  /** The token's value. */
  value: string;
  /** Whether it was fetched just now rather than taken from the cache. */
  fresh: boolean;
}

/**
 * The outcome of a batch whose token could not be had.
 *
 * @param err - What getting the token threw.
 * @returns `retry` or `failed` with the error's message.
 * @throws {unknown} `err` itself when it is not a {@link TokenError}.
 */
export function tokenOutcome(err: unknown): ObservabilityOutcome {
  if (!(err instanceof TokenError)) throw err;
  return err.retry
    ? { kind: "retry", value: { message: err.message } }
    : { kind: "failed", value: err.message };
}

/**
 * The outcome of a batch the receiver answered, after a refused token.
 *
 * A `401` means the receiver no longer takes the token (revoked, rotated
 * or expired early): the token is dropped. A batch sent with a cached
 * token is sent again, so it goes with a new token rather than being
 * lost, whatever attempt it is on. A token fetched just for this send and
 * refused at once will not do better next time: that batch fails as the
 * receiver said.
 *
 * @param outcome - What the receiver's answer means.
 * @param lease - The token the batch was sent with.
 * @param tokens - The cache the token came from.
 * @returns `outcome`, or `retry` for a cached token refused with `401`.
 */
export function afterTokenRefused(
  outcome: ObservabilityOutcome,
  lease: TokenLease,
  tokens: TokenCache,
): ObservabilityOutcome {
  if (outcome.kind !== "failed" || !/^HTTP 401\b/.test(outcome.value)) return outcome;
  tokens.clear(lease.value);
  return lease.fresh
    ? outcome
    : { kind: "retry", value: { message: `${outcome.value}; signing in again` } };
}

/** How many credential sources one isolate keeps at once. */
export const MAX_CACHED_SOURCES = 8;

/**
 * The value cached under `key`, made when absent. Each instance of a
 * plugin in the isolate keeps its own source, so instances with different
 * credentials do not throw away each other's tokens; the least recently
 * used is dropped past {@link MAX_CACHED_SOURCES}.
 *
 * @param cache - The isolate's cache.
 * @param key - What the source is built from (the credentials).
 * @param make - Builds a new source.
 * @returns The cached or new value.
 */
export function cachedSource<V>(cache: Map<string, V>, key: string, make: () => V): V {
  let value = cache.get(key);
  if (value === undefined) {
    value = make();
  } else {
    cache.delete(key);
  }
  cache.set(key, value);
  while (cache.size > MAX_CACHED_SOURCES) {
    const oldest = cache.keys().next();
    if (oldest.done === true) break;
    cache.delete(oldest.value);
  }
  return value;
}
