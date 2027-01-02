// `/recommend` with a theme: books of the global catalog for anyone, with or
// without a library. In a server, what the club nominated and picked moves
// books that resemble it up, and so do its linked members' tastes (tastes.ts).

import { describeTheme } from "../catalog/recommendation.ts";
import {
  before,
  GLOBAL_EDIT_ATTEMPT_MS,
  GLOBAL_MS,
  RESPONSE,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import {
  bookDetails,
  MAX_BOOKS,
  searchTheme,
  type BookDetails,
  type FoundBook,
} from "./catalog.ts";
import { editAnswer } from "./discord.ts";
import type { BookList } from "./frames.ts";
import type { Origin } from "./interactions.ts";
import { askedBook, clubTaste } from "./tastes.ts";
import { relatedBooks, shortlist, themeScores, titleKey, titleMatch } from "./theme.ts";
import {
  CLUB_TEXT,
  EPHEMERAL,
  message,
  themeMessage,
  type Message,
  type Recommended,
} from "./render.ts";

/** Empty global requests must never disclose the reader's personal picks. */
export const GLOBAL_QUERY_REQUIRED =
  "Add a query to search the global catalog, or use `/recommend` without a scope for library picks.";

/** Most books in one answer, as many as a row of buttons holds. */
export const RECOMMENDED = 5;

/** Keep the library's query rank, showing a title and credit only once. */
export function libraryRecommendations(list: BookList): BookList {
  const seen = new Set<string>();
  const distinct = list.books.filter(({ title, authors }) => {
    const key = JSON.stringify([title, authors]).toLowerCase();
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
  const books = distinct.slice(0, RECOMMENDED);
  return { books, more: list.more + distinct.length - books.length };
}

/**
 * Give a cold related-title search up to ten seconds while preserving at
 * least five for metadata. Skip a second charge if it has under three
 * seconds to return useful matches. Both reads share the original budget.
 *
 * @param now - Start of the optional search in Unix milliseconds.
 * @param deadline - End of the original command's read budget.
 * @returns The optional search deadline, or undefined when there is too little time.
 */
export function relatedDeadline(now: number, deadline: number): number | undefined {
  const until = Math.min(now + 10_000, deadline - 5000);
  return until - now >= 3000 ? until : undefined;
}

/** How far resembling the club's books can lift a score from 0 to 1. */
const CLUB_WEIGHT = 0.2;

/** How far the members' tastes can lift a score, or lower it. */
const TASTE_WEIGHT = 0.2;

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
 * Leave room for different reads on the five-book shelf. Stationery often
 * appears under dozens of product names with the same long slogan. Keep
 * those variants in reserve, along with repeated titles. A known series,
 * audiobook or description is evidence against the stationery heuristic.
 *
 * @param ranked - Candidates in the order the club would prefer them.
 * @param details - Optional facts already read for the club comparison.
 * @returns Distinct suggestions first, preserving score order in each group.
 */
function varied(ranked: FoundBook[], details: ReadonlyMap<string, BookDetails>): FoundBook[] {
  const variants = new Map<string, Set<string>>();
  const candidates = ranked.map((book) => {
    const { words, title } = titleKey(book.title);
    const facts = details.get(book.work);
    if (words.length <= 6 || facts?.audio || facts?.description || facts?.series)
      return { book, title };
    const ending = words.slice(-6).join(" ");
    const group = variants.get(ending) ?? new Set<string>();
    group.add(title);
    variants.set(ending, group);
    return { book, title, group };
  });
  const seen = new Set<string>();
  const first: FoundBook[] = [];
  const reserve: FoundBook[] = [];
  for (const { book, title, group } of candidates) {
    if (seen.has(title) || (group && group.size >= 3)) reserve.push(book);
    else {
      seen.add(title);
      first.push(book);
    }
  }
  return first.concat(reserve);
}

/**
 * Orders the books a search found by its score, lifted for books that share
 * genres with the club's and for books its members would like.
 *
 * @param found - The books.
 * @param details - What is known about them and about the club's books.
 * @param club - Work ids of all the club's books. They are left out.
 * @param tastes - How far the members' tastes lift a book, -1 to 1, by work
 *   id.
 * @returns The books, the best first.
 */
export function rank(
  found: readonly FoundBook[],
  details: ReadonlyMap<string, BookDetails>,
  club: readonly string[],
  tastes: ReadonlyMap<string, number> = new Map(),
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
      const liked = TASTE_WEIGHT * (tastes.get(book.work) ?? 0);
      return { book, score: book.score + CLUB_WEIGHT * Math.max(0, ...own) + liked };
    });
  return varied(
    lifted.toSorted((a, b) => b.score - a.score).map((one) => one.book),
    details,
  );
}

/**
 * The server whose club an answer is for.
 *
 * @param origin - Who asks, and where.
 * @returns The server's id. Undefined in a direct message, and in a server
 *   that never added the bot, where the other club commands do not exist.
 */
function clubOf(origin: Origin): string | undefined {
  return origin.server?.installed === true ? origin.server.guild : undefined;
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
  const { user } = origin;
  const guild = clubOf(origin);
  const deadline = Date.now() + GLOBAL_MS;
  const found = await searchTheme(env, clubs, user.id, guild, theme, deadline);
  if (found === undefined) return message(CLUB_TEXT.noTheme);
  // The catalog owns retrieval. Use its same intent only for ranking the results.
  const idea = describeTheme(theme);
  const club = guild === undefined ? [] : await before(deadline, () => clubs.works(guild));
  const match = idea ? undefined : titleMatch(theme, found);
  // Charge one optional search to the usual reader, club and daily limits.
  const until = relatedDeadline(Date.now(), deadline);
  const related =
    match && until !== undefined
      ? await searchTheme(env, clubs, user.id, guild, match.query, until, "related").catch(
          () => undefined,
        )
      : undefined;
  // The ranked shelf already has titles and authors. Losing an optional
  // lookup should only cost its descriptions or its ranking adjustment.
  // Sales and plot evidence can sit farther down the same results page.
  // Keep that full batch within the existing metadata read budget.
  const candidates = match
    ? relatedBooks(match, [...found, ...(related ?? [])], club)
    : idea && !idea.reception
      ? shortlist(found, club)
      : found;
  const asked = [candidates.map((book) => book.work), club.slice(0, MAX_BOOKS)];
  const [theirs, ours] = await Promise.all(
    asked.map((works) =>
      bookDetails(env, clubs, works, deadline, "recommend").catch(() => undefined),
    ),
  );
  const details = new Map([...(theirs ?? []), ...(ours ?? [])]);
  const scored = themeScores(idea, candidates, details, match, theme);
  const ranked = rank(scored, details, club);
  const tastes =
    guild === undefined
      ? undefined
      : await clubTaste(
          context,
          guild,
          ranked.map((book) => ({
            work: book.work,
            asked: askedBook(book, details.get(book.work)),
          })),
          deadline,
        ).catch(() => undefined);
  const books = rank(scored, details, club, tastes)
    .slice(0, RECOMMENDED)
    .map((book): Recommended => ({ book, details: details.get(book.work) }));
  if (books.length === 0) return message(CLUB_TEXT.nothingFound);
  return themeMessage(theme, books, {
    cards: true,
    buttons: guild !== undefined,
  });
}

/**
 * `/recommend` with an explicit catalog query. Shared unless the reader opts out.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks, and where.
 * @param theme - What about.
 * @param hidden - Whether to keep this lookup private.
 * @returns The first answer, a note that the bot is working.
 */
export function recommendTheme(
  context: Context,
  origin: Origin,
  theme: string,
  hidden = false,
): FirstAnswer {
  const work = async (): Promise<void> => {
    // Whatever goes wrong, the note must not stay.
    const shown = await answer(context, origin, theme).catch(() => message(CLUB_TEXT.noTheme));
    await editAnswer(origin.application, origin.token, shown, GLOBAL_EDIT_ATTEMPT_MS);
  };
  context.later(work());
  const flags = hidden ? EPHEMERAL : 0;
  return { type: RESPONSE.deferred, data: { flags } };
}
