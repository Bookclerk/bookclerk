/**
 * What the Accounts page says about a store account.
 *
 * @module
 */
import type { PortalConnection, PortalScan } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { shortTime } from "@/lib/pace";

/**
 * When an account was last read and how many books came from it.
 *
 * @param scan - The account's checks.
 * @param now - The current time (today's date decides the format).
 * @returns For example "Checked today at 15:02, 9 books".
 */
export function accountCheckedLine(scan: PortalScan, now: Date = new Date()): string {
  const books = `${scan.title_count} ${scan.title_count === 1 ? "book" : "books"}`;
  if (!scan.checked_at) return `Not checked yet, ${books}`;
  const time = shortTime(scan.checked_at, now);
  const today = new Date(scan.checked_at).toDateString() === now.toDateString();
  return `Checked ${today ? `today at ${time}` : time}, ${books}`;
}

/**
 * Whether an account has lost its sign-in and waits to be connected again.
 *
 * @param connection - The account.
 * @returns True for a revoked account that is still linked.
 */
export function isSignedOut(connection: Pick<PortalConnection, "connection_status">): boolean {
  return connection.connection_status !== "active";
}

/**
 * A store's name for the head of an account's card.
 *
 * @param connection - The account.
 * @param stores - The stores deployed here, which know their own names.
 * @returns The store's own name, or the best known one when it isn't
 *   deployed here.
 */
export function accountStoreName(
  connection: Pick<PortalConnection, "source">,
  stores: readonly { id: string; name: string }[],
): string {
  const store = stores.find((candidate) => candidate.id === connection.source);
  return store?.name ?? storeLabel(connection.source);
}
