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

/** How often the matches of one set of results are asked for while some are being measured. */
const MATCH_ASKS = 5;

/** How long the first repeat waits; each later one waits that much more. */
const MATCH_PAUSE_MS = 3_000;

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

/**
 * Asks for the matches of the results that came without one, again until
 * the model has read them. Results stand without a mark when asking fails.
 *
 * @param hits - The results.
 * @param wanted - Whether the results are still shown; an answer that comes
 *   after they are gone is dropped, and nothing more is asked.
 * @param onFound - Takes the matches as they come, 0 to 100 by `work_key`.
 */
export async function followTasteMatches(
  hits: readonly CatalogSearchHit[],
  wanted: () => boolean,
  onFound: (matches: Record<string, number>) => void,
): Promise<void> {
  let waiting = hits.filter((hit) => hit.taste_match == null);
  for (let ask = 0; ask < MATCH_ASKS && waiting.length > 0; ask += 1) {
    if (ask > 0) await new Promise((done) => setTimeout(done, ask * MATCH_PAUSE_MS));
    if (!wanted()) return;
    let answer: TasteMatches;
    try {
      answer = await fetchTasteMatches(waiting.map(matchQuery));
    } catch {
      return;
    }
    if (!wanted()) return;
    const known = answer.matches;
    const found = waiting.flatMap((hit, i) => {
      const match = known[i];
      return match == null ? [] : [[hit.work_key, match] as const];
    });
    if (found.length > 0) onFound(Object.fromEntries(found));
    if (!answer.pending) return;
    waiting = waiting.filter((_, i) => known[i] == null);
  }
}
