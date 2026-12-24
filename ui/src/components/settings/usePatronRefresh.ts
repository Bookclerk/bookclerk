import { useCallback, type Dispatch, type SetStateAction } from "react";
import { listUsers, type ListedUser } from "@/lib/api";
import { useLiveRefresh } from "@/lib/live";

/** How often presence is read again while a patron page is open, in ms. */
const PRESENCE_POLL_MS = 30_000;

/**
 * Keeps the patrons current while a page shows them: a change re-reads at
 * once, and since presence ages with time alone, a timer keeps running while
 * the live socket is up.
 *
 * @param setUsers - Stores the patrons.
 */
export function usePatronRefresh(setUsers: Dispatch<SetStateAction<ListedUser[]>>): void {
  const reload = useCallback(() => {
    void listUsers()
      .then(setUsers)
      .catch(() => {
        /* Keep the last answer when a read fails. */
      });
  }, [setUsers]);
  useLiveRefresh(["users"], reload, {
    pollMs: PRESENCE_POLL_MS,
    openPollMs: PRESENCE_POLL_MS,
  });
}
