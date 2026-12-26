/**
 * New books on their way to connected servers.
 *
 * Each acquired edition is noted, and every quarter of an hour what was
 * noted becomes one post per server, so a big import is one message rather
 * than hundreds. A post stays in the database until the bot confirms it, and
 * keeps its id, by which the bot recognizes one it has posted already.
 */

import type { HostWebSocket, LibraryBinding, LibraryBooks } from "@bookclerk/plugin-sdk/workerd";
import { codeOf, namesOf, titleOf } from "./answers.ts";
import { sha256 } from "./connection.ts";
import { MAX_BOOKS, write, type Book, type RequestRefusal } from "./frames.ts";
import { oneLine } from "./settings.ts";
import type { Post, Store } from "./store.ts";

/** One book as the host describes it. */
export type LibraryBook = Awaited<ReturnType<LibraryBooks["get"]>>;

/** Editions looked up for one round of posts; the rest is only counted. */
export const MAX_LOOKUPS = 40;

/** Posts sent at a time, as many as the bot takes from a library a minute. */
export const MAX_SENDS = 10;

/** How long a post is tried, in milliseconds. */
export const GIVE_UP_MS = 24 * 60 * 60_000;

/** How long an agreement is kept for a "too late", in milliseconds. */
const AGREED_MS = 60 * 60_000;

/** Longest series sent, in UTF-16 code units. */
const MAX_SERIES = 100;

/** Longest cover address the bot takes, in UTF-16 code units. */
const MAX_COVER = 500;

/** Longest running time the bot takes, in minutes. */
const MAX_MINUTES = 100_000;

/**
 * A new book as the bot takes it.
 *
 * @param book - The book.
 * @param edition - The edition that was acquired.
 * @returns The book, with what is known of that edition.
 */
export function describe(book: LibraryBook, edition: string): Book {
  const { durationMinutes: minutes, coverUrl: cover } =
    book.editions.find((one) => one.editionId === edition) ?? {};
  const named = (kind: string): string[] =>
    namesOf(book.names.filter((name) => name.kind === kind).map((name) => name.name));
  const narrators = named("narrator");
  const [first = ""] = named("series");
  const series = oneLine(`${first} ${first === "" ? "" : (book.seriesPosition ?? "")}`, MAX_SERIES);
  return {
    title: titleOf(book.title),
    authors: named("author"),
    ...(narrators.length > 0 ? { narrators } : {}),
    ...(series === "" ? {} : { series }),
    ...(minutes !== undefined && minutes > 0 && minutes <= MAX_MINUTES ? { minutes } : {}),
    ...(cover !== undefined && cover.length <= MAX_COVER ? { cover } : {}),
  };
}

/**
 * Turns the books noted since the last round into posts.
 *
 * @param store - The plugin's database.
 * @param library - The library's books.
 * @param now - Unix milliseconds.
 * @throws The host's error; the books then wait for the next round.
 */
export async function gather(
  store: Store,
  library: LibraryBinding | undefined,
  now: number,
): Promise<void> {
  const editions = await store.fresh();
  if (editions.length === 0) return;
  const servers = await store.servers();
  if (servers.length === 0 || library?.books === undefined) {
    await store.clearFresh();
    return;
  }
  const works = new Set<string>();
  const books: Book[] = [];
  const looked = editions.slice(0, MAX_LOOKUPS);
  for (const editionId of looked) {
    let book: LibraryBook;
    try {
      book = await library.books.get({ book: { editionId } });
    } catch (error) {
      // Removed again since.
      if (codeOf(error) === "not_found") continue;
      throw error;
    }
    if (works.has(book.workId) || (await store.announced(book.workId))) continue;
    works.add(book.workId);
    if (books.length < MAX_BOOKS) books.push(describe(book, editionId));
  }
  const more = works.size - books.length + editions.length - looked.length;
  const posts: Post[] = [];
  if (books.length > 0) {
    // The same books make the same id, should this round run twice.
    const round = await sha256(looked.join("\n"));
    for (const guild of servers) {
      const id = `n${(await sha256(`${guild}.${round}`)).slice(0, 31)}`;
      posts.push({ id, guild, body: write({ type: "added", id, guild, books, more }) });
    }
  }
  await store.queue(editions, [...works], posts, now);
}

/**
 * Gives up on old posts, and forgets agreements that can't come too late any
 * more.
 *
 * @param store - The plugin's database.
 * @param now - Unix milliseconds.
 */
export async function tidy(store: Store, now: number): Promise<void> {
  await store.forgetBefore(now - GIVE_UP_MS, now - AGREED_MS);
}

/**
 * Sends the posts the bot has not confirmed yet.
 *
 * @param store - The plugin's database.
 * @param socket - The connection to the bot.
 */
export async function send(store: Store, socket: HostWebSocket): Promise<void> {
  for (const post of await store.posts(MAX_SENDS)) await socket.send(post.body);
}

/**
 * Settles a post by the bot's reply.
 *
 * @param store - The plugin's database.
 * @param id - The request's id; one that names no post is ignored.
 * @param refusal - Why the bot refused, or `undefined` when it is posted.
 */
export async function settle(
  store: Store,
  id: string,
  refusal: RequestRefusal | undefined,
): Promise<void> {
  switch (refusal) {
    case undefined:
      await store.dropPost(id);
      return;
    case "not_paired": {
      const guild = await store.postServer(id);
      if (guild !== undefined) await store.dropServer(guild);
      return;
    }
    case "code":
      return;
    // Tried again each round for a day: someone may fix the channel.
    case "forbidden":
    case "later":
      return;
  }
}
