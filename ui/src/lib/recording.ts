/**
 * Kinds of recording ("tracks") of a work: keys, comparison and labels.
 *
 * @module
 */
import type { RecordingTrack } from "@/lib/api";

/**
 * The key the server builds for a track (`narration:full:en`, `*` for no
 * language), so a client can compare a wish's track with a queue entry's or
 * a series page's.
 *
 * @param track - The track, or nothing for "any recording".
 * @returns The key, or an empty string for no track.
 */
export function recordingKey(track: RecordingTrack | null | undefined): string {
  if (!track) return "";
  return `${track.kind}:${track.abridged ? "abridged" : "full"}:${track.language || "*"}`;
}

/**
 * True when two tracks name the same kind of recording (both absent counts as
 * the same).
 *
 * @param a - One track.
 * @param b - The other.
 * @returns Whether their keys agree.
 */
export function sameRecording(
  a: RecordingTrack | null | undefined,
  b: RecordingTrack | null | undefined,
): boolean {
  return recordingKey(a) === recordingKey(b);
}

/** Display words for each recording kind. */
const KIND_LABELS: Record<RecordingTrack["kind"], string> = {
  narration: "Narrated",
  dramatisation: "Dramatized",
  original_audio: "Original audio",
  text: "Ebook and print",
  graphic: "Graphic",
};

/**
 * A short label for a track: its kind, then "abridged" and the language when
 * they apply (`Dramatized`, `Narrated · Abridged · German`).
 *
 * @param track - The track.
 * @param locale - The reader's locale, for the language name.
 * @returns The label.
 */
export function recordingLabel(track: RecordingTrack, locale?: string): string {
  const parts = [KIND_LABELS[track.kind]];
  if (track.abridged) parts.push("Abridged");
  if (track.language) {
    let name: string | undefined;
    try {
      name = new Intl.DisplayNames(locale ? [locale] : undefined, { type: "language" }).of(
        track.language,
      );
    } catch {
      name = undefined;
    }
    parts.push(name ?? track.language.toUpperCase());
  }
  return parts.join(" · ");
}

/**
 * The label to show beside a title when its recording is not the usual one
 * (anything but an unabridged narration), so a dramatised or abridged wish
 * reads differently from the narrated book.
 *
 * @param track - The track, if any.
 * @param locale - The reader's locale, for the language name.
 * @returns The label, or `null` for no track or a plain narration.
 */
export function notableRecording(
  track: RecordingTrack | null | undefined,
  locale?: string,
): string | null {
  if (!track) return null;
  if (track.kind === "narration" && !track.abridged) return null;
  return recordingLabel({ ...track, language: null }, locale);
}
