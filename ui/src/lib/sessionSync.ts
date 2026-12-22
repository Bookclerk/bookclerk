/**
 * Tells the web app's other open tabs that the signed-in identity changed.
 *
 * All tabs share one session cookie, so a sign-out or a new identity in one
 * tab changes who the others are signed in as. The tab that made the change
 * announces it, and the others ask the library again who they are. The
 * message says only that something changed, never who is signed in.
 *
 * @module
 */

/**
 * What changed:
 *
 * - `identity`: someone signed out or in, or impersonation started or
 *   stopped. What the other tabs show belongs to someone else.
 * - `elevation`: the same person elevated to the operator, or ended it.
 */
export type SessionChange = "identity" | "elevation";

/** Name of the channel every tab of the web app shares. */
const CHANNEL = "bookclerk.session";

/**
 * This tab's end of the channel. One per tab, because a channel hears every
 * other `BroadcastChannel` of its name, those of its own tab included.
 */
let shared: BroadcastChannel | null = null;

/**
 * Opens this tab's end of the channel, once.
 *
 * @returns The channel, or null where the browser has none; the other tabs
 *   then notice on their next request, as they would without this module.
 */
function channel(): BroadcastChannel | null {
  if (shared === null && typeof BroadcastChannel !== "undefined") {
    try {
      shared = new BroadcastChannel(CHANNEL);
    } catch {
      return null;
    }
  }
  return shared;
}

/**
 * Tells the other tabs that this one changed the session. Call it once the
 * library has answered, so a tab that asks at once gets the new session.
 *
 * @param change - What changed.
 */
export function announceSessionChange(change: SessionChange): void {
  try {
    channel()?.postMessage(change);
  } catch {
    // The change itself is done; the other tabs notice on their next request.
  }
}

/** `sessionStorage` key of the change a trip to another site may make. */
const PENDING = "bookclerk.session.pending";

/**
 * Remembers that this tab is leaving for a single sign-on page, whose answer
 * comes back as a full page load. That load announces the change with
 * {@link announceReturn}.
 *
 * @param change - What the trip changes when it succeeds.
 */
export function announceOnReturn(change: SessionChange): void {
  try {
    sessionStorage.setItem(PENDING, change);
  } catch {
    // Without storage the other tabs notice on their next request.
  }
}

/**
 * Announces the change remembered by {@link announceOnReturn}, once. A trip
 * that was given up is announced too: the other tabs then only ask again
 * who they are.
 */
export function announceReturn(): void {
  let change: string | null = null;
  try {
    change = sessionStorage.getItem(PENDING);
    sessionStorage.removeItem(PENDING);
  } catch {
    return;
  }
  if (change === "identity" || change === "elevation") announceSessionChange(change);
}

/**
 * Listens for session changes made in other tabs.
 *
 * @param listener - Called with what changed; never for this tab's own
 *   changes.
 * @returns Stops listening.
 */
export function onSessionChange(listener: (change: SessionChange) => void): () => void {
  const from = channel();
  if (from === null) return () => undefined;
  /**
   * Passes a known change on; a newer version's tab may send others.
   *
   * @param event - The message from another tab.
   */
  const receive = (event: MessageEvent<unknown>): void => {
    if (event.data === "identity" || event.data === "elevation") listener(event.data);
  };
  from.addEventListener("message", receive);
  return () => from.removeEventListener("message", receive);
}
