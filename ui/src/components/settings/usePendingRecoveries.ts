import { useCallback, useEffect, useRef, useState } from "react";
import { listRecoveries, type PendingRecovery } from "@/lib/api";
import { useLiveRefresh } from "@/lib/live";

/** How often the pending list is read again while Settings is open, in ms. */
const RECOVERY_POLL_MS = 30_000;

/** The recoveries waiting for an answer. */
export interface Recoveries {
  /** Each pending recovery the session may see. */
  pending: PendingRecovery[];
  /** Reads them again. */
  reload: () => void;
}

/**
 * The patrons asking to come back without a second factor.
 *
 * @param enabled - Whether the session manages patrons; nothing is read
 *   otherwise.
 * @returns The list, kept current.
 */
export function usePendingRecoveries(enabled: boolean): Recoveries {
  const [pending, setPending] = useState<PendingRecovery[]>([]);
  // Counts the reads started, so an older read that answers last cannot
  // bring back a recovery a newer read no longer lists.
  const latestRead = useRef(0);

  const reload = useCallback(() => {
    const read = ++latestRead.current;
    if (!enabled) return;
    void listRecoveries()
      .then((list) => {
        if (read === latestRead.current) setPending(list);
      })
      .catch(() => {
        /* Keep the last list; nothing shows while none loaded. */
      });
  }, [enabled]);

  useEffect(() => {
    reload();
  }, [reload]);
  // A recovery starts from a reset link, which sends no live event, so the
  // list is read again on a timer too; a failed first read retries there.
  useLiveRefresh(["users"], reload, {
    pollMs: RECOVERY_POLL_MS,
    openPollMs: RECOVERY_POLL_MS,
  });

  return { pending: enabled ? pending : [], reload };
}
