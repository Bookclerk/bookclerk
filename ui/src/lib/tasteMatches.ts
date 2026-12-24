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

/** Most books one request asks about; the server refuses more. */
const MATCHES_AT_ONCE = 48;

/** Most characters of a description sent for a match; the daemon reads fewer. */
const DESCRIPTION_CHARS = 2000;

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
 * The start of a description, never ending in half of a character: the
 * server refuses the whole request over one.
 *
 * @param text - The description.
 * @returns At most {@link DESCRIPTION_CHARS} of it.
 */
function descriptionStart(text: string): string {
  return text.slice(0, DESCRIPTION_CHARS).replace(/[\uD800-\uDBFF]$/, "");
}

/**
 * What a store result is asked about by: its library work, or its text.
 *
 * @param hit - The result.
 * @returns The book, as the taste radar names one.
 */
export function matchQuery(hit: CatalogSearchHit): TasteRadarQuery {
  return {
    work_id: hit.library_work_id ?? null,
    title: hit.title,
    authors: hit.authors ?? null,
    series: hit.series ?? null,
    genres: hit.genres ?? null,
    description: hit.description ? descriptionStart(hit.description) : null,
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
