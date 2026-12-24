import { useEffect, useState } from "react";

/** How often a countdown of whole minutes looks at the clock again, in ms. */
export const CLOCK_MS = 15_000;

/**
 * The current time, read again on a timer.
 *
 * @param everyMs - How often to read it, in milliseconds.
 * @returns Milliseconds since the epoch.
 */
export function useNow(everyMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), everyMs);
    return () => window.clearInterval(timer);
  }, [everyMs]);
  return now;
}
