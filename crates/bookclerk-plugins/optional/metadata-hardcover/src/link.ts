/**
 * Linking a Hardcover account through the sign-in relay, and keeping the
 * link fresh.
 *
 * `start` registers a sign-in with the relay: redirect mode when the host
 * pinned the library's public origin (the browser comes back to the host's
 * sign-in route, which hands the request to `request`), pickup mode
 * otherwise (the relay seals the code to a key only this isolate holds, and
 * `complete` polls for it). `complete` then trades the code for tokens with
 * the PKCE verifier, which never leaves the isolate, and asks Hardcover who
 * signed in. `refresh` renews the access token with the rotating refresh
 * token.
 */

import type { Fetch } from "./client.ts";
import { MAX_BODY_BYTES, readCapped } from "./client.ts";
import { GRAPHQL_URL, ProviderFailure, userAgent } from "./hardcover.ts";
import {
  CALLBACK_SEGMENT,
  PICKUP_POLL_MS,
  PICKUP_WAIT_MS,
  RELAY_ORIGIN,
  SCOPES,
  TOKEN_URL,
  base64Url,
  parseCallbackTarget,
  parseMe,
  parseRelaySession,
  parseTokenReply,
  openPickup,
  pickupKey,
  pkce,
  type Callback,
  type Credentials,
  type Me,
  type PickupKey,
  type RelaySession,
} from "./signin.ts";

/** Longest one relay or token request may take, in milliseconds. */
const REQUEST_TIMEOUT_MS = 30_000;

/** How the link reaches the relay and Hardcover. */
export interface LinkOptions {
  /** `fetch` to call. */
  readonly fetch: Fetch;
  /** Plugin version, sent in `User-Agent`. */
  readonly version: string;
  /** Waits `ms` milliseconds (the tests pass one that does not). */
  readonly sleep: (ms: number) => Promise<void>;
  /** The current time, UTC Unix milliseconds. */
  readonly now: () => number;
}

/** One sign-in between `start` and `complete`. */
interface Pending {
  /** What the relay answered. */
  readonly relay: RelaySession;
  /** The PKCE verifier. */
  readonly verifier: string;
  /** The host's sign-in path (redirect mode), for matching the callback. */
  readonly path: string;
  /** The pickup key (pickup mode). */
  readonly key?: PickupKey;
  /** Settles with the callback once the browser brings it (redirect mode). */
  readonly arrived: Promise<Callback>;
  /** Resolves {@link Pending.arrived}. */
  readonly arrive: (callback: Callback) => void;
}

/** Sign-ins in progress in this isolate, by relay session id. */
const pending = new Map<string, Pending>();

/**
 * Sends one request and reads a JSON body no larger than the client's cap.
 *
 * @param options - How to reach the network.
 * @param url - Where.
 * @param init - The request.
 * @returns HTTP status and parsed body (`undefined` when not JSON).
 * @throws {ProviderFailure} `unavailable` when the request fails.
 */
async function call(
  options: LinkOptions,
  url: string,
  init: RequestInit,
): Promise<{ status: number; body: unknown }> {
  let response: Response;
  try {
    response = await options.fetch(url, {
      ...init,
      headers: {
        ...(init.headers as Record<string, string>),
        "user-agent": userAgent(options.version),
      },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      redirect: "manual",
    });
  } catch (err) {
    const reason = err instanceof Error ? err.message : String(err);
    throw new ProviderFailure("unavailable", `request to ${new URL(url).host} failed: ${reason}`);
  }
  const bytes = await readCapped(response, MAX_BODY_BYTES).catch(() => undefined);
  let body: unknown;
  try {
    body =
      bytes === undefined ? undefined : (JSON.parse(new TextDecoder().decode(bytes)) as unknown);
  } catch {
    body = undefined;
  }
  return { status: response.status, body };
}

/**
 * Registers a sign-in with the relay and returns where the browser goes.
 *
 * @param options - How to reach the network.
 * @param signIn - The host's sign-in path, and the library's pinned public
 *   origin when it has one.
 * @returns The session id and the relay's start URL.
 * @throws {ProviderFailure} `unavailable` when the relay refuses or answers
 *   something that is not a session.
 */
export async function start(
  options: LinkOptions,
  signIn: { path: string; origin?: string | undefined },
): Promise<{ sessionId: string; url: string }> {
  const code = await pkce();
  const origin = (signIn.origin ?? "").replace(/\/+$/, "");
  const redirect = origin !== "" && signIn.path !== "";
  const key = redirect ? undefined : await pickupKey();
  const registration = redirect
    ? {
        provider: "hardcover",
        challenge: code.challenge,
        scopes: SCOPES,
        mode: "redirect",
        returnUrl: origin + signIn.path + CALLBACK_SEGMENT,
      }
    : {
        provider: "hardcover",
        challenge: code.challenge,
        scopes: SCOPES,
        mode: "pickup",
        pickupKey: base64Url((key as PickupKey).publicKey),
      };
  const answer = await call(options, `${RELAY_ORIGIN}/v1/sessions`, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify(registration),
  });
  const relay = answer.status === 201 ? parseRelaySession(answer.body, !redirect) : undefined;
  if (relay === undefined) {
    throw new ProviderFailure(
      "unavailable",
      `the sign-in relay refused the sign-in (HTTP ${answer.status})`,
    );
  }
  let arrive: (callback: Callback) => void = () => {};
  const arrived = new Promise<Callback>((resolve) => {
    arrive = resolve;
  });
  pending.set(relay.session, {
    relay,
    verifier: code.verifier,
    path: signIn.path,
    ...(key === undefined ? {} : { key }),
    arrived,
    arrive,
  });
  return { sessionId: relay.session, url: relay.startUrl };
}

/** A small page that tells the person they are done. */
function donePage(message: string): Uint8Array {
  return new TextEncoder().encode(
    `<!doctype html><meta charset="utf-8"><title>Hardcover</title><p>${message}</p>`,
  );
}

/**
 * Answers one browser request under the host's sign-in path: the relay's
 * redirect back with the code (redirect mode).
 *
 * @param sessionId - The session `start` returned.
 * @param target - Path and query.
 * @returns HTTP status, an HTML body, and whether the code arrived, which
 *   ends the browser's part.
 */
export function request(
  sessionId: string,
  target: string,
): { status: number; body: Uint8Array; finished: boolean } {
  const session = pending.get(sessionId);
  const callback =
    session === undefined || session.key !== undefined
      ? undefined
      : parseCallbackTarget(target, session.path, session.relay.session);
  if (session === undefined || callback === undefined) {
    return {
      status: 404,
      body: donePage("This sign-in link is not known here."),
      finished: false,
    };
  }
  session.arrive(callback);
  return {
    status: 200,
    body: donePage(
      callback.kind === "code"
        ? "Hardcover is linked. You can close this tab."
        : "The sign-in was not finished. You can close this tab.",
    ),
    finished: callback.kind === "code",
  };
}

/**
 * Waits for the pickup of one sign-in.
 *
 * @param options - How to reach the network.
 * @param session - The sign-in.
 * @returns The callback.
 * @throws {ProviderFailure} `unavailable` when the relay forgets the sign-in
 *   or the wait runs out.
 */
async function pickUp(options: LinkOptions, session: Pending): Promise<Callback> {
  const pickup = session.relay.pickup;
  const key = session.key;
  if (pickup === undefined || key === undefined) {
    throw new ProviderFailure("unavailable", "this sign-in has no pickup");
  }
  const deadline = options.now() + PICKUP_WAIT_MS;
  while (options.now() < deadline) {
    await options.sleep(PICKUP_POLL_MS);
    const answer = await call(options, pickup.url, {
      method: "GET",
      headers: { authorization: `Bearer ${pickup.secret}`, accept: "application/json" },
    });
    if (answer.status === 202 || answer.status === 429) continue;
    const sealed =
      answer.status === 200 && typeof answer.body === "object" && answer.body !== null
        ? (answer.body as Record<string, unknown>)["sealed"]
        : undefined;
    const callback = typeof sealed === "string" ? await openPickup(key, sealed) : undefined;
    if (callback !== undefined) return callback;
    throw new ProviderFailure(
      "unavailable",
      `the sign-in relay could not hand the sign-in back (HTTP ${answer.status})`,
    );
  }
  throw new ProviderFailure("unavailable", "the sign-in was not finished within ten minutes");
}

/**
 * Asks Hardcover who a token belongs to.
 *
 * @param options - How to reach the network.
 * @param accessToken - The token.
 * @returns The account.
 * @throws {ProviderFailure} When Hardcover refuses or names no one.
 */
async function whoAmI(options: LinkOptions, accessToken: string): Promise<Me> {
  const answer = await call(options, GRAPHQL_URL, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "application/json",
      authorization: `Bearer ${accessToken}`,
    },
    body: JSON.stringify({ query: "query Me { me { id username } }" }),
  });
  const me = answer.status === 200 ? parseMe(answer.body) : undefined;
  if (me === undefined) {
    throw new ProviderFailure(
      "unauthorized",
      `Hardcover did not say who signed in (HTTP ${answer.status})`,
    );
  }
  return me;
}

/**
 * Sends one token request.
 *
 * @param options - How to reach the network.
 * @param form - The form fields.
 * @param clientId - The client id.
 * @param previousRefresh - The refresh token sent, if any.
 * @returns The new sign-in.
 * @throws {ProviderFailure} `unauthorized` when Hardcover refuses the grant,
 *   `rate_limited` on HTTP 429, `unavailable` otherwise.
 */
async function token(
  options: LinkOptions,
  form: Record<string, string>,
  clientId: string,
  previousRefresh?: string,
): Promise<Credentials> {
  const answer = await call(options, TOKEN_URL, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" },
    body: new URLSearchParams({ ...form, client_id: clientId }).toString(),
  });
  if (answer.status === 400 || answer.status === 401) {
    throw new ProviderFailure(
      "unauthorized",
      "Hardcover refused the sign-in; link the account again",
    );
  }
  if (answer.status === 429) {
    throw new ProviderFailure("rate_limited", "Hardcover asked for fewer requests (HTTP 429)");
  }
  const credentials =
    answer.status === 200
      ? parseTokenReply(answer.body, clientId, options.now(), previousRefresh)
      : undefined;
  if (credentials === undefined) {
    throw new ProviderFailure(
      "unavailable",
      `Hardcover's token answer was not usable (HTTP ${answer.status})`,
    );
  }
  return credentials;
}

/**
 * Finishes a sign-in: waits for the code, trades it for tokens and names
 * the account.
 *
 * @param options - How to reach the network.
 * @param sessionId - The session `start` returned.
 * @returns The account and its sign-in.
 * @throws {ProviderFailure} When the sign-in is unknown, was declined, or a
 *   request fails.
 */
export async function complete(
  options: LinkOptions,
  sessionId: string,
): Promise<{ me: Me; credentials: Credentials }> {
  const session = pending.get(sessionId);
  if (session === undefined) throw new ProviderFailure("invalid_params", "unknown sign-in");
  try {
    const callback =
      session.key === undefined ? await session.arrived : await pickUp(options, session);
    if (callback.kind === "error") {
      throw new ProviderFailure(
        "unauthorized",
        `Hardcover did not link the account (${callback.error})`,
      );
    }
    const credentials = await token(
      options,
      {
        grant_type: "authorization_code",
        code: callback.code,
        redirect_uri: session.relay.redirectUri,
        code_verifier: session.verifier,
      },
      session.relay.clientId,
    );
    return { me: await whoAmI(options, credentials.accessToken), credentials };
  } finally {
    pending.delete(sessionId);
  }
}

/**
 * Renews a sign-in when its access token expires within `withinMs`.
 *
 * Hardcover rotates the refresh token on every use and revokes the whole
 * chain when an old one is presented again, so the host refreshes one
 * account at a time and stores the answer before the next call.
 *
 * @param options - How to reach the network.
 * @param credentials - The stored sign-in.
 * @param withinMs - Refresh when the token expires within this many ms.
 * @returns The renewed sign-in, or `undefined` when it is still good.
 * @throws {ProviderFailure} When Hardcover refuses or the request fails.
 */
export async function refresh(
  options: LinkOptions,
  credentials: Credentials,
  withinMs: number,
): Promise<Credentials | undefined> {
  if (credentials.expiresAtMs - options.now() > withinMs) return undefined;
  return token(
    options,
    { grant_type: "refresh_token", refresh_token: credentials.refreshToken },
    credentials.clientId,
    credentials.refreshToken,
  );
}

/**
 * Forgets every sign-in in progress (tests).
 *
 * @internal
 */
export function resetPending(): void {
  pending.clear();
}
