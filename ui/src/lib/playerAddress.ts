/**
 * The full player's address: `?player=<list>` on whatever page it covers,
 * so Back closes it, a reload opens it again and each of its lists can be
 * linked to.
 *
 * @module
 */
import { useSyncExternalStore } from "react";

/** The lists beside the controls, in the order of their tabs. */
export const PLAYER_LISTS = ["chapters", "up-next", "patrons", "bookmarks", "history"] as const;

/** One of {@link PLAYER_LISTS}. */
export type PlayerList = (typeof PLAYER_LISTS)[number];

/** What the full player shows. */
export interface PlayerView {
  /** The list picked. */
  list: PlayerList;
  /** Whether a list was asked for by name, which a small screen opens over the controls. */
  listOpen: boolean;
}

/** The query parameter. */
const PARAM = "player";

/** The parameter's value with no list asked for. */
const NO_LIST = "open";

/** Marks a history entry this module pushed: Back leaves it for the page below. */
const PUSHED = "bookclerkPlayer";

/**
 * Reads the full player from a query string.
 *
 * @param search - `location.search`.
 * @returns What it shows; `null` when it is closed.
 */
export function playerViewFrom(search: string): PlayerView | null {
  const value = new URLSearchParams(search).get(PARAM);
  if (value === null) return null;
  const list = PLAYER_LISTS.find((name) => name === value);
  return { list: list ?? "chapters", listOpen: list !== undefined };
}

/**
 * A query string with the full player in it, or taken out.
 *
 * @param search - `location.search`.
 * @param view - What it shows; `null` closes it.
 * @returns The new query string, with its `?`, or empty.
 */
export function withPlayerView(search: string, view: PlayerView | null): string {
  const params = new URLSearchParams(search);
  if (view) params.set(PARAM, view.listOpen ? view.list : NO_LIST);
  else params.delete(PARAM);
  const text = params.toString();
  return text ? `?${text}` : "";
}

/** What is shown now; read from the address on first use. */
let current: PlayerView | null | undefined;

/** Who is told when it changes. */
const listeners = new Set<() => void>();

/**
 * Shows or closes the full player for everyone listening.
 *
 * @param view - What it shows now.
 */
function show(view: PlayerView | null): void {
  current = view;
  for (const listener of listeners) listener();
}

/**
 * Writes a view into the address.
 *
 * @param view - What the full player shows; `null` when closed.
 * @param how - A new history entry, or the current one changed.
 */
function write(view: PlayerView | null, how: "push" | "replace"): void {
  const { pathname, search, hash } = window.location;
  const url = `${pathname}${withPlayerView(search, view)}${hash}`;
  const kept = (window.history.state ?? {}) as Record<string, unknown>;
  if (how === "push") window.history.pushState({ ...kept, [PUSHED]: true }, "", url);
  else window.history.replaceState(kept, "", url);
}

/**
 * Opens the full player, or another of its lists.
 *
 * @param list - The list to show; left out, the controls alone where the
 *   screen has no room for both.
 */
export function openPlayer(list?: PlayerList): void {
  const open = playerView();
  const view = { list: list ?? open?.list ?? "chapters", listOpen: list !== undefined };
  // One entry for the player, however many lists are looked at.
  write(view, open ? "replace" : "push");
  show(view);
}

/** Closes the full player and gives the page below its address back. */
export function closePlayer(): void {
  if (!playerView()) return;
  const state = window.history.state as Record<string, unknown> | null;
  const { search } = window.location;
  const onItsEntry = state?.[PUSHED] === true && playerViewFrom(search) !== null;
  show(null);
  if (onItsEntry) window.history.back();
  else write(null, "replace");
}

/**
 * Closes the full player on the way to another page: the entry stays and
 * loses the player, and the caller pushes the page's own.
 */
export function leavePlayer(): void {
  if (!playerView()) return;
  write(null, "replace");
  show(null);
}

/**
 * What the full player shows.
 *
 * @returns The view; `null` while it is closed.
 */
export function playerView(): PlayerView | null {
  if (current === undefined) current = playerViewFrom(window.location.search);
  return current;
}

/**
 * Listens for the full player opening, closing and changing list, by the
 * page or by Back and Forward.
 *
 * @param listener - Called after each change.
 * @returns Stops listening.
 */
function subscribe(listener: () => void): () => void {
  if (listeners.size === 0) window.addEventListener("popstate", onPopState);
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("popstate", onPopState);
  };
}

/** Follows Back and Forward. */
function onPopState(): void {
  show(playerViewFrom(window.location.search));
}

/**
 * What the full player shows, re-rendering the caller when it changes.
 *
 * @returns The view; `null` while it is closed.
 */
export function usePlayerView(): PlayerView | null {
  return useSyncExternalStore(subscribe, playerView);
}
