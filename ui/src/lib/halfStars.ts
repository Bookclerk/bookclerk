/**
 * Half-star ratings as the work state editor sets them: Bookclerk keeps a
 * patron's ratings in half stars from 0.5 to 5, and a store with another
 * scale gets them rounded at sync time.
 *
 * @module
 */

/**
 * A stored rating rounded to the nearest half star, or 0 when unrated.
 *
 * @param value - The stored rating in stars, or null.
 * @returns The rating in stars, a multiple of 0.5 from 0 to 5.
 */
export function halfStars(value: number | null | undefined): number {
  if (value == null || !Number.isFinite(value) || value < 0.25) return 0;
  return Math.min(5, Math.round(value * 2) / 2);
}

/**
 * The rating after a click on star `n`: a click on an unlit or partly lit
 * star sets `n` whole stars, a click on the last whole star makes it a
 * half star, and a click on that half star clears the rating.
 *
 * @param current - The rating now, in stars (0 when unrated).
 * @param n - The star clicked, 1 to 5.
 * @returns The new rating in stars, or null to clear it.
 */
export function nextRating(current: number, n: number): number | null {
  if (current === n) return n - 0.5;
  if (current === n - 0.5) return null;
  return n;
}

/**
 * How full star `n` is drawn for a rating.
 *
 * @param current - The rating, in stars.
 * @param n - The star, 1 to 5.
 * @returns `"full"`, `"half"` or `"empty"`.
 */
export function starFill(current: number, n: number): "full" | "half" | "empty" {
  if (current >= n) return "full";
  if (current === n - 0.5) return "half";
  return "empty";
}
