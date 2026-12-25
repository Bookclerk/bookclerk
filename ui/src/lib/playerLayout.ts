/**
 * How much room the players have. Their controls, lists and dialogs stand
 * in different places on each kind of screen, so the choice is made here
 * once instead of in every class list.
 *
 * @module
 */
import { useSyncExternalStore } from "react";

/**
 * The kinds of screen:
 *
 * - `phone`: upright and narrow. The small player keeps play and stop; the
 *   lists open over the full player.
 * - `short`: a phone on its side. Panels stand at the right edge.
 * - `medium`: a tablet or a small window. The lists still open over the
 *   controls.
 * - `wide`: room for every tool, and the lists beside the controls.
 */
export type PlayerLayout = "phone" | "short" | "medium" | "wide";

/** The media query of each kind, asked in this order; `medium` is the rest. */
const QUERIES: readonly (readonly [PlayerLayout, string])[] = [
  ["short", "(max-height: 32.5rem) and (min-width: 30rem)"],
  ["phone", "(max-width: 39.99rem)"],
  ["wide", "(min-width: 60rem)"],
];

/**
 * The kind of screen this is.
 *
 * @param matches - Answers a media query.
 * @returns The kind.
 */
export function playerLayout(matches: (query: string) => boolean): PlayerLayout {
  return QUERIES.find(([, query]) => matches(query))?.[0] ?? "medium";
}

/**
 * The kind of screen now.
 *
 * @returns The kind; `wide` where there is no screen to ask.
 */
function layoutNow(): PlayerLayout {
  if (typeof window === "undefined" || !window.matchMedia) return "wide";
  return playerLayout((query) => window.matchMedia(query).matches);
}

/**
 * Listens for the window changing kind.
 *
 * @param listener - Called when it may have.
 * @returns Stops listening.
 */
function subscribe(listener: () => void): () => void {
  const lists = QUERIES.map(([, query]) => window.matchMedia(query));
  for (const list of lists) list.addEventListener("change", listener);
  return () => {
    for (const list of lists) list.removeEventListener("change", listener);
  };
}

/**
 * The kind of screen, re-rendering the caller when it changes.
 *
 * @returns The kind.
 */
export function usePlayerLayout(): PlayerLayout {
  return useSyncExternalStore(subscribe, layoutNow);
}
