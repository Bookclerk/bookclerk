import { useCallback, useEffect, useRef, useState } from "react";
import { isApiError } from "@/lib/api";
import { useLoad, useNewestRead } from "@/lib/hooks";

/** A read of the Stats page: its latest answer, and why the last try failed. */
export interface StatsRead<T> {
  /** The latest answer; it stays while another is read. */
  answer: T | null;
  /** When it was read, in milliseconds; 0 before the first. */
  readAt: number;
  /** Why the last read failed; `null` after one that did not. */
  error: string | null;
  /** Reads again. */
  reload: () => Promise<void>;
}

/**
 * Reads a part of the Stats page as it shows, and again whenever `read`
 * changes identity. An ended session signs the viewer out instead of leaving
 * the last answer on the screen.
 *
 * @param read - Fetches the answer (a `useCallback` over the period).
 * @param onLogout - Shows the sign-in page.
 * @returns The read.
 */
export function useStatsRead<T>(read: () => Promise<T>, onLogout: () => void): StatsRead<T> {
  const logout = useRef(onLogout);
  useEffect(() => {
    logout.current = onLogout;
  }, [onLogout]);
  const [answer, setAnswer] = useState<T | null>(null);
  const [readAt, setReadAt] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const startRead = useNewestRead();
  const reload = useCallback(async () => {
    const isNewest = startRead();
    try {
      const next = await read();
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
  }, [read, startRead]);
  useLoad(reload);
  return { answer, readAt, error, reload };
}
