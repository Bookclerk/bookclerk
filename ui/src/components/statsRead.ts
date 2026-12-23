import { useCallback, useState } from "react";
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
 * changes identity.
 *
 * @param read - Fetches the answer (a `useCallback` over the period).
 * @returns The read.
 */
export function useStatsRead<T>(read: () => Promise<T>): StatsRead<T> {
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
      if (isNewest()) setError(err instanceof Error ? err.message : "Could not load the stats");
    }
  }, [read, startRead]);
  useLoad(reload);
  return { answer, readAt, error, reload };
}
