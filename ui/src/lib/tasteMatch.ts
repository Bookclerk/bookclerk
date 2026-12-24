/** A listener's place in a book, as far as a taste match needs it. */
export interface MatchProgress {
  /** Whether they have played any of it. */
  is_started: boolean;
  /** Whether they finished it. */
  is_finished: boolean;
}

/**
 * The choices of the "Match with your taste" filter: the lowest match that
 * passes, as the works list's `match` filter and the store search's
 * `min_match` name it, best first.
 */
export const TASTE_MATCH_FILTERS: readonly { value: string; label: string }[] = [
  { value: "80", label: "80% or better" },
  { value: "60", label: "60% or better" },
];

/**
 * The match to show for a book, or for a person's or series' books.
 *
 * A match says how much a book may please someone who has not heard it, so
 * there is none once they started it.
 *
 * @param match - The match the server gave, 0 to 100; nothing when it knows none.
 * @param progress - Where the listener is in the book, when they are in it.
 * @returns A whole percentage, or null for nothing to show.
 */
export function shownMatch(
  match: number | null | undefined,
  progress?: MatchProgress | null,
): number | null {
  if (typeof match !== "number" || !Number.isFinite(match)) return null;
  if (progress?.is_started || progress?.is_finished) return null;
  return Math.min(100, Math.max(0, Math.round(match)));
}
