/**
 * The formats a work is read or listened to in: their order and names, the
 * Library's tabs, and what the marks under a title say.
 *
 * @module
 */
import type { WorkFormat, WorkSummary } from "@/lib/api";
import type { BrowseMode } from "@/lib/libraryAddress";

/** What a format is called. */
interface FormatNames {
  /** On a tab, where the format holds many titles. */
  tab: string;
  /** One title of it, inside a sentence. */
  one: string;
  /** Several titles of it, inside a sentence. */
  many: string;
}

/** Every format's names, in the order of the tabs. */
const NAMES: Record<WorkFormat, FormatNames> = {
  audiobook: { tab: "Audiobooks", one: "audiobook", many: "audiobooks" },
  podcast: { tab: "Podcasts", one: "podcast", many: "podcasts" },
  ebook: { tab: "eBooks", one: "eBook", many: "eBooks" },
  comic: { tab: "Comics", one: "comic", many: "comics" },
  print: { tab: "Print", one: "print book", many: "print books" },
};

/** The formats, in the order of the tabs. */
export const WORK_FORMATS = Object.keys(NAMES) as WorkFormat[];

/**
 * Reads a format's name, as the server and the address write it.
 *
 * @param text - The text, such as `ebook`.
 * @returns The format, or `null` for any other text.
 */
export function parseFormat(text: string | null | undefined): WorkFormat | null {
  return WORK_FORMATS.find((format) => format === text) ?? null;
}

/**
 * What a format's tab is called.
 *
 * @param format - The format.
 * @returns For example `eBooks`.
 */
export function formatTab(format: WorkFormat): string {
  return NAMES[format].tab;
}

/**
 * What one title of a format is called, with a capital.
 *
 * @param format - The format.
 * @returns For example `Audiobook`, `eBook` or `Print`.
 */
export function formatName(format: WorkFormat): string {
  if (format === "print") return "Print";
  const { one } = NAMES[format];
  return format === "ebook" ? one : one.charAt(0).toUpperCase() + one.slice(1);
}

/**
 * What a list of titles calls them: by the format of its tab, or as books.
 *
 * @param format - The tab's format; `null` for every format.
 * @param count - How many there are.
 * @returns For example `eBooks`, or `book` for one of any format.
 */
export function titlesNoun(format: WorkFormat | null, count: number): string {
  const names = format ? NAMES[format] : { one: "book", many: "books" };
  return count === 1 ? names.one : names.many;
}

/**
 * Whether a format is listened to, so the player plays it.
 *
 * @param format - The format.
 * @returns True for an audiobook or a podcast.
 */
export function isAudioFormat(format: WorkFormat): boolean {
  return format === "audiobook" || format === "podcast";
}

/**
 * The tabs a page shows: a format is one while the library has a title in
 * it, or while it is the one chosen. With a single format and none chosen
 * there is nothing to choose, so there are none; one chosen keeps its tab, so
 * All can be chosen again.
 *
 * @param held - The formats the library has titles in, in any order.
 * @param chosen - The format chosen now; `null` for all of them.
 * @returns The formats with a tab, in order, or an empty list.
 */
export function formatTabs(held: readonly WorkFormat[], chosen: WorkFormat | null): WorkFormat[] {
  const tabs = WORK_FORMATS.filter((format) => held.includes(format) || format === chosen);
  return tabs.length > 1 || chosen !== null ? tabs : [];
}

/** One format of a work, and whether the library has the work in it. */
export interface FormatMark {
  /** The format. */
  format: WorkFormat;
  /** Whether the library has it. */
  held: boolean;
}

/**
 * The marks under a title: one per format it exists in, in the tabs' order.
 *
 * @param work - The title's row.
 * @returns The marks.
 */
export function formatMarks(work: Pick<WorkSummary, "formats" | "held_formats">): FormatMark[] {
  return WORK_FORMATS.filter((format) => work.formats.includes(format)).map((format) => ({
    format,
    held: work.held_formats.includes(format),
  }));
}

/**
 * Whether a title in a list needs its marks: only where they say what the
 * tab doesn't. That is, it comes in other formats too or, among titles of
 * every format, it isn't one to listen to.
 *
 * @param work - The title's row.
 * @param tab - The tab's format; `null` for every format.
 * @returns True when its marks should show.
 */
export function needsMarks(work: Pick<WorkSummary, "formats">, tab: WorkFormat | null): boolean {
  return work.formats.length > 1 || (tab === null && !work.formats.some(isAudioFormat));
}

/**
 * What the marks say, for a screen reader and on hover.
 *
 * @param marks - The marks.
 * @returns For example `Audiobook, in the library. eBook, not in the library`.
 */
export function marksInWords(marks: readonly FormatMark[]): string {
  return marks
    .map(({ format, held }) => `${formatName(format)}, ${held ? "in" : "not in"} the library`)
    .join(". ");
}

/** One way to list the titles of a tab. */
export interface BrowseChoice {
  /** The list. */
  value: BrowseMode;
  /** Its name. */
  label: string;
}

/**
 * The lists a tab offers: its titles, or the series and people of them.
 *
 * @param format - The tab's format; `null` for every format.
 * @returns The lists, in order.
 */
export function browseChoices(format: WorkFormat | null): BrowseChoice[] {
  switch (format) {
    case "podcast":
      return [
        { value: "titles", label: "Shows" },
        { value: "authors", label: "Hosts" },
      ];
    case "comic":
      return [
        { value: "titles", label: "Titles" },
        { value: "series", label: "Series" },
        { value: "authors", label: "Creators" },
      ];
    case "ebook":
    case "print":
      return [
        { value: "titles", label: "Titles" },
        { value: "series", label: "Series" },
        { value: "authors", label: "Authors" },
      ];
    case "audiobook":
    case null:
      return [
        { value: "titles", label: "Titles" },
        { value: "series", label: "Series" },
        { value: "authors", label: "Authors" },
        { value: "narrators", label: "Narrators" },
      ];
  }
}

/**
 * What being part of the way through a title is called in a tab.
 *
 * @param format - The tab's format; `null` for every format.
 * @returns `Reading` for what is read, else `Listening`.
 */
export function underwayLabel(format: WorkFormat | null): string {
  return format === null || isAudioFormat(format) ? "Listening" : "Reading";
}
