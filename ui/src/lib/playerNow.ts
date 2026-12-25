/**
 * What both players say about the book right now: which stretch the
 * timeline shows, the times at its ends, and the chapter being heard.
 *
 * @module
 */
import type { PlayerState } from "@/lib/player";
import {
  chapterAt,
  formatClock,
  formatRemaining,
  timelineStretch,
  type TimelineStretch,
  type TimelineView,
} from "@/lib/playerTimeline";

/** The state {@link playerNow} reads. */
export type NowState = Pick<PlayerState, "chapters" | "positionMs" | "durationMs" | "speed">;

/** What the players say. */
export interface PlayerNow {
  /** What the timeline shows. */
  stretch: TimelineStretch;
  /** The chapter being heard, from 0; `null` before the first or without any. */
  chapter: number | null;
  /** Its name. */
  chapterTitle: string | null;
  /** The time at the timeline's start side: how far into the stretch. */
  into: string;
  /** The time at its end side: what is left of the stretch, with a minus. */
  left: string;
  /** What is left of the other measure: the book's time left in the chapter view, else the chapter's number. */
  middle: string;
  /** What is left of the book at this speed; empty while its length is unknown. */
  bookLeft: string;
  /** The timeline's value for a screen reader. */
  spoken: string;
}

/**
 * What is left of a stretch, as the player's clock shows it.
 *
 * @param ms - How much is left.
 * @returns The time after a minus sign; without one when nothing is left.
 */
function leftClock(ms: number): string {
  const clock = formatClock(ms);
  return ms < 1000 ? clock : `−${clock}`;
}

/**
 * Words for what the players show.
 *
 * @param state - The player's state.
 * @param view - What the listener wants the timeline to cover.
 * @returns The words.
 */
export function playerNow(state: NowState, view: TimelineView): PlayerNow {
  const { chapters, positionMs, durationMs, speed } = state;
  const stretch = timelineStretch(view, chapters, positionMs, durationMs);
  const at = chapterAt(chapters, positionMs);
  const chapter = at >= 0 ? at : null;
  const chapterTitle = chapter === null ? null : chapters[chapter].title;
  const length = stretch.endMs - stretch.startMs;
  const into = formatClock(positionMs - stretch.startMs);
  const bookLeft =
    durationMs === null ? "" : `${formatRemaining(durationMs - positionMs, speed)} left`;
  const number = chapter === null ? "" : `Chapter ${chapter + 1} of ${chapters.length}`;
  const known = length > 0;
  return {
    stretch,
    chapter,
    chapterTitle,
    into,
    left: known ? leftClock(stretch.endMs - positionMs) : "--:--",
    middle: stretch.chapter === null ? number : bookLeft,
    bookLeft,
    spoken: known
      ? `${into} of ${formatClock(length)}${stretch.chapter === null ? "" : ` in ${chapterTitle ?? "this chapter"}`}`
      : into,
  };
}

/**
 * When a place was left, as a listener would say it: `Today, 5:31 AM`,
 * `Yesterday, 10:48 PM`, `Sunday, 9:05 AM`, `Nov 3, 9:05 AM`.
 *
 * @param at - The moment, in milliseconds since 1970.
 * @param now - The moment it is read.
 * @param locale - The words' language; left out, the browser's.
 * @returns The words.
 */
export function whenText(at: number, now: number, locale?: string): string {
  const time = new Date(at).toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  const midnight = new Date(now);
  midnight.setHours(0, 0, 0, 0);
  const days = Math.ceil((midnight.getTime() - at) / 86_400_000);
  if (days <= 0) return `Today, ${time}`;
  if (days === 1) return `Yesterday, ${time}`;
  const day = new Date(at).toLocaleDateString(
    locale,
    days < 7 ? { weekday: "long" } : { month: "short", day: "numeric" },
  );
  return `${day}, ${time}`;
}
