/**
 * Whose eyes a page is read for.
 */

import type { AuthSession } from "@/lib/api";

/**
 * Names the person a session reads as, so that what was kept for one person
 * is never shown to the next one signed in at the same browser.
 *
 * @param session - The session, of a signed-in browser.
 * @returns A key that differs between people, and between a person and whom
 *   they impersonate. A sign-in from before accounts were people has no user;
 *   its identity tells it apart.
 */
export function viewerOf(
  session: Pick<AuthSession, "role" | "user" | "portal" | "impersonating">,
): string {
  const who = session.user
    ? `user-${session.user.id}`
    : session.portal
      ? `identity-${session.portal.identity_id}`
      : "";
  return `${session.role ?? ""}:${who}:${session.impersonating?.user_id ?? ""}`;
}
