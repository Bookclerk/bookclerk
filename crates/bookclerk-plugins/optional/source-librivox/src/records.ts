/**
 * LibriVox books as the host's catalog records.
 */

import {
  credit,
  normalizeLanguage,
  type CatalogHit,
  type Credit,
  type CreditRole,
  type ExpressionKind,
  type GenreLabel,
  type PurchaseHint,
} from "@bookclerk/plugin-sdk/workerd";

import { downloadUrl } from "./archive.ts";
import { ownLink, type Book, type Person } from "./books.ts";

/** What LibriVox's books cost, as the host shows it. */
export const FREE_LABEL = "Free";

/** Most readers credited on a book; a group project can have hundreds. */
export const MAX_READERS = 40;

/** Most authors or translators credited on a book (an anthology names many). */
const MAX_WRITERS = 20;

/** Bytes a second of a 64 kbps MP3 takes. */
const BYTES_PER_SECOND = 8_000;

/** Largest file offered as a sample: the host fetches at most 32 MiB. */
const MAX_SAMPLE_BYTES = 30 * 1024 * 1024;

/** Shortest section offered as a sample, in seconds: past a dedication. */
const MIN_SAMPLE_SECONDS = 120;

/** Articles LibriVox leaves off the front of a title but keeps in its link. */
const ARTICLES = new Set(
  (
    "the a an der die das ein eine el la los las un una le les une il lo gli i o os as um uma " +
    "de het een"
  ).split(" "),
);

/** A title as readers know it, and which reading of it this is. */
export interface SplitTitle {
  /** The title ("The Count of Monte Cristo"). */
  title: string;
  /** What sets this recording apart ("Version 2"), when the title says. */
  edition?: string;
}

/**
 * Text as LibriVox writes it in a link: lower case, no accents, words
 * joined by hyphens.
 *
 * @param value - The text.
 * @returns The words.
 */
function slug(value: string): string {
  return value
    .normalize("NFKD")
    .replace(/[\u0300-\u036f'’]/g, "")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "");
}

/**
 * Splits the marker LibriVox puts after a title it has recorded more than
 * once ("Emma (version 4)", "Dracula (version 5 dramatic reading)") from the
 * title, and puts back the article its link still has.
 *
 * @param raw - LibriVox's title.
 * @param page - The book's page on librivox.org, if known.
 * @returns The title and the marker.
 */
export function splitTitle(raw: string, page?: string): SplitTitle {
  const marked = /^(.*\S)\s*\(((?:version\s+\d+|dramatic reading)[^()]*)\)$/i.exec(raw);
  let title = marked?.[1] ?? raw;
  const words = page === undefined ? "" : (new URL(page).pathname.split("/")[1] ?? "");
  const cut = words.indexOf("-");
  const article = words.slice(0, Math.max(cut, 0));
  const own = slug(title);
  if (ARTICLES.has(article) && own !== "" && words.slice(cut + 1).startsWith(own)) {
    title = `${article.charAt(0).toUpperCase()}${article.slice(1)} ${title}`;
  }
  const marker = marked?.[2]?.trim().toLowerCase();
  if (marker === undefined) return { title };
  return { title, edition: marker.charAt(0).toUpperCase() + marker.slice(1) };
}

/**
 * How a book is performed: LibriVox marks full-cast recordings in the title
 * or files them under "Dramatic Readings".
 *
 * @param book - The book.
 * @returns `dramatisation` for those, else `narration`.
 */
export function expressionKind(book: Book): ExpressionKind {
  return /dramatic reading/i.test(book.title) ||
    book.genres.some((genre) => /^dramatic readings$/i.test(genre))
    ? "dramatisation"
    : "narration";
}

/**
 * Credits for people, each once, under the id their page on librivox.org
 * has. Authors and readers are numbered apart there, so the id says which.
 *
 * @param people - The people.
 * @param role - Their credit.
 * @param kind - `author` or `reader`, as LibriVox's links name them.
 * @param limit - Most credits to give.
 * @returns The credits.
 */
function credits(
  people: readonly Person[],
  role: CreditRole,
  kind: "author" | "reader",
  limit: number,
): Credit[] {
  const seen = new Set<string>();
  const out: Credit[] = [];
  for (const person of people) {
    const key = person.id === "" ? person.name : person.id;
    if (seen.has(key)) continue;
    seen.add(key);
    const made = credit(person.name, role);
    if (made === undefined) continue;
    if (/^[1-9][0-9]{0,8}$/.test(person.id)) made.storeContributorId = `${kind}-${person.id}`;
    out.push(made);
    if (out.length >= limit) break;
  }
  return out;
}

/**
 * The language of a book as a code when it has one the SDK knows.
 *
 * @param raw - LibriVox's name for it.
 * @returns The code, or LibriVox's name for a language without one, or
 *   `undefined` for a book in several.
 */
export function bookLanguage(raw: string | undefined): string | undefined {
  if (raw === undefined || /^multilingual$/i.test(raw)) return undefined;
  return normalizeLanguage(raw) ?? raw;
}

/**
 * Genre labels. LibriVox marks a few with a leading `*`.
 *
 * @param names - Its genre names.
 * @returns One flat label per name.
 */
function genreLabels(names: readonly string[]): GenreLabel[] {
  return names
    .map((name) => name.replace(/^\*+\s*/, ""))
    .filter((name) => name !== "")
    .map((name) => ({ path: [{ name }] }));
}

/**
 * A section to listen to before adding the book: the first one long enough
 * to be more than a dedication and small enough for the host to fetch.
 *
 * @param book - The book.
 * @returns The section's 64 kbps MP3, or `undefined` when none fits.
 */
export function sampleOf(book: Book): string | undefined {
  const fits = book.sections.filter(
    (section) =>
      section.file !== undefined &&
      section.seconds !== undefined &&
      section.seconds > 0 &&
      section.seconds * BYTES_PER_SECOND <= MAX_SAMPLE_BYTES,
  );
  const pick = fits.find((section) => (section.seconds ?? 0) >= MIN_SAMPLE_SECONDS) ?? fits[0];
  return pick?.file === undefined ? undefined : downloadUrl(pick.file);
}

/**
 * One book as a catalog record.
 *
 * @param book - The book.
 * @param origin - Where it came from, for the operator ("search").
 * @returns The record, priced free.
 */
export function catalogHit(book: Book, origin: string): CatalogHit {
  const { title, edition } = splitTitle(book.title, book.page);
  const expression = expressionKind(book);
  const hit: CatalogHit = {
    productId: book.id,
    title,
    origin,
    publisher: "LibriVox",
    genres: genreLabels(book.genres),
    priceCents: 0n,
    currency: "USD",
    priceLabel: FREE_LABEL,
    abridgement: "unknown",
    workKind: "book",
    expressionKind: expression,
    mediaKind: "audio",
    identifiers: [{ scheme: "sourceEdition", value: `librivox:${book.id}` }],
    credits: [
      ...credits(book.authors, "author", "author", MAX_WRITERS),
      ...credits(book.translators, "translator", "author", MAX_WRITERS),
      ...credits(
        book.sections.flatMap((section) => section.readers),
        "narrator",
        "reader",
        MAX_READERS,
      ),
    ],
    seriesEntries: [],
    explicitness: "unknown",
  };
  if (edition !== undefined) hit.subtitle = edition;
  if (book.description !== undefined) hit.description = book.description;
  if (book.page !== undefined) hit.url = book.page;
  const cover = ownLink(book.cover);
  if (cover !== undefined) hit.coverUrl = cover;
  if (book.seconds >= 60) hit.lengthMinutes = BigInt(Math.floor(book.seconds / 60));
  const language = bookLanguage(book.language);
  if (language !== undefined) hit.language = language;
  const sample = sampleOf(book);
  if (sample !== undefined) hit.sampleUrl = sample;
  return hit;
}

/**
 * The purchase answer for a book: it is free.
 *
 * @param id - Its LibriVox id.
 * @param book - The book, when it is known.
 * @returns The hint.
 */
export function freeHint(id: string, book?: Book): PurchaseHint {
  const hint: PurchaseHint = {
    productId: id,
    priceCents: 0n,
    currency: "USD",
    priceLabel: FREE_LABEL,
  };
  if (book !== undefined) {
    hint.title = splitTitle(book.title, book.page).title;
    if (book.page !== undefined) hint.url = book.page;
  }
  return hint;
}
