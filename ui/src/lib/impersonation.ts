/**
 * Ends an impersonation just before the operator session behind it runs out.
 *
 * Once that session has ended, nobody is signed in to the browser any more.
 * Stopping a moment earlier signs an Owner back in as themselves, and lets a
 * book playing as the other person be closed while they still have a session.
 *
 * @module
 */

/** How long before the end the impersonation is stopped, in milliseconds. */
export const STOP_BEFORE_END_MS = 10_000;

/** How often the clock is read, in milliseconds. */
const TICK_MS = 1_000;

/**
 * Watches the wall clock for the end of an impersonation. A single timer
 * would be late after the computer slept, because timers stand still then.
 *
 * @param expiresInSecs - Seconds left, as the library just answered.
 * @param onEnding - Called once, {@link STOP_BEFORE_END_MS} before the end or
 *   as soon as the page runs again after it.
 * @returns Whether the time has run out, and a way to stop watching.
 */
export function watchImpersonation(
  expiresInSecs: number,
  onEnding: () => void,
): { over: () => boolean; stop: () => void } {
  const end = Date.now() + expiresInSecs * 1000;
  const timer = setInterval(() => {
    if (Date.now() < end - STOP_BEFORE_END_MS) return;
    clearInterval(timer);
    onEnding();
  }, TICK_MS);
  return { over: () => Date.now() >= end, stop: () => clearInterval(timer) };
}

/**
 * Says on the sign-in page why nobody is signed in any more.
 *
 * @param who - The person who was being impersonated.
 * @returns The sentence to show.
 */
export function impersonationOverNotice(who: {
  user_id: number;
  display_name: string | null;
}): string {
  const name = who.display_name?.trim() || `user #${who.user_id}`;
  return `Your operator access ran out while you were impersonating ${name}. Sign in again to continue.`;
}

/**
 * Runs `work` in one tab at a time. Every tab stops the impersonation at
 * about the same moment, and two stops at once would each sign the Owner in,
 * leaving a session that no browser holds.
 *
 * @param work - What to run.
 * @returns What `work` resolved with.
 */
export async function oneTabAtATime<T>(work: () => Promise<T>): Promise<T> {
  // Browsers offer locks only over HTTPS and on this computer.
  const locks = (navigator as { locks?: LockManager }).locks;
  if (!locks) return work();
  return locks.request("bookclerk.impersonation-end", work);
}
