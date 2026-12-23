/**
 * A patron's Hardcover "Want to read" shelf, page by page, as the host turns
 * it into wishes (`docs/adr/store-personal-state.md`), without I/O.
 *
 * A page takes two requests: one lists the next rows of the shelf, one reads
 * their books with the identifiers of a few editions. The query stays three
 * levels deep at most. Every answer is untrusted JSON, so each field is
 * checked before it is used.
 */

import type { Credit, Identifier, WantedTitle } from "@bookclerk/plugin-sdk/workerd";
import {
  FORMAT_AUDIOBOOK,
  ProviderFailure,
  addCredits,
  columnIsbn13,
  graphqlData,
  hardcoverId,
  imageUrl,
  normalizeAsin,
  object,
  text,
  type GraphqlRequest,
} from "./hardcover.ts";

/** Shelf rows read per page; the ABI's `maxWantedTitles`. */
export const WANTED_PAGE = 50;

/** Most identifiers in one list of a title; the ABI's `maxPersonalTitleIdentifiers`. */
export const MAX_WANTED_IDENTIFIERS = 16;

/** Longest title kept, in UTF-8 bytes; the ABI's `maxWantedTitleBytes`. */
export const MAX_WANTED_TITLE = 2048;

/** Audiobook editions read per book: three identifiers each, beside the book id. */
const AUDIO_EDITIONS = 5;

/** Other editions read per book: an ISBN and an ASIN each. */
const OTHER_EDITIONS = 8;

/** Hardcover's status id of the "Want to read" shelf. */
const WANT_TO_READ = 1;

/** Control characters, which the host refuses in a title or a name. */
const CONTROL = /[\u0000-\u001F\u007F-\u009F]/g;

/** One page of the shelf. */
export interface WantedRows {
  /** The books on the page, in shelf order, each once. */
  books: string[];
  /** Where the next page starts; empty after the last one. */
  nextCursor: string;
}

/**
 * The request that lists one page of the shelf.
 *
 * @param cursor - The previous page's `nextCursor`; empty for the first.
 * @returns The request.
 * @throws {ProviderFailure} `invalid_params` for a cursor this module did
 *   not make.
 */
export function planWantedRows(cursor: string): GraphqlRequest {
  const after = cursor === "" ? "0" : hardcoverId(cursor);
  if (after === undefined) {
    throw new ProviderFailure("invalid_params", "unknown want-to-read cursor");
  }
  return {
    query: `query WantedRows($after: Int!) {
me { user_books(where: {status_id: {_eq: ${WANT_TO_READ}}, id: {_gt: $after}},
  order_by: {id: asc}, limit: ${WANTED_PAGE}) { id book_id } }
}`,
    variables: { after: Number(after) },
  };
}

/**
 * The data of an answer that must be whole: the host reads a title missing
 * from the list as no longer wanted, so a partial answer is a failure.
 *
 * @param body - Parsed JSON body.
 * @returns The response's `data` object.
 * @throws {ProviderFailure} As {@link graphqlData}; `unavailable` when the
 *   answer also carries errors.
 */
function wholeData(body: unknown): Record<string, unknown> {
  const data = graphqlData(body);
  const errors = object(body)?.["errors"];
  if (Array.isArray(errors) && errors.length > 0) {
    throw new ProviderFailure("unavailable", "Hardcover answered the shelf read with an error");
  }
  return data;
}

/**
 * Reads one page of the shelf.
 *
 * @param body - Parsed JSON body.
 * @param cursor - The cursor the page was asked with.
 * @returns The page's books and the next cursor.
 * @throws {ProviderFailure} As {@link graphqlData}; `unavailable` for a
 *   partial answer, one without the shelf list, or a full page whose last
 *   row does not come after `cursor`.
 */
export function wantedRowsFromBody(body: unknown, cursor: string): WantedRows {
  const data = wholeData(body);
  const me = Array.isArray(data["me"]) ? object(data["me"][0]) : object(data["me"]);
  const rows = me?.["user_books"];
  if (!Array.isArray(rows)) {
    throw new ProviderFailure("unavailable", "Hardcover sent no shelf for the account");
  }
  const page = (rows as unknown[]).slice(0, WANTED_PAGE);
  const books = new Set<string>();
  for (const value of page) {
    const book = hardcoverId(object(value)?.["book_id"]);
    if (book !== undefined) books.add(book);
  }
  let nextCursor = "";
  if (page.length === WANTED_PAGE) {
    const last = hardcoverId(object(page[WANTED_PAGE - 1])?.["id"]);
    if (last === undefined || Number(last) <= Number(cursor === "" ? "0" : cursor)) {
      throw new ProviderFailure("unavailable", "Hardcover sent a shelf page out of order");
    }
    nextCursor = last;
  }
  return { books: [...books], nextCursor };
}

/**
 * The request that reads the books of one page: title, authors and cover,
 * the identifiers of the most used audiobook editions, and those of a few
 * other editions, which only help the host find the book.
 *
 * @param books - Hardcover book ids, at most {@link WANTED_PAGE}.
 * @returns The request.
 */
export function planWantedBooks(books: readonly string[]): GraphqlRequest {
  return {
    query: `query WantedBooks($books: [Int!]!) {
books(where: {id: {_in: $books}}) { id title cached_contributors cached_image
  audio: editions(where: {reading_format_id: {_eq: ${FORMAT_AUDIOBOOK}}},
    order_by: {users_count: desc}, limit: ${AUDIO_EDITIONS}) { id isbn_10 isbn_13 asin }
  other: editions(where: {_or: [{reading_format_id: {_neq: ${FORMAT_AUDIOBOOK}}},
    {reading_format_id: {_is_null: true}}]},
    order_by: {users_count: desc}, limit: ${OTHER_EDITIONS}) { isbn_10 isbn_13 asin } }
}`,
    variables: { books: books.map(Number) },
  };
}

/**
 * One line of text as the host takes it: control characters turned into
 * spaces, trimmed, and capped.
 *
 * @param value - Untrusted JSON value.
 * @param max - Most UTF-8 bytes kept.
 * @returns The line, or `undefined` when nothing is left.
 */
function line(value: unknown, max: number): string | undefined {
  return text(typeof value === "string" ? value.replace(CONTROL, " ") : value, max)?.trimEnd();
}

/**
 * Adds an identifier unless it is there already or the list is full.
 *
 * @param out - The identifiers collected so far.
 * @param scheme - The identifier's scheme.
 * @param value - Its value, `undefined` when the column held none.
 */
function addId(out: Identifier[], scheme: Identifier["scheme"], value: string | undefined): void {
  if (value === undefined || out.length >= MAX_WANTED_IDENTIFIERS) return;
  if (!out.some((id) => id.scheme === scheme && id.value === value)) out.push({ scheme, value });
}

/**
 * Adds the ISBN and ASIN of each edition in an untrusted list.
 *
 * @param out - The identifiers collected so far.
 * @param value - Untrusted editions list.
 * @param withEdition - Whether to add each edition's Hardcover id too.
 */
function addEditions(out: Identifier[], value: unknown, withEdition: boolean): void {
  if (!Array.isArray(value)) return;
  for (const entry of value.slice(0, AUDIO_EDITIONS + OTHER_EDITIONS)) {
    const edition = object(entry);
    if (edition === undefined) continue;
    if (withEdition) addId(out, "hardcoverEdition", hardcoverId(edition["id"]));
    addId(out, "isbn", columnIsbn13(edition["isbn_13"]) ?? columnIsbn13(edition["isbn_10"]));
    addId(out, "asin", normalizeAsin(text(edition["asin"], 32) ?? ""));
  }
}

/**
 * The cover URL a `cached_image` column names, unless its host is an IP
 * address or no plain name: the host refuses a page with such a cover, and
 * a title without its cover is better than no page.
 *
 * @param value - Untrusted JSON value.
 * @returns The URL, or `undefined`.
 */
function namedCover(value: unknown): string | undefined {
  const cover = imageUrl(value);
  if (cover === undefined) return undefined;
  const { hostname } = new URL(cover);
  const named = /^(?:[a-z0-9-]{1,63}\.)*[a-z0-9-]{1,63}$/.test(hostname);
  return named && !/(?:^|\.)[0-9]+$/.test(hostname) ? cover : undefined;
}

/**
 * The titles of one page, in shelf order. A book Hardcover no longer
 * describes, or one without a title, is left out.
 *
 * @param body - Parsed JSON body.
 * @param books - The page's books, from {@link wantedRowsFromBody}.
 * @returns The titles.
 * @throws {ProviderFailure} As {@link graphqlData}; `unavailable` for a
 *   partial answer or one without the books list.
 */
export function wantedTitlesFromBody(body: unknown, books: readonly string[]): WantedTitle[] {
  const list = wholeData(body)["books"];
  if (!Array.isArray(list)) {
    throw new ProviderFailure("unavailable", "Hardcover sent no books for the shelf");
  }
  const byId = new Map<string, WantedTitle>();
  for (const value of (list as unknown[]).slice(0, WANTED_PAGE * 2)) {
    const row = object(value);
    const id = hardcoverId(row?.["id"]);
    const title = line(row?.["title"], MAX_WANTED_TITLE);
    if (row === undefined || id === undefined || title === undefined || byId.has(id)) continue;
    const credits: Credit[] = [];
    addCredits(credits, row["cached_contributors"], new Set(["author"]));
    const identifiers: Identifier[] = [{ scheme: "hardcoverBook", value: id }];
    addEditions(identifiers, row["audio"], true);
    const otherIdentifiers: Identifier[] = [];
    addEditions(otherIdentifiers, row["other"], false);
    const cover = namedCover(row["cached_image"]);
    byId.set(id, {
      storeRef: id,
      title,
      authors: credits
        .map((credit) => line(credit.name, 256))
        .filter((name): name is string => name !== undefined),
      identifiers,
      otherIdentifiers,
      ...(cover === undefined ? {} : { coverUrl: cover }),
    });
  }
  return books
    .map((book) => byId.get(book))
    .filter((title): title is WantedTitle => title !== undefined);
}
