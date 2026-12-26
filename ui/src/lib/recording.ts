/**
 * Kinds of recording ("tracks") of a work: keys, comparison and labels.
 *
 * @module
 */
import type { QueueEntryRef, RecordingCount, RecordingTrack } from "@/lib/api";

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
 * How a wish names the request-queue entry it joins.
 *
 * @param entry - The entry's work id and track.
 * @param entry.work_id - The library work the entry is for.
 * @param entry.recording - The entry's track; absent for any recording.
 * @returns The pair the server reads, or null for an entry with no work.
 */
export function queueEntryRef(entry: {
  work_id?: string | null;
  recording?: RecordingTrack | null;
}): QueueEntryRef | null {
  const work_id = entry.work_id?.trim();
  if (!work_id) return null;
  if (!entry.recording) return { work_id };
  const { kind, abridged, language } = entry.recording;
  return { work_id, recording: { kind, abridged, language } };
}

/**
 * The key of a request-queue entry: its work and its track, as the server
 * groups entries. Stable across metadata enrichment; compare, never parse.
 *
 * @param entry - The entry's work id and track.
 * @param entry.work_id - The library work the entry is for.
 * @param entry.recording - The entry's track; absent for any recording.
 * @returns The key.
 */
export function queueEntryKey(entry: {
  work_id: string;
  recording?: RecordingTrack | null;
}): string {
  const track = recordingKey(entry.recording);
  return track ? `${entry.work_id}#${track}` : entry.work_id;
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
  if (track.language) parts.push(languageName(track.language, locale));
  return parts.join(" · ");
}

/**
 * A language code's name in the reader's language (`de` -> `German`), or
 * the code in capitals when the browser cannot name it.
 *
 * @param code - The language code (`en`, `de`).
 * @param locale - The reader's locale.
 * @returns The name.
 */
export function languageName(code: string, locale?: string): string {
  let name: string | undefined;
  try {
    name = new Intl.DisplayNames(locale ? [locale] : undefined, { type: "language" }).of(code);
  } catch {
    name = undefined;
  }
  return name ?? code.toUpperCase();
}

/**
 * A language as a store writes it, for reading: a code's name
 * ({@link languageName}), or the store's own word with a capital
 * (`english` -> `English`).
 *
 * @param language - The store's language, if any.
 * @param locale - The reader's locale.
 * @returns The name, or `null` for none.
 */
export function writtenLanguage(
  language: string | null | undefined,
  locale?: string,
): string | null {
  const written = language?.trim();
  if (!written) return null;
  if (/^[a-z]{2,3}(-|$)/i.test(written)) return languageName(written, locale);
  return written.charAt(0).toLocaleUpperCase(locale) + written.slice(1);
}

/**
 * The label to show beside a title when its recording is not the usual one
 * (anything but an unabridged narration), so a dramatised or abridged wish
 * reads differently from the narrated book. With `withLanguage`, the
 * language is named too, and a plain narration gets a label when it has a
 * language: for a list where two recordings of one work differ only by it.
 *
 * @param track - The track, if any.
 * @param locale - The reader's locale, for the language name.
 * @param withLanguage - Whether the language tells this recording apart.
 * @returns The label, or `null` for no track or a plain narration.
 */
export function notableRecording(
  track: RecordingTrack | null | undefined,
  locale?: string,
  withLanguage = false,
): string | null {
  if (!track) return null;
  if (withLanguage && track.language) return recordingLabel(track, locale);
  if (track.kind === "narration" && !track.abridged) return null;
  return recordingLabel({ ...track, language: null }, locale);
}

/**
 * True when the works' recordings in `items` differ in language for the
 * work `workId`, so a list must name the language to tell them apart.
 *
 * @param items - The list's rows, each with its work and recording.
 * @param workId - The work to look at.
 * @returns Whether at least two languages are listed for that work.
 */
export function languagesDiffer(
  items: readonly { work_id?: string | null; recording?: RecordingTrack | null }[],
  workId: string | null | undefined,
): boolean {
  if (!workId) return false;
  const languages = new Set(
    items.filter((i) => i.work_id === workId && i.recording).map((i) => i.recording?.language),
  );
  return languages.size > 1;
}

/**
 * The forms one work comes in, for its card on a page that lists each work
 * once: `2 narrations · Dramatized · Also in German`.
 *
 * @param recordings - The work's kinds of recording.
 * @param language - The language the card stands under; `null` among the
 *   books in the viewer's own languages.
 * @param locale - The reader's locale, for the language names.
 * @returns The line, or `null` when there is one unabridged narration and
 *   nothing else to say.
 */
export function workForms(
  recordings: readonly RecordingCount[],
  language: string | null,
  locale?: string,
): string | null {
  const isHere = (r: RecordingCount) =>
    language ? r.recording.language === language || !r.recording.language : !r.other_language;
  const forms = new Map<string, { track: RecordingTrack; count: number }>();
  for (const { recording, count } of recordings.filter(isHere)) {
    const track = { ...recording, language: null };
    const known = forms.get(recordingKey(track));
    if (known) known.count += count;
    else forms.set(recordingKey(track), { track, count });
  }
  const elsewhere = new Set(
    recordings.filter((r) => !isHere(r)).flatMap((r) => r.recording.language ?? []),
  );
  const parts = [...forms.values()].map(({ track, count }) =>
    track.kind === "narration" && !track.abridged && count > 1
      ? `${count} narrations`
      : recordingLabel(track, locale),
  );
  const [only] = forms.values();
  const plain =
    forms.size === 1 && only?.count === 1 && notableRecording(only.track, locale) === null;
  const said = plain ? [] : parts;
  if (elsewhere.size > 0) {
    const names = [...elsewhere].map((code) => languageName(code, locale)).sort();
    said.push(`Also in ${new Intl.ListFormat(locale, { type: "conjunction" }).format(names)}`);
  }
  return said.length > 0 ? said.join(" · ") : null;
}
