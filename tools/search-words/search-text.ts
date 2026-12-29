// What of a typed search the model is asked about.

/**
 * Most characters of a search that count; the rest is cut. A search that
 * long finds the same books by its start.
 */
export const MAX_WORDS = 1600;

/**
 * The part of a search that counts.
 *
 * @param text - What was typed.
 * @returns It without space around it, cut at MAX_WORDS between characters.
 */
export function searchWords(text: string): string {
  // Cutting may leave half of a character outside the basic plane.
  return text
    .trim()
    .slice(0, MAX_WORDS)
    .replace(/[\uD800-\uDBFF]$/, "");
}
