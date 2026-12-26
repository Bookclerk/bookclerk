/**
 * LibriVox's catalog for the host: search, one book's details, "is it
 * free?" answers, and the feed of newly finished recordings.
 *
 * LibriVox's API finds a title only by how it starts (without its leading
 * article) and an author only by last name, so a search asks it both ways
 * and falls back to the Internet Archive's search over the same recordings
 * for a word in the middle of a title.
 */

import {
  PluginError,
  languageRank,
  type CatalogHit,
  type FeedDescriptor,
  type FeedList,
  type FeedPage,
  type PurchaseHintAnswer,
  type PurchaseHintParams,
  type ReadFeedParams,
  type SearchCatalogParams,
} from "@bookclerk/plugin-sdk/workerd";

import { bookId, type Book } from "./books.ts";
import { archiveTitles, findBook, findBooks, heldBook } from "./client.ts";
import { catalogHit, freeHint, splitTitle } from "./records.ts";

/** Titles a search returns when the host asks for `0`. */
export const DEFAULT_SEARCH_LIMIT = 20;

/** Most books one search reads from LibriVox at a time. */
const SEARCH_BOOKS = 50;

/** Most titles found by the archive's search that are looked up. */
export const ARCHIVE_LOOKUPS = 2;

/** Longest search text sent, in UTF-16 units. */
const MAX_QUERY = 200;

/** Leading articles, which LibriVox leaves out of its titles. */
const LEADING_ARTICLE = /^(?:the|an?|der|die|das|el|l[aeo]s?|il|les|une?|het|de)\s+/i;

/**
 * The words of a text, for comparing: lower case, no accents.
 *
 * @param value - The text.
 * @returns Its words of letters and digits.
 */
export function words(value: string): string[] {
  return (
    value
      .normalize("NFKD")
      .replace(/[\u0300-\u036f'’]/g, "")
      .toLowerCase()
      .match(/[\p{L}\p{N}]+/gu) ?? []
  );
}

/**
 * How many of the search's words a book's title or authors have.
 *
 * @param book - The book.
 * @param wanted - The search's words.
 * @returns The count.
 */
function matched(book: Book, wanted: readonly string[]): number {
  const own = new Set([
    ...words(splitTitle(book.title, book.page).title),
    ...book.authors.flatMap((author) => words(author.name)),
  ]);
  return wanted.filter((word) => own.has(word)).length;
}

/**
 * The books that match every word of a search, or, when none does, the ones
 * that match the most.
 *
 * @param books - The candidates, best first.
 * @param wanted - The search's words.
 * @returns The matches, in the order given.
 */
export function bestMatches(books: readonly Book[], wanted: readonly string[]): Book[] {
  const scored = books.map((book) => ({ book, score: matched(book, wanted) }));
  const best = Math.max(0, ...scored.map(({ score }) => score));
  return best === 0 ? [] : scored.filter(({ score }) => score === best).map(({ book }) => book);
}

/**
 * Searches LibriVox.
 *
 * @param query - The search text, not blank.
 * @param field - Which field it names, as the host asked.
 * @returns The matches, each book once.
 * @throws `rate_limited` or `unavailable` when LibriVox does not answer.
 */
async function search(query: string, field: SearchCatalogParams["field"]): Promise<Book[]> {
  const wanted = words(query);
  const last = wanted.at(-1);
  if (last === undefined) return [];
  const byAuthor = async (): Promise<Book[]> =>
    bestMatches(await findBooks({ author: last, limit: SEARCH_BOOKS }), wanted);
  if (field === "author") return byAuthor();
  const title = query.replace(LEADING_ARTICLE, "");
  const byTitle = await findBooks({ title: `^${title}`, limit: SEARCH_BOOKS });
  // Several words that start a title name that title; one word may as well
  // be an author ("Austen").
  if (byTitle.length > 0 && wanted.length > 1) return byTitle;
  const found = [...byTitle, ...(await byAuthor())];
  if (found.length > 0) {
    return found.filter((book, at) => found.findIndex((other) => other.id === book.id) === at);
  }
  // The archive's search is a second chance: without it nothing was found.
  const titles = await archiveTitles(wanted, 10).catch(() => []);
  const names = new Set(
    titles.map((full) => full.replace(LEADING_ARTICLE, "").replace(/\s*\([^()]*\)$/, "")),
  );
  const more: Book[] = [];
  for (const name of [...names].slice(0, ARCHIVE_LOOKUPS)) {
    more.push(...(await findBooks({ title: `^${name}`, limit: SEARCH_BOOKS })));
  }
  return bestMatches(
    more.filter((book, at) => more.findIndex((other) => other.id === book.id) === at),
    wanted,
  );
}

/**
 * Catalog search.
 *
 * @param params - The host's search.
 * @returns At most the asked-for number of hits, books in the preferred
 *   language first. A narrator, series or genre search finds nothing, since
 *   LibriVox's API cannot search by them.
 * @throws `rate_limited` or `unavailable` when LibriVox does not answer.
 */
export async function searchCatalog(params: SearchCatalogParams): Promise<CatalogHit[]> {
  switch (params.field) {
    case "any":
    case "author":
      break;
    case "narrator":
    case "series":
    case "genre":
      return [];
  }
  const query = params.query.replace(/\s+/g, " ").trim().slice(0, MAX_QUERY);
  if (query === "") return [];
  const limit = params.limit === 0 ? DEFAULT_SEARCH_LIMIT : params.limit;
  const start = (Math.max(1, params.page) - 1) * limit;
  // A copy: the answer may be one kept for reuse.
  const books = [...(await search(query, params.field))];
  const { language } = params;
  if (language !== undefined) {
    // `sort` is stable, so LibriVox's order stands within a rank.
    books.sort((a, b) => languageRank(a.language, language) - languageRank(b.language, language));
  }
  return books.slice(start, start + limit).map((book) => catalogHit(book, "search"));
}

/**
 * One book's catalog record.
 *
 * @param productId - LibriVox's book id.
 * @returns The record, or `null` for an id that is not one, or that names no
 *   finished recording.
 * @throws `rate_limited` or `unavailable` when LibriVox does not answer.
 */
export async function catalogDetail(productId: string): Promise<CatalogHit | null> {
  const id = bookId(productId);
  if (id === undefined) return null;
  const book = await findBook(id);
  return book === undefined ? null : catalogHit(book, "details");
}

/**
 * Answers a batch of purchase lookups without a request: every LibriVox book
 * is free, so a lookup that names one is answered from its id. A lookup by
 * title finds nothing; asking LibriVox about every title on a page of cards
 * is more than its API is meant for.
 *
 * @param queries - The lookups.
 * @returns One answer per lookup.
 */
export function purchaseAnswers(queries: readonly PurchaseHintParams[]): PurchaseHintAnswer[] {
  return queries.map((query) => {
    const id = bookId(query.productId);
    return { hint: id === undefined ? null : freeHint(id, heldBook(id)), records: [] };
  });
}

/** The feed of newly finished recordings. */
export const NEW_FEED: FeedDescriptor = {
  feedId: "new",
  title: "New at LibriVox",
  subtitle: "Free public domain audiobooks finished in the last month",
  kind: "editorial",
  regions: [],
  languages: [],
  refreshEveryHours: 24,
  attribution: {
    label: "Free audiobooks read by LibriVox volunteers",
    url: "https://librivox.org",
  },
  mediaKinds: ["audio"],
};

/** How far back the feed looks, in days. */
export const FEED_DAYS = 30;

/** Most entries one feed page holds: the host's `MAX_FEED_PAGE`. */
const FEED_PAGE_MAX = 200;

/**
 * The feeds LibriVox publishes.
 *
 * @returns The new recordings.
 */
export function listFeeds(): FeedList {
  return { feeds: [NEW_FEED] };
}

/**
 * The feed's entries, newest project first, on one page.
 *
 * @param params - Which feed, and how many entries at most (`0` for the
 *   most a page holds).
 * @returns The page.
 * @throws `not_found` for another feed, `invalid_cursor` for a cursor (this
 *   function gives none), `rate_limited` or `unavailable` when LibriVox does
 *   not answer.
 */
export async function readFeed(params: ReadFeedParams): Promise<FeedPage> {
  if (params.feedId !== NEW_FEED.feedId) {
    throw PluginError.fromWire("not_found", `no feed ${params.feedId}`);
  }
  if (params.cursor !== "") {
    throw PluginError.fromWire("invalid_cursor", "the feed has one page");
  }
  const limit = params.limit > 0 ? Math.min(params.limit, FEED_PAGE_MAX) : FEED_PAGE_MAX;
  // Whole days, so a second read of the same day is answered from the cache.
  const today = Math.floor(Date.now() / 86_400_000);
  const books = await findBooks({ since: (today - FEED_DAYS) * 86_400, limit: FEED_PAGE_MAX });
  return {
    entries: books
      .slice()
      .sort((a, b) => Number(b.id) - Number(a.id))
      .slice(0, limit)
      .map((book, at) => ({ rank: at + 1, hit: catalogHit(book, "new at librivox") })),
  };
}
