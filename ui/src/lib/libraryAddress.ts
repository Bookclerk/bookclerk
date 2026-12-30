/**
 * The Library's view as the page address holds it, so a reload, a shared
 * link and Back from a book's series or author page show the same books.
 *
 * @module
 */
import {
  MAX_WORKS_FILTER_VALUES,
  type EntityListKind,
  type WorkFacet,
  type WorkFormat,
  type WorkSort,
  type WorksFilters,
} from "@/lib/api";
import { browseChoices, parseFormat } from "@/lib/formats";
import type { LibraryPlace } from "@/lib/libraryMerge";
import { FILTER_LISTS, NAMED_VALUES, filterCost } from "@/lib/libraryWorks";

/** What the Library lists: its titles, or the series, authors or narrators of them. */
export type BrowseMode = "titles" | EntityListKind;

/** The part of the Library's state that the address holds. */
export interface LibraryAddress {
  /** The tab: the only format whose titles show, or `null` for every one. */
  format: WorkFormat | null;
  /** What is listed. */
  browse: BrowseMode;
  /** The search text; empty for none. */
  q: string;
  /** The filters in force. */
  filters: WorksFilters;
  /** Which libraries' books show. */
  place: LibraryPlace;
  /** The order. */
  sort: WorkSort;
  /** Whether every title shows instead of the shelves (See all of a shelf). */
  everything: boolean;
}

/** The lists other than the titles, as the address names them. */
const ENTITY_KINDS: readonly EntityListKind[] = ["series", "authors", "narrators"];

/** Page orders by the name the address gives them. */
const SORTS: Record<WorkSort, true> = {
  for_you: true,
  title: true,
  author: true,
  series: true,
  purchased: true,
  added: true,
  length: true,
};

/** Places with a fixed name; another library is `host:<host>`. */
const PLACES: readonly LibraryPlace[] = ["all", "this", "other", "yours"];

/** Most bytes the server takes in one filter value. */
const MAX_VALUE_BYTES = 256;

/** The address parameters the Library owns; each filter is one by its facet's name. */
export const LIBRARY_PARAMS: readonly string[] = [
  "format",
  "browse",
  "q",
  "place",
  "sort",
  "show",
  ...FILTER_LISTS.map(({ facet }) => facet),
];

/**
 * Whether the server takes a value under a facet. One it does not would
 * fail the whole list.
 *
 * @param facet - The facet.
 * @param value - The value the address names.
 * @returns Whether to filter by it.
 */
function takesValue(facet: WorkFacet, value: string): boolean {
  const named = NAMED_VALUES[facet];
  if (named) return named.some((option) => option.value === value);
  if (value === "") return facet === "series";
  // What the server's trim takes off, which is not quite what `trim()` does.
  if (/^\p{White_Space}|\p{White_Space}$/u.test(value)) return false;
  return new TextEncoder().encode(value).length <= MAX_VALUE_BYTES;
}

/**
 * Reads the Library's state from an address. What it does not know is
 * left out, so an old or mistyped link still opens the Library.
 *
 * @param search - The address's query, such as `?genre=horror&sort=added`.
 * @returns The state.
 */
export function readLibraryAddress(search: string): LibraryAddress {
  const params = new URLSearchParams(search);
  const browse = params.get("browse");
  const sort = params.get("sort");
  const place = params.get("place");
  const filters: WorksFilters = {};
  let room = MAX_WORKS_FILTER_VALUES;
  for (const { facet } of FILTER_LISTS) {
    const values = [...new Set(params.getAll(facet))].filter((value) => {
      const cost = filterCost(facet, value);
      if (!takesValue(facet, value) || cost > room) return false;
      room -= cost;
      return true;
    });
    if (values.length > 0) filters[facet] = values;
  }
  const format = parseFormat(params.get("format"));
  return {
    format,
    browse:
      ENTITY_KINDS.find(
        (kind) =>
          kind === browse &&
          browseChoices(format ? [format] : []).some((choice) => choice.value === browse),
      ) ?? "titles",
    q: params.get("q") ?? "",
    filters,
    place:
      PLACES.find((known) => known === place) ??
      (place?.startsWith("host:") ? (place as LibraryPlace) : "all"),
    sort: sort !== null && Object.hasOwn(SORTS, sort) ? (sort as WorkSort) : "title",
    everything: params.get("show") === "all",
  };
}

/**
 * Writes the Library's state into an address's query. What is as usual is
 * left out, and parameters of other parts of the app stay.
 *
 * @param search - The query now.
 * @param state - The Library's state.
 * @returns The new query, with its `?`, or an empty string.
 */
export function writeLibraryAddress(search: string, state: LibraryAddress): string {
  const params = new URLSearchParams(search);
  for (const name of LIBRARY_PARAMS) params.delete(name);
  if (state.format) params.set("format", state.format);
  if (state.browse !== "titles") params.set("browse", state.browse);
  if (state.q) params.set("q", state.q);
  for (const { facet } of FILTER_LISTS) {
    for (const value of state.filters[facet] ?? []) params.append(facet, value);
  }
  if (state.place !== "all") params.set("place", state.place);
  if (state.sort !== "title") params.set("sort", state.sort);
  if (state.everything) params.set("show", "all");
  const text = params.toString();
  return text ? `?${text}` : "";
}
