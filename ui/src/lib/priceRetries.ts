/**
 * When a page asks again for prices some store had not answered yet.
 *
 * @module
 */

/**
 * The waits before asking again, in milliseconds. The server keeps what the
 * other stores said, so each round asks only the stores still missing: the
 * first comes soon, for a store that was a moment late, and the last after
 * the pause a store that asked to slow down usually gets.
 */
export const PRICE_RETRY_DELAYS_MS: readonly number[] = [4_000, 10_000, 20_000];
