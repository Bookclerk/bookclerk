/**
 * The MCP server's sign-in and token checks (docs/adr/diagnostics-mcp.md).
 *
 * The Worker is its own OAuth authorization server for MCP clients, built
 * on `@cloudflare/workers-oauth-provider`: clients identify themselves with
 * a Client ID Metadata Document (no dynamic registration), a member approves
 * them on a consent page after the dashboard's usual GitHub sign-in, and
 * the library issues one-hour access tokens and seven-day refresh tokens,
 * stored hashed in `OAUTH_KV`. GitHub tokens never leave the sign-in: the
 * agent only ever holds this Worker's tokens.
 *
 * Routes:
 *
 * - `/.well-known/oauth-authorization-server`, `/oauth/token`: the library.
 * - `/.well-known/oauth-protected-resource[/mcp]`, `/mcp`: the library's
 *   resource server, which checks the bearer token; this module then
 *   checks organization membership (cached five minutes) and mcp-server.ts
 *   answers.
 * - `GET /oauth/authorize`: the consent page; `POST /oauth/consent` its
 *   answer.
 * - `GET /agents`, `POST /agents/revoke`: Connected agents.
 */

import {
  AuthorizationError,
  OAuthAuthorizationServer,
  OAuthResourceServer,
  type OAuthResourceContext,
} from "@cloudflare/workers-oauth-provider";
import type { Background, Env } from "./env.ts";
import { safeNext } from "./dashboard/auth.ts";
import { metered } from "./dashboard/budget.ts";
import { all, logAccess, run } from "./dashboard/db.ts";
import { membershipRole, repoRole, type GitHubConfig } from "./dashboard/github.ts";
import { SECURITY_HEADERS, html, htmlResponse, redirect } from "./dashboard/html.ts";
import { agentsPage, consentPage } from "./dashboard/mcp-pages.ts";
import { messagePage } from "./dashboard/pages.ts";
import {
  crossSiteNavigation,
  dashboardConfig,
  homeWith,
  sameSiteReload,
} from "./dashboard/routes.ts";
import { currentMember, sameOrigin, type Member } from "./dashboard/session.ts";
import type { B2Access } from "./dashboard/storage.ts";
import { linkAllowance } from "./mcp-reply.ts";
import { mcpFetch, type McpCaller } from "./mcp-server.ts";
import { REPORTS_SCOPE, SCOPES, SEALED_SCOPE } from "./mcp-tools.ts";
import type { SealedStore } from "./sealed-reports.ts";

/** Access token lifetime, in seconds. */
export const ACCESS_TOKEN_SECONDS = 3600;

/** Refresh token lifetime (absolute), in seconds. */
export const REFRESH_TOKEN_SECONDS = 7 * 24 * 3600;

/** How long a membership answer is reused, in ms. */
export const MEMBERSHIP_CACHE_MS = 5 * 60_000;

/** Longest consent or revoke form accepted, in characters. */
export const MAX_FORM_CHARS = 2048;

/** What a grant carries (encrypted by the library). */
export type GrantProps = {
  /** GitHub user id. */
  userId: number;
  /** GitHub login at approval time. */
  login: string;
};

/** Paths this module answers. */
const PATHS = new Set([
  "/mcp",
  "/.well-known/oauth-protected-resource",
  "/.well-known/oauth-protected-resource/mcp",
  "/.well-known/oauth-authorization-server",
  "/oauth/token",
  "/oauth/authorize",
  "/oauth/consent",
  "/agents",
  "/agents/revoke",
]);

/**
 * Whether a path belongs to the MCP server.
 *
 * @param path - Normalized path.
 * @returns True for the paths in the module header.
 */
export function isMcpPath(path: string): boolean {
  return PATHS.has(path);
}

/**
 * The authorization server for an origin.
 *
 * @param origin - This Worker's origin.
 * @returns A configured server (cheap to build; it holds no state).
 */
export function authorizationServer(origin: string): OAuthAuthorizationServer<Env> {
  return new OAuthAuthorizationServer<Env>({
    issuer: origin,
    resources: [`${origin}/mcp`],
    authorizeEndpoint: `${origin}/oauth/authorize`,
    tokenEndpoint: `${origin}/oauth/token`,
    scopesSupported: [...SCOPES],
    accessTokenTTL: ACCESS_TOKEN_SECONDS,
    refreshTokenTTL: REFRESH_TOKEN_SECONDS,
    clientIdMetadataDocumentEnabled: true,
    clientIdMetadataDocumentFallback: false,
    // Status and code only: descriptions can quote client input.
    onError: ({ status, code }) => console.warn(`mcp oauth: ${status} ${code}`),
  });
}

/** Membership answers by GitHub user id: role (or null) and when it was read. */
const MEMBERSHIP = new Map<number, { member: boolean; at: number }>();

/**
 * Whether a user is still an active organization member, reusing an answer
 * for {@link MEMBERSHIP_CACHE_MS} within one isolate.
 *
 * @param cfg - GitHub settings.
 * @param user - The grant's user.
 * @param now - Unix ms.
 * @returns True for an active member.
 * @throws {Error} When GitHub cannot answer.
 */
async function stillMember(cfg: GitHubConfig, user: GrantProps, now: number): Promise<boolean> {
  const cached = MEMBERSHIP.get(user.userId);
  if (cached && now - cached.at < MEMBERSHIP_CACHE_MS) return cached.member;
  const member = (await membershipRole(cfg, { id: user.userId, login: user.login }, now)) !== null;
  if (MEMBERSHIP.size > 1000) MEMBERSHIP.clear();
  MEMBERSHIP.set(user.userId, { member, at: now });
  return member;
}

/** Forgets cached membership answers (tests). */
export function clearMembershipCache(): void {
  MEMBERSHIP.clear();
}

/**
 * Reads grant props back (they were written by this module, but are parsed
 * defensively).
 *
 * @param props - Decrypted props.
 * @returns The props, or null when malformed.
 */
export function grantProps(props: unknown): GrantProps | null {
  if (typeof props !== "object" || props === null) return null;
  const p = props as Record<string, unknown>;
  const userId = p.userId;
  const login = p.login;
  if (typeof userId !== "number" || !Number.isSafeInteger(userId) || userId <= 0) return null;
  if (typeof login !== "string" || !/^[A-Za-z0-9-]{1,39}$/.test(login)) return null;
  return { userId, login };
}

/**
 * The host of a CIMD client id, as pages and the access log name it.
 *
 * @param clientId - Client id URL.
 * @returns Its hostname, or "unknown".
 */
export function clientDomain(clientId: string): string {
  try {
    const host = new URL(clientId).hostname;
    return /^[a-z0-9.-]{1,253}$/.test(host) ? host : "unknown";
  } catch {
    return "unknown";
  }
}

/**
 * Revokes every grant a user holds and forgets their rows.
 *
 * @param env - Bindings (with `OAUTH_KV`).
 * @param db - Database.
 * @param origin - This Worker's origin.
 * @param userId - GitHub user id.
 */
export async function revokeAllFor(
  env: Env,
  db: D1Database,
  origin: string,
  userId: number,
): Promise<void> {
  const api = authorizationServer(origin).getOAuthApi(env);
  let cursor: string | undefined;
  do {
    const page = await api.listUserGrants(String(userId), cursor === undefined ? {} : { cursor });
    for (const g of page.items) await api.revokeGrant(g.id, String(userId));
    cursor = page.cursor;
  } while (cursor);
  await run(db, "DELETE FROM mcp_grants WHERE user_id = ?", userId);
}

/**
 * Revokes every member's grants ("Sign out everywhere").
 *
 * @param env - Bindings.
 * @param db - Database.
 * @param origin - This Worker's origin.
 */
export async function revokeAllGrants(env: Env, db: D1Database, origin: string): Promise<void> {
  if (!env.OAUTH_KV) return;
  const users = await all<{ user_id: number }>(db, "SELECT DISTINCT user_id FROM mcp_grants");
  for (const u of users) await revokeAllFor(env, db, origin, Number(u.user_id));
}

/** The consent form, parsed. */
export type ConsentForm = {
  /** The consent transaction handle. */
  handle: string;
  /** Allow or deny. */
  approve: boolean;
  /** Whether sealed report access was ticked. */
  sealed: boolean;
};

/**
 * Parses an urlencoded form body with each key at most once (sans-IO).
 *
 * @param contentType - `Content-Type` header.
 * @param body - Body text.
 * @param keys - Keys allowed.
 * @returns The values, or null for another type, an oversized body, an
 *   unknown or repeated key.
 */
function form(
  contentType: string | null,
  body: string,
  keys: readonly string[],
): Map<string, string> | null {
  if (
    (contentType ?? "").split(";")[0]?.trim().toLowerCase() !== "application/x-www-form-urlencoded"
  ) {
    return null;
  }
  if (body.length > MAX_FORM_CHARS) return null;
  const out = new Map<string, string>();
  // The leading "&" keeps URLSearchParams from dropping a leading "?",
  // which a form body does not have.
  for (const [k, v] of new URLSearchParams(`&${body}`)) {
    if (!keys.includes(k) || out.has(k)) return null;
    out.set(k, v);
  }
  return out;
}

/**
 * Parses the consent form (sans-IO; the body is untrusted).
 *
 * @param contentType - `Content-Type` header.
 * @param body - Body text.
 * @returns The answer, or null unless the handle is 43 base64url
 *   characters, the decision is `approve` or `deny`, and `sealed`, when
 *   present, is `on`.
 */
export function parseConsentForm(contentType: string | null, body: string): ConsentForm | null {
  const f = form(contentType, body, ["handle", "decision", "sealed"]);
  if (!f) return null;
  const handle = f.get("handle") ?? "";
  const decision = f.get("decision");
  const sealed = f.get("sealed");
  if (!/^[A-Za-z0-9_-]{43}$/.test(handle)) return null;
  if (decision !== "approve" && decision !== "deny") return null;
  if (sealed !== undefined && sealed !== "on") return null;
  return { handle, approve: decision === "approve", sealed: sealed === "on" };
}

/**
 * Parses the revoke form (sans-IO).
 *
 * @param contentType - `Content-Type` header.
 * @param body - Body text.
 * @returns The grant id (16 characters the library generates), or null.
 */
export function parseRevokeForm(contentType: string | null, body: string): string | null {
  const f = form(contentType, body, ["grant"]);
  const grant = f?.get("grant") ?? "";
  return /^[A-Za-z0-9_-]{16}$/.test(grant) ? grant : null;
}

/** Schemes the consent page never names as a form target. */
const UNSAFE_SCHEMES: ReadonlySet<string> = new Set([
  "javascript:",
  "data:",
  "vbscript:",
  "blob:",
  "file:",
]);

/**
 * The `form-action` sources the consent page needs: itself and the
 * client's redirect target, which the browser checks after the POST.
 *
 * @param redirectUri - The validated redirect URI.
 * @returns A CSP source list.
 */
export function formActionSources(redirectUri: string): string {
  try {
    const u = new URL(redirectUri);
    if (u.protocol === "https:" || u.protocol === "http:") {
      return /^https?:\/\/[A-Za-z0-9.:[\]-]+$/.test(u.origin) ? `'self' ${u.origin}` : "'self'";
    }
    if (UNSAFE_SCHEMES.has(u.protocol)) return "'self'";
    return /^[a-z][a-z0-9+.-]{0,31}:$/.test(u.protocol) ? `'self' ${u.protocol}` : "'self'";
  } catch {
    return "'self'";
  }
}

/** Everything the MCP routes need besides the request. */
export type McpRouteDeps = {
  /** Report storage. */
  b2: B2Access;
  /** Sealed report storage. */
  sealed: SealedStore;
  /** Unix ms. */
  now: number;
};

/**
 * An `ExecutionContext` for the library from the Worker's context.
 *
 * @param ctx - The Worker's context (tests pass only `waitUntil`).
 * @returns A context the library may add `props` to.
 */
function executionContext(ctx: Background): ExecutionContext {
  const out = {
    waitUntil: (p: Promise<unknown>): void => ctx.waitUntil(p),
    passThroughOnException: (): void => undefined,
    props: {},
  };
  // The library reads only waitUntil and writes props.
  return out as unknown as ExecutionContext;
}

/**
 * Answers the MCP server's routes.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param ctx - Context.
 * @param path - Normalized path.
 * @param deps - Storage and clock.
 * @returns The answer; null for another path, or when the MCP server is not
 *   configured (no dashboard or no `OAUTH_KV`), so those paths 404.
 */
export async function mcpOAuthFetch(
  request: Request,
  env: Env,
  ctx: Background,
  path: string,
  deps: McpRouteDeps,
): Promise<Response | null> {
  if (!isMcpPath(path)) return null;
  const cfg = dashboardConfig(env);
  if (!cfg || !env.DASHBOARD_DB || !env.OAUTH_KV) return null;
  const origin = new URL(request.url).origin;
  const as = authorizationServer(origin);
  const db = metered(env.DASHBOARD_DB);

  if (path === "/.well-known/oauth-authorization-server" || path === "/oauth/token") {
    return as.fetch(request, env, executionContext(ctx));
  }
  if (path === "/mcp" || path.startsWith("/.well-known/oauth-protected-resource")) {
    const rs = new OAuthResourceServer<Env, GrantProps>({
      resourceMetadata: { resource: `${origin}/mcp`, authorization_servers: [origin] },
      requiredScopes: [REPORTS_SCOPE],
      validateToken: (bindings) => async (resource, token) => {
        const v = await as.validateToken<unknown>(resource, token, bindings);
        const props = v ? grantProps(v.props) : null;
        if (!v || !props) return null;
        if (!(await stillMember(cfg, props, deps.now))) {
          ctx.waitUntil(revokeAllFor(bindings, db, origin, props.userId).catch(() => undefined));
          return null;
        }
        return {
          props,
          audience: v.audience,
          expiresAt: v.expiresAt,
          scope: v.scope,
          userId: v.userId,
          clientId: v.clientId,
        };
      },
      handler: {
        fetch: (req: Request, bindings: Env, c: OAuthResourceContext<GrantProps>) => {
          const caller: McpCaller = {
            userId: c.props.userId,
            login: c.props.login,
            clientId: c.auth.clientId ?? "",
            clientDomain: clientDomain(c.auth.clientId ?? ""),
            scopes: c.auth.scope,
          };
          return mcpFetch(
            req,
            {
              env: bindings,
              db,
              b2: deps.b2,
              sealed: deps.sealed,
              allow: linkAllowance(bindings.SITE_URL, bindings.GITHUB_REPOSITORY),
              now: deps.now,
              maintainer: async () =>
                (await repoRole(cfg, { id: caller.userId, login: caller.login }, deps.now)) !==
                null,
            },
            caller,
          );
        },
      },
    });
    return rs.fetch(request, env, executionContext(ctx));
  }

  const member = await currentMember(db, request, deps.now);
  if (path === "/oauth/authorize") {
    if (request.method !== "GET") return methodNotAllowed("GET");
    if (!member) {
      const here = safeNext(path + new URL(request.url).search);
      if (!here) {
        return htmlResponse(
          messagePage(
            "Sign in first",
            html`<p>Sign in to the diagnostics dashboard, then connect the agent again.</p>`,
          ),
          401,
        );
      }
      if (crossSiteNavigation(request)) return sameSiteReload(here);
      return redirect(homeWith(here));
    }
    return authorize(request, env, cfg, member, origin, deps.now);
  }
  if (path === "/oauth/consent") {
    if (request.method !== "POST") return methodNotAllowed("POST");
    if (!sameOrigin(request) || !member) return refused();
    return consent(request, env, db, cfg, member, origin, deps.now);
  }
  if (!member) {
    if (path === "/agents" && request.method === "GET") return redirect(homeWith(null));
    return refused();
  }
  if (path === "/agents") {
    if (request.method !== "GET") return methodNotAllowed("GET");
    return agents(env, db, member, origin);
  }
  // /agents/revoke
  if (request.method !== "POST") return methodNotAllowed("POST");
  if (!sameOrigin(request)) return refused();
  const grant = parseRevokeForm(request.headers.get("content-type"), await request.text());
  if (!grant)
    return htmlResponse(messagePage("Bad request", html`<p>That form was not valid.</p>`), 400);
  await as.getOAuthApi(env).revokeGrant(grant, String(member.userId));
  await logAccess(db, member, "mcp:revoke", null, deps.now);
  return redirect("/agents");
}

/**
 * A 405 page.
 *
 * @param allow - Allowed method.
 * @returns The response.
 */
function methodNotAllowed(allow: string): Response {
  return htmlResponse(
    messagePage("Not allowed", html`<p>This address does not take that method.</p>`),
    405,
    {
      Allow: allow,
    },
  );
}

/**
 * The page for a form post that did not come from this site's own page or
 * has no session.
 *
 * @returns A 403 page.
 */
function refused(): Response {
  return htmlResponse(
    messagePage(
      "Request refused",
      html`<p>Use the buttons on this site's own pages, signed in.</p>`,
    ),
    403,
  );
}

/**
 * `GET /oauth/authorize` with a signed-in member: validates the request and
 * shows the consent page.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param cfg - GitHub settings.
 * @param member - The member.
 * @param origin - This Worker's origin.
 * @param now - Unix ms.
 * @returns The consent page or an error page.
 */
async function authorize(
  request: Request,
  env: Env,
  cfg: GitHubConfig,
  member: Member,
  origin: string,
  now: number,
): Promise<Response> {
  const api = authorizationServer(origin).getOAuthApi(env);
  let authRequest;
  let described;
  try {
    authRequest = await api.parseAuthRequest(request);
    described = await api.describeConsent(authRequest);
  } catch (err) {
    const code = err instanceof AuthorizationError ? err.code : "invalid_request";
    return htmlResponse(
      messagePage(
        "The agent's request is not valid",
        html`<p>The sign-in request the agent opened could not be accepted, so nothing was granted.</p>
          <p class="notice">Reason: <code>${code}</code></p>`,
      ),
      400,
    );
  }
  let maintainer = false;
  try {
    maintainer = (await repoRole(cfg, { id: member.userId, login: member.login }, now)) !== null;
  } catch {
    maintainer = false;
  }
  const tx = await api.beginConsent(authRequest);
  const page = consentPage({
    member,
    handle: tx.handle,
    clientName: described.clientName,
    clientDomain: described.clientDomain ?? clientDomain(described.clientId),
    redirectHost: described.redirectHost,
    redirectIsLoopback: described.redirectIsLoopback,
    maintainer,
    sealedRequested: authRequest.scope.includes(SEALED_SCOPE),
    repository: `${cfg.owner}/${cfg.repo}`,
  });
  const headers = new Headers({ "Content-Type": "text/html; charset=utf-8", ...SECURITY_HEADERS });
  headers.set(
    "Content-Security-Policy",
    SECURITY_HEADERS["Content-Security-Policy"].replace(
      "form-action 'self'",
      `form-action ${formActionSources(authRequest.redirectUri)}`,
    ),
  );
  for (const [k, v] of tx.headers) {
    if (k.toLowerCase() === "set-cookie") headers.append("Set-Cookie", v);
  }
  return new Response(String(page), { status: 200, headers });
}

/**
 * `POST /oauth/consent`: approves or denies.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param db - Database.
 * @param cfg - GitHub settings.
 * @param member - The member.
 * @param origin - This Worker's origin.
 * @param now - Unix ms.
 * @returns A redirect back to the client, or an error page.
 */
async function consent(
  request: Request,
  env: Env,
  db: D1Database,
  cfg: GitHubConfig,
  member: Member,
  origin: string,
  now: number,
): Promise<Response> {
  const body = await request.text();
  const parsed = parseConsentForm(request.headers.get("content-type"), body);
  if (!parsed)
    return htmlResponse(messagePage("Bad request", html`<p>That form was not valid.</p>`), 400);
  const api = authorizationServer(origin).getOAuthApi(env);
  const expired = (): Response =>
    htmlResponse(
      messagePage(
        "Connection request expired",
        html`<p>This approval was already used or took too long. Start the connection from the agent again.</p>`,
      ),
      400,
    );
  if (!parsed.approve) {
    try {
      const denied = await api.denyConsent(request, parsed.handle);
      return new Response(null, { status: 302, headers: denied.headers });
    } catch {
      return expired();
    }
  }
  let sealed = false;
  if (parsed.sealed) {
    try {
      sealed = (await repoRole(cfg, { id: member.userId, login: member.login }, now)) !== null;
    } catch {
      sealed = false;
    }
  }
  const scope = sealed ? [REPORTS_SCOPE, SEALED_SCOPE] : [REPORTS_SCOPE];
  let approved;
  try {
    approved = await api.approveConsent(request, parsed.handle, { scope });
  } catch {
    return expired();
  }
  const domain = clientDomain(approved.request.clientId);
  const props: GrantProps = { userId: member.userId, login: member.login };
  const { redirectTo } = await api.completeAuthorization({
    request: approved.request,
    userId: String(member.userId),
    metadata: { login: member.login, clientDomain: domain },
    scope,
    props,
    revokeExistingGrants: true,
  });
  await run(
    db,
    `INSERT INTO mcp_grants (user_id, client_id, login, created_at, last_used_at) VALUES (?, ?, ?, ?, NULL)
     ON CONFLICT (user_id, client_id) DO UPDATE SET login = excluded.login, created_at = excluded.created_at`,
    member.userId,
    approved.request.clientId,
    member.login,
    now,
  );
  await logAccess(db, member, "mcp:approve", null, now, domain);
  const headers = new Headers(approved.headers);
  headers.set("Location", redirectTo);
  return new Response(null, { status: 302, headers });
}

/**
 * `GET /agents`.
 *
 * @param env - Bindings.
 * @param db - Database.
 * @param member - The member.
 * @param origin - This Worker's origin.
 * @returns The page.
 */
async function agents(env: Env, db: D1Database, member: Member, origin: string): Promise<Response> {
  const api = authorizationServer(origin).getOAuthApi(env);
  const grants = (await api.listUserGrants(String(member.userId), { limit: 100 })).items;
  const used = await all<{ client_id: string; last_used_at: number | null }>(
    db,
    "SELECT client_id, last_used_at FROM mcp_grants WHERE user_id = ?",
    member.userId,
  );
  const lastUsed = new Map(used.map((u) => [u.client_id, u.last_used_at]));
  return htmlResponse(
    agentsPage(
      member,
      grants.map((g) => ({
        grantId: g.id,
        clientDomain: clientDomain(g.clientId),
        scope: g.scope,
        createdAt: g.createdAt * 1000,
        expiresAt: g.expiresAt === undefined ? null : g.expiresAt * 1000,
        lastUsedAt: lastUsed.get(g.clientId) ?? null,
      })),
    ),
  );
}
