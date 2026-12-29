/**
 * Connected services: outside accounts linked to the signed-in patron for a
 * plugin (a chat bot's user, say), and what plugins lately changed for them.
 * Also link codes, which a person reads here and types where the plugin
 * serves them: a patron's links their account, the library's connects
 * something for everyone.
 *
 * The routes are under `/api/me/connected-services`, and the library's codes
 * under `/api/plugins/link-codes`. A plugin hands its
 * user a one-time address; the token follows `#`, so only this app reads it.
 */
import { request } from "@/lib/join";

/** An outside account linked to the patron. */
export interface ConnectedAccount {
  /** Key of the plugin that uses the link. */
  plugin_key: string;
  /** The plugin's name. */
  plugin_name: string;
  /** The outside account's own id. */
  external_id: string;
  /** How the plugin named the outside account. */
  label: string;
  /** When the patron confirmed the link (RFC 3339). */
  linked_at: string;
}

/** What a plugin did for the patron. */
export type PluginChangeKind =
  | "add_wish"
  | "remove_wish"
  | "add_follow"
  | "remove_follow"
  | "set_position"
  | "set_finished"
  | "set_reading_status"
  | "set_rating"
  | "remove_rating"
  | "set_review"
  | "remove_review";

/** One change a plugin made for the patron, counting repeats. */
export interface PluginChange {
  /** Key of the plugin. */
  plugin_key: string;
  /** The plugin's name. */
  plugin_name: string;
  /** What it did. */
  kind: PluginChangeKind;
  /** The book, series or person it did it to, as named then. */
  title: string;
  /** How often it did so. */
  changes: number;
  /** When it last did (RFC 3339). */
  changed_at: string;
}

/** A plugin that takes link codes now. */
export interface LinkCodeOffer {
  /** Key of the plugin. */
  plugin_key: string;
  /** The plugin's name. */
  plugin_name: string;
  /** What a code connects, such as `Discord`. */
  name: string;
  /** Where to type the code, in the plugin's words. */
  hint: string;
}

/** A link code just made. */
export interface LinkCode {
  /** The code, as `XXXX-XXXX`. Whoever types it first uses it. */
  code: string;
  /** When it stops working (RFC 3339). */
  expires_at: string;
}

/** The patron's links and recent plugin changes. */
export interface ConnectedServices {
  /** Plugins the patron can link an account for by a code. */
  offers: LinkCodeOffer[];
  /** Linked outside accounts, newest first. */
  accounts: ConnectedAccount[];
  /** Recent changes, newest first. */
  changes: PluginChange[];
}

/** What a link address asks the patron to confirm. */
export interface PendingLink {
  /** Key of the plugin that asks. */
  plugin_key: string;
  /** The plugin's name. */
  plugin_name: string;
  /** How the plugin names the outside account. */
  label: string;
  /** The signed-in patron the account would be linked to. */
  display_name?: string | null;
}

/** What each kind of change is called before the title it names. */
const CHANGE_WORDS: Record<PluginChangeKind, string> = {
  add_wish: "Added to your wishlist:",
  remove_wish: "Removed from your wishlist:",
  add_follow: "Followed:",
  remove_follow: "Unfollowed:",
  set_position: "Moved your place in:",
  set_finished: "Changed whether you finished:",
  set_reading_status: "Changed the reading status of:",
  set_rating: "Rated:",
  remove_rating: "Removed your rating of:",
  set_review: "Reviewed:",
  remove_review: "Removed your review of:",
};

/**
 * A change in words, such as "Added to your wishlist: Leviathan Wakes".
 *
 * @param change - One change.
 * @returns The line to show.
 */
export function changeLine(change: PluginChange): string {
  const line = `${CHANGE_WORDS[change.kind]} ${change.title}`;
  return change.changes > 1 ? `${line} (${change.changes} times)` : line;
}

/**
 * The token of a link address.
 *
 * @param hash - The page's `location.hash`.
 * @returns What follows `#`, or `null` when nothing does.
 */
export function linkToken(hash: string): string | null {
  const token = hash.replace(/^#/, "");
  return token === "" ? null : token;
}

/**
 * Reads the patron's links and recent plugin changes.
 *
 * @returns Both lists.
 */
export function fetchConnectedServices(): Promise<ConnectedServices> {
  return request("/api/me/connected-services");
}

/**
 * Reads what a link address asks for, without confirming it.
 *
 * @param token - The address's token.
 * @returns The plugin, the outside account and the signed-in patron.
 */
export function fetchPendingLink(token: string): Promise<PendingLink> {
  return request("/api/me/connected-services/pending", { method: "POST", body: { token } });
}

/**
 * Links the address's outside account to the signed-in patron.
 *
 * @param token - The address's token, which works once.
 * @returns Nothing, once the account is linked.
 */
export function confirmLink(token: string): Promise<void> {
  return request("/api/me/connected-services/confirm", { method: "POST", body: { token } });
}

/**
 * Removes a link: the plugin no longer knows the outside account as the
 * patron.
 *
 * @param account - The linked account.
 * @returns Nothing, once the link is gone.
 */
export function removeConnectedAccount(account: ConnectedAccount): Promise<void> {
  return request("/api/me/connected-services/remove", {
    method: "POST",
    body: { plugin_key: account.plugin_key, external_id: account.external_id },
  });
}

/**
 * Makes a code that links an account elsewhere to the patron. It works once,
 * for ten minutes, and ends the last one for the same plugin.
 *
 * @param pluginKey - The plugin, as offered.
 * @returns The code to show.
 */
export function makeLinkCode(pluginKey: string): Promise<LinkCode> {
  return request("/api/me/connected-services/code", {
    method: "POST",
    body: { plugin_key: pluginKey },
  });
}

/**
 * Lists the plugins that take a code from the library itself. For an
 * operator or an Administrator.
 *
 * @returns The plugins, by their keys.
 */
export async function fetchLibraryLinkCodes(): Promise<LinkCodeOffer[]> {
  const body = await request<{ offers: LinkCodeOffer[] }>("/api/plugins/link-codes");
  return body.offers;
}

/**
 * Makes the library's code for a plugin, as {@link makeLinkCode} does a
 * patron's.
 *
 * @param pluginKey - The plugin, as offered.
 * @returns The code to show.
 */
export function makeLibraryLinkCode(pluginKey: string): Promise<LinkCode> {
  return request("/api/plugins/link-codes", { method: "POST", body: { plugin_key: pluginKey } });
}

/**
 * The account a plugin has linked since the list was last read: a new one,
 * or one linked again.
 *
 * @param before - The accounts as they were.
 * @param after - The accounts now.
 * @param pluginKey - The plugin whose code the patron was shown.
 * @returns The account, or `undefined` while there is none.
 */
export function newlyLinked(
  before: ConnectedAccount[],
  after: ConnectedAccount[],
  pluginKey: string,
): ConnectedAccount | undefined {
  return after.find(
    (account) =>
      account.plugin_key === pluginKey &&
      !before.some(
        (other) =>
          other.plugin_key === pluginKey &&
          other.external_id === account.external_id &&
          other.linked_at === account.linked_at,
      ),
  );
}

/**
 * The accounts to compare the next read with, after the row of one plugin
 * looked. Another plugin's code may be open too, and its new account is still
 * to be told by its own row, so what is known of the others stays.
 *
 * @param before - The accounts known until now.
 * @param after - The accounts as just read.
 * @param pluginKey - The plugin whose row looked.
 * @returns The accounts known from now on.
 */
export function nowKnown(
  before: ConnectedAccount[],
  after: ConnectedAccount[],
  pluginKey: string,
): ConnectedAccount[] {
  return [
    ...before.filter((account) => account.plugin_key !== pluginKey),
    ...after.filter((account) => account.plugin_key === pluginKey),
  ];
}
