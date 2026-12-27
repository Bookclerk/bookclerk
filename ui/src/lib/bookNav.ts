/**
 * Opening a book's page from anywhere in the app, and hearing on the page
 * behind it what was changed there.
 *
 * @module
 */
import { createContext, useContext, useEffect } from "react";
import type { TasteRadarExample, WorkSummary } from "@/lib/api";
import { pathForBook, type BookRoute, type BookSeed } from "@/lib/bookRoute";
import type { CatalogTitle } from "@/lib/catalogTitle";
import { useLatest } from "@/lib/hooks";

/** Opens a book's page, with what is already known about the book. */
export type OpenBook = (route: BookRoute, seed?: BookSeed) => void;

/**
 * Opens the page with a full load, for a surface outside the app shell
 * (a story, say), where no provider gives the in-app navigation.
 *
 * @param route - The book to open.
 */
function loadBookPage(route: BookRoute): void {
  window.location.assign(pathForBook(route));
}

/** How a cover or title opens its book: the app shell provides in-app navigation. */
export const BookNavContext = createContext<OpenBook>(loadBookPage);

/**
 * The function that opens a book's page.
 *
 * @returns The app's navigation, or a full page load outside the app.
 */
export function useOpenBook(): OpenBook {
  return useContext(BookNavContext);
}

/**
 * A Library row as the title its book page starts from.
 *
 * @param work - The row, or as much of it as the caller has.
 * @returns The title, naming the held work.
 */
export function titleFromWork(
  work: Pick<WorkSummary, "id" | "title" | "cover_path"> &
    Partial<Pick<WorkSummary, "authors" | "series" | "series_position" | "length_minutes">>,
): CatalogTitle {
  return {
    work_key: "",
    title: work.title,
    authors: work.authors ?? null,
    narrators: null,
    series: work.series ?? null,
    series_index: work.series_position ?? null,
    asin: null,
    isbn: null,
    cover_url: null,
    cover_path: work.cover_path,
    store_editions: [],
    sources: [],
    length_minutes: work.length_minutes ?? null,
    library_work_id: work.id,
  };
}

/**
 * One of a taste radar's nearest books as the title its book page starts
 * from. Only a held one names a library work: a wish is for a book the
 * library does not have.
 *
 * @param example - The book, as the radar lists it.
 * @returns The title.
 */
export function titleFromExample(example: TasteRadarExample): CatalogTitle {
  const title = titleFromWork({
    id: example.work_id,
    title: example.title,
    cover_path: example.cover_path ?? null,
  });
  return example.held
    ? title
    : { ...title, library_work_id: undefined, catalog_work_id: example.work_id };
}

/** What a book page can change that other pages show. */
export type BookChange = "wish" | "library";

/** Who wants to hear of changes made on a book page. */
const listeners = new Set<(change: BookChange) => void>();

/**
 * Tells the page behind a book page that something it may show changed.
 *
 * @param change - `wish` for the patron's wishes; `library` for a held book's
 *   acquire state or the patron's own state of it.
 */
export function announceBookChange(change: BookChange): void {
  for (const listener of listeners) listener(change);
}

/**
 * Runs `heard` whenever a book page changes something. The page a book was
 * opened from stays loaded behind it, and reads again what changed.
 *
 * @param heard - Called with what changed.
 */
export function useBookChanges(heard: (change: BookChange) => void): void {
  const latest = useLatest(heard);
  useEffect(() => {
    const listener = (change: BookChange) => latest.current(change);
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, [latest]);
}
