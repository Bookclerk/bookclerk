// Routing of a store's browser sign-in pages to the session that opened
// them. bookclerkd serves those pages under /api/portal/sign-in/<token> in a
// sandbox with no origin, so the browser sends their requests without the
// demo's SameSite=Lax cookies. The first request, a top-level navigation from
// the visitor's tab, carries the cookie and claims the page; later requests
// without a cookie follow the claim. Loading a page also needs the page
// cookie that claim set, so a link to somebody else's sign-in opens nothing:
// it would link the store account of whoever followed it to the session that
// sent it. The decision is sans-IO: the claims live behind a SignInPageStore,
// which the Worker backs with D1 and the fuzz test with a map.

/** A sign-in page's path: bookclerkd's 32-hex-digit token, then anything. */
const SIGN_IN_PAGE_PATH = /^\/api\/portal\/sign-in\/([0-9a-f]{32})(?:\/|$)/;

/**
 * How long a sign-in page routes to the session that opened it, in seconds:
 * bookclerkd's sign-in timeout (five minutes) plus its one-minute grace.
 */
export const SIGN_IN_PAGE_SECONDS = 6 * 60;

/**
 * The cookie that ties a sign-in page to the browser that opened it. Its
 * path is that one page's, and it is `SameSite=None` because the page's own
 * form posts come from a sandbox with no origin. `__Secure-` names are the
 * Worker's own, so it never reaches the container.
 */
export const SIGN_IN_PAGE_COOKIE = "__Secure-demo-sign-in";

/** `Sec-Fetch-Mode` values of requests that load a page's parts, never a page. */
const SUBRESOURCE_MODES = new Set(["cors", "no-cors", "same-origin"]);

/** `Sec-Fetch-Dest` values of requests whose answer is shown as a document. */
const DOCUMENT_DESTS = new Set(["document", "embed", "fencedframe", "frame", "iframe", "object"]);

/** Where the claims on sign-in pages are kept, keyed by token hash. */
export interface SignInPageStore {
  /**
   * Records that a session opened a page until `expiresAt`, unless the page
   * is already claimed (the first claim wins).
   *
   * @param tokenHash - SHA-256 of the page's token (hex).
   * @param id - The session that opened it.
   * @param expiresAt - Unix seconds after which the claim no longer routes.
   */
  claim(tokenHash: string, id: string, expiresAt: number): Promise<void>;
  /**
   * The session that claimed a page, while its claim lasts.
   *
   * @param tokenHash - SHA-256 of the page's token (hex).
   * @param now - Current Unix seconds.
   * @returns The session id, or null for an unknown or expired page.
   */
  lookup(tokenHash: string, now: number): Promise<string | null>;
}

/**
 * The token of a sign-in page's path.
 *
 * @param path - The request's path, as the URL parser gives it.
 * @returns The 32 lowercase hex digits, or null when the path is not a
 *   sign-in page.
 */
export function signInPageToken(path: string): string | null {
  return SIGN_IN_PAGE_PATH.exec(path)?.[1] ?? null;
}

/**
 * Hex SHA-256 of a sign-in page's token, the key it is routed by, so the
 * store never holds a live token.
 *
 * @param token - The token from the path.
 * @returns 64 lowercase hex digits.
 */
export async function signInTokenHash(token: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Whether a request may load a document, going by the headers browsers set
 * and scripts cannot. A request without them counts as one.
 *
 * @param headers - The request's headers.
 * @returns False only for a request a browser says is for a page's part
 *   (a script, an image, a `fetch`).
 */
export function loadsDocument(headers: Headers): boolean {
  return (
    !SUBRESOURCE_MODES.has(headers.get("Sec-Fetch-Mode") ?? "") ||
    DOCUMENT_DESTS.has(headers.get("Sec-Fetch-Dest") ?? "")
  );
}

/**
 * The `Set-Cookie` line that ties a sign-in page to this browser.
 *
 * @param token - The page's token.
 * @param proof - The value `routedSession` compares (`SignInRequest.prove`).
 * @returns The line; the cookie lasts as long as a claim does.
 */
export function signInPageCookie(token: string, proof: string): string {
  return `${SIGN_IN_PAGE_COOKIE}=${proof}; Path=/api/portal/sign-in/${token}; Max-Age=${SIGN_IN_PAGE_SECONDS}; HttpOnly; Secure; SameSite=None`;
}

/** What routing needs to know about a request. */
export interface SignInRequest {
  /** The request's path. */
  path: string;
  /** The session from the cookie, if any. */
  id: string | null;
  /** Whether it may load a document (`loadsDocument`). */
  document: boolean;
  /** The values of its `SIGN_IN_PAGE_COOKIE` cookies. */
  proofs: readonly string[];
  /** Current Unix seconds. */
  now: number;
  /**
   * The page cookie's value for a session's page, which only the Worker can
   * work out.
   *
   * @param tokenHash - SHA-256 of the page's token (hex).
   * @param id - The session that opened it.
   * @returns The value.
   */
  prove(tokenHash: string, id: string): Promise<string>;
}

/** Where a request goes. */
export interface Routed {
  /** The session. */
  id: string;
  /** The page cookie to set on the answer, or null to set none. */
  cookie: string | null;
}

/**
 * The session a request is routed to. A request with a session cookie keeps
 * it (and claims the page, and gets its page cookie, when it is a sign-in
 * page). A sign-in page request without one goes to the session that claimed
 * the page, but only from the browser that opened it when it may load a
 * document. Anything else has no session.
 *
 * @param store - The claims.
 * @param request - The request.
 * @returns The session, or null when there is none.
 */
export async function routedSession(
  store: SignInPageStore,
  request: SignInRequest,
): Promise<Routed | null> {
  const { path, id, now } = request;
  const token = signInPageToken(path);
  if (token === null) return id ? { id, cookie: null } : null;
  const tokenHash = await signInTokenHash(token);
  if (id) {
    await store.claim(tokenHash, id, now + SIGN_IN_PAGE_SECONDS);
    return { id, cookie: signInPageCookie(token, await request.prove(tokenHash, id)) };
  }
  const claimed = await store.lookup(tokenHash, now);
  if (claimed === null) return null;
  if (request.document && !request.proofs.includes(await request.prove(tokenHash, claimed)))
    return null;
  return { id: claimed, cookie: null };
}
