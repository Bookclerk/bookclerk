/**
 * Matching the viewer's own wishes to shared request-queue entries.
 *
 * @module
 */
import type { GlobalQueueEntry, TitleRequest } from "@/lib/api";
import { sameRecording } from "@/lib/recording";

/**
 * The viewer's own open wish behind a queue entry.
 *
 * A wish is behind an entry when it is for the entry's library work (or,
 * with no work to compare, has the entry's key) and either names the
 * entry's kind of recording or names none and joined the entry. The server
 * puts a wish for any recording into its work's one entry for a single
 * kind of recording, so such a wish is behind a tracked entry only while
 * the queue holds no other entry for that work. A wish for the dramatised
 * recording is never behind the narrated entry.
 *
 * @param mine - The viewer's wishes.
 * @param entry - A request-queue entry.
 * @param queue - The whole queue the entry is from, to tell whether it is
 *   its work's only entry; omit when it is.
 * @returns The matching wish, or `undefined` when the viewer has none.
 */
export function myWishFor(
  mine: readonly TitleRequest[],
  entry: GlobalQueueEntry,
  queue: readonly GlobalQueueEntry[] = [entry],
): TitleRequest | undefined {
  const workId = entry.work_id?.trim();
  const sole = !workId || queue.every((e) => e === entry || e.work_id?.trim() !== workId);
  const fits = (r: TitleRequest) =>
    sameRecording(r.recording, entry.recording) || (!r.recording && sole);
  const exact = (r: TitleRequest) => sameRecording(r.recording, entry.recording);
  const byWork = (r: TitleRequest) => !!workId && r.work_id === workId;
  const byKey = (r: TitleRequest) => !!r.work_key && r.work_key === entry.work_key;
  return (
    mine.find((r) => byWork(r) && exact(r)) ??
    mine.find((r) => byWork(r) && fits(r)) ??
    mine.find((r) => byKey(r) && fits(r))
  );
}
