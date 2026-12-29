/**
 * How a person's page divides their works: what they wrote, what they only
 * read, their comics and their podcasts; in each the viewer's languages
 * first, then every other language on its own.
 *
 * @module
 */
import type { PersonPage, PersonWork, WorkFormat } from "@/lib/api";

/** One series of a person's page, as a tile. */
export interface SeriesTile {
  /** The series' id. */
  id: string;
  /** Display name. */
  name: string;
  /** The person's books in it, in this part's language. */
  books: number;
  /** How many of those the library has. */
  held: number;
  /** Covers of up to three of those books, in reading order. */
  covers: string[];
}

/** The works of one group in one language, or in the viewer's own. */
export interface PersonSection {
  /** The language code the part is for; `null` for the viewer's own part. */
  language: string | null;
  /** The series whose books are listed here, most of them in the library first. */
  series: SeriesTile[];
  /** The works listed here, in the order given. */
  workIds: string[];
}

/** What a tile needs of one of the page's books. */
interface TileBook {
  /** Whether the library has it. */
  held: boolean;
  /** Its cover, when it has one. */
  cover?: string | null;
  /** Its place in the series; `Infinity` when it has no number. */
  place: number;
}

/**
 * A series position as a number to order by.
 *
 * @param position - The store's text, such as `1.5`.
 * @returns The number, or `Infinity` for none.
 */
function placeOf(position?: string | null): number {
  const place = Number.parseFloat(position ?? "");
  return Number.isNaN(place) ? Infinity : place;
}

/**
 * Divides works of a person's page into the viewer's languages and the
 * others.
 *
 * A series stands in the first part that lists one of its books, and its
 * counts and covers are of the books in that part's language, so a
 * translation neither adds to the count nor gives a tile its cover.
 *
 * @param page - The page as read.
 * @param shown - The works to list, in order: all of the page's, or those
 *   with a chosen genre or theme. It decides which parts and tiles show; a
 *   tile's counts are always of the whole page.
 * @returns The viewer's own part, unless only other languages have books
 *   to show, then one part a language in the page's order.
 */
export function personSections(page: PersonPage, shown: readonly string[]): PersonSection[] {
  const books = new Map<string, TileBook>([
    ...page.held.map((w): [string, TileBook] => [
      w.id,
      { held: true, cover: w.cover_path, place: placeOf(w.series_position) },
    ]),
    ...page.others.flatMap((c): [string, TileBook][] =>
      c.work_id
        ? [[c.work_id, { held: false, cover: c.cover_path, place: placeOf(c.series_index) }]]
        : [],
    ),
  ]);
  const languageOf = new Map(
    page.other_languages.flatMap((g) => g.work_ids.map((id): [string, string] => [id, g.language])),
  );
  const visible = new Set(shown);
  const parts = [null, ...page.other_languages.map((g) => g.language)].map(
    (language): PersonSection => ({
      language,
      series: [],
      workIds: shown.filter((id) => (languageOf.get(id) ?? null) === language),
    }),
  );
  for (const { id, name, work_ids } of page.series) {
    for (const part of parts) {
      const works = work_ids.filter((w) => (languageOf.get(w) ?? null) === part.language);
      if (!works.some((w) => visible.has(w))) continue;
      const own = works
        .flatMap((w) => books.get(w) ?? [])
        .sort((a, b) => (a.place === b.place ? 0 : a.place - b.place));
      part.series.push({
        id,
        name,
        books: works.length,
        held: own.filter((b) => b.held).length,
        covers: own.flatMap((b) => b.cover ?? []).slice(0, 3),
      });
      break;
    }
  }
  for (const part of parts) {
    // Already by name; a stable sort keeps that order among equals.
    part.series.sort((a, b) => b.held - a.held || b.books - a.books);
  }
  const filled = parts.filter((p) => p.workIds.length > 0);
  // A page with nothing in any language still has its own, empty part.
  return filled.length > 0 ? filled : parts.slice(0, 1);
}

/** The kinds of work a person's page groups, in the order it shows them. */
const GROUPS = ["books", "reads", "comics", "podcasts"] as const;

/** One kind of work on a person's page. */
export type PersonGroupKind = (typeof GROUPS)[number];

/** What each group is called on a page that has more than one. */
export const GROUP_TITLE: Record<PersonGroupKind, string> = {
  books: "Books",
  reads: "Reads",
  comics: "Comics",
  podcasts: "Podcasts",
};

/** One group of a person's works. */
export interface PersonGroup {
  /** Which kind. */
  kind: PersonGroupKind;
  /** Its works, by language. */
  sections: PersonSection[];
}

/**
 * Where a work stands on a person's page. A book they wrote and read
 * themselves is one of their books, not of their readings.
 *
 * @param work - Their part in it and its formats.
 * @returns The group.
 */
function groupOf(work: PersonWork): PersonGroupKind {
  const { roles, formats } = work;
  const only = (format: WorkFormat) => formats.length > 0 && formats.every((f) => f === format);
  if (only("podcast")) return "podcasts";
  if (only("comic")) return "comics";
  return roles.includes("author") || roles.length === 0 ? "books" : "reads";
}

/**
 * Divides a person's page into its groups, each with its series and
 * languages. A series they wrote part of and read another part of stands in
 * both, counting there what is there.
 *
 * @param page - The page as read.
 * @param shown - The works to list, in order: all of the page's, or those in
 *   a chosen format or with a chosen genre or theme.
 * @returns The groups that list something, in order; one empty group when
 *   none does.
 */
export function personGroups(page: PersonPage, shown: readonly string[]): PersonGroup[] {
  const groups = new Map(page.works.map((w) => [w.work_id, groupOf(w)]));
  const inGroup = (kind: PersonGroupKind) => (id: string) => (groups.get(id) ?? "books") === kind;
  const filled = GROUPS.flatMap((kind): PersonGroup[] => {
    const here = shown.filter(inGroup(kind));
    if (here.length === 0) return [];
    const series = page.series.map((s) => ({ ...s, work_ids: s.work_ids.filter(inGroup(kind)) }));
    return [{ kind, sections: personSections({ ...page, series }, here) }];
  });
  return filled.length > 0 ? filled : [{ kind: "books", sections: personSections(page, []) }];
}
