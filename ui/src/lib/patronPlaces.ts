/**
 * What the players say about the other patrons in a book: what is safe to
 * talk about, and who is ahead. Chapters are named by number only, since a
 * chapter's name can give the story away.
 *
 * @module
 */
import type { EditionPatrons, PatronInBook, PatronPlace } from "@/lib/playback";
import type { TimelineStretch } from "@/lib/playerTimeline";
import { shareOf } from "@/lib/playerTimeline";
import { userDisplayLabel } from "@/lib/userLabel";

/**
 * A patron's name as shown.
 *
 * @param one - The patron.
 * @returns Their display name, or `Someone` when they set none.
 */
export function patronName(one: PatronInBook): string {
  return one.patron.display_name ? userDisplayLabel(one.patron) : "Someone";
}

/** Where somebody is beside the listener. */
export type Beside = "ahead" | "behind" | "elsewhere";

/**
 * Whether a patron has heard all the listener has.
 *
 * @param place - The patron's place.
 * @param heardMs - How far the listener has heard ({@link heardTo}).
 * @returns `ahead` or `behind`; `elsewhere` for one whose edition does not
 *   line up with this one.
 */
export function beside(place: PatronPlace, heardMs: number): Beside {
  if (place.finished) return "ahead";
  if (!place.comparable || place.position_ms === null) return "elsewhere";
  return place.position_ms > heardMs ? "ahead" : "behind";
}

/**
 * How far the listener has heard: going back to hear a part again does not
 * make them forget the rest.
 *
 * @param book - The patrons in the book.
 * @param positionMs - Where the listener is now.
 * @returns The furthest of the two places; past every place once finished.
 */
export function heardTo(book: EditionPatrons, positionMs: number): number {
  if (book.you?.finished) return Number.POSITIVE_INFINITY;
  return Math.max(positionMs, book.you?.position_ms ?? 0);
}

/**
 * Chapters as people say them: `chapter 1`, `chapters 1 to 6`.
 *
 * @param count - How many, from the first; at least 1.
 * @returns The words.
 */
function chapters(count: number): string {
  return count === 1 ? "chapter 1" : `chapters 1 to ${count}`;
}

/**
 * The one line on what is safe to talk about with everybody in the book.
 *
 * @param book - The patrons in it.
 * @param heardMs - How far the listener has heard ({@link heardTo}).
 * @returns The line; `null` when nobody's place can be compared.
 */
export function safeLine(book: EditionPatrons, heardMs: number): string | null {
  const known = book.patrons.filter((one) => beside(one.place, heardMs) !== "elsewhere");
  if (known.length === 0) return null;
  const behind = known.filter((one) => beside(one.place, heardMs) === "behind");
  if (behind.length === 0) {
    return known.length === 1
      ? `${patronName(known[0])} has heard all you have. Talk freely.`
      : "Everyone here has heard all you have. Talk freely.";
  }
  const safe = book.safe_chapters;
  // An edition without chapters has no words for how far is safe.
  if (safe === null) return "Not everyone has heard as far as you.";
  if (safe === 0) {
    const newest = behind[behind.length - 1];
    return (newest.place.chapters_heard ?? 0) === 0
      ? `${patronName(newest)} has only just started. No spoilers.`
      : "You have only just started.";
  }
  return `Safe to discuss with everyone: ${chapters(safe)}`;
}

/**
 * Where a patron is, in words beside their name.
 *
 * @param place - Their place.
 * @param current - The chapter the listener is in, from 1; `null` without
 *   chapters.
 * @returns Such as `Chapter 7, 2 ahead`.
 */
export function placeText(place: PatronPlace, current: number | null): string {
  if (place.finished) return "Finished it";
  if (!place.comparable) return "In another edition";
  if (place.chapter === null) return "Listening";
  if (current === null) return `Chapter ${place.chapter}`;
  const apart = place.chapter - current;
  if (apart === 0) return `Chapter ${place.chapter}, like you`;
  return `Chapter ${place.chapter}, ${Math.abs(apart)} ${apart > 0 ? "ahead" : "behind"}`;
}

/**
 * What the listener can talk about with one patron.
 *
 * @param place - Their place.
 * @param heardMs - How far the listener has heard ({@link heardTo}).
 * @returns The words; empty when nothing is known.
 */
export function safeWith(place: PatronPlace, heardMs: number): string {
  switch (beside(place, heardMs)) {
    case "ahead":
      return "All you have heard";
    case "elsewhere":
      return "";
    case "behind":
      if (place.chapters_heard === null) return "";
      return place.chapters_heard === 0 ? "Just started" : `Up to chapter ${place.chapters_heard}`;
  }
}

/** A patron's face under a timeline. */
export interface FaceMark {
  /** Whose. */
  one: PatronInBook;
  /** Where on the timeline, from 0 to 1. */
  share: number;
  /** Set when they are off the stretch shown: past which end. */
  off: "before" | "after" | null;
  /** What a screen reader says, and the tooltip. */
  label: string;
}

/**
 * The faces to draw under a timeline, from its start to its end. A patron
 * outside the chapter shown waits at the end they are past; one whose
 * edition does not line up is only in the list.
 *
 * @param book - The patrons in the book.
 * @param stretch - What the timeline shows.
 * @returns The faces, in the order they stand.
 */
export function faceMarks(book: EditionPatrons, stretch: TimelineStretch): FaceMark[] {
  return book.patrons
    .flatMap((one) => {
      const { finished, comparable, position_ms: at, chapter } = one.place;
      if (!comparable && !finished) return [];
      const where = finished ? stretch.endMs : at;
      if (where === null || (!finished && at === null)) return [];
      const past = stretch.chapter !== null && (finished || where >= stretch.endMs);
      const before = stretch.chapter !== null && !past && where < stretch.startMs;
      const name = patronName(one);
      return [
        {
          one,
          share: shareOf(stretch, where),
          off: past ? ("after" as const) : before ? ("before" as const) : null,
          label: finished ? `${name}, finished` : chapter ? `${name}, chapter ${chapter}` : name,
          order: finished ? Number.POSITIVE_INFINITY : where,
        },
      ];
    })
    .sort((a, b) => (a.order === b.order ? 0 : a.order - b.order))
    .map(({ one, share, off, label }) => ({ one, share, off, label }));
}
