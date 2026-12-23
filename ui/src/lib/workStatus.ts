/**
 * The one line a library work's row or cover says about its state: the
 * download while there is no copy here, then where the listener is in it.
 *
 * @module
 */
import type { WorkListening, WorkSummary } from "@/lib/api";
import type { PlaybackProgress } from "@/lib/playback";
import { formatRemaining } from "@/lib/playerTimeline";

/** What a work's state line says and how it is marked. */
export interface WorkStatus {
  /** The text, such as `Not acquired` or `1 h 40 min left`. */
  label: string;
  /** `good` is ready to use, `bad` needs an acquire, `quiet` is under way. */
  tone: "good" | "bad" | "quiet";
}

/**
 * The state line of a work.
 *
 * @param work - The row.
 * @param listening - Where the listener is in it, when they started it.
 * @param viewer - Who reads it. `personal` is false for a viewer who
 *   listens to nothing (the operator), whose acquired works just read
 *   `Acquired`; `speed` is the playback speed the time left is counted at.
 * @returns The line.
 */
export function workStatus(
  work: Pick<WorkSummary, "acquire_status" | "media_kinds">,
  listening: WorkListening | undefined,
  viewer: { personal: boolean; speed: number },
): WorkStatus {
  switch (work.acquire_status) {
    case "not_acquired":
      return { label: "Not acquired", tone: "bad" };
    case "error":
      return { label: "Did not download", tone: "bad" };
    case "queued":
      return { label: "Queued", tone: "quiet" };
    case "downloading":
      return { label: "Downloading", tone: "quiet" };
    case "acquired":
      break;
  }
  if (!viewer.personal) return { label: "Acquired", tone: "good" };
  // A book finished once and started again is being listened to.
  if (listening?.position_ms) {
    return {
      label: listening.duration_ms
        ? `${formatRemaining(listening.duration_ms - listening.position_ms, viewer.speed)} left`
        : "Started",
      tone: "good",
    };
  }
  if (listening?.is_finished) return { label: "Finished", tone: "good" };
  return { label: work.media_kinds.includes("audio") ? "Not started" : "Acquired", tone: "good" };
}

/**
 * The newest progress of each work, for overlaying on rows read before it.
 *
 * @param items - Progress rows, most recent first.
 * @returns Where the listener is, by work id.
 */
export function listeningByWork(items: readonly PlaybackProgress[]): Map<string, WorkListening> {
  const byWork = new Map<string, WorkListening>();
  for (const item of items) {
    if (!item.work_id || byWork.has(item.work_id)) continue;
    byWork.set(item.work_id, {
      is_finished: item.is_finished,
      ...(item.is_finished ? {} : { position_ms: item.position_ms }),
      ...(item.duration_ms === null ? {} : { duration_ms: item.duration_ms }),
    });
  }
  return byWork;
}

/** Names of the formats a work comes in, as a row lists them. */
const MEDIA_LABELS = { audio: "Audio", ebook: "Ebook", print: "Print" } as const;

/**
 * What a row says a work comes as.
 *
 * @param work - The row.
 * @returns For example `Audio, Ebook` or `Podcast`.
 */
export function workFormats(work: Pick<WorkSummary, "kind" | "media_kinds">): string {
  const formats = work.media_kinds.map((kind) => MEDIA_LABELS[kind]);
  return (work.kind === "podcast" ? ["Podcast", ...formats] : formats).join(", ");
}

/**
 * The series a work is in and its place there.
 *
 * @param work - The row.
 * @returns For example `Sherlock Holmes #5`; `null` outside a series.
 */
export function workSeries(work: Pick<WorkSummary, "series" | "series_position">): string | null {
  if (!work.series) return null;
  return work.series_position ? `${work.series} #${work.series_position}` : work.series;
}
