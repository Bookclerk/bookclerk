// Bookclerk sign-in relay Worker (docs/adr/sign-in-relay.md), served at
// link.bookclerk.app.
//
// Self-hosted libraries cannot each be registered as an OAuth redirect URI
// with a provider, so Bookclerk registers this Worker once and it relays
// the provider's redirect to the library that started the sign-in. It is a
// relay only: it holds no client secret and never sees a PKCE verifier, so
// it cannot redeem a code, and it never calls the provider. The library
// redeems the code and refreshes its tokens with the provider directly.
//
// Routes:
//
// - POST /v1/sessions: a library registers a sign-in (requests.ts).
// - GET /v1/start/<id>: the confirm screen; POST binds the browser with a
//   cookie and redirects to the provider's authorize page.
// - GET /v1/hardcover: Hardcover's callback, relayed to the library by
//   redirect, or sealed (seal.ts) for the library to fetch.
// - GET /v1/sessions/<id>/pickup: a library fetches a sealed code.

import { clientNetwork } from "./client-network.ts";
import { STYLE_HASH, confirmPage, errorPage, linkedPage } from "./pages.ts";
import {
  encodeBase64Url,
  isSessionId,
  MAX_REGISTRATION,
  parseCallback,
  parsePickupAuthorization,
  parseRegistration,
} from "./requests.ts";
import { seal } from "./seal.ts";
import { LinkSession, SESSION_TTL_MS, type SessionRecord } from "./session.ts";

export { LinkSession };

/** Hardcover's authorize endpoint. */
export const HARDCOVER_AUTHORIZE = "https://hardcover.app/oauth2/authorize";

/** The issuer Hardcover names in its callbacks and discovery document. */
export const HARDCOVER_ISSUER = "https://api.hardcover.app";

/** Path of session registration. */
export const SESSIONS_PATH = "/v1/sessions";

/** Path prefix of the confirm screen. */
export const START_PREFIX = "/v1/start/";

/** Path of Hardcover's callback, the redirect URI registered with Hardcover. */
export const HARDCOVER_CALLBACK_PATH = "/v1/hardcover";

/** A pickup path: `/v1/sessions/<id>/pickup`. */
const PICKUP_PATH = /^\/v1\/sessions\/([A-Za-z0-9_-]{22})\/pickup$/;

/** Seconds a library waits between pickup polls. */
const RETRY_AFTER = "2";

/** A rate-limiting binding. */
export interface RateLimiter {
  /** Counts one request against a key; success is false once over the limit. */
  limit(options: { key: string }): Promise<{ success: boolean }>;
}

/** The session object's methods the Worker calls. */
export type SessionStub = Pick<
  LinkSession,
  "create" | "peek" | "start" | "claim" | "deliver" | "poll"
>;

/** The part of a Durable Object namespace the Worker uses. */
export interface SessionNamespace {
  /** The stub of the object named `name`. */
  getByName(name: string): SessionStub;
}

/** The Worker's bindings. */
export interface Env {
  /** This Worker's own origin, such as https://link.bookclerk.app. */
  readonly PUBLIC_ORIGIN: string;
  /** Bookclerk's Hardcover OAuth client id, set at deploy. Public, not a secret. */
  readonly HARDCOVER_CLIENT_ID?: string;
  /** The sessions. */
  readonly SESSIONS: SessionNamespace;
  /** Registrations per client network (client-network.ts). */
  readonly LIMIT_REGISTER: RateLimiter;
  /** Browser requests (confirm, callback) per client network (client-network.ts). */
  readonly LIMIT_BROWSER: RateLimiter;
  /** Pickup polls per client network (client-network.ts). */
  readonly LIMIT_PICKUP: RateLimiter;
  /** All registrations together. */
  readonly LIMIT_TOTAL: RateLimiter;
}

/**
 * The content security policy, with the form targets a page may post to.
 *
 * @param formAction - Sources for `form-action`.
 * @returns The policy.
 */
function policy(formAction: string): string {
  return `default-src 'none'; style-src ${STYLE_HASH}; img-src data:; form-action ${formAction}; frame-ancestors 'none'; base-uri 'none'`;
}

/** Headers on every answer. */
const SECURITY_HEADERS: Readonly<Record<string, string>> = {
  "Content-Security-Policy": policy("'self' https://hardcover.app"),
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
  "Cache-Control": "no-store",
  "Cross-Origin-Resource-Policy": "same-origin",
  "X-Frame-Options": "DENY",
};

/**
 * Builds a response with the security headers.
 *
 * @param body - Body text, or null.
 * @param status - Status code.
 * @param headers - Extra headers.
 * @returns The response.
 */
function respond(
  body: string | null,
  status: number,
  headers: Record<string, string> = {},
): Response {
  return new Response(body, { status, headers: { ...SECURITY_HEADERS, ...headers } });
}

/**
 * An HTML page response.
 *
 * @param html - The page.
 * @param status - Status code.
 * @param headers - Extra headers.
 * @returns The response.
 */
function html(html: string, status = 200, headers: Record<string, string> = {}): Response {
  return respond(html, status, { "Content-Type": "text/html; charset=utf-8", ...headers });
}

/**
 * A JSON response.
 *
 * @param value - The body.
 * @param status - Status code.
 * @param headers - Extra headers.
 * @returns The response.
 */
function json(value: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return respond(JSON.stringify(value), status, {
    "Content-Type": "application/json",
    ...headers,
  });
}

/**
 * SHA-256 of a string, as base64url.
 *
 * @param text - Input.
 * @returns The digest.
 */
export async function sha256(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return encodeBase64Url(new Uint8Array(digest));
}

/**
 * Random bytes as base64url.
 *
 * @param bytes - How many.
 * @returns The text.
 */
function randomText(bytes: number): string {
  return encodeBase64Url(crypto.getRandomValues(new Uint8Array(bytes)));
}

/**
 * The name of a session's browser cookie. `__Host-` pins it to this host,
 * path `/`, Secure.
 *
 * @param id - Session id.
 * @returns The cookie name.
 */
export function cookieName(id: string): string {
  return `__Host-link-${id}`;
}

/**
 * Reads one cookie from a Cookie header.
 *
 * @param header - The header, or null.
 * @param name - Cookie name.
 * @returns Its value, or undefined.
 */
export function readCookie(header: string | null, name: string): string | undefined {
  if (header === null) return undefined;
  for (const part of header.split(";")) {
    const at = part.indexOf("=");
    if (at > 0 && part.slice(0, at).trim() === name) return part.slice(at + 1).trim();
  }
  return undefined;
}

/**
 * Counts a request against a limit.
 *
 * @param limiter - The binding.
 * @param key - What to count by.
 * @returns True when the request may go on.
 */
async function allowed(limiter: RateLimiter, key: string): Promise<boolean> {
  return (await limiter.limit({ key })).success;
}

/** The answer to a request over its rate limit. */
function tooMany(): Response {
  return respond("Too many requests", 429, { "Retry-After": "60" });
}

/**
 * The provider authorize URL a session's browser is sent to.
 *
 * @param env - Bindings.
 * @param session - The session.
 * @param clientId - Bookclerk's client id.
 * @returns The URL.
 */
export function authorizeUrl(env: Env, session: SessionRecord, clientId: string): string {
  const query = new URLSearchParams({
    response_type: "code",
    client_id: clientId,
    redirect_uri: env.PUBLIC_ORIGIN + HARDCOVER_CALLBACK_PATH,
    scope: session.registration.scopes.join(" "),
    state: session.id,
    code_challenge: session.registration.challenge,
    code_challenge_method: "S256",
  });
  return `${HARDCOVER_AUTHORIZE}?${query.toString()}`;
}

/**
 * Reads a request body as text, stopping once it passes a cap, so a body
 * without a Content-Length is never buffered whole.
 *
 * @param request - The request.
 * @param cap - Most bytes read.
 * @returns The body, or undefined when it is longer than cap.
 */
async function readCapped(request: Request, cap: number): Promise<string | undefined> {
  if (request.body === null) return "";
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > cap) {
      await reader.cancel();
      return undefined;
    }
    chunks.push(value);
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return new TextDecoder().decode(bytes);
}

/**
 * POST /v1/sessions: registers a sign-in.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param network - The client's network, for rate limits only.
 * @returns 201 with the session, or a refusal.
 */
async function register(request: Request, env: Env, network: string): Promise<Response> {
  if (!(await allowed(env.LIMIT_REGISTER, network)) || !(await allowed(env.LIMIT_TOTAL, "all")))
    return tooMany();
  const clientId = env.HARDCOVER_CLIENT_ID;
  if (clientId === undefined || clientId === "") return json({ error: "not_configured" }, 503);
  if ((request.headers.get("Content-Type") ?? "").split(";")[0]?.trim() !== "application/json")
    return json({ error: "content_type" }, 415);
  const length = Number(request.headers.get("Content-Length") ?? "0");
  if (length > MAX_REGISTRATION * 4) return json({ error: "too_long" }, 413);
  const body = await readCapped(request, MAX_REGISTRATION * 4);
  if (body === undefined) return json({ error: "too_long" }, 413);
  const parsed = parseRegistration(body);
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const id = randomText(16);
  const pickupSecret = parsed.value.mode.kind === "pickup" ? randomText(32) : undefined;
  const record = await env.SESSIONS.getByName(id).create(
    id,
    parsed.value,
    pickupSecret === undefined ? "" : await sha256(pickupSecret),
  );
  return json(
    {
      session: id,
      state: id,
      startUrl: env.PUBLIC_ORIGIN + START_PREFIX + id,
      clientId,
      redirectUri: env.PUBLIC_ORIGIN + HARDCOVER_CALLBACK_PATH,
      issuer: HARDCOVER_ISSUER,
      expiresAt: record.expiresAt,
      ...(pickupSecret === undefined
        ? {}
        : {
            pickupUrl: `${env.PUBLIC_ORIGIN}${SESSIONS_PATH}/${id}/pickup`,
            pickupSecret,
          }),
    },
    201,
  );
}

/**
 * The `form-action` sources of a redirect-mode confirm page.
 *
 * Browsers check `form-action` against every redirect the Continue
 * navigation follows, and when Hardcover answers at once the chain ends at
 * the library, so its origin must be listed too. The return URL was
 * validated at registration (`parseReturnUrl`): its host is lowercase
 * letters, digits, dots and hyphens, or a bracketed IPv6 address. CSP has
 * no syntax for an IPv6 host, so that case lists the scheme instead.
 *
 * @param returnUrl - The library's validated return URL.
 * @returns The sources, space-separated.
 */
function confirmFormAction(returnUrl: string): string {
  const url = new URL(returnUrl);
  const library = url.hostname.startsWith("[") ? url.protocol : url.origin;
  return `'self' https://hardcover.app ${library}`;
}

/**
 * Whether a POST to the confirm screen came from the relay's own page.
 *
 * @param request - The POST.
 * @param env - Bindings, for the public origin.
 * @returns True for the relay's own form, false for any other site.
 */
function fromOwnPage(request: Request, env: Env): boolean {
  const origin = request.headers.get("Origin");
  // The confirm page sends no referrer, so a browser posts its form with
  // `Origin: null`; Fetch Metadata then says whether it came from this site.
  if (origin === "null") return request.headers.get("Sec-Fetch-Site") === "same-origin";
  return origin === env.PUBLIC_ORIGIN;
}

/**
 * GET and POST /v1/start/<id>: the confirm screen, and Continue.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param id - Session id from the path.
 * @returns The page, or a redirect to Hardcover.
 */
async function start(request: Request, env: Env, id: string): Promise<Response> {
  const stub = env.SESSIONS.getByName(id);
  if (request.method === "GET") {
    const session = await stub.peek();
    if (session === undefined || session.phase !== "registered")
      return html(errorPage("This sign-in link has expired or was already used."), 404);
    const mode = session.registration.mode;
    const target = mode.kind === "redirect" ? new URL(mode.returnUrl).host : undefined;
    const sources =
      mode.kind === "redirect" ? confirmFormAction(mode.returnUrl) : "'self' https://hardcover.app";
    return html(confirmPage(target, START_PREFIX + id), 200, {
      "Content-Security-Policy": policy(sources),
    });
  }
  if (!fromOwnPage(request, env))
    return html(errorPage("Press Continue on the sign-in page to go on."), 403);
  const cookie = randomText(32);
  const started = await stub.start(await sha256(cookie));
  const clientId = env.HARDCOVER_CLIENT_ID;
  if (!started.ok || clientId === undefined || clientId === "")
    return html(errorPage("This sign-in link has expired or was already used."), 404);
  const maxAge = Math.ceil(SESSION_TTL_MS / 1000);
  return respond(null, 303, {
    Location: authorizeUrl(env, started.session, clientId),
    "Set-Cookie": `${cookieName(id)}=${cookie}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=${maxAge}`,
  });
}

/**
 * GET /v1/hardcover: Hardcover's callback.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @returns A redirect to the library, the "linked" page, or an error page.
 */
async function callback(request: Request, env: Env): Promise<Response> {
  const parsed = parseCallback(new URL(request.url).search);
  if (!parsed.ok) return html(errorPage("Hardcover's answer could not be read."), 400);
  const answer = parsed.value;
  if (answer.kind === "code" && answer.iss !== HARDCOVER_ISSUER)
    return html(errorPage("The answer did not come from Hardcover."), 400);
  const cookie = readCookie(request.headers.get("Cookie"), cookieName(answer.state));
  if (cookie === undefined)
    return html(errorPage("Finish the sign-in in the browser tab where you started it."), 403);
  const stub = env.SESSIONS.getByName(answer.state);
  const claimed = await stub.claim(await sha256(cookie));
  if (!claimed.ok)
    return html(
      errorPage(
        claimed.reason === "gone"
          ? "This sign-in has expired or was already finished."
          : "Finish the sign-in in the browser tab where you started it.",
      ),
      claimed.reason === "gone" ? 404 : 403,
    );
  const clear = `${cookieName(answer.state)}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0`;
  const mode = claimed.session.registration.mode;
  if (mode.kind === "redirect") {
    const query =
      answer.kind === "code"
        ? new URLSearchParams({ code: answer.code, state: answer.state, iss: answer.iss })
        : new URLSearchParams({ error: answer.error, state: answer.state });
    return respond(null, 303, {
      Location: `${mode.returnUrl}?${query.toString()}`,
      "Set-Cookie": clear,
    });
  }
  const sealed = await seal(
    Uint8Array.from(mode.pickupKey),
    answer.kind === "code" ? { code: answer.code, iss: answer.iss } : { error: answer.error },
  );
  if (!(await stub.deliver(sealed)))
    return html(errorPage("This sign-in has expired."), 404, { "Set-Cookie": clear });
  if (answer.kind === "error")
    return html(errorPage("Hardcover did not link the account."), 200, { "Set-Cookie": clear });
  return html(linkedPage(), 200, { "Set-Cookie": clear });
}

/**
 * GET /v1/sessions/<id>/pickup: a library fetches its sealed code.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param id - Session id from the path.
 * @returns The sealed message, or the session's state.
 */
async function pickup(request: Request, env: Env, id: string): Promise<Response> {
  const secret = parsePickupAuthorization(request.headers.get("Authorization"));
  if (secret === undefined) return json({ error: "unauthorized" }, 401);
  const result = await env.SESSIONS.getByName(id).poll(await sha256(secret));
  switch (result.kind) {
    case "ready":
      return json({ sealed: result.sealed });
    case "pending":
      return json({ status: "pending" }, 202, { "Retry-After": RETRY_AFTER });
    case "too_soon":
      return json({ error: "too_soon" }, 429, { "Retry-After": RETRY_AFTER });
    case "forbidden":
      return json({ error: "forbidden" }, 403);
    case "gone":
      return json({ error: "gone" }, 404);
  }
}

/**
 * Routes one request.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @returns The response.
 */
export async function handle(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  const network = clientNetwork(request.headers.get("CF-Connecting-IP"));
  const path = url.pathname;
  if (path === "/robots.txt" && request.method === "GET")
    return respond("User-agent: *\nDisallow: /\n", 200, { "Content-Type": "text/plain" });
  if (path === SESSIONS_PATH) {
    if (request.method !== "POST") return respond(null, 405, { Allow: "POST" });
    return register(request, env, network);
  }
  if (path.startsWith(START_PREFIX)) {
    const id = path.slice(START_PREFIX.length);
    if (!isSessionId(id)) return html(errorPage("This sign-in link is not valid."), 404);
    if (request.method !== "GET" && request.method !== "POST")
      return respond(null, 405, { Allow: "GET, POST" });
    if (!(await allowed(env.LIMIT_BROWSER, network))) return tooMany();
    return start(request, env, id);
  }
  if (path === HARDCOVER_CALLBACK_PATH) {
    if (request.method !== "GET") return respond(null, 405, { Allow: "GET" });
    if (!(await allowed(env.LIMIT_BROWSER, network))) return tooMany();
    return callback(request, env);
  }
  const pickupMatch = PICKUP_PATH.exec(path);
  if (pickupMatch !== null) {
    const id = pickupMatch[1];
    if (id === undefined || !isSessionId(id)) return json({ error: "gone" }, 404);
    if (request.method !== "GET") return respond(null, 405, { Allow: "GET" });
    if (!(await allowed(env.LIMIT_PICKUP, network))) return tooMany();
    return pickup(request, env, id);
  }
  return respond("Not found", 404, { "Content-Type": "text/plain" });
}

export default {
  /**
   * The Worker's fetch handler.
   *
   * @param request - The request.
   * @param env - Bindings.
   * @returns The response.
   */
  fetch(request: Request, env: Env): Promise<Response> {
    return handle(request, env);
  },
} satisfies ExportedHandler<Env>;
