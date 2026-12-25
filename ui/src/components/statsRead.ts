import { useCallback, useEffect, useState } from "react";
import { isApiError } from "@/lib/api";
import { useBookChanges } from "@/lib/bookNav";
import { useLatest, useLoadOn, useNewestRead } from "@/lib/hooks";

/** A read of the Stats page: its latest answer, and why the last try failed. */
export interface StatsRead<T> {
  /** The latest answer; it stays while another is read. */
  answer: T | null;
  /** When it was read, in milliseconds; 0 before the first. */
  readAt: number;
  /** Why the last read failed; `null` after one that did not. */
  error: string | null;
  /**
   * Reads again. It is the same function in every render and reads what the
   * page shows when it is called, so one kept by a save in progress does not
   * bring back the days shown before.
   */
  reload: () => Promise<void>;
}

/**
 * Reads a part of the Stats page as it shows, and again whenever `read`
 * changes identity, or a book page opened from here changed the library. An
 * ended session signs the viewer out instead of leaving
 * the last answer on the screen.
 *
 * @param read - Fetches the answer (a `useCallback` over the period).
 * @param onLogout - Shows the sign-in page.
 * @returns The read.
 */
export function useStatsRead<T>(read: () => Promise<T>, onLogout: () => void): StatsRead<T> {
  const logout = useLatest(onLogout);
  const latest = useLatest(read);
  const [answer, setAnswer] = useState<T | null>(null);
  const [readAt, setReadAt] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const startRead = useNewestRead();
  const reload = useCallback(async () => {
    const isNewest = startRead();
    try {
      const next = await latest.current();
      if (!isNewest()) return;
      setAnswer(next);
      setReadAt(Date.now());
      setError(null);
    } catch (err) {
      if (!isNewest()) return;
      if (isApiError(err) && err.status === 401) {
        logout.current();
        return;
      }
      setError(err instanceof Error ? err.message : "Could not load the stats");
    }
  }, [latest, logout, startRead]);
  useLoadOn(read, reload);
  useBookChanges((change) => {
    if (change === "library") void reload();
  });
  return { answer, readAt, error, reload };
}

/**
 * Reads again every so often, while the page is on screen.
 *
 * @param reload - The read's own `reload`.
 * @param every - How often, in milliseconds.
 */
export function useStatsRefresh(reload: () => Promise<void>, every: number): void {
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void reload();
    }, every);
    return () => window.clearInterval(timer);
  }, [reload, every]);
}
