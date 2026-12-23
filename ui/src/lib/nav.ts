import type { AppView, AuthRole } from "@/lib/api";

/** A link to one of the app's pages. */
export interface NavLink {
  /** The page it opens. */
  id: AppView;
  /** The link's text. */
  label: string;
}

/**
 * The pages for finding and listening to books, always in view: across the
 * top bar on a wide screen, along the bottom on a phone.
 */
export const PRIMARY_LINKS: readonly NavLink[] = [
  { id: "discover", label: "Discover" },
  { id: "library", label: "Library" },
  { id: "wishlist", label: "Wishlist" },
  { id: "stats", label: "Stats" },
];

/**
 * The primary page a page belongs to, whose link is marked while it shows.
 *
 * @param view - The page showing.
 * @returns A primary page, or `null` for the account menu's own pages.
 */
export function primaryViewFor(view: AppView): AppView | null {
  if (view === "taste") return "discover";
  return PRIMARY_LINKS.some((link) => link.id === view) ? view : null;
}

/**
 * Whether the library Status page is available: to operators, Owners and
 * Administrators, and to a Member who owns a node (a branch they linked).
 * Each sees the nodes they own.
 *
 * @param role - Effective session role.
 * @param administersNodes - The session's `administers_nodes`; when the
 *   server sent none, the role alone decides.
 * @returns True when Status appears in the nav and may be opened.
 */
export function showStatusNav(role?: AuthRole, administersNodes?: boolean): boolean {
  if (administersNodes !== undefined) return administersNodes;
  return role === "operator" || role === "owner" || role === "administrator";
}

/**
 * Whether the Observability page is available: to the operator, Owners
 * and Administrators, since stored logs and traces can name anyone in the
 * library.
 *
 * @param role - Effective session role.
 * @returns True when Observability appears in the nav and may be opened.
 */
export function showObservabilityNav(role?: AuthRole): boolean {
  return role === "operator" || role === "owner" || role === "administrator";
}

/**
 * Whether the Activity page is available: to the operator, Owners and
 * Administrators, whom the library tells about everyone's jobs.
 *
 * @param role - Effective session role.
 * @returns True when Activity appears in the top bar and may be opened.
 */
export function showActivityNav(role?: AuthRole): boolean {
  return role === "operator" || role === "owner" || role === "administrator";
}

/**
 * The account menu's pages for an effective role. Everyone signed in gets
 * My taste, Accounts and Settings, whose own sections depend on the role.
 *
 * @param role - Effective session role; Status is added for node
 *   administrators, Observability for the operator, Owners and
 *   Administrators.
 * @param administersNodes - The session's `administers_nodes`, if sent.
 * @returns The links, in menu order.
 */
export function accountLinksForRole(role?: AuthRole, administersNodes?: boolean): NavLink[] {
  const links: NavLink[] = [
    { id: "taste", label: "My taste" },
    { id: "accounts", label: "Accounts" },
    { id: "settings", label: "Settings" },
  ];
  if (showStatusNav(role, administersNodes)) links.push({ id: "status", label: "Status" });
  if (showObservabilityNav(role)) links.push({ id: "observability", label: "Observability" });
  return links;
}
