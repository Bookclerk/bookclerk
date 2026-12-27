/**
 * Checks for the numbers the operator types in Settings.
 *
 * @module
 */

/**
 * What is wrong with a whole number.
 *
 * @param value - The number as typed.
 * @param min - The lowest accepted.
 * @param max - The highest accepted, when there is one.
 * @returns The problem, or `null` when it can be saved.
 */
export function wholeNumberProblem(value: string, min: number, max?: number): string | null {
  const trimmed = value.trim();
  const number = /^\d+$/.test(trimmed) ? Number(trimmed) : Number.NaN;
  if (Number.isSafeInteger(number) && number >= min && (max === undefined || number <= max)) {
    return null;
  }
  return max === undefined
    ? `Enter a whole number, ${min} or more.`
    : `Enter a whole number from ${min} to ${max}.`;
}
