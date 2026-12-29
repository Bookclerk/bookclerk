/**
 * What the Library's list offers for the formats it shows: its orders and
 * its columns.
 *
 * @module
 */
import type { WorkFormat, WorkSort } from "@/lib/api";
import { traitsOf, type TitleTraits } from "@/lib/formats";

/** Page orders; a search orders by relevance instead. */
const SORT_OPTIONS: { value: WorkSort; label: string }[] = [
  { value: "for_you", label: "For you" },
  { value: "title", label: "Title" },
  { value: "author", label: "Author" },
  { value: "series", label: "Series" },
  { value: "purchased", label: "Purchase date" },
  { value: "added", label: "Date added" },
  { value: "length", label: "Duration" },
];

/**
 * The orders titles of some formats have, each named as they would.
 *
 * @param shown - The formats of the titles; empty while unknown.
 * @param personal - Whether the viewer has a taste of their own to order by.
 * @returns The orders, in the menu's order.
 */
export function sortChoices(
  shown: readonly WorkFormat[],
  personal: boolean,
): { value: WorkSort; label: string }[] {
  const { narrated, inSeries, maker } = traitsOf(shown);
  return SORT_OPTIONS.flatMap((option) => {
    switch (option.value) {
      case "for_you":
        return personal ? [option] : [];
      case "author":
        return [{ ...option, label: maker }];
      case "series":
        return inSeries ? [option] : [];
      case "length":
        return narrated ? [option] : [];
      case "title":
      case "purchased":
      case "added":
        return [option];
    }
  });
}

/**
 * The widths of a wide list's columns: cover, title, narrator, series,
 * length, format, store, status, buttons. One that no title has anything
 * for is left out, and the others share its room.
 *
 * @param traits - What the titles have to tell.
 * @returns The value of `--list-columns`, which the list sets.
 */
export function listColumns(traits: TitleTraits): string {
  const { narrated, inSeries } = traits;
  return [
    "3rem minmax(0,2.3fr)",
    narrated ? "minmax(0,1.1fr)" : "",
    inSeries ? "minmax(0,1.1fr)" : "",
    narrated ? "4.5rem" : "",
    "minmax(6.5rem,0.8fr) minmax(0,0.8fr) minmax(0,1.7fr) 7rem",
  ]
    .filter(Boolean)
    .join(" ");
}
