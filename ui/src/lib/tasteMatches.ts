/**
 * The matches of store results that came without one: the library's model
 * reads a book it has not met only after the page has shown it.
 *
 * @module
 */
import {
  fetchWithTimeout,
  parseJson,
  type CatalogSearchHit,
  type TasteRadarQuery,
} from "@/lib/api";
import { utf8Length, utf8Start } from "@/lib/utf8";

/** Most books one request asks about; the server refuses more. */
const MATCHES_AT_ONCE = 48;

/** Most bytes a book's title, authors, series, genres and description may take together. */
const BOOK_BYTES = 16 * 1024;

/** How long a match request may take, in milliseconds. */
const MATCHES_TIMEOUT_MS = 10_000;

/** What the server knows of the books asked about. */
export interface TasteMatches {
  /** For each book in turn, 0 to 100, or `null` when no match is known. */
  matches: (number | null)[];
  /** Whether some of the unknown ones are being measured: ask again soon. */
  pending: boolean;
}

/**
 * What a store result is asked about by: its library work, or its text,
 * whole where the server takes it so that it is measured as the server's own
 * ordering measures it. Only the description of a book over
 * {@link BOOK_BYTES} is cut.
 *
 * @param hit - The result.
 * @returns The book, as the taste radar names one.
 */
export function matchQuery(hit: CatalogSearchHit): TasteRadarQuery {
  const rest = [hit.title, hit.authors, hit.series, hit.genres];
  const room = BOOK_BYTES - rest.reduce((sum, text) => sum + utf8Length(text), 0);
  return {
    work_id: hit.library_work_id ?? null,
    title: hit.title,
    authors: hit.authors ?? null,
    series: hit.series ?? null,
    genres: hit.genres ?? null,
    description: hit.description ? utf8Start(hit.description, room) : null,
  };
}

/**
 * Asks how well books match the viewer's taste.
 *
 * @param books - The books; those past the most one request takes are left out.
 * @returns A match for each book asked about, and whether more are coming.
 */
export async function fetchTasteMatches(books: readonly TasteRadarQuery[]): Promise<TasteMatches> {
  const res = await fetchWithTimeout(
    "/api/discover/taste/matches",
    {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ books: books.slice(0, MATCHES_AT_ONCE) }),
    },
    MATCHES_TIMEOUT_MS,
    "Taste match",
  );
  return parseJson(res);
}
