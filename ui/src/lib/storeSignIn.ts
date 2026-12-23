import type { PortalConnection } from "@/lib/api";

/** What a sign-in is followed by: the part of a connection that names it. */
export type SignInConnection = Pick<
  PortalConnection,
  "source" | "plugin_key" | "account_id" | "connection_status"
>;

/** A read of a patron's connections, as far as a sign-in is followed by it. */
export interface StoreSignInRead {
  /** The patron's connections. */
  connections: readonly SignInConnection[];
  /** The stores the patron has a browser sign-in open for. */
  signing_in: readonly string[];
}

/** A browser sign-in the Accounts page started in another tab. */
export interface StoreSignIn {
  /** The store's id. */
  sourceId: string;
  /** The store's name, for messages. */
  name: string;
  /** The store's active connections when the sign-in started, by {@link connectionKey}. */
  before: ReadonlySet<string>;
  /** Connections reads numbered up to this started before the sign-in did. */
  startedAt: number;
}

/**
 * Names one connection: its plugin and its store account.
 *
 * @param connection - The connection.
 * @returns A key unique among a patron's connections.
 */
export function connectionKey(
  connection: Pick<PortalConnection, "plugin_key" | "account_id">,
): string {
  return JSON.stringify([connection.plugin_key, connection.account_id]);
}

/**
 * The active connections of one store.
 *
 * @param connections - The patron's connections.
 * @param sourceId - The store's id.
 * @returns Their keys.
 */
export function activeConnections(
  connections: readonly SignInConnection[],
  sourceId: string,
): Set<string> {
  return new Set(
    connections
      .filter((c) => c.source === sourceId && c.connection_status === "active")
      .map(connectionKey),
  );
}

/**
 * What the page says once a store account is connected.
 *
 * @param name - The store's name.
 * @returns The message.
 */
export function connectedLine(name: string): string {
  return `${name} is connected. Bookclerk is looking for its books now; they appear in Library as it finds them.`;
}

/**
 * Whether a sign-in in another tab has ended, and what to say about it.
 *
 * The library lists the stores a patron has a sign-in open for; one that is
 * gone from the list has ended, and an account it connected is listed by then.
 * A new account ends it either way: it may have been connected in the tab of an
 * earlier try.
 *
 * @param signIn - The sign-in the page started.
 * @param read - A connections read.
 * @param readSeq - The read's number; a read from before the sign-in says nothing about it.
 * @returns The message once it ended, or `null` while it is open.
 */
export function signInEnded(
  signIn: StoreSignIn,
  read: StoreSignInRead,
  readSeq: number,
): string | null {
  if (readSeq <= signIn.startedAt) return null;
  const now = activeConnections(read.connections, signIn.sourceId);
  if ([...now].some((key) => !signIn.before.has(key))) {
    return connectedLine(signIn.name);
  }
  if (read.signing_in.includes(signIn.sourceId)) return null;
  // Signing in again to an account that was already connected ends here too,
  // and so does a sign-in that failed or ran out of time.
  return now.size > 0
    ? `The ${signIn.name} sign-in has ended. No new account was added; if you meant to add one, choose Connect again.`
    : `The ${signIn.name} sign-in ended without connecting an account. Choose Connect to try again.`;
}
