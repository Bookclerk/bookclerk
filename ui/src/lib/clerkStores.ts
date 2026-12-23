/**
 * Store accounts of a library this install holds a card for: the SPA side
 * of connecting one from a clerk.
 *
 * A clerk runs no store itself, so the library signs in for its person:
 *
 * - `/api/config/clerk/stores` lists the library's stores and the person's
 *   accounts there;
 * - `/api/config/clerk/stores/sign-in` answers a page on the library that
 *   works once, to open in the system browser. In the desktop app that
 *   page's end has a link back to the app;
 * - `/api/config/clerk/stores/password` passes an email and password on,
 *   for a store that takes them.
 */

import { ApiError } from "@/lib/api";
import { isDesktopWindow } from "@/lib/desktop";
import { request } from "@/lib/join";
import type { StoreSignInRead } from "@/lib/storeSignIn";

/** One store the library can connect accounts of. */
export interface ClerkStore {
  /** The store's id. */
  id: string;
  /** The store's name. */
  name: string;
  /** Whether the person signs in in the browser, or with a password. */
  auth: "browser" | "password";
  /** Whether the person has a browser sign-in to it open now. */
  signing_in: boolean;
}

/** One store account of the person, on the library. */
export interface ClerkStoreAccount {
  /** The store's id. */
  store: string;
  /** The account's id at the store. */
  account_id: string;
  /** The account's label, when it has one. */
  label: string | null;
  /** Whether the library can use the account now. */
  active: boolean;
}

/** `GET /api/config/clerk/stores`. */
export interface ClerkStores {
  /** Whether the library's administrator lets the person connect accounts. */
  may_connect: boolean;
  /** The library's stores. */
  stores: ClerkStore[];
  /** The person's accounts on them. */
  accounts: ClerkStoreAccount[];
}

/**
 * Lists a library's stores and the person's accounts there.
 *
 * @param libraryId - The library id.
 * @returns The stores and accounts, read from the library now.
 */
export function fetchClerkStores(libraryId: string): Promise<ClerkStores> {
  return request(`/api/config/clerk/stores?library_id=${encodeURIComponent(libraryId)}`);
}

/**
 * Starts a browser sign-in to a store on the library.
 *
 * @param libraryId - The library id.
 * @param store - The store's id.
 * @returns The page to open in the system browser; it works once.
 */
export async function startClerkStoreSignIn(libraryId: string, store: string): Promise<string> {
  const page = await request<{ url: string }>("/api/config/clerk/stores/sign-in", {
    method: "POST",
    body: { library_id: libraryId, store, app: isDesktopWindow() },
  });
  return page.url;
}

/**
 * Connects an account of a store that takes an email and a password.
 *
 * @param libraryId - The library id.
 * @param store - The store's id.
 * @param credentials - The account's email and password at the store.
 */
export async function connectClerkStorePassword(
  libraryId: string,
  store: string,
  credentials: { email: string; password: string },
): Promise<void> {
  await request("/api/config/clerk/stores/password", {
    method: "POST",
    body: { library_id: libraryId, store, ...credentials },
  });
}

/**
 * A stores read in the form {@link signInEnded} compares.
 *
 * @param read - What the library listed.
 * @returns The accounts as connections, and the stores being signed in to.
 */
export function asSignInRead(read: ClerkStores): StoreSignInRead {
  return {
    connections: read.accounts.map((account) => ({
      source: account.store,
      plugin_key: account.store,
      account_id: account.account_id,
      connection_status: account.active ? "active" : "revoked",
    })),
    signing_in: read.stores.filter((store) => store.signing_in).map((store) => store.id),
  };
}

/**
 * What to tell the person when the library's stores could not be used.
 *
 * @param err - What the request threw.
 * @returns A sentence for the person.
 */
export function clerkStoresFailure(err: unknown): string {
  const code = err instanceof ApiError ? err.code : undefined;
  switch (code) {
    case "store_refused":
      return "The store did not accept this sign-in. Check the details and try again.";
    case "not_allowed":
      return "The library doesn't let you connect store accounts from here.";
    case "card_refused":
      return "The library no longer accepts this library card. Sign in to it again in Settings.";
    case "disconnected":
      return "The account was disconnected while the sign-in finished. Sign in again.";
    case "library_busy":
      return "The library is busy. Try again in a moment.";
    case "library_error":
      return "The library couldn't do that. It may need an update.";
    case "not_found":
      return "This computer no longer holds a library card for that library.";
    case "unreachable":
      return "The library couldn't be reached. Try again later.";
    default:
      return err instanceof Error && err.message ? err.message : "The library couldn't do that.";
  }
}
