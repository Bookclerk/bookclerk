/**
 * Pure arithmetic of the web player: one timeline over several files,
 * clock text and playback speeds.
 *
 * @module
 */

/** A place inside one track. */
export interface TrackPlace {
  /** The track's index. */
  index: number;
  /** Milliseconds from that track's start. */
  offsetMs: number;
}

/**
 * Where each track starts on the edition's timeline.
 *
 * @param durationsMs - Each track's length in play order.
 * @returns One start per track; the first is 0.
 */
export function trackStarts(durationsMs: readonly number[]): number[] {
  const starts: number[] = [];
  let at = 0;
  for (const duration of durationsMs) {
    starts.push(at);
    at += Math.max(0, duration);
  }
  return starts;
}

/**
 * Finds the track a timeline position falls in.
 *
 * @param durationsMs - Each track's length in play order.
 * @param positionMs - A position on the whole timeline.
 * @returns The track and the offset inside it. A position past the end
 *   is the end of the last track; one before the start is the start.
 */
export function locate(durationsMs: readonly number[], positionMs: number): TrackPlace {
  const position = Math.max(0, positionMs);
  const starts = trackStarts(durationsMs);
  for (let index = durationsMs.length - 1; index >= 0; index -= 1) {
    if (position >= starts[index] || index === 0) {
      return {
        index,
        offsetMs: Math.min(position - starts[index], Math.max(0, durationsMs[index])),
      };
    }
  }
  return { index: 0, offsetMs: 0 };
}

/**
 * Text for a length of time: `1:02:03`, or `2:03` under an hour.
 *
 * @param ms - Milliseconds; negative or non-finite reads as 0.
 * @returns The clock text.
 */
export function formatClock(ms: number): string {
  const total = Number.isFinite(ms) && ms > 0 ? Math.floor(ms / 1000) : 0;
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = String(total % 60).padStart(2, "0");
  return hours > 0
    ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}`
    : `${minutes}:${seconds}`;
}

/**
 * Text for the listening time left at a speed: `4 h 52 min`, `12 min`.
 *
 * @param remainingMs - Timeline left.
 * @param speed - Playback speed.
 * @returns The text; under a minute reads `less than a minute`.
 */
export function formatRemaining(remainingMs: number, speed: number): string {
  const minutes = Math.floor(Math.max(0, remainingMs) / Math.max(0.1, speed) / 60_000);
  if (minutes < 1) return "less than a minute";
  const hours = Math.floor(minutes / 60);
  return hours > 0 ? `${hours} h ${minutes % 60} min` : `${minutes} min`;
}

/** The speeds the player offers at one press, slowest first. */
export const SPEEDS: readonly number[] = [0.75, 1, 1.2, 1.5, 2, 3];

/** The slowest speed the player can be set to. */
export const SLOWEST = 0.5;

/** The fastest speed the player can be set to. */
export const FASTEST = 3;

/** How much one press of slower or faster changes the speed. */
export const SPEED_STEP = 0.05;

/**
 * The speed nearest a stored value that the player can be set to.
 *
 * @param value - A speed, from storage or anywhere.
 * @returns A multiple of {@link SPEED_STEP} from {@link SLOWEST} to
 *   {@link FASTEST}; 1 for anything unusable.
 */
export function nearestSpeed(value: unknown): number {
  // Only a number or its text converts; `Number` throws on a symbol.
  const wanted =
    typeof value === "number" ? value : typeof value === "string" ? Number(value) : NaN;
  if (!Number.isFinite(wanted) || wanted <= 0) return 1;
  const steps = Math.round(Math.min(FASTEST, Math.max(SLOWEST, wanted)) / SPEED_STEP);
  return Number((steps * SPEED_STEP).toFixed(2));
}

/**
 * Text for a speed: `1×`, `1.2×`.
 *
 * @param speed - A speed.
 * @returns The label.
 */
export function speedLabel(speed: number): string {
  return `${Number(speed.toFixed(2))}×`;
}

/** A chapter as the web player seeks between them. */
export interface ChapterMark {
  /** Where it starts on the edition's timeline, in milliseconds. */
  start_ms: number;
  /** Where it ends: the next chapter's start, or the end of the timeline. */
  end_ms: number;
}

/**
 * Milliseconds into a chapter within which "previous chapter" goes to the
 * chapter before rather than back to this one's start.
 */
export const RESTART_CHAPTER_MS = 3000;

/**
 * The chapter playing at `positionMs`: the last one starting at or before
 * it, so of chapters sharing a start the innermost (latest in pre-order)
 * wins.
 *
 * @param chapters - The chapters, starts non-decreasing.
 * @param positionMs - The position on the timeline.
 * @returns Its index, or -1 before the first chapter or with none.
 */
export function chapterAt(chapters: readonly ChapterMark[], positionMs: number): number {
  let found = -1;
  for (const [index, chapter] of chapters.entries()) {
    if (chapter.start_ms > positionMs) break;
    found = index;
  }
  return found;
}

/**
 * Where "previous chapter" goes: this chapter's start when more than
 * {@link RESTART_CHAPTER_MS} into it, else the start of the latest earlier
 * chapter that starts before it.
 *
 * @param chapters - The chapters, starts non-decreasing.
 * @param positionMs - The position on the timeline.
 * @returns The position to seek to; 0 with no earlier chapter.
 */
export function previousChapterStart(chapters: readonly ChapterMark[], positionMs: number): number {
  const current = chapterAt(chapters, positionMs);
  if (current < 0) return 0;
  const start = chapters[current].start_ms;
  if (positionMs - start > RESTART_CHAPTER_MS) return start;
  for (let index = current - 1; index >= 0; index -= 1) {
    if (chapters[index].start_ms < start) return chapters[index].start_ms;
  }
  return 0;
}

/**
 * Where "next chapter" goes: the first chapter starting after `positionMs`.
 *
 * @param chapters - The chapters, starts non-decreasing.
 * @param positionMs - The position on the timeline.
 * @returns The position to seek to, or `null` in the last chapter.
 */
export function nextChapterStart(
  chapters: readonly ChapterMark[],
  positionMs: number,
): number | null {
  const next = chapters.find((chapter) => chapter.start_ms > positionMs);
  return next ? next.start_ms : null;
}

/** A chapter with its end, as {@link timelineStretch} reads it. */
export interface ChapterRange extends ChapterMark {
  /** Where it ends on the book's timeline, in milliseconds. */
  end_ms: number;
}

/** What a player's timeline covers: the chapter being heard, or the whole book. */
export type TimelineView = "chapter" | "book";

/** The stretch of a book a timeline shows. */
export interface TimelineStretch {
  /** Where it starts on the book's timeline, in milliseconds. */
  startMs: number;
  /** Where it ends; equal to the start while the length is unknown. */
  endMs: number;
  /** The index of the chapter it is; `null` for the whole book. */
  chapter: number | null;
}

/**
 * The stretch of the book a timeline shows at a position. A book without
 * chapters, and a position before the first one, show the whole book.
 *
 * @param view - What the listener wants the timeline to cover.
 * @param chapters - The chapters, starts non-decreasing.
 * @param positionMs - Where the listener is.
 * @param durationMs - The book's length; `null` until known.
 * @returns The stretch.
 */
export function timelineStretch(
  view: TimelineView,
  chapters: readonly ChapterRange[],
  positionMs: number,
  durationMs: number | null,
): TimelineStretch {
  if (view === "chapter") {
    const chapter = chapterAt(chapters, positionMs);
    if (chapter >= 0) {
      const { start_ms: startMs } = chapters[chapter];
      const endMs = chapterEnd(chapters, chapter, durationMs);
      if (endMs > startMs) return { startMs, endMs, chapter };
    }
  }
  return { startMs: 0, endMs: Math.max(0, durationMs ?? 0), chapter: null };
}

/**
 * Where a chapter ends. The last one ends with the book, whose length the
 * player may know better than the server that listed the chapters.
 *
 * @param chapters - The chapters.
 * @param index - The chapter's index.
 * @param durationMs - The book's length; `null` until known.
 * @returns The end, in milliseconds on the book's timeline.
 */
export function chapterEnd(
  chapters: readonly ChapterRange[],
  index: number,
  durationMs: number | null,
): number {
  const last = index === chapters.length - 1;
  return last && durationMs !== null ? durationMs : (chapters[index]?.end_ms ?? 0);
}

/**
 * The chapters there are to hear from a position on. A part's heading that
 * starts where its first chapter does has no length and is not one of them.
 *
 * @param chapters - The chapters, starts non-decreasing.
 * @param positionMs - Where the listener is.
 * @param durationMs - The book's length; `null` until known.
 * @returns Their indexes, the one playing first; empty without chapters.
 */
export function chaptersAhead(
  chapters: readonly ChapterRange[],
  positionMs: number,
  durationMs: number | null,
): number[] {
  if (chapters.length === 0) return [];
  const current = Math.max(0, chapterAt(chapters, positionMs));
  const ahead = [...chapters.keys()].filter(
    (index) =>
      index >= current && chapterEnd(chapters, index, durationMs) > chapters[index].start_ms,
  );
  return ahead.length > 0 ? ahead : [current];
}

/**
 * Where a position falls on a stretch.
 *
 * @param stretch - The stretch.
 * @param positionMs - A position on the book's timeline.
 * @returns From 0 to 1; 0 while the stretch has no length.
 */
export function shareOf(stretch: TimelineStretch, positionMs: number): number {
  const length = stretch.endMs - stretch.startMs;
  return length > 0 ? Math.min(1, Math.max(0, (positionMs - stretch.startMs) / length)) : 0;
}

/**
 * Moves markers apart so none covers another, keeping their order and
 * staying on the line. When they cannot all fit they share the line evenly.
 *
 * @param shares - Where each marker belongs, from 0 to 1, in order.
 * @param gap - The room a marker needs, as a share of the line.
 * @param kept - What to keep free before the first and after the last, as
 *   shares of the line.
 * @returns Where to draw each.
 */
export function spreadMarkers(
  shares: readonly number[],
  gap: number,
  kept: { before: number; after: number } = { before: 0, after: 0 },
): number[] {
  if (shares.length === 0) return [];
  const { before, after } = kept;
  const room = Math.min(gap, Math.max(0, 1 - before - after) / shares.length);
  const placed: number[] = [];
  for (const [index, share] of shares.entries()) {
    placed.push(Math.max(share, index === 0 ? before + room / 2 : placed[index - 1] + room));
  }
  for (let index = placed.length - 1; index >= 0; index -= 1) {
    const limit = index === placed.length - 1 ? 1 - after - room / 2 : placed[index + 1] - room;
    placed[index] = Math.min(placed[index], limit);
  }
  return placed;
}
