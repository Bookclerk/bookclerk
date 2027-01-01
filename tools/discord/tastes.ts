// What libraries say about books someone may like (docs/adr/discord-bot.md,
// decisions 19 and 20): how a list goes with the tastes of a club's linked
// members, and how one book goes with the person who asks. The library
// compares, the bot only hears the result and keeps none of it.

import { before, RESPONSE, say, type Context, type FirstAnswer } from "./answers.ts";
import { lookUp, type BookDetails, type CatalogBook } from "./catalog.ts";
import { editAnswer } from "./discord.ts";
import { allowed, type Env } from "./env.ts";
import { MAX_FRAME, type AskedBook, type Taste } from "./frames.ts";
import type { Origin } from "./interactions.ts";
import {
  CLUB_TEXT,
  EPHEMERAL,
  message,
  oneLine,
  refusedMessage,
  suitsMessage,
  TEXT,
  type Message,
} from "./render.ts";
import type { LibraryRow } from "./routing.ts";

/**
 * Fewest members who must have an opinion on a book before it counts. With
 * fewer, a changed order could tell one of them something about another.
 */
export const MIN_OPINIONS = 3;

/** Most members asked for one answer. */
export const MAX_ASKED = 12;

/** Most members asked of one library, which answers few such questions a minute. */
export const MAX_PER_LIBRARY = 4;

/** How long the members' libraries may take, in milliseconds. */
const TASTE_WAIT_MS = 8000;

/**
 * Largest list of books sent, in UTF-8 bytes. It leaves room for the rest of
 * the message.
 */
const MAX_LIST_BYTES = MAX_FRAME - 512;

/** What an opinion counts. */
const COUNTS = { likely: 1, neutral: 0, unlikely: -1 } as const;

/**
 * A book as a library is asked about it.
 *
 * @param book - The book.
 * @param details - What the catalog knows about it.
 * @returns What tells the library which book it is and what it is about.
 */
export function askedBook(book: CatalogBook, details: BookDetails | undefined): AskedBook {
  const { asin, isbn } = details ?? {};
  const words = {
    authors: book.authors,
    series: details?.series ?? "",
    genres: oneLine(details?.genres.slice(0, 8).join(", ") ?? "", 200),
    description: details?.description ?? "",
  };
  return {
    title: book.title,
    ...(asin === undefined ? {} : { asin }),
    ...(isbn === undefined ? {} : { isbn }),
    ...Object.fromEntries(Object.entries(words).filter(([, text]) => text !== "")),
  };
}

/**
 * Shortens a list until it fits in one message. The books at its end lose
 * their descriptions first, then their genres and series.
 *
 * @param books - The books, the most important first.
 * @returns As many as fit, in the same order.
 */
export function fitting(books: readonly AskedBook[]): AskedBook[] {
  const kept = [...books];
  const bytes = (): number => new TextEncoder().encode(JSON.stringify(kept)).length;
  for (const field of ["description", "genres", "series"] as const)
    for (let at = kept.length - 1; at >= 0 && bytes() > MAX_LIST_BYTES; at--) {
      const { [field]: _, ...rest } = kept[at] ?? { title: "" };
      kept[at] = rest;
    }
  while (bytes() > MAX_LIST_BYTES) kept.pop();
  return kept;
}

/**
 * How far a club's opinions lift each book.
 *
 * @param opinions - One list per member, in the order of the books.
 * @param count - How many books there are.
 * @returns From -1, when nobody would like it, to 1; 0 without enough
 *   opinions.
 */
export function agreement(opinions: readonly (readonly Taste[])[], count: number): number[] {
  return Array.from({ length: count }, (_, at) => {
    const known = opinions
      .map((one) => one[at] ?? "unknown")
      .filter((taste) => taste !== "unknown")
      .map((taste): number => COUNTS[taste]);
    if (known.length < MIN_OPINIONS) return 0;
    return known.reduce((sum, one) => sum + one, 0) / known.length;
  });
}

/**
 * Asks the libraries of a club's linked members how books go with their
 * tastes. What each one answers is used here and nowhere else.
 *
 * @param context - Bindings and database.
 * @param guild - The server.
 * @param books - The books, the most important first.
 * @param deadline - Last instant for the recommendation's reads, Unix milliseconds.
 * @returns How far each book is lifted, by work id. Empty when too few
 *   members could be asked.
 */
export async function clubTaste(
  context: Context,
  guild: string,
  books: readonly { readonly work: string; readonly asked: AskedBook }[],
  deadline: number,
): Promise<ReadonlyMap<string, number>> {
  const { env, routing } = context;
  const members = await before(deadline, () => routing.tasters(guild, MAX_ASKED, MAX_PER_LIBRARY));
  if (members.length < MIN_OPINIONS || books.length === 0) return new Map();
  const list = fitting(books.map((book) => book.asked));
  const answers = await Promise.all(
    members.map(async ({ user, library }): Promise<readonly Taste[]> => {
      try {
        if (!(await before(deadline, () => allowed(env.LIMIT_TASTES, library)))) return [];
        const question = { kind: "tastes", books: list } as const;
        const wait = Math.min(TASTE_WAIT_MS, deadline - Date.now());
        const got = await before(
          deadline,
          async () => env.LIBRARIES.getByName(library).exchange(user, question, wait),
          wait,
        );
        return typeof got === "object" && got.kind === "tastes" ? got.books : [];
      } catch {
        // One library that fails must not take the answer from the club.
        return [];
      }
    }),
  );
  const lifts = agreement(answers, books.length);
  return new Map(books.map(({ work }, at) => [work, lifts[at] ?? 0]));
}

/**
 * Asks a person's library about one book.
 *
 * @param env - Bindings.
 * @param user - Who asks.
 * @param library - Their library.
 * @param found - The book and what the catalog knows about it.
 * @param found.book - The book.
 * @param found.details - What the catalog knows about it.
 * @returns The message to show.
 */
async function suits(
  env: Env,
  user: string,
  library: LibraryRow,
  { book, details }: { book: CatalogBook; details: BookDetails | undefined },
): Promise<Message> {
  const [asked = { title: book.title }] = fitting([askedBook(book, details)]);
  const question = { kind: "suits", book: asked } as const;
  const answer = await env.LIBRARIES.getByName(library.id).exchange(user, question);
  if (typeof answer === "string") return message(TEXT[answer]);
  if (answer.kind === "refused") return refusedMessage(answer.reason);
  return answer.kind === "suits"
    ? suitsMessage(library.name, book, answer)
    : refusedMessage("failed");
}

/**
 * The menu under recommended books: how one goes with the person who chose
 * it, whether they have it, and what it costs. Only they see the answer.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks.
 * @param library - Their library, or undefined when they linked none.
 * @param work - The book's work id.
 * @returns The first answer, a note that the bot is working.
 */
export async function onSuits(
  context: Context,
  origin: Origin,
  library: LibraryRow | undefined,
  work: string,
): Promise<FirstAnswer> {
  const { env, clubs } = context;
  if (library === undefined) return say(TEXT.noLink);
  if (!(await allowed(env.LIMIT_COMMANDS, origin.user.id))) return say(TEXT.tooManyTries);
  const answer = async (): Promise<Message> => {
    const found = await lookUp(env, clubs, origin.user.id, work);
    return found === undefined
      ? message(CLUB_TEXT.noDetails)
      : suits(env, origin.user.id, library, found);
  };
  context.later(
    answer()
      // Whatever goes wrong, the note must not stay.
      .catch(() => refusedMessage("failed"))
      .then((shown) => editAnswer(origin.application, origin.token, shown)),
  );
  return { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
}
