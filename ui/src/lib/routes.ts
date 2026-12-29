import type { AppView, EntityKind, EntityListKind } from "@/lib/api";
import { UPKEEP_PARAM } from "@/lib/activity";
import { LIBRARY_PARAMS } from "@/lib/libraryAddress";
import { pathForSettings, settingsFromPath, type SettingsRoute } from "@/lib/settingsPages";
import { STATS_PARAMS } from "@/lib/stats";
import { STORE_SEARCH_PARAMS } from "@/lib/storeSearchAddress";

/** The library's consent page for a branch's sign-in. */
export const JOIN_APPROVE_PATH = "/join/approve";

/** The library's consent page for a clerk's sign-in (a library card). */
export const CLERK_APPROVE_PATH = "/clerk/approve";

/** Where a library sends the joining install's browser back. */
export const JOIN_CALLBACK_PATH = "/join/callback";

/** Where a library sends the browser back after a library card sign-in. */
export const CLERK_CALLBACK_PATH = "/clerk/callback";

/** Where a library sends a patron's browser back after they link their account on it. */
export const LINK_CALLBACK_PATH = "/linked-libraries/callback";

/** The library's consent page for a player app's browser sign-in. */
export const PLAYER_APPROVE_PATH = "/apps/approve";

/** Where a plugin's link address asks a patron to confirm an outside account. */
export const CONNECT_ACCOUNT_PATH = "/connected-services/approve";

/** The page a mailed link that verifies an email address opens. */
export const VERIFY_EMAIL_PATH = "/verify-email";

/** The page a mailed password-reset link opens. */
export const RESET_PASSWORD_PATH = "/reset-password";

/** The page the link in a recovery notice opens, which cancels the recovery. */
export const CANCEL_RECOVERY_PATH = "/cancel-recovery";

/**
 * Every address parameter of the Observability page, which no other page keeps
 * (`observabilityAddress.ts` reads and writes them).
 */
export const OBSERVABILITY_PARAMS = [
  "view",
  "range",
  "trace",
  "sql",
  "signal",
  "dataset",
  "measure",
  "of",
  "split",
  "where",
  "op",
  "value",
] as const;

/** Document paths the React app owns (served as `index.html` by bookclerkd). */
const APP_PATHS = new Set([
  "/",
  "/discover",
  "/library",
  "/wishlist",
  "/taste",
  "/stats",
  "/accounts",
  "/library-status",
  "/observability",
  "/activity",
  "/settings",
  "/invite",
  // Join a library: the library's consent page, and the joining install's
  // callback.
  JOIN_APPROVE_PATH,
  JOIN_CALLBACK_PATH,
  // A clerk's sign-in: the library's consent page, and this install's
  // callback.
  CLERK_APPROVE_PATH,
  CLERK_CALLBACK_PATH,
  // A patron linking their account on a library: this branch's callback.
  LINK_CALLBACK_PATH,
  // A player app's browser sign-in: the library's consent page.
  PLAYER_APPROVE_PATH,
  // A plugin's link address: confirming an outside account.
  CONNECT_ACCOUNT_PATH,
  // Mailed links that verify an email address, reset a password or
  // cancel a recovery; they need no sign-in.
  VERIFY_EMAIL_PATH,
  RESET_PASSWORD_PATH,
  CANCEL_RECOVERY_PATH,
]);

/**
 * A page that sign-in flows from other installs own: a branch's consent
 * (`approve`), a clerk's consent (`clerk-approve`), the joining install's
 * callback (`callback`), this install's library card callback
 * (`clerk-callback`), a patron's linked-library callback
 * (`link-callback`), a player app's consent (`player-approve`), or the
 * confirmation of an outside account (`connect-account`).
 */
export type JoinPage =
  | "approve"
  | "clerk-approve"
  | "callback"
  | "clerk-callback"
  | "link-callback"
  | "player-approve"
  | "connect-account";

/**
 * True for a consent page, which keeps its address across a sign-in.
 *
 * @param page - The page, from {@link joinPage}.
 * @returns Whether it is a branch's, a clerk's or a player app's consent
 *   page, or the one that confirms an outside account.
 */
export function isConsentPage(page: JoinPage | null): boolean {
  return (
    page === "approve" ||
    page === "clerk-approve" ||
    page === "player-approve" ||
    page === "connect-account"
  );
}

/**
 * True for a page whose address an SSO sign-in (which leaves the SPA and
 * comes back to `/`) must bring back: a consent page, or a patron link's
 * callback, whose code is still waiting to be redeemed.
 *
 * @param page - The page, from {@link joinPage}.
 * @returns Whether its address is kept across a sign-in.
 */
export function keepsAddressAcrossSignIn(page: JoinPage | null): boolean {
  return isConsentPage(page) || page === "link-callback";
}

/**
 * Which Join a library page this document is, if any.
 *
 * @param pathname - Document pathname.
 * @returns `approve`, `clerk-approve`, `callback`, `clerk-callback`,
 *   `link-callback`, `player-approve`, `connect-account`, or `null`.
 */
export function joinPage(pathname: string = window.location.pathname): JoinPage | null {
  switch (normalizePathname(pathname)) {
    case JOIN_APPROVE_PATH:
      return "approve";
    case CLERK_APPROVE_PATH:
      return "clerk-approve";
    case JOIN_CALLBACK_PATH:
      return "callback";
    case CLERK_CALLBACK_PATH:
      return "clerk-callback";
    case LINK_CALLBACK_PATH:
      return "link-callback";
    case PLAYER_APPROVE_PATH:
      return "player-approve";
    case CONNECT_ACCOUNT_PATH:
      return "connect-account";
    default:
      return null;
  }
}

/**
 * Returns whether `pathname` is a known GUI route (not an API/static/unknown URL).
 *
 * @param pathname - Document pathname (may include a trailing slash).
 * @returns True when the path is owned by the React SPA.
 */
export function isAppPath(pathname: string): boolean {
  return (
    APP_PATHS.has(normalizePathname(pathname)) ||
    entityFromPath(pathname) !== null ||
    settingsFromPath(pathname) !== null
  );
}

/** A series or person page. */
export interface EntityRoute {
  /** Which kind of page. */
  kind: EntityKind;
  /** The library's id for the series or person. */
  id: string;
}

/** Longest entity id a page path may carry, in characters. */
const MAX_ENTITY_ID = 128;

/**
 * Which series or person page a document path is. A person has one page;
 * `/authors/{id}` and `/narrators/{id}`, their addresses before that, still
 * lead to it.
 *
 * @param pathname - Document pathname, such as `/series/ser_1`.
 * @returns The page, or `null` for any other path (an id that is empty,
 *   too long, or holds anything but letters, digits, `_` and `-`).
 */
export function entityFromPath(pathname: string): EntityRoute | null {
  const match = /^\/(series|people|authors|narrators)\/([A-Za-z0-9_-]+)$/.exec(
    normalizePathname(pathname),
  );
  if (!match || match[2]!.length > MAX_ENTITY_ID) return null;
  return { kind: match[1] === "series" ? "series" : "people", id: match[2]! };
}

/**
 * The page a name of a book or of a Library list opens.
 *
 * @param list - What the name is there.
 * @param id - The series' or person's id.
 * @returns The page.
 */
export function entityRoute(list: EntityListKind, id: string): EntityRoute {
  return { kind: list === "series" ? "series" : "people", id };
}

/**
 * The document path of a series or person page.
 *
 * @param route - The page.
 * @returns A path such as `/people/ctb_1`.
 */
export function pathForEntity(route: EntityRoute): string {
  return `/${route.kind}/${encodeURIComponent(route.id)}`;
}

/**
 * The view an entity page shows as current in the navigation: the Library
 * when it was opened from there (`?from=library`), else Discover.
 *
 * @param search - Document query string.
 * @returns `library` or `discover`.
 */
export function entityHomeView(search: string = window.location.search): AppView {
  return new URLSearchParams(search).get("from") === "library" ? "library" : "discover";
}

/** The views a book's page can be opened from and go back to. */
const BOOK_HOMES: readonly AppView[] = ["library", "wishlist", "taste", "stats"];

/**
 * The view a book's page shows as current in the navigation: the one it
 * was opened from (`?from=wishlist`), else Discover.
 *
 * @param search - Document query string.
 * @returns The view.
 */
export function bookHomeView(search: string = window.location.search): AppView {
  const from = new URLSearchParams(search).get("from");
  return BOOK_HOMES.find((view) => view === from) ?? "discover";
}

/**
 * Strips a trailing slash (except for `/`).
 *
 * @param pathname - Raw document pathname.
 * @returns Normalized pathname.
 */
export function normalizePathname(pathname: string): string {
  const raw = pathname || "/";
  if (raw.length > 1 && raw.endsWith("/")) {
    return raw.slice(0, -1);
  }
  return raw === "" ? "/" : raw;
}

/**
 * Maps a document path to an app view, or `null` for `/` (use default_view).
 *
 * @param pathname - Document pathname.
 * @returns Matching {@link AppView}, or `null` when the path is `/` or unknown.
 */
export function viewFromPath(pathname: string): AppView | null {
  switch (normalizePathname(pathname)) {
    case "/discover":
      return "discover";
    case "/library":
      return "library";
    case "/wishlist":
      return "wishlist";
    case "/taste":
      return "taste";
    case "/stats":
      return "stats";
    case "/accounts":
      return "accounts";
    case "/library-status":
      return "status";
    case "/observability":
      return "observability";
    case "/activity":
      return "activity";
    default:
      return settingsFromPath(pathname) ? "settings" : null;
  }
}

/**
 * Returns the canonical document path for an app view.
 *
 * @param view - SPA view id.
 * @returns Path such as `/library`.
 */
export function pathForView(view: AppView): string {
  switch (view) {
    case "discover":
      return "/discover";
    case "library":
      return "/library";
    case "wishlist":
      return "/wishlist";
    case "taste":
      return "/taste";
    case "stats":
      return "/stats";
    case "accounts":
      return "/accounts";
    case "status":
      // `/status` is the daemon's legacy JSON status route.
      return "/library-status";
    case "observability":
      return "/observability";
    case "activity":
      return "/activity";
    case "settings":
      return "/settings";
  }
}

/**
 * Resolves the view to show for the current URL plus signed-in default.
 *
 * @param pathname - Document pathname.
 * @param defaultView - Session default view when the path is `/`.
 * @returns Effective {@link AppView}.
 */
export function resolveView(pathname: string, defaultView: AppView | string | undefined): AppView {
  return viewFromPath(pathname) ?? normalizeAppView(defaultView);
}

/**
 * Coerces an unknown string into a valid {@link AppView}.
 *
 * @param v - Candidate view id from the session or URL.
 * @returns Valid view, defaulting to `discover`.
 */
export function normalizeAppView(v: string | undefined): AppView {
  if (
    v === "library" ||
    v === "accounts" ||
    v === "discover" ||
    v === "wishlist" ||
    v === "settings"
  ) {
    return v;
  }
  return "discover";
}

/**
 * True when this document is the magic-link invite route.
 *
 * @param pathname - Document pathname.
 * @returns True for `/invite` (trailing slash ignored).
 */
export function isInvitePath(pathname: string = window.location.pathname): boolean {
  return normalizePathname(pathname) === "/invite";
}

/**
 * True when this document is the page a mailed verification link opens.
 *
 * @param pathname - Document pathname.
 * @returns True for `/verify-email` (trailing slash ignored).
 */
export function isVerifyEmailPath(pathname: string = window.location.pathname): boolean {
  return normalizePathname(pathname) === VERIFY_EMAIL_PATH;
}

/**
 * True when this document is the page a mailed password-reset link opens.
 *
 * @param pathname - Document pathname.
 * @returns True for `/reset-password` (trailing slash ignored).
 */
export function isResetPasswordPath(pathname: string = window.location.pathname): boolean {
  return normalizePathname(pathname) === RESET_PASSWORD_PATH;
}

/**
 * True when this document is the page a recovery notice's cancel link opens.
 *
 * @param pathname - Document pathname.
 * @returns True for `/cancel-recovery` (trailing slash ignored).
 */
export function isCancelRecoveryPath(pathname: string = window.location.pathname): boolean {
  return normalizePathname(pathname) === CANCEL_RECOVERY_PATH;
}

/**
 * Invite magic links are `/invite?ticket=` only. Drop `ticket` on any other
 * path so `/discover?ticket=` cannot open the accept-invite form.
 */
export function dropTicketUnlessInvitePath(): void {
  if (isInvitePath()) return;
  const params = new URLSearchParams(window.location.search);
  if (!params.has("ticket")) return;
  params.delete("ticket");
  const search = params.toString();
  const url = `${window.location.pathname}${search ? `?${search}` : ""}${window.location.hash}`;
  window.history.replaceState(null, "", url);
}

/**
 * This library's page for the invitation in `pasted`, a link someone was sent.
 *
 * Only the ticket is taken from the link, never its host: the same library can
 * be reached under another address, and a pasted link must not lead the browser
 * to another site.
 *
 * @param pasted - What was pasted, spaces around it allowed.
 * @returns A path on this origin, or null when `pasted` is not an invitation link.
 */
export function invitationAddress(pasted: string): string | null {
  let link: URL;
  try {
    link = new URL(pasted.trim());
  } catch {
    return null;
  }
  if (link.protocol !== "https:" && link.protocol !== "http:") return null;
  if (!isInvitePath(link.pathname)) return null;
  const ticket = link.searchParams.get("ticket")?.trim();
  return ticket ? `/invite?${new URLSearchParams({ ticket })}` : null;
}

/**
 * Updates the URL bar without a full reload.
 *
 * Drops `ticket` and `sso_error` so a claimed invite URL is not kept on
 * `/discover?ticket=…` (a refresh of that path would skip the 410 invite page),
 * `from`, which only a book's or a person's page has,
 * and `trace` on any page but Observability, so an opened trace stays with its
 * own history entry instead of reopening from the next Observability link.
 * The Library's and a store search's own parameters stay only while their
 * page does: both have a `q`, which must not follow from one to the other.
 *
 * @param view - View to reflect in the path.
 * @param mode - History `push` (default) or `replace`.
 * @param settings - The Settings page, when `view` is Settings; the page the
 *   address already names when omitted.
 */
export function syncUrlToView(
  view: AppView,
  mode: "push" | "replace" = "push",
  settings?: SettingsRoute,
) {
  const next =
    view === "settings"
      ? pathForSettings(settings ?? settingsFromPath(window.location.pathname) ?? { page: null })
      : pathForView(view);
  const params = new URLSearchParams(window.location.search);
  params.delete("ticket");
  params.delete("sso_error");
  params.delete("from");
  const from = viewFromPath(window.location.pathname);
  const drop = (names: readonly string[]) => names.forEach((name) => params.delete(name));
  if (view !== "observability") drop(OBSERVABILITY_PARAMS);
  const searchable = view === "library" || view === "discover";
  if (!searchable || ((from === "library" || from === "discover") && from !== view)) {
    drop(LIBRARY_PARAMS);
    drop(STORE_SEARCH_PARAMS);
  }
  if (view !== "activity") params.delete(UPKEEP_PARAM);
  if (view !== "stats") drop(STATS_PARAMS);
  const search = params.toString();
  const url = `${next}${search ? `?${search}` : ""}${window.location.hash}`;
  const current = `${normalizePathname(window.location.pathname)}${window.location.search}${window.location.hash}`;
  if (current === url) return;
  if (mode === "replace") {
    window.history.replaceState(null, "", url);
  } else {
    window.history.pushState(null, "", url);
  }
}

const DISCOVER_SEARCH_HANDOFF = "bookclerk.discoverSearch";

/**
 * Optional post-search filter/sort applied after a Discover catalog query.
 */
export type DiscoverSearchHandoff = {
  q: string;
  /** Storefront-scoped search (`author` / `narrator` / `series` / `genre`). */
  field?: "author" | "narrator" | "series" | "genre";
  sort?: "relevance" | "popularity" | "rating" | "title" | "author" | "price" | "length";
  sortDir?: "asc" | "desc";
  /** Seed include filters (server-applied). */
  authors?: string[];
  narrators?: string[];
  series?: string[];
  genres?: string[];
  sources?: string[];
  excludeSources?: string[];
  minRating?: number;
  runtimeBucket?: "any" | "under6" | "6to12" | "12to20" | "over20";
  /**
   * Hard language include (`en`, `zh`, …) or `__all__` for no hard filter.
   * Omit to use the browser language default.
   */
  language?: string;
  /** When false, do not exclude Virtual Voice (default hide is on). */
  hideVirtualVoice?: boolean;
  /** @deprecated legacy single-dimension filter */
  filterKind?: "all" | "authors" | "series" | "narrators" | "genres" | "sources";
  /** @deprecated */
  filterValue?: string;
  /** @deprecated */
  sortKey?:
    "title" | "author" | "series" | "relevance" | "popularity" | "rating" | "price" | "length";
};

/**
 * Queues a Discover catalog search for the next Discover page mount (cross-view).
 *
 * @param handoff - Query string or full handoff object (ignored when `q` is under 2 chars).
 */
export function queueDiscoverSearch(handoff: string | DiscoverSearchHandoff) {
  const payload: DiscoverSearchHandoff =
    typeof handoff === "string" ? { q: handoff } : { ...handoff };
  payload.q = payload.q.trim();
  if (payload.q.length < 2) return;
  try {
    sessionStorage.setItem(DISCOVER_SEARCH_HANDOFF, JSON.stringify(payload));
  } catch {
    // private mode / quota — Discover simply won't auto-search
  }
}

/**
 * Consumes a queued Discover search (once).
 *
 * @returns Handoff payload, or `null` when none / invalid.
 */
export function takeQueuedDiscoverSearch(): DiscoverSearchHandoff | null {
  try {
    const raw = sessionStorage.getItem(DISCOVER_SEARCH_HANDOFF);
    if (!raw) return null;
    sessionStorage.removeItem(DISCOVER_SEARCH_HANDOFF);
    // Back-compat: plain string query from older builds / callers.
    if (raw.startsWith("{")) {
      const parsed = JSON.parse(raw) as DiscoverSearchHandoff;
      const q = typeof parsed.q === "string" ? parsed.q.trim() : "";
      if (q.length < 2) return null;
      return { ...parsed, q };
    }
    const q = raw.trim();
    return q.length >= 2 ? { q } : null;
  } catch {
    return null;
  }
}
