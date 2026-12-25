/**
 * What an operator types to say where a plugin runs, and the labels of a
 * branch it can be kept to.
 *
 * @module
 */

/**
 * How many branches should run a plugin.
 *
 * @param text - A whole number, or `all` in any case.
 * @returns The number, `"all"`, or `null` when it is neither.
 */
export function parseReplicas(text: string): number | "all" | null {
  const trimmed = text.trim().toLowerCase();
  if (trimmed === "all") return "all";
  return /^\d{1,6}$/.test(trimmed) ? Number(trimmed) : null;
}

/**
 * Splits a line of labels or label rules at commas and spaces.
 *
 * @param text - Such as `nas, zone=eu  !slow`.
 * @returns Each one, trimmed, without empty ones.
 */
export function parseConstraints(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((part) => part.trim())
    .filter(Boolean);
}
