/**
 * Matching the viewer's own wishes to shared request-queue entries.
 *
 * @module
 */
import type { GlobalQueueEntry, TitleRequest } from "@/lib/api";
import { sameRecording } from "@/lib/recording";

/** What {@link myWishFor} reads from a request-queue entry. */
export type QueueEntryIdentity = Pick<
  GlobalQueueEntry,
  "work_id" | "work_key" | "recording" | "own_track_only"
>;

/**
 * The viewer's own open wish behind a queue entry.
 *
 * A wish is behind an entry when it is for the entry's library work (or,
 * with no work to compare, has the entry's key) and either names the
 * entry's kind of recording or names none and joined the entry. A wish for
 * any recording joins its work's entry for a single kind of recording
 * unless the server marks that entry `own_track_only`, because the work is
 * wished in several recordings. A wish for the dramatised recording is
 * never behind the narrated entry.
 *
 * @param mine - The viewer's wishes.
 * @param entry - A request-queue entry.
 * @returns The matching wish, or `undefined` when the viewer has none.
 */
export function myWishFor(
  mine: readonly TitleRequest[],
  entry: QueueEntryIdentity,
): TitleRequest | undefined {
  const workId = entry.work_id?.trim();
  const fits = (r: TitleRequest) =>
    sameRecording(r.recording, entry.recording) || (!r.recording && !entry.own_track_only);
  const exact = (r: TitleRequest) => sameRecording(r.recording, entry.recording);
  const byWork = (r: TitleRequest) => !!workId && r.work_id === workId;
  const byKey = (r: TitleRequest) => !!r.work_key && r.work_key === entry.work_key;
  return (
    mine.find((r) => byWork(r) && exact(r)) ??
    mine.find((r) => byWork(r) && fits(r)) ??
    mine.find((r) => byKey(r) && fits(r))
  );
}
