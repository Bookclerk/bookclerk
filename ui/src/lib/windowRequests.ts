/**
 * Marks the desktop window's own writes.
 *
 * The window's host answers every page the webview shows, a library's
 * sign-in page included, so it takes a write only with proof that the app
 * sent it. A webview does not always tell it the page's `Origin`, so the app
 * adds a header of its own. A page from elsewhere cannot: a cross-origin
 * request that carries a custom header needs a permission the host never
 * gives. See `docs/adr/desktop-window-identity.md`.
 */

import { isDesktopWindow } from "@/lib/desktop";

/** The header that marks a request as the app's own; the host checks that it is there. */
export const APP_REQUEST_HEADER = "x-bookclerk-app";

/** Methods that change nothing, which need no mark. */
const READS: readonly string[] = ["GET", "HEAD", "OPTIONS"];

/**
 * Wraps `send` so that every same-origin write carries
 * {@link APP_REQUEST_HEADER}. Reads and requests to other sites pass
 * unchanged.
 *
 * @param send - The page's own `fetch`.
 * @param origin - The app's origin, as `protocol//host`.
 * @returns The wrapped `fetch`.
 */
export function markingFetch(send: typeof fetch, origin: string): typeof fetch {
  return (input, init) => {
    const method = init?.method ?? (input instanceof Request ? input.method : "GET");
    if (READS.includes(method.toUpperCase())) return send(input, init);
    const target = new URL(input instanceof Request ? input.url : input, `${origin}/`);
    if (`${target.protocol}//${target.host}` !== origin) return send(input, init);
    const headers = new Headers(
      init?.headers ?? (input instanceof Request ? input.headers : undefined),
    );
    headers.set(APP_REQUEST_HEADER, "1");
    return send(input, { ...init, headers });
  };
}

/**
 * Marks the page's writes from now on when it runs in the desktop window;
 * does nothing in a browser. Call it once, before the app renders.
 */
export function markWindowRequests(): void {
  if (!isDesktopWindow()) return;
  const { protocol, host } = window.location;
  window.fetch = markingFetch(window.fetch.bind(window), `${protocol}//${host}`);
}
