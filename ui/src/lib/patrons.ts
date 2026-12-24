import type { AuthSession, ListedUser } from "@/lib/api";

/**
 * A time as the pages show it.
 *
 * @param iso - RFC 3339 time, if any.
 * @returns The local date and time, or a dash.
 */
export function formatWhen(iso: string | null | undefined): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

/** Session activity younger than this counts as currently active. */
const PRESENCE_ACTIVE_MS = 5 * 60 * 1000;
/** Unfinished listen younger than this counts as current playback. */
const PLAYBACK_NOW_MS = 5 * 60 * 1000;
/** What a patron's badge and line say about them. */
export type PresenceKind = "disabled" | "listening" | "active" | "idle" | "offline" | "invited";

/**
 * Milliseconds since `iso`, or null when the timestamp is missing/invalid.
 *
 * @param iso - RFC 3339 timestamp from the users API.
 * @returns Age in milliseconds, or null.
 */
function ageMs(iso: string | null | undefined): number | null {
  if (!iso) return null;
  const t = new Date(iso).getTime();
  if (Number.isNaN(t)) return null;
  return Date.now() - t;
}

/**
 * Whether unfinished listening was updated within the current-playback window.
 *
 * @param user - Listed user row.
 * @returns True when the waveform badge should show.
 */
export function isPlaybackNow(user: ListedUser): boolean {
  const ago = ageMs(user.listening?.last_listened_at);
  return ago != null && ago <= PLAYBACK_NOW_MS;
}

/**
 * Presence kind for the avatar badge (disabled, then playback, then session).
 *
 * @param user - Listed user row.
 * @returns Disabled, listening, active, idle, offline, or invited.
 */
export function presenceKind(user: ListedUser): PresenceKind {
  if (user.status === "disabled") return "disabled";
  if (isPlaybackNow(user)) return "listening";
  const ago = ageMs(user.last_active_at);
  if (user.online && ago != null && ago <= PRESENCE_ACTIVE_MS) return "active";
  if (user.online) return "idle";
  if (user.last_seen_at) return "offline";
  return "invited";
}

/**
 * Tooltip / activity label for a presence kind.
 *
 * @param user - Listed user row.
 * @returns Human-readable presence text.
 */
export function presenceLabel(user: ListedUser): string {
  switch (presenceKind(user)) {
    case "disabled":
      return "Turned off";
    case "listening": {
      const title = user.listening?.title?.trim();
      return title ? `Listening to ${title}` : "Listening";
    }
    case "active":
      return "Active";
    case "idle":
      return "Idle";
    case "invited":
      return "Never signed in";
    default:
      return "Offline";
  }
}

/**
 * Roles the current session may assign to others.
 *
 * @param session - The session.
 * @returns The roles, lowest first.
 */
export function assignableRoles(session: AuthSession | null): string[] {
  if (!session) return [];
  if (session.role === "operator" || session.elevated) {
    return ["member", "administrator", "owner"];
  }
  if (session.role === "owner") {
    return ["member", "administrator"];
  }
  if (session.role === "administrator") {
    return ["member"];
  }
  return [];
}

/**
 * Whether the session may change a patron.
 *
 * @param session - The session.
 * @param target - The patron.
 * @param currentUserId - The signed-in patron's id, who may always change themselves.
 * @returns True when the page offers the controls.
 */
export function canManagePatron(
  session: AuthSession | null,
  target: ListedUser,
  currentUserId?: number,
): boolean {
  if (currentUserId != null && target.id === currentUserId) {
    return true;
  }
  return assignableRoles(session).includes(target.role);
}

/**
 * Whether deleting or demoting a patron would leave no active Owner.
 *
 * @param users - Every patron.
 * @param target - The patron.
 * @returns True for the last active Owner.
 */
export function isLastOwner(users: readonly ListedUser[], target: ListedUser): boolean {
  if (target.role !== "owner" || target.status !== "active") return false;
  return !users.some((u) => u.id !== target.id && u.role === "owner" && u.status === "active");
}

/** The names of the roles, as people read them. */
const ROLE_NAMES: Record<string, string> = {
  owner: "Owner",
  administrator: "Administrator",
  member: "Member",
};

/**
 * A role's name.
 *
 * @param role - The role as the server names it.
 * @returns The name to show.
 */
export function roleName(role: string): string {
  return ROLE_NAMES[role] ?? role;
}

/** The choices of the list's status filter. */
export type PatronFilter = "all" | "active" | "invited" | "disabled";

/**
 * The patrons a search and a status leave.
 *
 * @param users - Every patron.
 * @param query - What was typed: part of a name, sign-in name, email, role,
 *   id or store account.
 * @param filter - The status; `invited` are active accounts nobody has
 *   signed in to yet.
 * @returns The matches, in the order given.
 */
export function filterPatrons(
  users: readonly ListedUser[],
  query: string,
  filter: PatronFilter,
): ListedUser[] {
  const q = query.trim().toLowerCase();
  return users.filter((u) => {
    if (filter === "invited" && presenceKind(u) !== "invited") return false;
    if ((filter === "active" || filter === "disabled") && u.status !== filter) return false;
    if (!q) return true;
    return [
      u.display_name,
      u.login_name,
      u.email,
      u.role,
      String(u.id),
      ...(u.integrations ?? []).flatMap((i) => [i.source, i.label, i.account_id]),
    ]
      .filter(Boolean)
      .join(" ")
      .toLowerCase()
      .includes(q);
  });
}

/** An invitation or reset link just made, shown once. */
export interface PatronTicket {
  /** The bare claim ticket. */
  ticket: string;
  /** What the link is and who it is for. */
  label: string;
  /** The link, when the library knows its address. */
  inviteUrl?: string | null;
}
