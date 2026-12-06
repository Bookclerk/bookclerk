// Routing of a store's browser sign-in pages to the session that opened
// them. bookclerkd serves those pages under /api/portal/sign-in/<token> in a
// sandbox with no origin, so the browser sends their requests without the
// demo's SameSite=Lax cookies. The first request, a top-level navigation from
// the visitor's tab, carries the cookie and claims the page; later requests
// without a cookie follow the claim. The decision is sans-IO: the claims live
// behind a SignInPageStore, which the Worker backs with D1 and the fuzz test
// with a map.

/** A sign-in page's path: bookclerkd's 32-hex-digit token, then anything. */
const SIGN_IN_PAGE_PATH = /^\/api\/portal\/sign-in\/([0-9a-f]{32})(?:\/|$)/;

/**
 * How long a sign-in page routes to the session that opened it, in seconds:
 * bookclerkd's sign-in timeout (five minutes) plus its one-minute grace.
 */
export const SIGN_IN_PAGE_SECONDS = 6 * 60;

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
 * The session a request is routed to. A request with a session cookie keeps
 * it (and claims the page when it is a sign-in page); a sign-in page request
 * without one goes to the session that claimed the page; anything else has
 * no session.
 *
 * @param store - The claims.
 * @param path - The request's path.
 * @param id - The session from the cookie, if any.
 * @param now - Current Unix seconds.
 * @returns The session id, or null when there is none.
 */
export async function routedSession(
  store: SignInPageStore,
  path: string,
  id: string | null,
  now: number,
): Promise<string | null> {
  const token = signInPageToken(path);
  if (token === null) return id;
  const tokenHash = await signInTokenHash(token);
  if (id) {
    await store.claim(tokenHash, id, now + SIGN_IN_PAGE_SECONDS);
    return id;
  }
  return store.lookup(tokenHash, now);
}
