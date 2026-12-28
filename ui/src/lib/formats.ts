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
 * What a list of titles calls them. A tab goes by its format; without one
 * they are what the whole list has in common.
 *
 * @param format - The tab's format; `null` for every format.
 * @param held - The formats the library has titles in; empty while unknown.
 * @param count - How many titles there are.
 * @returns For example `eBooks` in a tab, `podcast` where there is nothing
 *   else, `books` for audiobooks beside eBooks, `titles` once podcasts are
 *   among them.
 */
export function titlesNoun(
  format: WorkFormat | null,
  held: readonly WorkFormat[],
  count: number,
): string {
  const { one, many } = format ? NAMES[format] : commonNames(held);
  return count === 1 ? one : many;
}

/**
 * What titles of any of these formats are all called.
 *
 * @param held - The formats; empty while unknown.
 * @returns The names of one title and of several.
 */
function commonNames(held: readonly WorkFormat[]): Pick<FormatNames, "one" | "many"> {
  const [only, ...others] = held;
  if (others.length === 0 && (only === "podcast" || only === "comic")) return NAMES[only];
  return held.includes("podcast")
    ? { one: "title", many: "titles" }
    : { one: "book", many: "books" };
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
 * What a page can say of its titles, by the formats they are in: a library
 * of podcasts has no narrators, one of eBooks no lengths.
 */
export interface TitleTraits {
  /** Whether any is listened to. */
  listened: boolean;
  /** Whether any is read aloud, so it has narrators and a length. */
  narrated: boolean;
  /** Whether any can be part of a series. */
  inSeries: boolean;
  /** Who makes them, for example `Author`. */
  maker: string;
}

/**
 * What titles of some formats have to tell.
 *
 * @param shown - The formats of the titles; empty while unknown, which
 *   leaves nothing out.
 * @returns What any of them has.
 */
export function traitsOf(shown: readonly WorkFormat[]): TitleTraits {
  const any = (test: (format: WorkFormat) => boolean) => shown.length === 0 || shown.some(test);
  const only = shown.length === 1 ? shown[0] : null;
  return {
    listened: any(isAudioFormat),
    narrated: any((format) => format === "audiobook"),
    inSeries: any((format) => format !== "podcast"),
    maker: only === "podcast" ? "Host" : only === "comic" ? "Creator" : "Author",
  };
}

/**
 * The lists a page offers: its titles, or the series and people of them.
 *
 * @param shown - The formats of the titles; empty while unknown.
 * @returns The lists, in order: those any of the formats has.
 */
export function browseChoices(shown: readonly WorkFormat[]): BrowseChoice[] {
  const { narrated, inSeries, maker } = traitsOf(shown);
  const titles = inSeries ? "Titles" : "Shows";
  return [
    { value: "titles", label: titles },
    ...(inSeries ? [{ value: "series", label: "Series" } as const] : []),
    { value: "authors", label: `${maker}s` },
    ...(narrated ? [{ value: "narrators", label: "Narrators" } as const] : []),
  ];
}

/**
 * What being part of the way through a title is called.
 *
 * @param shown - The formats of the titles; empty while unknown.
 * @returns `Reading` where nothing is listened to, else `Listening`.
 */
export function underwayLabel(shown: readonly WorkFormat[]): string {
  return traitsOf(shown).listened ? "Listening" : "Reading";
}
