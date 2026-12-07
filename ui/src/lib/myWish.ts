/**
 * Matching the viewer's own wishes to shared request-queue entries.
 *
 * @module
 */
import type { GlobalQueueEntry, TitleRequest } from "@/lib/api";
import { sameRecording } from "@/lib/recording";

/**
 * The viewer's own open wish behind a queue entry: the one for the entry's
 * library work in the entry's kind of recording, else the one with its key.
 * Wishes for one work in one recording share an entry even when their keys
 * differ, so the key alone can miss; a wish for the dramatised recording is
 * not behind the narrated entry.
 *
 * @param mine - The viewer's wishes.
 * @param entry - A request-queue entry.
 * @returns The matching wish, or `undefined` when the viewer has none.
 */
export function myWishFor(
  mine: readonly TitleRequest[],
  entry: GlobalQueueEntry,
): TitleRequest | undefined {
  const workId = entry.work_id?.trim();
  return (
    (workId
      ? mine.find((r) => r.work_id === workId && sameRecording(r.recording, entry.recording))
      : undefined) ?? mine.find((r) => r.work_key && r.work_key === entry.work_key)
  );
}
