/**
 * Linking a Hardcover account through the sign-in relay, and keeping the
 * link fresh.
 *
 * `start` registers a sign-in with the relay, with a key only this isolate
 * holds, and sends the browser to a page of its own under the host's
 * sign-in path. `request` serves that page: a link to the relay, which
 * leads on to Hardcover, and a box for the finish code the relay shows
 * afterwards. The relay gives the sealed authorization code only for the
 * right finish code, so an approval links an account to the library its
 * owner typed the code into, and to no other. `complete` then trades the
 * authorization code for tokens with the PKCE verifier, which never leaves
 * the isolate, and asks Hardcover who signed in. `refresh` renews the
 * access token with the rotating refresh token.
 */

import type { Fetch } from "./client.ts";
import { MAX_BODY_BYTES, readCapped } from "./client.ts";
import { GRAPHQL_URL, ProviderFailure, userAgent } from "./hardcover.ts";
import {
  RELAY_ORIGIN,
  SCOPES,
  SIGN_IN_WAIT_MS,
  TOKEN_URL,
  base64Url,
  openPickup,
  parseFinishForm,
  parseMe,
  parsePickupReply,
  parseRelaySession,
  parseTokenReply,
  pickupKey,
  pkce,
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
  /** Calls `fire` after `ms` milliseconds, unless the answer is called first. */
  readonly timer: (ms: number, fire: () => void) => () => void;
  /** The current time, UTC Unix milliseconds. */
  readonly now: () => number;
}

/** One sign-in between `start` and `complete`. */
interface Pending {
  /** What the relay answered. */
  readonly relay: RelaySession;
  /** The PKCE verifier. */
  readonly verifier: string;
  /** The host's sign-in path, where the page is served. */
  readonly path: string;
  /** The key the relay seals the authorization code to. */
  readonly key: PickupKey;
  /** Settles with the authorization code, or why there will be none. */
  readonly code: Promise<string>;
  /** Resolves {@link Pending.code}. */
  readonly arrive: (code: string) => void;
  /** Rejects {@link Pending.code}. */
  readonly fail: (reason: ProviderFailure) => void;
  /** The finish code being checked now, so a form sent twice counts once. */
  checking?: Promise<Page>;
}

/** An answer to one browser request. */
interface Page {
  /** HTTP status. */
  readonly status: number;
  /** HTML body. */
  readonly body: Uint8Array;
  /** Whether the browser's part is over. */
  readonly finished: boolean;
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
 * @param path - The host's sign-in path, which this plugin's page is served
 *   on.
 * @returns The session id and the path.
 * @throws {ProviderFailure} `invalid_params` without a path, since the
 *   finish code has to be typed somewhere; `unavailable` when the relay
 *   refuses or answers something that is not a session.
 */
export async function start(
  options: LinkOptions,
  path: string,
): Promise<{ sessionId: string; url: string }> {
  if (path === "") {
    throw new ProviderFailure(
      "invalid_params",
      "Hardcover accounts are linked from Accounts in the web app",
    );
  }
  const proof = await pkce();
  const key = await pickupKey();
  const answer = await call(options, `${RELAY_ORIGIN}/v1/sessions`, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify({
      provider: "hardcover",
      challenge: proof.challenge,
      scopes: SCOPES,
      pickupKey: base64Url(key.publicKey),
    }),
  });
  const relay = answer.status === 201 ? parseRelaySession(answer.body) : undefined;
  if (relay === undefined) {
    throw new ProviderFailure(
      "unavailable",
      `the sign-in relay refused the sign-in (HTTP ${answer.status})`,
    );
  }
  let arrive: (code: string) => void = () => undefined;
  let fail: (reason: ProviderFailure) => void = () => undefined;
  const code = new Promise<string>((resolve, reject) => {
    arrive = resolve;
    fail = reject;
  });
  // `complete` reports a failure; one before it is called must not count as
  // unhandled.
  code.catch(() => undefined);
  pending.set(relay.session, { relay, verifier: proof.verifier, path, key, code, arrive, fail });
  return { sessionId: relay.session, url: path };
}

/** The style of the plugin's page: readable on a phone, light and dark. */
const PAGE_STYLE =
  "body{font:17px/1.5 system-ui,sans-serif;max-width:30rem;margin:2rem auto;padding:0 1rem;" +
  "color-scheme:light dark}li{margin:0 0 1.2rem}" +
  "a,button{display:inline-block;margin-top:.5rem;padding:.6rem 1.2rem;border:0;" +
  "border-radius:.5rem;background:#6366f1;color:#fff;font:inherit;text-decoration:none}" +
  "input{font:600 1.4rem/1.2 ui-monospace,monospace;letter-spacing:.1em;width:11em;" +
  "padding:.5rem;margin-right:.5rem}.note{border-left:3px solid #c2410c;padding-left:.8rem}";

/**
 * Builds a page.
 *
 * @param body - Body HTML.
 * @param status - HTTP status.
 * @param finished - Whether the browser's part is over.
 * @returns The page.
 */
function page(body: string, status = 200, finished = false): Page {
  return {
    status,
    body: new TextEncoder().encode(
      '<!doctype html><html lang="en"><head><meta charset="utf-8">' +
        '<meta name="viewport" content="width=device-width">' +
        `<title>Link Hardcover</title><style>${PAGE_STYLE}</style></head><body>` +
        `<h1>Link Hardcover</h1>${body}</body></html>`,
    ),
    finished,
  };
}

/**
 * The page with the two steps of a sign-in.
 *
 * @param session - The sign-in. Its start URL passed the relay session
 *   parser: an address on the relay's origin.
 * @param note - What to say above the steps, if anything (safe HTML).
 * @returns The page.
 */
function stepsPage(session: Pending, note = ""): Page {
  const href = new URL(session.relay.startUrl).href.replaceAll("&", "&amp;");
  return page(
    `${note === "" ? "" : `<p class="note" role="alert">${note}</p>`}<ol>` +
      "<li>Open Hardcover and allow Bookclerk. It opens in a new tab.<br>" +
      `<a href="${href}" target="_blank" rel="noopener">Open Hardcover</a></li>` +
      '<li><form method="post"><label for="code">Type the code you get at the end:</label><br>' +
      '<input id="code" name="code" required maxlength="20" autocomplete="one-time-code" ' +
      'autocapitalize="characters" spellcheck="false" placeholder="XXXX-XXXX"> ' +
      "<button>Link account</button></form></li></ol>",
  );
}

/** The page of a sign-in that cannot go on. */
function endedPage(): Page {
  return page("<p>This sign-in has ended. Start again from Accounts in Bookclerk.</p>", 410);
}

/**
 * Trades a finish code for the authorization code.
 *
 * @param options - How to reach the network.
 * @param session - The sign-in.
 * @param code - The finish code's letters.
 * @returns The page that says how it went.
 */
async function finish(options: LinkOptions, session: Pending, code: string): Promise<Page> {
  const { url, secret } = session.relay.pickup;
  const answer = await call(options, url, {
    method: "POST",
    headers: {
      authorization: `Bearer ${secret}`,
      "content-type": "application/json",
      accept: "application/json",
    },
    body: JSON.stringify({ code }),
  }).catch(() => ({ status: 0, body: undefined }));
  const reply = parsePickupReply(answer.status, answer.body);
  switch (reply.kind) {
    case "sealed": {
      const authorization = await openPickup(session.key, reply.sealed);
      if (authorization === undefined) {
        session.fail(
          new ProviderFailure("unavailable", "the sign-in relay's answer could not be opened"),
        );
        return endedPage();
      }
      session.arrive(authorization);
      return page("<p>Hardcover is linked. You can close this tab.</p>", 200, true);
    }
    case "wrong":
      if (reply.left > 0) {
        const tries = reply.left === 1 ? "1 try" : `${reply.left} tries`;
        return stepsPage(session, `That code was not right. ${tries} left.`);
      }
      session.fail(new ProviderFailure("unauthorized", "too many wrong finish codes"));
      return endedPage();
    case "pending":
      return stepsPage(session, "Hardcover has not answered yet. Finish step 1 first.");
    case "gone":
      session.fail(
        new ProviderFailure("unauthorized", "the sign-in was declined, or took too long"),
      );
      return endedPage();
    case "busy":
      return stepsPage(session, "The code could not be checked just now. Try again in a moment.");
  }
}

/**
 * Answers one browser request under the host's sign-in path: the page with
 * the two steps, and the form that brings the finish code.
 *
 * @param options - How to reach the network.
 * @param sessionId - The session `start` returned.
 * @param asked - The request's method, target (path and query) and body.
 * @returns HTTP status, an HTML body, and whether the code was right, which
 *   ends the browser's part.
 */
export async function request(
  options: LinkOptions,
  sessionId: string,
  asked: { readonly method: string; readonly target: string; readonly body: Uint8Array },
): Promise<Page> {
  const session = pending.get(sessionId);
  if (session === undefined || asked.target !== session.path) {
    return page("<p>This sign-in link is not known here.</p>", 404);
  }
  if (asked.method !== "POST") return stepsPage(session);
  if (session.checking !== undefined) return session.checking;
  const code = parseFinishForm(asked.body);
  if (code === undefined) {
    return stepsPage(session, "That is not a code. It has eight letters, like BCDF-GHJK.");
  }
  session.checking = finish(options, session, code);
  try {
    return await session.checking;
  } finally {
    delete session.checking;
  }
}

/**
 * Waits for the authorization code of one sign-in.
 *
 * @param options - Where the timer comes from.
 * @param session - The sign-in.
 * @returns The code.
 * @throws {ProviderFailure} When the sign-in failed or took too long.
 */
async function arrival(options: LinkOptions, session: Pending): Promise<string> {
  const cancel = options.timer(SIGN_IN_WAIT_MS, () => {
    session.fail(
      new ProviderFailure("unavailable", "the sign-in was not finished within ten minutes"),
    );
  });
  try {
    return await session.code;
  } finally {
    cancel();
  }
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
    const code = await arrival(options, session);
    const credentials = await token(
      options,
      {
        grant_type: "authorization_code",
        code,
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
