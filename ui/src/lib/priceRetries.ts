/**
 * When a page asks again for prices some store had not answered yet.
 *
 * @module
 */

/**
 * The waits before asking again, in milliseconds. The server keeps what the
 * other stores said and lets a slow one go on, so each round asks only for the
 * stores still missing: the first ones come soon, for a store that was a
 * moment late, and the last after
 * the pause a store that asked to slow down usually gets.
 */
export const PRICE_RETRY_DELAYS_MS: readonly number[] = [2_000, 5_000, 10_000, 20_000];
