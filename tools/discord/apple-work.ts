// Some recordings are sold under a different ISBN from the discs in the
// public catalog. Only a confirmed public work credit may leave the Worker.
import type { BookDetails, CatalogBook } from "./catalog.ts";
import { isWorkId } from "./interactions.ts";
import { isObject } from "./library-key.ts";
import { boundedBody, usd } from "./public-media.ts";
import { applePage } from "./storefronts.ts";

/** Maximum decompressed search response including descriptions and artwork. */
const MAX_BYTES = 96 * 1024;

/** Only public, complete, bounded titles and names are eligible for a text lookup. */
function credit(book: CatalogBook) {
  const { title, authors, authorNames } = book;
  const eligible = (text: string) =>
    text.length <= 180 &&
    !/\b(?:https?:|www\.)/iu.test(text) &&
    /^[\p{L}\p{N}\p{M} .,'’“”"()&:!?-]+$/u.test(text) &&
    /\p{L}/u.test(text);
  if (
    !isWorkId(book.work) ||
    !authorNames?.length ||
    !authorNames.every(eligible) ||
    authorNames.join(", ") !== authors ||
    !eligible(title) ||
    !eligible(authors) ||
    /^(?:unknown|unknown author|various authors|anonymous)$/iu.test(authors)
  )
    return undefined;
  return { title, authors };
}

/** Preserve subtitles, series numbers and punctuation when comparing a whole credit. */
function comparable(text: unknown): string {
  return typeof text === "string" && text.length <= 256
    ? text.normalize("NFC").trim().toLowerCase().replace(/\s+/gu, " ").replaceAll("’", "'")
    : "";
}

/**
 * Verify a unique audiobook by full public title and author. A translated
 * title, a second matching recording or a study guide cannot supply a quote.
 *
 * @param text - Bounded UTF-8 JSON returned by Apple's US audiobook search.
 * @param book - The public work selected by the reader.
 * @returns A USD quote and locally constructed product page, if unambiguous.
 */
export function parseAppleWork(
  text: string,
  book: CatalogBook,
): NonNullable<BookDetails["offers"]>[number] | undefined {
  const names = credit(book);
  if (!names || text.length > MAX_BYTES) return undefined;
  let reply: unknown;
  try {
    reply = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(reply)) return undefined;
  const rows = reply["results"];
  // The directory can return slightly more than the ten requested rows.
  if (!Array.isArray(rows) || rows.length > 20 || reply["resultCount"] !== rows.length)
    return undefined;
  const title = comparable(names.title);
  const author = comparable(names.authors);
  const matches = (rows as unknown[])
    .filter(isObject)
    .filter(
      (row) =>
        row["wrapperType"] === "audiobook" &&
        comparable(row["artistName"]) === author &&
        comparable(row["collectionName"]).replace(/ \(unabridged\)$/, "") === title,
    );
  const [match] = matches;
  if (!match || matches.length !== 1) return undefined;
  const id = match["collectionId"];
  const price = usd(match["collectionPrice"]);
  if (
    (match["kind"] !== undefined && match["kind"] !== "audiobook") ||
    (match["country"] !== "USA" && match["country"] !== "US") ||
    match["currency"] !== "USD" ||
    typeof id !== "number" ||
    !Number.isSafeInteger(id) ||
    id <= 0 ||
    !price
  )
    return undefined;
  return { format: "audio", store: "Apple Books", price, url: applePage("audio", id) };
}

/**
 * Make one anonymous request after exact recording ISBNs missed. Accept
 * only catalog bylines, never a command, query string or library result.
 *
 * @param book - Named public catalog work with individual author credits.
 * @returns The verified US offer, or undefined when the directory cannot confirm it.
 */
export async function appleRecording(book: CatalogBook) {
  const names = credit(book);
  if (!names) return undefined;
  const query = new URLSearchParams({
    term: names.title + " " + names.authors,
    media: "audiobook",
    entity: "audiobook",
    country: "us",
    limit: "10",
  });
  try {
    const response = await fetch("https://itunes.apple.com/search?" + query, {
      method: "GET",
      redirect: "manual",
      signal: AbortSignal.timeout(950),
      cf: { cacheEverything: true, cacheTtlByStatus: { "200": 300, "300-599": 0 } },
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return undefined;
    }
    const bytes = await boundedBody(response, MAX_BYTES);
    if (!bytes) return undefined;
    return parseAppleWork(new TextDecoder("utf-8", { fatal: true }).decode(bytes), book);
  } catch {
    return undefined;
  }
}
