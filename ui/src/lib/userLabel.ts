/**
 * Best available public label for a user row (never the sequential id).
 *
 * @param user - Display name, login, and/or email fields.
 * @returns Trimmed name, login, email, or "Unnamed user".
 */
export function userDisplayLabel(user: {
  display_name?: string | null;
  login_name?: string | null;
  email?: string | null;
}): string {
  return (
    user.display_name?.trim() || user.login_name?.trim() || user.email?.trim() || "Unnamed user"
  );
}
