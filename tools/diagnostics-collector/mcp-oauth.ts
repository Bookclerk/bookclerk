/**
 * The MCP server's sign-in and token checks (docs/adr/diagnostics-mcp.md).
 *
 * The Worker is its own OAuth authorization server for MCP clients, built
 * on `@cloudflare/workers-oauth-provider`: clients identify themselves with
 * a Client ID Metadata Document (no dynamic registration), a member approves
 * them on a consent page after the dashboard's usual GitHub sign-in, and
 * the library issues one-hour access tokens and refresh tokens that expire
 * after 90 days without a refresh,
 * stored hashed in `OAUTH_KV`. GitHub tokens never leave the sign-in: the
 * agent only ever holds this Worker's tokens.
 *
 * Routes:
 *
 * - `/.well-known/oauth-authorization-server`, `/oauth/token`: the library.
 * - `/.well-known/oauth-protected-resource[/mcp]`, `/mcp`: the library's
 *   resource server, which checks the bearer token; this module then checks
 *   the grant's approval in D1 (the authority on revocation, since KV can
 *   take a minute to show one) and organization membership (cached five
 *   minutes), and mcp-server.ts answers.
 * - `GET /oauth/authorize`: the consent page; `POST /oauth/consent` its
 *   answer.
 * - `GET /agents`, `POST /agents/revoke`: Connected agents.
 */

import {
  AuthorizationError,
  GrantType,
  OAuthAuthorizationServer,
  OAuthError,
  OAuthResourceServer,
  type OAuthResourceContext,
} from "@cloudflare/workers-oauth-provider";
import type { Background, Env } from "./env.ts";
import { safeNext } from "./dashboard/auth.ts";
import { metered } from "./dashboard/budget.ts";
import { all, first, logAccess, run } from "./dashboard/db.ts";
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
import { currentMember, sameOrigin, sessionHash, type Member } from "./dashboard/session.ts";
import type { B2Access } from "./dashboard/storage.ts";
import { linkAllowance } from "./mcp-reply.ts";
import { mcpFetch, type McpCaller } from "./mcp-server.ts";
import { REPORTS_SCOPE, SCOPES, SEALED_SCOPE } from "./mcp-tools.ts";
import type { SealedStore } from "./sealed-reports.ts";

/** Access token lifetime, in seconds. */
export const ACCESS_TOKEN_SECONDS = 3600;

/**
 * Refresh token lifetime, in seconds. Each refresh token expires this long
 * after it was issued; a successful refresh issues a new one and moves the
 * connection's end (the grant in KV and the approval in D1) to this long
 * after the refresh, so a connection lasts while its agent keeps
 * refreshing and ends after this long unused.
 */
export const REFRESH_TOKEN_SECONDS = 90 * 24 * 3600;

/** How long a membership answer is reused, in ms. */
export const MEMBERSHIP_CACHE_MS = 5 * 60_000;

/** Longest consent or revoke form accepted, in characters. */
export const MAX_FORM_CHARS = 2048;

/** The `sync_state` key holding the approval epoch. */
export const EPOCH_KEY = "mcp_epoch";

/** SQL for the current approval epoch (0 before the first sign-out). */
const CURRENT_EPOCH = `COALESCE((SELECT CAST(value AS INTEGER) FROM sync_state WHERE key = '${EPOCH_KEY}'), 0)`;

/** Most revoked grants one cleanup call revokes in KV. */
const CLEANUP_BATCH = 20;

/**
 * How long after an approval is made its consent request may still be
 * storing the library's grant; a grant not found before then may yet
 * appear, so its cleanup is retried rather than confirmed.
 */
const ISSUE_WINDOW_MS = 15 * 60 * 1000;

/** Pages of 100 grants read per member before a cleanup gives up for now. */
const MAX_GRANT_PAGES = 50;

/** What a grant carries (encrypted by the library). */
export type GrantProps = {
  /** GitHub user id. */
  userId: number;
  /** GitHub login at approval time. */
  login: string;
  /** The `mcp_approvals` row that must still be live: 32 lowercase hex digits. */
  approval: string;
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
    refreshTokenIdleTTL: REFRESH_TOKEN_SECONDS,
    tokenExchangeCallback: async ({ grantType, props, grantId, env }) => {
      if (grantType !== GrantType.REFRESH_TOKEN) return;
      const p = grantProps(props);
      const db = env.DASHBOARD_DB;
      if (!p || !db || !(await extendApproval(db, p, grantId, Date.now()))) {
        // invalid_grant also makes the library revoke the grant and its tokens.
        throw new OAuthError("invalid_grant", { description: "The connection has ended." });
      }
    },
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
  const approval = p.approval;
  if (typeof userId !== "number" || !Number.isSafeInteger(userId) || userId <= 0) return null;
  if (typeof login !== "string" || !/^[A-Za-z0-9-]{1,39}$/.test(login)) return null;
  if (typeof approval !== "string" || !/^[0-9a-f]{32}$/.test(approval)) return null;
  return { userId, login, approval };
}

/**
 * The grant id in a bearer token the library has already accepted: its
 * tokens read `<userId>:<grantId>:<secret>`.
 *
 * @param token - The bearer token.
 * @returns The grant id, or null when the token has another shape.
 */
export function tokenGrantId(token: string): string | null {
  const parts = token.split(":");
  const grant = parts[1] ?? "";
  return parts.length === 3 && /^[A-Za-z0-9_-]{1,64}$/.test(grant) ? grant : null;
}

/**
 * Whether an approval still admits calls: its row exists for this user, is
 * unrevoked and unexpired, belongs to the current epoch, and names this
 * grant (learned from the first token used, then fixed). D1 answers at once
 * after a revocation; the library's KV records may lag.
 *
 * @param db - Database.
 * @param props - The grant's props.
 * @param grantId - The grant the token belongs to.
 * @param now - Unix ms.
 * @returns True when the call may go on.
 */
export async function approvalLive(
  db: D1Database,
  props: GrantProps,
  grantId: string,
  now: number,
): Promise<boolean> {
  const row = await first<{
    revoked_at: number | null;
    epoch: number;
    expires_at: number;
    grant_id: string | null;
    current: number;
  }>(
    db,
    `SELECT a.revoked_at, a.epoch, a.expires_at, a.grant_id,
       ${CURRENT_EPOCH} AS current
     FROM mcp_approvals a WHERE a.approval_id = ? AND a.user_id = ?`,
    props.approval,
    props.userId,
  );
  if (!row || row.revoked_at !== null || Number(row.expires_at) <= now) return false;
  if (Number(row.epoch) !== Number(row.current)) return false;
  if (row.grant_id === null) {
    await run(
      db,
      "UPDATE mcp_approvals SET grant_id = ? WHERE approval_id = ? AND grant_id IS NULL",
      grantId,
      props.approval,
    );
    return true;
  }
  return row.grant_id === grantId;
}

/**
 * On a refresh: checks the grant's approval as `approvalLive` does and, when
 * it is live, moves its end to `REFRESH_TOKEN_SECONDS` after `now`, matching
 * the grant the library extends in KV.
 *
 * @param db - Database.
 * @param props - The grant's props.
 * @param grantId - The grant being refreshed.
 * @param now - Unix ms.
 * @returns True when the refresh may go on.
 */
export async function extendApproval(
  db: D1Database,
  props: GrantProps,
  grantId: string,
  now: number,
): Promise<boolean> {
  if (!(await approvalLive(db, props, grantId, now))) return false;
  await run(
    db,
    "UPDATE mcp_approvals SET expires_at = ? WHERE approval_id = ? AND revoked_at IS NULL AND expires_at < ?",
    now + REFRESH_TOKEN_SECONDS * 1000,
    props.approval,
    now + REFRESH_TOKEN_SECONDS * 1000,
  );
  return true;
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
 * Revokes every approval a user holds, at once (D1); the library's grants
 * follow in {@link cleanupRevoked}.
 *
 * @param db - Database.
 * @param userId - GitHub user id.
 * @param now - Unix ms.
 */
export async function revokeUserApprovals(
  db: D1Database,
  userId: number,
  now: number,
): Promise<void> {
  await run(
    db,
    "UPDATE mcp_approvals SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL",
    now,
    userId,
  );
}

/**
 * "Sign out everywhere": in one batch, raises the epoch (which refuses every
 * earlier approval from the next request on), marks every approval revoked
 * so the cleanup finds them, and deletes every dashboard session. A consent
 * still in flight then finds its session gone, or its approval revoked
 * (see {@link consent}).
 *
 * @param db - Database.
 * @param now - Unix ms.
 */
export async function endAllAccess(db: D1Database, now: number): Promise<void> {
  await db.batch([
    db
      .prepare(
        `INSERT INTO sync_state (key, value) VALUES ('${EPOCH_KEY}', '1')
         ON CONFLICT (key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)`,
      )
      .bind(),
    db.prepare("UPDATE mcp_approvals SET revoked_at = ? WHERE revoked_at IS NULL").bind(now),
    db.prepare("DELETE FROM sessions").bind(),
  ]);
}

/**
 * Revokes, in the library's KV store, the grants of approvals already
 * revoked in D1. Calls stop at once either way; this removes the tokens
 * themselves. An approval whose grant id was never learned (no token used)
 * is found by the approval id in the grant's metadata, reading every page
 * of the member's grants. A row is marked cleaned only once its grant is
 * revoked, or confirmed absent: every page was read and the consent that
 * made the approval can no longer be storing one ({@link ISSUE_WINDOW_MS}
 * after it was made). Anything else leaves the row for the next run (the
 * cron).
 *
 * @param env - Bindings (with `OAUTH_KV`).
 * @param db - Database.
 * @param origin - This Worker's origin.
 * @param now - Unix ms.
 * @returns How many approvals were cleaned up.
 */
export async function cleanupRevoked(
  env: Env,
  db: D1Database,
  origin: string,
  now: number,
): Promise<number> {
  if (!env.OAUTH_KV) return 0;
  const rows = await all<{
    approval_id: string;
    user_id: number;
    grant_id: string | null;
    created_at: number;
  }>(
    db,
    `SELECT approval_id, user_id, grant_id, created_at FROM mcp_approvals
     WHERE cleaned_at IS NULL AND revoked_at IS NOT NULL ORDER BY revoked_at LIMIT ?`,
    CLEANUP_BATCH,
  );
  const api = authorizationServer(origin).getOAuthApi(env);
  const listed = new Map<number, Map<string, string> | null>();
  let done = 0;
  for (const r of rows) {
    const userId = Number(r.user_id);
    try {
      let grant = r.grant_id;
      if (grant === null) {
        if (!listed.has(userId)) listed.set(userId, await grantsByApproval(api, userId));
        const byApproval = listed.get(userId) ?? null;
        // Every page could not be read: nothing is confirmed.
        if (byApproval === null) continue;
        grant = byApproval.get(r.approval_id) ?? null;
        // Not found while its consent may still be storing it: retry later.
        if (grant === null && Number(r.created_at) > now - ISSUE_WINDOW_MS) continue;
      }
      if (grant !== null) await api.revokeGrant(grant, String(userId));
    } catch {
      continue;
    }
    await run(
      db,
      "UPDATE mcp_approvals SET cleaned_at = ? WHERE approval_id = ?",
      now,
      r.approval_id,
    );
    done++;
  }
  return done;
}

/**
 * Maps approval ids to grant ids over every page of a member's grants.
 *
 * @param api - The library's API.
 * @param userId - GitHub user ID.
 * @returns The map, or null when the pages ran past {@link MAX_GRANT_PAGES}
 *   (an unread page could hold the grant).
 * @throws {Error} When the library cannot list (KV down).
 */
async function grantsByApproval(
  api: ReturnType<ReturnType<typeof authorizationServer>["getOAuthApi"]>,
  userId: number,
): Promise<Map<string, string> | null> {
  const byApproval = new Map<string, string>();
  let cursor: string | undefined;
  for (let page = 0; page < MAX_GRANT_PAGES; page++) {
    const listed = await api.listUserGrants(
      String(userId),
      cursor === undefined ? { limit: 100 } : { limit: 100, cursor },
    );
    for (const g of listed.items) {
      const meta: unknown = g.metadata;
      const a =
        typeof meta === "object" && meta !== null
          ? (meta as Record<string, unknown>).approval
          : null;
      if (typeof a === "string") byApproval.set(a, g.id);
    }
    if (!listed.cursor) return byApproval;
    cursor = listed.cursor;
  }
  return null;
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
 * @returns The approval id (32 lowercase hex digits), or null.
 */
export function parseRevokeForm(contentType: string | null, body: string): string | null {
  const f = form(contentType, body, ["approval"]);
  const approval = f?.get("approval") ?? "";
  return /^[0-9a-f]{32}$/.test(approval) ? approval : null;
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
        const grantId = tokenGrantId(token);
        if (!v || !props || grantId === null) return null;
        if (!(await approvalLive(db, props, grantId, deps.now))) return null;
        if (!(await stillMember(cfg, props, deps.now))) {
          await revokeUserApprovals(db, props.userId, deps.now);
          ctx.waitUntil(cleanupRevoked(bindings, db, origin, deps.now).catch(() => 0));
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
            approvalId: c.props.approval,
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
    return agents(db, member, deps.now);
  }
  // /agents/revoke
  if (request.method !== "POST") return methodNotAllowed("POST");
  if (!sameOrigin(request)) return refused();
  const approval = parseRevokeForm(request.headers.get("content-type"), await request.text());
  if (!approval)
    return htmlResponse(messagePage("Bad request", html`<p>That form was not valid.</p>`), 400);
  const row = await first<{ client_id: string }>(
    db,
    "SELECT client_id FROM mcp_approvals WHERE approval_id = ? AND user_id = ?",
    approval,
    member.userId,
  );
  // D1 first: the next request with any of this approval's tokens is refused
  // from here on, whatever KV still holds.
  await run(
    db,
    "UPDATE mcp_approvals SET revoked_at = ? WHERE approval_id = ? AND user_id = ? AND revoked_at IS NULL",
    deps.now,
    approval,
    member.userId,
  );
  await cleanupRevoked(env, db, origin, deps.now).catch(() => 0);
  await logAccess(
    db,
    member,
    "mcp:revoke",
    null,
    deps.now,
    row ? clientDomain(row.client_id) : undefined,
  );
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
  const approval = [...crypto.getRandomValues(new Uint8Array(16))]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
  const props: GrantProps = { userId: member.userId, login: member.login, approval };
  const session = (await sessionHash(request)) ?? "";
  const signedOut = (): Response =>
    htmlResponse(
      messagePage(
        "Signed out",
        html`<p>Your dashboard session ended before the agent was connected. Sign in and start the connection from the agent again.</p>`,
      ),
      403,
    );
  // The approval is written before the library issues anything, and only
  // while the session that sent this form is still live; "Sign out
  // everywhere" deletes sessions and raises the epoch in one batch, so a
  // consent that loses that race inserts nothing, and revokes nothing
  // either, so it can't end a connection made after the sign-out. The
  // library revokes this client's earlier grants for the member; their
  // approvals end here too.
  const [, inserted] = await db.batch([
    db
      .prepare(
        `UPDATE mcp_approvals SET revoked_at = ? WHERE user_id = ? AND client_id = ? AND revoked_at IS NULL
         AND EXISTS (SELECT 1 FROM sessions WHERE id_hash = ? AND expires_at > ?)`,
      )
      .bind(now, member.userId, approved.request.clientId, session, now),
    db
      .prepare(
        `INSERT INTO mcp_approvals (approval_id, user_id, login, client_id, scope, epoch, created_at, expires_at)
         SELECT ?, ?, ?, ?, ?, ${CURRENT_EPOCH}, ?, ?
         WHERE EXISTS (SELECT 1 FROM sessions WHERE id_hash = ? AND expires_at > ?)`,
      )
      .bind(
        approval,
        member.userId,
        member.login,
        approved.request.clientId,
        scope.join(" "),
        now,
        now + REFRESH_TOKEN_SECONDS * 1000,
        session,
        now,
      ),
  ]);
  if (inserted?.meta.changes !== 1) return signedOut();
  const { redirectTo } = await api.completeAuthorization({
    request: approved.request,
    userId: String(member.userId),
    metadata: { login: member.login, clientDomain: domain, approval },
    scope,
    props,
    revokeExistingGrants: true,
  });
  // A sign-out while the library worked revoked the approval (or removed
  // the session): then the code is never handed out, and the grant the
  // library just stored is removed by the cleanup.
  const live = await first<{ ok: number }>(
    db,
    `SELECT 1 AS ok FROM mcp_approvals
     WHERE approval_id = ? AND revoked_at IS NULL AND epoch = ${CURRENT_EPOCH}
       AND EXISTS (SELECT 1 FROM sessions WHERE id_hash = ? AND expires_at > ?)`,
    approval,
    session,
    now,
  );
  if (!live) {
    // The code names its grant; record it so the cron retries by id, and
    // reopen the cleanup in case a sign-out's cleanup ran while the grant
    // was still being stored.
    const grant = tokenGrantId(new URL(redirectTo).searchParams.get("code") ?? "");
    await run(
      db,
      `UPDATE mcp_approvals SET revoked_at = COALESCE(revoked_at, ?), grant_id = ?, cleaned_at = NULL
       WHERE approval_id = ?`,
      now,
      grant,
      approval,
    );
    if (grant !== null) {
      try {
        await api.revokeGrant(grant, String(member.userId));
        await run(
          db,
          "UPDATE mcp_approvals SET cleaned_at = ? WHERE approval_id = ?",
          now,
          approval,
        );
      } catch {
        // Left for the cron.
      }
    }
    return signedOut();
  }
  await logAccess(db, member, "mcp:approve", null, now, domain);
  const headers = new Headers(approved.headers);
  headers.set("Location", redirectTo);
  return new Response(null, { status: 302, headers });
}

/**
 * `GET /agents`: the member's live approvals, read from D1, the
 * authority for revocation.
 *
 * @param db - Database.
 * @param member - The member.
 * @param now - Unix ms.
 * @returns The page.
 */
async function agents(db: D1Database, member: Member, now: number): Promise<Response> {
  const rows = await all<{
    approval_id: string;
    client_id: string;
    scope: string;
    created_at: number;
    expires_at: number;
    last_used_at: number | null;
  }>(
    db,
    `SELECT approval_id, client_id, scope, created_at, expires_at, last_used_at FROM mcp_approvals
     WHERE user_id = ? AND revoked_at IS NULL AND expires_at > ?
       AND epoch = ${CURRENT_EPOCH}
     ORDER BY created_at DESC LIMIT 100`,
    member.userId,
    now,
  );
  return htmlResponse(
    agentsPage(
      member,
      rows.map((r) => ({
        approvalId: r.approval_id,
        clientDomain: clientDomain(r.client_id),
        scope: r.scope.split(" "),
        createdAt: Number(r.created_at),
        expiresAt: Number(r.expires_at),
        lastUsedAt: r.last_used_at === null ? null : Number(r.last_used_at),
      })),
    ),
  );
}
