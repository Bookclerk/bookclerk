/**
 * What the library answers to a question from Discord. The host decides who
 * someone is and what they may see; this module only asks it.
 */

import type {
  DiscoverBinding,
  LibraryBinding,
  PatronsBinding,
} from "@bookclerk/plugin-sdk/workerd";
import {
  MAX_BOOKS,
  type Answer,
  type AskedBook,
  type Book,
  type Question,
  type Refusal,
  type Taste,
} from "./frames.ts";
import { oneLine } from "./settings.ts";
import type { Agreed, Store } from "./store.ts";

/**
 * How long the stores may take to say what a book costs, in milliseconds. The
 * plugin gets one message after the other, so everyone's next question waits
 * for it; the bot gives a question 20 seconds.
 */
const PRICE_MS = 5000;

/** Longest title, name or series sent, in UTF-16 code units. */
const MAX_WORDS = 200;

/** Most authors or narrators sent of a book. */
const MAX_NAMES = 5;

/** Matches counted for a search. */
const MAX_FOUND = 50;

/**
 * Shelves read for one answer. The host allows a plugin 20 such calls a
 * minute, over all patrons.
 */
const MAX_SHELVES = 2;

/** Longest label the host takes for a linked account, in UTF-8 bytes. */
const MAX_LABEL_BYTES = 128;

/**
 * From this match on, a club is told that a member would likely enjoy a book.
 * In a library of 1,750 works, 44% of its owner's books reached it and 14% of
 * others.
 */
const LIKELY = 80;

/** Below this match, a club is told that a member likely would not. */
const UNLIKELY = 40;

/** Longest address the bot takes, in UTF-16 code units. */
const MAX_ADDRESS = 500;

/** What answering needs. */
export interface Desk {
  /** Who is linked. */
  readonly patrons: PatronsBinding | undefined;
  /** The library's books. */
  readonly library: LibraryBinding | undefined;
  /** What is recommended, when an administrator allowed it. */
  readonly discover: DiscoverBinding | undefined;
  /** The plugin's database. */
  readonly store: Store;
  /** Unix milliseconds. */
  readonly now: number;
}

/**
 * A refusal.
 *
 * @param reason - Why.
 * @returns The answer.
 */
function refused(reason: Refusal): Answer {
  return { kind: "refused", reason };
}

/**
 * The code of an error the host threw.
 *
 * @param error - Anything thrown.
 * @returns The code, or an empty string.
 */
export function codeOf(error: unknown): string {
  const code: unknown = (error as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : "";
}

/**
 * Names as the bot takes them.
 *
 * @param names - The names.
 * @returns At most {@link MAX_NAMES}, without empty ones.
 */
export function namesOf(names: readonly string[]): string[] {
  return names
    .map((name) => oneLine(name, MAX_WORDS))
    .filter((name) => name !== "")
    .slice(0, MAX_NAMES);
}

/**
 * A title as the bot takes it.
 *
 * @param title - The title.
 * @returns The title, never empty.
 */
export function titleOf(title: string): string {
  const line = oneLine(title, MAX_WORDS);
  return line === "" ? "Untitled" : line;
}

/**
 * A listed book as the bot takes it. A list shows titles and authors only.
 *
 * @param book - The book.
 * @returns The book.
 */
function listed(book: { readonly title: string; readonly authors?: string }): Book {
  return { title: titleOf(book.title), authors: namesOf([book.authors ?? ""]) };
}

/**
 * Finds books in the library that this patron may see.
 *
 * @param desk - The bindings.
 * @param patron - Whose view.
 * @param query - What they typed.
 * @returns The first matches, and how many of the next ones there are.
 */
async function search(desk: Desk, patron: string, query: string): Promise<Answer> {
  const books = desk.library?.books;
  if (books === undefined) return refused("failed");
  const words = oneLine(query, MAX_WORDS);
  if (words === "") return { kind: "books", books: [], more: 0 };
  const page = await books.search({ query: words, forPatron: patron, limit: MAX_FOUND });
  return {
    kind: "books",
    books: page.books.slice(0, MAX_BOOKS).map(listed),
    more: Math.max(0, page.books.length - MAX_BOOKS),
  };
}

/**
 * What the library recommends to this patron, from their first shelves.
 *
 * @param desk - The bindings.
 * @param patron - Who asked.
 * @returns Books, each once.
 */
async function recommend(desk: Desk, patron: string): Promise<Answer> {
  const shelves = desk.discover?.shelves;
  if (shelves === undefined) return refused("not_allowed");
  const found = new Map<string, Book>();
  const some = (await shelves.list(patron)).filter((shelf) => shelf.books > 0);
  for (const { shelfId } of some.slice(0, MAX_SHELVES)) {
    if (found.size >= MAX_BOOKS) break;
    let page;
    try {
      page = await shelves.get({ patronId: patron, shelfId, limit: MAX_BOOKS });
    } catch (error) {
      // A new ranking can end a shelf. After another failure, some books are
      // better than none.
      if (codeOf(error) === "not_found") continue;
      if (found.size > 0) break;
      throw error;
    }
    for (const book of page.books.map(listed)) {
      const key = JSON.stringify([book.title, book.authors]);
      if (found.size < MAX_BOOKS && !found.has(key)) found.set(key, book);
    }
  }
  return { kind: "books", books: [...found.values()], more: 0 };
}

/**
 * How books go with this patron's taste, for a club. Only a rough word per
 * book leaves the library, never the match itself, what it has or a title.
 *
 * @param desk - The bindings.
 * @param patron - Whose taste.
 * @param books - The books.
 * @returns A word for each book, in their order.
 */
async function tastes(desk: Desk, patron: string, books: readonly AskedBook[]): Promise<Answer> {
  const matches = desk.discover?.matches;
  if (matches === undefined) return refused("not_allowed");
  const found = await matches({ patronId: patron, books: [...books] });
  const word = ({ known, percent }: (typeof found)[number]): Taste => {
    if (!known) return "unknown";
    if (percent >= LIKELY) return "likely";
    return percent < UNLIKELY ? "unlikely" : "neutral";
  };
  return { kind: "tastes", books: found.map(word) };
}

/**
 * Waits for something, but not for long.
 *
 * @param work - What to wait for. When it fails later, nobody hears of it.
 * @param ms - How long.
 * @returns Its result, or `undefined` when it took too long.
 */
async function within<T>(work: Promise<T>, ms: number): Promise<T | undefined> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<undefined>((done) => {
    timer = setTimeout(() => done(undefined), ms);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * How one book goes with this patron, whether they have it, and what it
 * costs when they do not. Only they are shown it. Without the price when the
 * stores are slow.
 *
 * @param desk - The bindings.
 * @param patron - Who asked.
 * @param book - The book.
 * @returns What is known.
 */
async function suits(desk: Desk, patron: string, book: AskedBook): Promise<Answer> {
  const matches = desk.discover?.matches;
  if (matches === undefined) return refused("not_allowed");
  const query = { patronId: patron, books: [book] };
  const [found] =
    (await within(matches({ ...query, withOffers: true }), PRICE_MS)) ?? (await matches(query));
  if (found === undefined) return refused("failed");
  const { known, percent, held, offers, sampleUrl } = found;
  const [offer] = held ? [] : offers;
  const address = <K extends string>(key: K, url: string | undefined): { [key in K]?: string } =>
    (url === undefined || url.length > MAX_ADDRESS ? {} : { [key]: url }) as {
      [key in K]?: string;
    };
  return {
    kind: "suits",
    ...(known ? { percent } : {}),
    held,
    ...(offer === undefined
      ? {}
      : {
          price: {
            amount: offer.priceCents,
            currency: offer.currency,
            ...address("url", offer.url),
          },
        }),
    ...address("sample", sampleUrl),
  };
}

/**
 * What the host should call a linked Discord account.
 *
 * @param name - The name Discord gave.
 * @returns One line the host accepts.
 */
export function labelOf(name: string): string {
  let label = "";
  let bytes = 0;
  for (const char of oneLine(name, MAX_LABEL_BYTES)) {
    bytes += new TextEncoder().encode(char).length;
    if (bytes > MAX_LABEL_BYTES) break;
    label += char;
  }
  return label.trim() === "" ? "Discord" : label.trim();
}

/**
 * Whether agreeing to a question would add something. A person or a server
 * that is there already stays when the bot does not get the answer, unless
 * it never got the one that added them either.
 *
 * @param desk - The bindings.
 * @param patrons - Who is linked.
 * @param question - The question.
 * @param user - Discord id of the person.
 * @returns Whether it would.
 */
async function added(
  desk: Desk,
  patrons: PatronsBinding,
  question: Extract<Question, { code: string }>,
  user: string,
): Promise<boolean> {
  if (question.kind === "pair") return !(await desk.store.servers()).includes(question.guild);
  try {
    return (await patrons.linked(user)) === undefined;
  } catch {
    // Linked to someone the host refuses now, such as a disabled patron.
    return false;
  }
}

/**
 * Uses a code up: links the person who confirmed it, or connects their
 * server. What that adds is written down first, so that it can be taken back
 * when the bot does not get the answer in time.
 *
 * @param desk - The bindings.
 * @param nonce - The question's nonce.
 * @param user - Discord id of the person.
 * @param question - The question.
 * @returns Agreed, or that the code does not work.
 */
async function redeem(
  desk: Desk,
  nonce: string,
  user: string,
  question: Extract<Question, { code: string }>,
): Promise<Answer> {
  const { patrons, store } = desk;
  if (patrons === undefined) return refused("failed");
  const { code: codeHash } = question;
  const agreed: Agreed =
    question.kind === "pair" ? { kind: "pair", who: question.guild } : { kind: "link", who: user };
  await store.agree(nonce, agreed, await added(desk, patrons, question, user), desk.now);
  try {
    if (question.kind === "link") {
      await patrons.redeemCode({
        kind: "patron",
        codeHash,
        externalId: user,
        label: labelOf(question.name),
      });
    } else {
      await patrons.redeemCode({ kind: "library", codeHash });
      await store.addServer(question.guild);
    }
  } catch (error) {
    await store.takeAgreed(nonce);
    if (codeOf(error) === "not_found") return refused("expired");
    throw error;
  }
  return { kind: "done" };
}

/**
 * Answers a question. It never throws: the person on Discord is waiting.
 *
 * @param desk - The bindings.
 * @param nonce - The question's nonce.
 * @param user - Discord id of the person asking.
 * @param question - The question.
 * @returns The answer.
 */
export async function answer(
  desk: Desk,
  nonce: string,
  user: string,
  question: Question,
): Promise<Answer> {
  try {
    if (question.kind === "link" || question.kind === "pair")
      return await redeem(desk, nonce, user, question);
    // Asked each time: the patron can end the link in Bookclerk.
    const patron = await desk.patrons?.linked(user);
    if (patron === undefined) return refused("not_linked");
    switch (question.kind) {
      case "search":
        return await search(desk, patron, question.query);
      case "recommend":
        return await recommend(desk, patron);
      case "tastes":
        return await tastes(desk, patron, question.books);
      case "suits":
        return await suits(desk, patron, question.book);
    }
  } catch (error) {
    const code = codeOf(error);
    // The host refuses a patron who was disabled or removed.
    if (code === "forbidden" || code === "not_found") return refused("not_allowed");
    // The kind and the code only: the rest may repeat what someone typed.
    console.warn(`could not answer a ${question.kind} from Discord (${code || "error"})`);
    return refused("failed");
  }
}
