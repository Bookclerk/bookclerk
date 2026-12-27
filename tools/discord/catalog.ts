// The global catalog, asked over a private binding (tools/catalog). It has
// no limit of its own there, so the limits are here: per person, per server
// and per day.

import { allowed, type Env } from "./env.ts";
import { type ClubBook, type Clubs } from "./clubs.ts";
import { isObject } from "./library-key.ts";
import { oneLine } from "./render.ts";

/** Most questions to the catalog a day, over all servers. */
export const DAILY_CALLS = 50_000;

/** How many of them suggestions may use, so commands still work after. */
export const DAILY_SUGGESTIONS = 40_000;

/** Books asked for as someone types. */
export const SUGGESTIONS = 10;

/** Shortest text worth looking up. */
const MIN_TEXT = 2;

/** Longest title or list of authors kept, in characters. */
export const MAX_BOOK_TEXT = 200;

/** Most authors named. */
const MAX_AUTHORS = 3;

/** Most books read from one answer. */
const MAX_BOOKS = 25;

/**
 * How long a suggestion or a lookup may take, in milliseconds. Discord drops
 * an interaction that is not answered within three seconds.
 */
const WAIT_MS = 2000;

/** The catalog Worker's `CatalogBooks` entrypoint, as far as it is used. */
export interface CatalogBooks {
  /**
   * Books whose title, author or series starts like a text.
   *
   * @param text - What was typed.
   * @param limit - Most books.
   * @returns A reply for {@link readBooks}.
   */
  suggest(text: string, limit: number): Promise<unknown>;
  /**
   * Books with an ISBN, an ASIN or a catalog id.
   *
   * @param text - What was typed.
   * @returns A reply for {@link readBooks}.
   */
  find(text: string): Promise<unknown>;
}

/** A book of the catalog. */
export type CatalogBook = ClubBook & {
  /** Its work id. */
  readonly work: string;
};

/**
 * Reads an answer of the catalog. A book without a usable id or title is
 * left out.
 *
 * @param reply - `{ ok: true, value: [...] }`, or a refusal.
 * @returns The books, or undefined for a refusal or anything else.
 */
export function readBooks(reply: unknown): CatalogBook[] | undefined {
  if (!isObject(reply) || reply["ok"] !== true || !Array.isArray(reply["value"])) return undefined;
  const books: CatalogBook[] = [];
  for (const entry of (reply["value"] as unknown[]).slice(0, MAX_BOOKS)) {
    if (!isObject(entry)) continue;
    const { id, title, authors } = entry;
    if (typeof id !== "string" || !/^W[0-9A-HJKMNP-TV-Z]{26}$/.test(id)) continue;
    const shown = typeof title === "string" ? oneLine(title, MAX_BOOK_TEXT) : "";
    if (shown === "") continue;
    const names = (Array.isArray(authors) ? (authors as unknown[]) : [])
      .filter((name): name is string => typeof name === "string")
      .map((name) => oneLine(name, MAX_BOOK_TEXT))
      .filter((name) => name !== "")
      .slice(0, MAX_AUTHORS);
    books.push({ work: id, title: shown, authors: oneLine(names.join(", "), MAX_BOOK_TEXT) });
  }
  return books;
}

/**
 * Waits for an answer, but not for long.
 *
 * @param answer - The answer.
 * @returns Its books, or undefined when it failed or took too long.
 */
async function within(answer: Promise<unknown>): Promise<CatalogBook[] | undefined> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const late = new Promise<undefined>((done) => {
    timer = setTimeout(() => done(undefined), WAIT_MS);
  });
  try {
    return readBooks(await Promise.race([answer, late]));
  } catch {
    return undefined;
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Books that match what a person is typing.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param user - Who types.
 * @param guild - The server they type in.
 * @param text - What they typed so far.
 * @returns The books; none when a limit is reached or the catalog is away.
 */
export async function suggestBooks(
  env: Env,
  clubs: Clubs,
  user: string,
  guild: string,
  text: string,
): Promise<readonly CatalogBook[]> {
  if (env.CATALOG === undefined || text.length < MIN_TEXT) return [];
  if (!(await allowed(env.LIMIT_SUGGEST, user))) return [];
  if (!(await allowed(env.LIMIT_CLUB, guild))) return [];
  if (!(await clubs.countCall(DAILY_SUGGESTIONS))) return [];
  return (await within(env.CATALOG.suggest(text, SUGGESTIONS))) ?? [];
}

/**
 * The book with an ISBN, an ASIN or a catalog id.
 *
 * @param env - Bindings.
 * @param clubs - Counts the day's questions.
 * @param guild - The server that asks.
 * @param text - What was typed or chosen.
 * @returns The book, `none` when the catalog knows no such id, or `away`
 *   when it could not be asked.
 */
export async function findBook(
  env: Env,
  clubs: Clubs,
  guild: string,
  text: string,
): Promise<CatalogBook | "none" | "away"> {
  if (env.CATALOG === undefined) return "away";
  if (!(await allowed(env.LIMIT_CLUB, guild))) return "away";
  if (!(await clubs.countCall(DAILY_CALLS))) return "away";
  let refused = false;
  const reply = env.CATALOG.find(text).then((value) => {
    // "Not an id" is an answer too.
    refused = isObject(value) && value["ok"] === false && value["reason"] === "invalid";
    return value;
  });
  const books = await within(reply);
  if (refused) return "none";
  return books === undefined ? "away" : (books[0] ?? "none");
}
