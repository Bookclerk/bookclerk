import type { AuthRole, AuthSession } from "@/lib/api";
import { canChangeBranchSharing } from "@/lib/join";
import { showStatusNav } from "@/lib/nav";

/** One page of Settings, as its address names it (`/settings/<page>`). */
export type SettingsPageId =
  | "account"
  | "devices"
  | "notifications"
  | "linked"
  | "patrons"
  | "rules"
  | "look"
  | "signin"
  | "messages"
  | "getting"
  | "files"
  | "channels"
  | "branches"
  | "plugins"
  | "server"
  | "reports";

/** What a Settings address names. */
export interface SettingsRoute {
  /** The page, or `null` for the bare `/settings`: the list of pages on a phone, Your account elsewhere. */
  page: SettingsPageId | null;
  /** The patron whose page it is, under `patrons` only. */
  patronId?: number;
  /** The plugin whose page it is, under `plugins` only: its id, or its instance's. */
  plugin?: string;
}

/** One page as the navigation, the phone's list and the search show it. */
export interface SettingsPageInfo {
  /** The page's address segment. */
  id: SettingsPageId;
  /** Its name in the navigation. */
  label: string;
  /** What it holds, in one line, for the phone's list. */
  summary: string;
}

/** A titled group of pages in the navigation. */
export interface SettingsPageGroup {
  /** The group's heading. */
  label: string;
  /** Its pages, in order. */
  pages: readonly SettingsPageInfo[];
}

/** Every page, in the order the navigation lists them. */
export const SETTINGS_GROUPS: readonly SettingsPageGroup[] = [
  {
    label: "You",
    pages: [
      { id: "account", label: "Your account", summary: "Name, picture, password, passkeys" },
      { id: "devices", label: "Devices and apps", summary: "Where you are signed in, player apps" },
      { id: "notifications", label: "Your notifications", summary: "Have them sent to you" },
      { id: "linked", label: "Other libraries", summary: "Linked accounts and library cards" },
    ],
  },
  {
    label: "Patrons",
    pages: [
      { id: "patrons", label: "All patrons", summary: "Add, invite and look after patrons" },
      { id: "rules", label: "What patrons can do", summary: "Defaults for each role, collections" },
      { id: "signin", label: "Signing in", summary: "Second factor, sign-in buttons, mail" },
      { id: "messages", label: "Book messages", summary: "What suggestions led to, in totals" },
    ],
  },
  {
    label: "Library",
    pages: [
      { id: "getting", label: "Getting books", summary: "Acquiring and better files" },
      { id: "files", label: "Files and names", summary: "Format, folders, covers" },
      { id: "look", label: "Look", summary: "Colors, fonts and logo, for pages and email" },
      {
        id: "channels",
        label: "Library notifications",
        summary: "Channels, and what patrons may have sent",
      },
      { id: "branches", label: "Branches", summary: "The places this library runs" },
    ],
  },
  {
    label: "Server",
    pages: [
      { id: "plugins", label: "Plugins", summary: "Stores, storage and add-ons" },
      { id: "server", label: "Address and safety", summary: "Where it listens, plugin limits" },
      { id: "reports", label: "Problem reports", summary: "What is shared with the maintainers" },
    ],
  },
];

/** Every page id, for reading an address. */
const PAGE_IDS: ReadonlySet<string> = new Set(
  SETTINGS_GROUPS.flatMap((group) => group.pages.map((page) => page.id)),
);

/**
 * A page's entry in {@link SETTINGS_GROUPS}.
 *
 * @param id - The page.
 * @returns Its name and summary.
 */
export function settingsPageInfo(id: SettingsPageId): SettingsPageInfo {
  for (const group of SETTINGS_GROUPS) {
    const info = group.pages.find((page) => page.id === id);
    if (info) return info;
  }
  return { id, label: id, summary: "" };
}

/** A patron's id in an address. */
const PATRON_ID = /^[1-9][0-9]{0,14}$/;

/**
 * Which Settings page a document path is.
 *
 * @param pathname - Document pathname; a trailing slash is ignored.
 * @returns The page, or `null` when the path is not a Settings address (an
 *   unknown page, a patron id that is not a positive whole number, or a
 *   plugin id with characters no plugin has).
 */
export function settingsFromPath(pathname: string): SettingsRoute | null {
  const match = /^\/settings(?:\/([a-z]+)(?:\/([A-Za-z0-9][A-Za-z0-9_.-]{0,127}))?)?\/?$/.exec(
    pathname,
  );
  if (!match) return null;
  const [, page, id] = match;
  if (page === undefined) return { page: null };
  if (!PAGE_IDS.has(page)) return null;
  if (id === undefined) return { page: page as SettingsPageId };
  if (page === "plugins") return { page, plugin: id };
  return page === "patrons" && PATRON_ID.test(id) ? { page, patronId: Number(id) } : null;
}

/**
 * The document path of a Settings page.
 *
 * @param route - The page.
 * @returns A path such as `/settings/patrons/3`.
 */
export function pathForSettings(route: SettingsRoute): string {
  if (route.page === null) return "/settings";
  const base = `/settings/${route.page}`;
  if (route.page === "patrons" && route.patronId !== undefined) return `${base}/${route.patronId}`;
  if (route.page === "plugins" && route.plugin !== undefined) {
    return `${base}/${encodeURIComponent(route.plugin)}`;
  }
  return base;
}

/** What decides which pages, and which parts of them, a session sees. */
export interface SettingsAccess {
  /** The operator, or an Owner with operator access on, acting as themselves. */
  operator: boolean;
  /** A signed-in patron acting as themselves, who can change their own account. */
  ownAccount: boolean;
  /** May manage patrons: the operator, an Owner or an Administrator. */
  managesPatrons: boolean;
  /** May see how patrons sign in, the branches and the shared branches: the operator or an Owner. */
  ownsLibrary: boolean;
  /** May change what this server shares with libraries it is a branch of. */
  sharesBranch: boolean;
  /** Has servers of their own to look after. */
  hasNodes: boolean;
}

/**
 * What a session may reach in Settings. The server checks every request
 * again; this only decides what is worth showing.
 *
 * @param role - The effective session role.
 * @param session - The session, if known.
 * @returns The parts of Settings to show.
 */
export function settingsAccess(
  role: AuthRole | undefined,
  session: AuthSession | null | undefined,
): SettingsAccess {
  const impersonating = Boolean(session?.impersonating);
  const operator = role === "operator" && !impersonating;
  return {
    operator,
    ownAccount: Boolean(session?.user) && !impersonating,
    managesPatrons: role === "operator" || role === "owner" || role === "administrator",
    ownsLibrary: role === "operator" || role === "owner",
    sharesBranch: canChangeBranchSharing(role, impersonating),
    hasNodes: operator || showStatusNav(role, session?.administers_nodes),
  };
}

/**
 * Whether a session has anything to do on a page.
 *
 * @param page - The page.
 * @param access - What the session may reach, from {@link settingsAccess}.
 * @returns True when the navigation lists it.
 */
export function canSeeSettingsPage(page: SettingsPageId, access: SettingsAccess): boolean {
  switch (page) {
    case "account":
    case "devices":
      return true;
    case "notifications":
      return access.ownAccount;
    case "linked":
      return access.ownAccount || access.sharesBranch;
    case "patrons":
    case "rules":
    case "look":
    case "channels":
    // An Administrator reaches Signing in for the mail to patrons alone.
    case "signin":
    case "messages":
      return access.managesPatrons;
    case "branches":
      return access.hasNodes || access.ownsLibrary || access.sharesBranch;
    case "getting":
    case "files":
    case "plugins":
    case "server":
    case "reports":
      return access.operator;
  }
}

/**
 * The navigation for a session: the groups with at least one page it sees.
 *
 * @param access - What the session may reach.
 * @returns The groups, each with the visible pages only.
 */
export function visibleSettingsGroups(access: SettingsAccess): SettingsPageGroup[] {
  return SETTINGS_GROUPS.map((group) => ({
    ...group,
    pages: group.pages.filter((page) => canSeeSettingsPage(page.id, access)),
  })).filter((group) => group.pages.length > 0);
}

/** One setting the search box can find. */
export interface FindableSetting {
  /** Its name, as the page shows it. */
  label: string;
  /** The page it is on. */
  page: SettingsPageId;
  /** The row to open and scroll to, when the page has it as a row. */
  row?: string;
  /** Other words people look for it by. */
  words: string;
  /** Hides it from sessions that see the page but not this part of it. */
  needs?: keyof SettingsAccess;
}

/** Every setting the search box knows, in the order of the pages. */
export const FINDABLE_SETTINGS: readonly FindableSetting[] = [
  { label: "Name", page: "account", row: "name", words: "display profile", needs: "ownAccount" },
  { label: "Email", page: "account", row: "email", words: "address verify", needs: "ownAccount" },
  {
    label: "What other patrons see",
    page: "account",
    words: "share hide my place progress privacy",
    needs: "ownAccount",
  },
  {
    label: "What suggestions led to",
    page: "account",
    words: "tracking visits opens email privacy recommendations taste",
    needs: "ownAccount",
  },
  {
    label: "Password",
    page: "account",
    row: "password",
    words: "change secret",
    needs: "ownAccount",
  },
  {
    label: "Passkeys",
    page: "account",
    row: "passkeys",
    words: "security key fingerprint face webauthn",
    needs: "ownAccount",
  },
  {
    label: "Authenticator app",
    page: "account",
    row: "authenticator",
    words: "totp 2fa mfa second factor code",
    needs: "ownAccount",
  },
  {
    label: "Recovery codes",
    page: "account",
    row: "recovery-codes",
    words: "backup lost second factor",
    needs: "ownAccount",
  },
  {
    label: "Operator access",
    page: "account",
    row: "operator-access",
    words: "elevate elevation admin sudo",
    needs: "ownsLibrary",
  },
  {
    label: "Delete my account",
    page: "account",
    row: "delete",
    words: "remove close",
    needs: "ownAccount",
  },
  { label: "Signed in", page: "devices", words: "sessions sign out log out revoke" },
  {
    label: "Player apps",
    page: "devices",
    row: "player-app",
    words: "audiobookshelf phone password",
    needs: "ownAccount",
  },
  {
    label: "Connected services",
    page: "devices",
    words: "plugin chat bot linked account changed",
    needs: "ownAccount",
  },
  {
    label: "Notifications on this device",
    page: "devices",
    words: "alerts browser system",
    needs: "ownAccount",
  },
  {
    label: "Add a place for your notifications",
    page: "notifications",
    row: "add-address",
    words: "discord webhook email address send own",
  },
  {
    label: "What is sent to you",
    page: "notifications",
    words: "new books alerts choose discord email",
  },
  {
    label: "Linked to your account",
    page: "linked",
    words: "sync progress library",
    needs: "ownAccount",
  },
  {
    label: "Library cards",
    page: "linked",
    words: "clerk sign in another library",
    needs: "sharesBranch",
  },
  {
    label: "List my books to joined libraries",
    page: "linked",
    words: "sharing catalog",
    needs: "ownAccount",
  },
  { label: "Add a patron", page: "patrons", row: "add-patron", words: "user invite create member" },
  { label: "What members can do", page: "rules", words: "download upload prices default controls" },
  {
    label: "What administrators can do",
    page: "rules",
    words: "manage switches default",
    needs: "ownsLibrary",
  },
  { label: "Between patrons", page: "rules", words: "share show place in a book privacy" },
  { label: "What members see", page: "rules", words: "scope explicit hide only show rules" },
  { label: "Collections", page: "rules", words: "folders groups kids" },
  {
    label: "Ask for a passkey or authenticator",
    page: "signin",
    words: "require second factor mfa 2fa policy",
    needs: "ownsLibrary",
  },
  {
    label: "Lost second factor",
    page: "signin",
    row: "lost-second-factor",
    words: "recovery wait days",
    needs: "ownsLibrary",
  },
  {
    label: "Sign in with another account",
    page: "signin",
    words: "sso google github apple discord oidc provider",
    needs: "ownsLibrary",
  },
  {
    label: "Apps that sign in with Bookclerk",
    page: "signin",
    words: "oidc client identity provider issuer",
    needs: "ownsLibrary",
  },
  {
    label: "This library's public address",
    page: "signin",
    row: "public-address",
    words: "origin url https domain",
    needs: "ownsLibrary",
  },
  {
    label: "Mail to patrons",
    page: "signin",
    words: "email notifier invitations smtp",
  },
  {
    label: "What suggestions led to",
    page: "messages",
    words: "campaign report totals visits opens utm email recommendations tracking",
  },
  { label: "Acquire new books", page: "getting", words: "auto acquire download automatic" },
  { label: "Replace a book with a better file", page: "getting", words: "upgrade quality limit" },
  { label: "File format", page: "files", words: "output m4b mp3 opus" },
  { label: "Names of folders and files", page: "files", words: "output profile audiobookshelf" },
  {
    label: "Name files myself",
    page: "files",
    row: "name-it-myself",
    words: "output template folder",
  },
  { label: "Saved with each book", page: "files", words: "cover pdf cue chapters json metadata" },
  { label: "Audio quality", page: "files", words: "widevine xhe aac opus flac codec" },
  {
    label: "The library's look",
    page: "look",
    words: "theme appearance colours colors fonts logo brand email",
  },
  {
    label: "Add a channel",
    page: "channels",
    row: "add-channel",
    words: "discord webhook slack email notifications post",
  },
  {
    label: "What goes where",
    page: "channels",
    words: "route notifications new books failed job alerts discord",
  },
  {
    label: "What patrons may have sent",
    page: "channels",
    words: "offer notifications role webhook discord email",
  },
  {
    label: "Joined libraries",
    page: "branches",
    words: "branch of consent share join leave",
    needs: "sharesBranch",
  },
  { label: "Let new branches join", page: "branches", words: "enrollment", needs: "ownsLibrary" },
  { label: "Branch limits and labels", page: "branches", words: "node budget cpu memory drain" },
  { label: "Plugins", page: "plugins", words: "store storage permission consent placement" },
  { label: "Who can open Bookclerk", page: "server", words: "listen daemon network localhost" },
  { label: "Port", page: "server", row: "port", words: "listen daemon address" },
  {
    label: "Exact addresses",
    page: "server",
    row: "listen-addresses",
    words: "listen daemon bind interface",
  },
  { label: "Operator sign-in", page: "server", words: "auth token require" },
  { label: "Keep plugins isolated", page: "server", words: "jail confinement sandbox media audio" },
  {
    label: "Memory for each plugin",
    page: "server",
    row: "plugin-memory",
    words: "limit jail ram",
  },
  {
    label: "Processor for each plugin",
    page: "server",
    row: "plugin-processor",
    words: "limit jail cpu cores",
  },
  {
    label: "Processes for each plugin",
    page: "server",
    row: "plugin-processes",
    words: "limit jail threads",
  },
  { label: "Problem reports", page: "reports", words: "diagnostics usage share crash" },
];

/** The most results the search box lists. */
const MAX_FOUND = 12;

/**
 * The settings whose name or other words hold every word typed.
 *
 * @param query - What was typed.
 * @param access - What the session may reach; settings outside it are left out.
 * @returns Matches, those named by the first word before the others.
 */
export function findSettings(query: string, access: SettingsAccess): FindableSetting[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [];
  const matches = FINDABLE_SETTINGS.filter((setting) => {
    if (!canSeeSettingsPage(setting.page, access)) return false;
    if (setting.needs && !access[setting.needs]) return false;
    const text = `${setting.label} ${setting.words} ${settingsPageInfo(setting.page).label}`;
    return words.every((word) => text.toLowerCase().includes(word));
  });
  const named = (setting: FindableSetting) => setting.label.toLowerCase().includes(words[0]!);
  return [...matches.filter(named), ...matches.filter((s) => !named(s))].slice(0, MAX_FOUND);
}

/**
 * Whole minutes until a time, rounded up, so a countdown never reads 0
 * while time is left.
 *
 * @param until - RFC 3339 time.
 * @param now - The current time in milliseconds since the epoch.
 * @returns The minutes, or `null` when the time is unreadable or past.
 */
export function minutesUntil(until: string | null | undefined, now: number): number | null {
  if (!until) return null;
  const left = new Date(until).getTime() - now;
  return Number.isFinite(left) && left > 0 ? Math.ceil(left / 60_000) : null;
}
