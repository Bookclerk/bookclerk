/**
 * Sign-in routes: `GET /auth/github`, `GET /auth/callback`,
 * `POST /auth/logout`.
 *
 * Flow: a random `state`, PKCE verifier and the page to return to go into a
 * 10-minute `__Host-` cookie; GitHub returns a code; the Worker checks `state`, trades code and
 * verifier for a user token, reads `GET /user`, revokes the token, checks
 * organization membership with its own read-only installation token, and
 * creates a session for active members, then moves on to the page the
 * member asked for.
 */

import type { Background } from "../env.ts";
import { ASSET_URLS } from "./asset-urls.ts";
import { logAccess } from "./db.ts";
import {
  authorizeUrl,
  exchangeCode,
  fetchUser,
  membershipRole,
  revokeUserToken,
  type GitHubConfig,
} from "./github.ts";
import { html, htmlResponse, redirect, type SafeHtml } from "./html.ts";
import { messagePage } from "./pages.ts";
import {
  base64url,
  cookieValue,
  createSession,
  currentMember,
  endSession,
  hostCookie,
  randomToken,
  sameOrigin,
} from "./session.ts";

/**
 * Cookie holding `state.verifier[.next]` between the redirect and the
 * callback; `next` is the base64url of the page to return to.
 */
export const OAUTH_COOKIE = "__Host-bc_oauth";

/** Lifetime of the sign-in cookie, in seconds. */
const OAUTH_COOKIE_SECONDS = 600;

/**
 * Most times the "GitHub is busy" page starts the same sign-in's code
 * exchange again by itself before it asks the member to start over.
 */
export const MAX_BUSY_RETRIES = 5;

/** Wait before the busy page's first retry, in seconds; later ones add it again. */
const BUSY_RETRY_STEP_S = 15;

/** Longest wait before one busy-page retry, in seconds. */
const MAX_BUSY_RETRY_WAIT_S = 60;

/** A base64url token of 32 random bytes. */
const TOKEN_RE = /^[A-Za-z0-9_-]{43}$/;

/**
 * Constant-time comparison of two strings.
 *
 * @param a - First.
 * @param b - Second.
 * @returns True when equal.
 */
function equal(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let out = 0;
  for (let i = 0; i < a.length; i++) out |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return out === 0;
}

/**
 * PKCE S256 challenge for a verifier.
 *
 * @param verifier - Verifier.
 * @returns base64url SHA-256.
 */
export async function pkceChallenge(verifier: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  return base64url(new Uint8Array(digest));
}

/**
 * The callback URL for a request's origin, so the same code serves the
 * custom domain and a fork's workers.dev host.
 *
 * @param request - Incoming request.
 * @returns `<origin>/auth/callback`.
 */
export function callbackUrl(request: Request): string {
  return `${new URL(request.url).origin}/auth/callback`;
}

/** Longest sign-in code accepted, in characters. */
export const MAX_CODE_CHARS = 128;

/** Page a sign-in lands on when it carries no valid return page. */
export const DEFAULT_NEXT = "/dash";

/** Longest return page accepted (path and query), in characters. */
export const MAX_NEXT_CHARS = 2048;

/**
 * Dashboard pages a sign-in may return to (GET pages only), plus the MCP
 * consent page (`/oauth/authorize`, whose query carries the agent's request)
 * and Connected agents.
 */
const NEXT_PAGE =
  /^\/(?:dash|reports|issues|sealed|agents|oauth\/authorize|issues\/[1-9][0-9]{0,8}|(?:reports|sealed)\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/;

/** A query string kept with the return page: URL-encoded filter text only. */
const NEXT_QUERY = /^\?[A-Za-z0-9._~%&=+/:@-]+$/;

/**
 * Validates a page to return to after sign-in (sans-IO; the value comes from
 * a query parameter or the sign-in cookie, both untrusted).
 *
 * Accepts only a dashboard page path (`/dash`, `/reports`, `/issues`,
 * `/sealed`, `/agents`, `/oauth/authorize`, `/issues/<number>`,
 * `/reports/<uuid>`, `/sealed/<uuid>`), so the result can never name another origin (no
 * scheme, no `//`, no backslash) or a sign-in, admin or WebSocket path. A
 * query of URL-encoded filter characters is kept; any other query is
 * dropped.
 *
 * @param value - Candidate path, such as `/reports?version=1.2`.
 * @returns The path (and kept query), or null when the path
 *   is not a dashboard page or the value is longer than `MAX_NEXT_CHARS`.
 */
export function safeNext(value: unknown): string | null {
  if (typeof value !== "string" || value.length > MAX_NEXT_CHARS) return null;
  const q = value.indexOf("?");
  const path = q < 0 ? value : value.slice(0, q);
  const query = q < 0 ? "" : value.slice(q);
  if (!NEXT_PAGE.test(path)) return null;
  return NEXT_QUERY.test(query) ? path + query : path;
}

/**
 * Base64url-decodes ASCII text (the `next` part of the sign-in cookie).
 *
 * @param text - Base64url without padding (untrusted).
 * @returns The decoded text, or null when it is not
 *   base64url.
 */
function fromBase64url(text: string): string | null {
  if (!/^[A-Za-z0-9_-]+$/.test(text)) return null;
  try {
    return atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  } catch {
    return null;
  }
}

/**
 * Checks a sign-in callback's inputs: the query GitHub sent back and the
 * request's cookies. Sans-IO, so the fuzz tests drive the same code as the
 * route.
 *
 * Accepts only when `state` and the cookie's state are the same 32-byte
 * base64url token, the cookie carries a verifier of the same form, and
 * `code` is 1–`MAX_CODE_CHARS` base64url characters. The cookie's optional
 * third part is the return page; one that does not decode to a page
 * `safeNext` accepts falls back to `DEFAULT_NEXT` rather than refusing the
 * sign-in. A `retry` parameter (added by the "GitHub is busy" page) of 1 to
 * `MAX_BUSY_RETRIES` is how many times that page already restarted the
 * exchange; any other value counts as 0 rather than refusing the sign-in.
 *
 * @param search - Query string of the callback URL (untrusted).
 * @param cookieHeader - `Cookie` header (untrusted).
 * @returns What to
 *   trade with GitHub, the matching state, the page to land on and the
 *   busy-page retry count, or null when the callback must be refused.
 */
export function parseCallback(
  search: string,
  cookieHeader: string,
): { code: string; state: string; verifier: string; next: string; retry: number } | null {
  const q = new URLSearchParams(String(search));
  const code = q.get("code") || "";
  const state = q.get("state") || "";
  const parts = (cookieValue(cookieHeader, OAUTH_COOKIE) || "").split(".");
  if (parts.length !== 2 && parts.length !== 3) return null;
  const [cookieState = "", verifier = "", nextPart] = parts;
  if (
    !TOKEN_RE.test(state) ||
    !TOKEN_RE.test(cookieState) ||
    !TOKEN_RE.test(verifier) ||
    !equal(state, cookieState) ||
    !/^[A-Za-z0-9_-]+$/.test(code) ||
    code.length > MAX_CODE_CHARS
  ) {
    return null;
  }
  const next = (nextPart === undefined ? null : safeNext(fromBase64url(nextPart))) ?? DEFAULT_NEXT;
  const r = q.get("retry") || "";
  const retry = /^[1-9][0-9]?$/.test(r) && Number(r) <= MAX_BUSY_RETRIES ? Number(r) : 0;
  return { code, state, verifier, next, retry };
}

/**
 * `GET /auth/github`: redirects to GitHub with fresh state and PKCE. A
 * `next` query parameter that `safeNext` accepts rides along in the sign-in
 * cookie, so the callback returns the member to the page they opened.
 *
 * @param request - Incoming request.
 * @param cfg - Settings.
 * @returns 303 to github.com.
 */
export async function startSignIn(request: Request, cfg: GitHubConfig): Promise<Response> {
  const state = randomToken(32);
  const verifier = randomToken(32);
  const next = safeNext(new URL(request.url).searchParams.get("next"));
  const value = next
    ? `${state}.${verifier}.${base64url(new TextEncoder().encode(next))}`
    : `${state}.${verifier}`;
  const url = authorizeUrl(cfg, {
    redirectUri: callbackUrl(request),
    state,
    challenge: await pkceChallenge(verifier),
  });
  return redirect(url, [
    hostCookie(OAUTH_COOKIE, value, { maxAge: OAUTH_COOKIE_SECONDS, sameSite: "Lax" }),
  ]);
}

/**
 * A fresh start of the sign-in, offered wherever a sign-in could not finish:
 * `/auth/github` sets a new state cookie, so it works however long the
 * page sat open.
 */
const SIGN_IN_AGAIN = html`<p><a class="button" href="/auth/github">Sign in with GitHub again</a></p>`;

/**
 * The page for a sign-in GitHub refused, naming the step and GitHub's short
 * reason so an owner can tell a wrong client secret from an expired code.
 * The reason is logged too.
 *
 * @param step - Which call failed: "code exchange" or "account lookup".
 * @param reason - GitHub's OAuth error code or an HTTP status, from
 *   `exchangeCode` / `fetchUser` (never credentials or response text).
 * @param clear - Set-Cookie value that clears the sign-in cookie.
 * @returns A 400 error page.
 */
function signInFailed(step: string, reason: string, clear: string): Response {
  console.error(`sign-in ${step} failed: ${reason}`);
  return htmlResponse(
    messagePage(
      "Sign-in failed",
      html`<p>GitHub refused the sign-in at the ${step} step.</p>
        <p class="notice">GitHub's reason: <code>${reason}</code></p>
        ${SIGN_IN_AGAIN}`,
    ),
    400,
    {},
    [clear],
  );
}

/**
 * The page for a sign-in GitHub turned away for load (HTTP 429 or 503 after
 * the retries in `exchangeCode`). The member did nothing wrong. While the
 * busy-page retries last, the page keeps the sign-in cookie and (through a
 * `Refresh` header) opens the same callback again by itself after a
 * growing wait, so the same code is traded again without the member
 * starting over; GitHub's code lasts ten minutes and a throttled request
 * does not spend it. After
 * `MAX_BUSY_RETRIES` it clears the cookie and asks the member to sign in
 * again later.
 *
 * @param busy - GitHub's last status and `Retry-After` in seconds.
 * @param p - The callback's code and state, and how many times this page
 *   already retried.
 * @param clear - Set-Cookie value that clears the sign-in cookie.
 * @returns A 503 page with a `Retry-After` header.
 */
function signInBusy(
  busy: { status: number; retryAfter: number | null },
  p: { code: string; state: string; retry: number },
  clear: string,
): Response {
  console.error(
    `sign-in code exchange throttled: HTTP ${String(busy.status)}, Retry-After ${busy.retryAfter ?? "none"}, page retry ${String(p.retry)}`,
  );
  const answer = html`<p class="notice">GitHub's answer: <code>HTTP ${String(busy.status)}</code></p>`;
  if (p.retry < MAX_BUSY_RETRIES) {
    const seconds = Math.min(BUSY_RETRY_STEP_S * (p.retry + 1), MAX_BUSY_RETRY_WAIT_S);
    const again = `/auth/callback?${new URLSearchParams({
      code: p.code,
      state: p.state,
      retry: String(p.retry + 1),
    })}`;
    return htmlResponse(
      messagePage(
        "GitHub is busy",
        html`<p>GitHub asked Bookclerk to slow down while finishing your sign-in. Nothing is wrong
            with your account. This page tries again by itself in ${String(seconds)} seconds.</p>
          ${answer}
          <p><a class="button" href="${again}">Try again now</a></p>`,
      ),
      503,
      // The HTML standard reads a Refresh header like <meta http-equiv="refresh">.
      { "Retry-After": String(seconds), Refresh: `${String(seconds)};url=${again}` },
    );
  }
  const seconds = Math.max(busy.retryAfter ?? 60, 1);
  const when =
    seconds <= 90 ? "in a minute" : `in about ${String(Math.ceil(seconds / 60))} minutes`;
  return htmlResponse(
    messagePage(
      "GitHub is busy",
      html`<p>GitHub asked Bookclerk to slow down while finishing your sign-in, so it could not
          finish. Nothing is wrong with your account. Try again ${when}.</p>
        ${answer}
        ${SIGN_IN_AGAIN}`,
    ),
    503,
    { "Retry-After": String(seconds) },
    [clear],
  );
}

/**
 * `GET /auth/callback`: finishes sign-in.
 *
 * @param request - Incoming request.
 * @param env - Worker bindings.
 * @param cfg - Settings.
 * @param ctx - Execution context.
 * @param now - Unix time in milliseconds.
 * @returns A page that moves on to the page the sign-in
 *   started from (or `/dash`), or an error page.
 */
export async function finishSignIn(
  request: Request,
  env: { DASHBOARD_DB: D1Database },
  cfg: GitHubConfig,
  ctx: Background,
  now: number,
): Promise<Response> {
  const clear = hostCookie(OAUTH_COOKIE, "", { maxAge: 0, sameSite: "Lax" });
  const parsed = parseCallback(new URL(request.url).search, request.headers.get("cookie") || "");
  // Back to a callback that already signed this browser in (the Back
  // button, a restored tab, a reload): its code is spent, so open the
  // dashboard instead of failing. A fresh callback comes from github.com and
  // carries no SameSite=Strict session cookie, so it never lands here.
  if (await currentMember(env.DASHBOARD_DB, request, now)) {
    return htmlResponse(
      sameSiteHop("Signed in", parsed?.next ?? DEFAULT_NEXT, "You are signed in."),
      200,
      {},
      [clear],
    );
  }
  if (!parsed) {
    return htmlResponse(
      messagePage(
        "Sign-in expired",
        html`<p>This sign-in link was used already or took too long.</p>${SIGN_IN_AGAIN}`,
      ),
      400,
      {},
      [clear],
    );
  }

  let user;
  let role;
  try {
    const { code, state, verifier, retry } = parsed;
    const exchanged = await exchangeCode(cfg, {
      code,
      redirectUri: callbackUrl(request),
      verifier,
    });
    if ("busy" in exchanged) return signInBusy(exchanged.busy, { code, state, retry }, clear);
    if ("error" in exchanged) return signInFailed("code exchange", exchanged.error, clear);
    let got;
    try {
      got = await fetchUser(exchanged.token);
    } finally {
      ctx.waitUntil(revokeUserToken(cfg, exchanged.token));
    }
    if ("error" in got) return signInFailed("account lookup", got.error, clear);
    user = got.user;
    role = await membershipRole(cfg, user, now);
  } catch (err) {
    console.error(
      `sign-in GitHub call failed: ${err instanceof Error ? err.message : String(err)}`,
    );
    return htmlResponse(
      messagePage(
        "GitHub could not be reached",
        html`<p>Bookclerk could not check your organization membership just now. Try again in a minute.</p>`,
      ),
      502,
      {},
      [clear],
    );
  }

  if (!role) {
    return htmlResponse(
      messagePage(
        "This dashboard is for organization members",
        html`<p>You signed in as <b>${user.login}</b>, who is not an active member of the ${cfg.owner} organization.</p>
          <p class="notice">Diagnostics issues are public on the ${cfg.owner}/${cfg.repo} repository. If you were just invited, accept the invitation on GitHub, then sign in again.</p>`,
      ),
      403,
      {},
      [clear],
    );
  }

  const who = { userId: user.id, login: user.login, role };
  const session = await createSession(env.DASHBOARD_DB, who, now);
  await logAccess(env.DASHBOARD_DB, who, "sign-in", null, now);
  // A 200 page that moves on by itself: the SameSite=Strict cookie set here
  // is not sent on a redirect chain that began on github.com, but it is on a
  // navigation this page starts.
  return htmlResponse(sameSiteHop("Signing in", parsed.next, "Signed in."), 200, {}, [
    clear,
    session,
  ]);
}

/**
 * A page that moves on to `target` by itself (meta refresh). The browser
 * counts the navigation it starts as same-site, so it carries the
 * SameSite=Strict session cookie that a navigation from another site (a
 * GitHub issue, chat or email link, or the sign-in redirect chain) leaves
 * out.
 *
 * @param title - Page title.
 * @param target - Same-origin path from `safeNext`, a dashboard
 *   path, or `/` with such a `next` (escaped here all the same).
 * @param lead - Text before the fallback link.
 * @returns The document.
 */
export function sameSiteHop(title: string, target: string, lead: string): SafeHtml {
  return html`<!doctype html><html lang="en"><head><meta charset="utf-8">
      <meta http-equiv="refresh" content="0;url=${target}"><title>${title}</title>
      <link rel="stylesheet" href="${ASSET_URLS["dashboard.css"]}"></head>
      <body class="center"><p>${lead} <a href="${target}">Open the dashboard</a>.</p></body></html>`;
}

/**
 * `POST /auth/logout`: deletes the session.
 *
 * @param request - Incoming request.
 * @param env - Worker bindings.
 * @returns 303 to the sign-in page, or 403 when the
 *   request did not come from this origin.
 */
export async function signOut(
  request: Request,
  env: { DASHBOARD_DB: D1Database },
): Promise<Response> {
  if (!sameOrigin(request)) {
    return htmlResponse(
      messagePage("Request refused", html`<p>Sign out from the dashboard's own button.</p>`),
      403,
    );
  }
  return redirect("/", [await endSession(env.DASHBOARD_DB, request)]);
}
