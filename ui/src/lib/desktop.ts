/**
 * The desktop window: the same app, served to a Tauri window over the
 * `bookclerk` custom scheme by a host running inside the window's own
 * process. The window never uses a port, also while the host serves one.
 *
 * A fresh install asks in the window whether this computer is a **clerk**
 * (it shows a library the person has an account on, and ends with its
 * window) or a **branch** (it keeps a library here, and runs on behind the
 * tray when the window closes). See `WelcomeScreen`.
 */

/** The page origins the desktop window serves the app from. */
export const DESKTOP_ORIGINS: readonly string[] = [
  "bookclerk://localhost",
  "http://bookclerk.localhost",
];

/**
 * Whether the app is running in the desktop window.
 *
 * @param location - The page's protocol and host (defaults to the page's own).
 * @returns True on the desktop window's custom scheme (or its WebView2 form).
 */
export function isDesktopWindow(
  location: { protocol: string; host: string } = window.location,
): boolean {
  return DESKTOP_ORIGINS.includes(`${location.protocol}//${location.host}`);
}

/**
 * Whether a session can play books: it needs a library user to play as.
 * The operator is none, except that in the desktop window a patron who
 * elevated keeps listening as themselves.
 *
 * @param role - The session's role, when signed in.
 * @param elevated - Whether the session elevated to the operator.
 * @param desktop - Whether this is the desktop window (defaults to the page's own check).
 * @returns True when the session has someone to play as.
 */
export function canListenAs(
  role: string | null | undefined,
  elevated: boolean | undefined,
  desktop: boolean = isDesktopWindow(),
): boolean {
  return (role != null && role !== "operator") || (desktop && Boolean(elevated));
}
