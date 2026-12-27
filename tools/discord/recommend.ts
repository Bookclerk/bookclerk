// `/recommend` with a theme: books of the global catalog for anyone, with or
// without a library. In a server, what the club nominated and picked moves
// books that resemble it up. Nothing about a single person is used.

import { RESPONSE, type Context, type FirstAnswer } from "./answers.ts";
import {
  bookDetails,
  MAX_BOOKS,
  searchTheme,
  type BookDetails,
  type FoundBook,
} from "./catalog.ts";
import { editAnswer } from "./discord.ts";
import type { Origin } from "./interactions.ts";
import {
  CLUB_TEXT,
  EPHEMERAL,
  message,
  themeMessage,
  type Message,
  type Recommended,
} from "./render.ts";

/** Most books in one answer, as many as a row of buttons holds. */
export const RECOMMENDED = 5;

/** How far resembling the club's books can lift a score from 0 to 1. */
const CLUB_WEIGHT = 0.2;

/** Genres that nearly every book has, which say nothing about a club. */
const COMMON: ReadonlySet<string> = new Set(["fiction", "general", "nonfiction", "non-fiction"]);

/**
 * The genres of a book that tell it from others.
 *
 * @param details - What is known about it.
 * @returns The genres in lower case.
 */
function telling(details: BookDetails | undefined): ReadonlySet<string> {
  const genres = (details?.genres ?? []).map((genre) => genre.toLowerCase());
  return new Set(genres.filter((genre) => !COMMON.has(genre)));
}

/**
 * Orders the books a search found by its score, lifted for books that share
 * genres with the club's.
 *
 * @param found - The books.
 * @param details - What is known about them and about the club's books.
 * @param club - Work ids of the club's books. They are left out.
 * @returns The books, the best first.
 */
export function rank(
  found: readonly FoundBook[],
  details: ReadonlyMap<string, BookDetails>,
  club: readonly string[],
): FoundBook[] {
  // A genre counts for the share of the club's books that have it, so one
  // odd nomination does not steer every later answer.
  const shares = new Map<string, number>();
  const known = club.map((work) => telling(details.get(work))).filter((one) => one.size > 0);
  for (const genres of known)
    for (const genre of genres) shares.set(genre, (shares.get(genre) ?? 0) + 1 / known.length);
  const lifted = found
    .filter((book) => !club.includes(book.work))
    .map((book) => {
      const own = [...telling(details.get(book.work))].map((genre) => shares.get(genre) ?? 0);
      return { book, score: book.score + CLUB_WEIGHT * Math.max(0, ...own) };
    });
  return lifted.toSorted((a, b) => b.score - a.score).map((one) => one.book);
}

/**
 * Finds the books for a theme.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks, and where.
 * @param theme - What about.
 * @returns The message to show.
 */
async function answer(context: Context, origin: Origin, theme: string): Promise<Message> {
  const { env, clubs } = context;
  const guild = origin.server?.guild;
  const found = await searchTheme(env, clubs, guild ?? origin.user.id, theme);
  if (found === undefined) return message(CLUB_TEXT.noTheme);
  const club = guild === undefined ? [] : await clubs.works(guild, MAX_BOOKS);
  const asked = [found.map((book) => book.work), club];
  const [theirs, ours] = await Promise.all(asked.map((works) => bookDetails(env, clubs, works)));
  const details = new Map([...(theirs ?? []), ...(ours ?? [])]);
  const books = rank(found, details, club)
    .slice(0, RECOMMENDED)
    .map((book): Recommended => ({ book, details: details.get(book.work) }));
  if (books.length === 0) return message(CLUB_TEXT.nothingFound);
  return themeMessage(theme, books, guild !== undefined);
}

/**
 * `/recommend` with a theme. In a server everyone sees the answer.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks, and where.
 * @param theme - What about.
 * @returns The first answer, a note that the bot is working.
 */
export function recommendTheme(context: Context, origin: Origin, theme: string): FirstAnswer {
  const work = async (): Promise<void> => {
    await editAnswer(origin.application, origin.token, await answer(context, origin, theme));
  };
  context.later(work());
  const flags = origin.server === undefined ? EPHEMERAL : 0;
  return { type: RESPONSE.deferred, data: { flags } };
}
