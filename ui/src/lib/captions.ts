/**
 * Captions of a playing track: reading the WebVTT the daemon serves
 * (`GET /api/playback/sessions/{id}/tracks/{index}/captions`) and finding
 * the lines to show at a moment.
 *
 * The audio element shows no captions itself, and the desktop window plays
 * through no element at all, so the player reads the file and shows the
 * lines beside its controls.
 *
 * @module
 */

/** One caption: the lines shown between two moments of a track. */
export interface CaptionCue {
  /** When it appears, in milliseconds from the start of its track. */
  startMs: number;
  /** When it goes, in milliseconds from the start of its track; after `startMs`. */
  endMs: number;
  /** Its lines of plain text, top first; never empty. */
  lines: string[];
}

/** Most cues one file gives: more than a day of speech holds. */
export const MAX_CUES = 100_000;

/** A cue's timing line: `start --> end`, hours optional, settings after. */
const TIMING =
  /^\s*(?:(\d+):)?(\d{2}):(\d{2})\.(\d{3})\s+-->\s+(?:(\d+):)?(\d{2}):(\d{2})\.(\d{3})/;

/** What WebVTT writes in place of characters its markup uses. */
const ENTITIES: Record<string, string> = {
  "&amp;": "&",
  "&lt;": "<",
  "&gt;": ">",
  "&nbsp;": " ",
  "&lrm;": "",
  "&rlm;": "",
};

/**
 * A timestamp's parts as milliseconds.
 *
 * @param hours - The hours' digits; `undefined` when left out.
 * @param minutes - Two digits.
 * @param seconds - Two digits.
 * @param millis - Three digits.
 * @returns Milliseconds.
 */
function stamp(
  hours: string | undefined,
  minutes: string,
  seconds: string,
  millis: string,
): number {
  return (
    ((Number(hours ?? 0) * 60 + Number(minutes)) * 60 + Number(seconds)) * 1000 + Number(millis)
  );
}

/**
 * A cue line as plain text: markup removed, entities read. The words are
 * shown as text, never as HTML, so what is left of a broken tag is only
 * read as written.
 *
 * @param line - The line as the file has it.
 * @returns The words to show; empty for a line of markup alone.
 */
function plain(line: string): string {
  let words = "";
  let inTag = false;
  for (const char of line) {
    // A tag runs from `<` to the next `>`; one never closed takes the rest.
    if (inTag) inTag = char !== ">";
    else if (char === "<") inTag = true;
    else words += char;
  }
  return words
    .replace(/&(?:amp|lt|gt|nbsp|lrm|rlm);/g, (entity) => ENTITIES[entity] ?? entity)
    .trim();
}

/**
 * Reads a WebVTT file's cues. Whatever is not a cue with a timing line
 * and words (the header, notes, styles, regions, a cue that ends before it
 * starts) is passed over, so a file that is not WebVTT gives no cues.
 *
 * @param text - The file.
 * @returns Its cues ordered by start, at most {@link MAX_CUES}.
 */
export function parseVtt(text: string): CaptionCue[] {
  const cues: CaptionCue[] = [];
  for (const block of text.replace(/\r\n?/g, "\n").split(/\n{2,}/)) {
    if (cues.length >= MAX_CUES) break;
    const rows = block.split("\n");
    // A cue may carry an identifier line above its timing.
    const at = rows.findIndex((row) => row.includes("-->"));
    if (at < 0 || at > 1) continue;
    const timing = TIMING.exec(rows[at]);
    if (!timing) continue;
    const startMs = stamp(timing[1], timing[2], timing[3], timing[4]);
    const endMs = stamp(timing[5], timing[6], timing[7], timing[8]);
    const lines = rows
      .slice(at + 1)
      .map(plain)
      .filter((line) => line !== "");
    if (endMs <= startMs || lines.length === 0) continue;
    cues.push({ startMs, endMs, lines });
  }
  return cues.sort((a, b) => a.startMs - b.startMs);
}

/**
 * The caption showing at a moment.
 *
 * @param cues - A track's cues ordered by start ({@link parseVtt}).
 * @param ms - The moment, in milliseconds from the start of the track.
 * @returns The latest cue that started and has not ended; `null` between
 *   cues.
 */
export function cueAt(cues: readonly CaptionCue[], ms: number): CaptionCue | null {
  let low = 0;
  let high = cues.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (cues[middle].startMs <= ms) low = middle + 1;
    else high = middle;
  }
  const cue = low > 0 ? cues[low - 1] : null;
  return cue && ms < cue.endMs ? cue : null;
}
