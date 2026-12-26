/**
 * What the library answers to a question from Discord. The host decides who
 * someone is and what they may see; this module only asks it.
 */

import type {
  DiscoverBinding,
  LibraryBinding,
  PatronsBinding,
} from "@bookclerk/plugin-sdk/workerd";
import { MAX_BOOKS, type Answer, type Book, type Question, type Refusal } from "./frames.ts";
import { oneLine } from "./settings.ts";
import type { Agreed, Store } from "./store.ts";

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
 * that is there already stays when the bot does not get the answer, since
 * the bot has them too.
 *
 * @param desk - The bindings.
 * @param patrons - Who is linked.
 * @param question - The question.
 * @param user - Discord id of the person.
 * @returns What would be new, or `undefined`.
 */
async function added(
  desk: Desk,
  patrons: PatronsBinding,
  question: Extract<Question, { code: string }>,
  user: string,
): Promise<Agreed | undefined> {
  if (question.kind === "pair") {
    const known = (await desk.store.servers()).includes(question.guild);
    return known ? undefined : { kind: "pair", who: question.guild };
  }
  try {
    return (await patrons.linked(user)) === undefined ? { kind: "link", who: user } : undefined;
  } catch {
    // Linked to someone the host refuses now, such as a disabled patron.
    return undefined;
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
  const agreed = await added(desk, patrons, question, user);
  if (agreed !== undefined) await store.agree(nonce, agreed, desk.now);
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
    return question.kind === "search"
      ? await search(desk, patron, question.query)
      : await recommend(desk, patron);
  } catch (error) {
    const code = codeOf(error);
    // The host refuses a patron who was disabled or removed.
    if (code === "forbidden" || code === "not_found") return refused("not_allowed");
    // The kind and the code only: the rest may repeat what someone typed.
    console.warn(`could not answer a ${question.kind} from Discord (${code || "error"})`);
    return refused("failed");
  }
}
