// Only public catalog identifiers go to these fixed endpoints. A public Google
// lookup may include the Worker's key in a request header to Google alone.
// No Discord tokens, account data, query text or library identifiers cross here.

import type { BookDetails } from "./catalog.ts";
import type { Format } from "./frames.ts";
import { isObject } from "./library-key.ts";
import { applePage, editionOf, googlePage, validIsbn } from "./storefronts.ts";

/**
 * Copies a bounded stream, including chunked or decompressed bodies.
 *
 * @param message - Request or response with a one-shot stream.
 * @param cap - Maximum bytes to keep.
 * @returns The complete bytes, or undefined if the stream is too long.
 */
export async function boundedBody(
  message: Request | Response,
  cap: number,
): Promise<Uint8Array<ArrayBuffer> | undefined> {
  if (!message.body) return new Uint8Array();
  const reader = message.body.getReader();
  const out = new Uint8Array(cap);
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return out.slice(0, size);
    if (size + value.length > cap) {
      await reader.cancel();
      return undefined;
    }
    out.set(value, size);
    size += value.length;
  }
}

/**
 * Checks the two Internet Archive redirects for a single Open Library thumbnail.
 * Both the zip path and padded filename must still name the requested cover.
 *
 * @param id - Original numeric cover ID.
 * @param hop - Zero at the cover server, one at the archive download page.
 * @param location - Absolute Location header.
 * @returns Whether to request this URL, with fresh headers and no credentials.
 */
export function coverRedirect(id: string, hop: number, location: string): boolean {
  if (!/^[1-9][0-9]{0,9}$/.test(id)) return false;
  const filename = id.padStart(10, "0");
  const group = "m_covers_" + filename.slice(0, 4);
  const zip = group + "/" + group + "_" + filename.slice(4, 6) + ".zip";
  if (hop === 0) return location === `https://archive.org/download/${zip}/${filename}-M.jpg`;
  if (hop !== 1) return false;
  const prefix =
    /^https:\/\/ia[0-9]{6}\.us\.archive\.org\/view_archive\.php\?archive=\/[0-9]{1,2}\/items\//.exec(
      location,
    );
  return prefix !== null && location.slice(prefix[0].length) === `${zip}&file=${filename}-M.jpg`;
}

/** Accept only a public catalog cover number, never an address or an arbitrary filename. */
export function coverSource(name: string) {
  const id = /^cover-([1-9][0-9]{0,9})\.jpg$/.exec(name)?.[1];
  if (!id || Number(id) > 2_147_483_647) return undefined;
  return { id, url: `https://covers.openlibrary.org/b/id/${id}-M.jpg?default=false` };
}

/**
 * Fetches one medium JPEG by cover ID with a shared time limit over all hops.
 *
 * @param name - The attachment filename from a validated catalog record.
 * @param signal - Shared image deadline for all hops.
 * @returns A small JPEG, or undefined when the image is unavailable or unsafe.
 */
export async function coverFile(
  name: string,
  signal = AbortSignal.timeout(950),
): Promise<Blob | undefined> {
  const source = coverSource(name);
  if (!source) return undefined;
  const { id } = source;
  let target = source.url;
  try {
    for (let hop = 0; ; hop++) {
      const response = await fetch(target, {
        redirect: "manual",
        signal,
        headers: { "User-Agent": "Bookclerk (https://bookclerk.app)" },
      });
      if (response.status !== 200) {
        await response.body?.cancel();
        const location = response.headers.get("Location");
        if (response.status !== 302 || !location || !coverRedirect(id, hop, location))
          return undefined;
        target = location;
        continue;
      }
      const type = response.headers.get("Content-Type")?.split(";")[0]?.trim().toLowerCase();
      if (type !== "image/jpeg") {
        await response.body?.cancel();
        return undefined;
      }
      const data = await boundedBody(response, 160 * 1024);
      if (
        !data ||
        data[0] !== 255 ||
        data[1] !== 216 ||
        data[2] !== 255 ||
        data.at(-2) !== 255 ||
        data.at(-1) !== 217
      )
        return undefined;
      return new Blob([data], { type: "image/jpeg" });
    }
  } catch {
    // A missing picture must not cost the book its place in the response.
    return undefined;
  }
}

/** A public, edition-specific quote intended for a link button. */
type Offer = NonNullable<BookDetails["offers"]>[number];

/**
 * Accepts bounded US-dollar amounts that can be displayed in whole cents.
 *
 * @param amount - Store-supplied decimal amount.
 * @returns A currency and two decimals, or undefined for an invalid price.
 */
export function usd(amount: unknown): string | undefined {
  if (
    typeof amount !== "number" ||
    !Number.isFinite(amount) ||
    amount < 0 ||
    amount > 10000 ||
    Number(amount.toFixed(2)) !== amount
  )
    return undefined;
  return "US$" + amount.toFixed(2);
}

/**
 * Interprets one row of Apple's ISBN lookup. Audiobooks use collection fields
 * instead of the ebook fields. A title or collection name alone identifies neither.
 *
 * @param row - The sole lookup result.
 * @param format - Format of the selected public edition.
 * @param isbn - Requested ISBN-13, checked again if the response echoes it.
 * @returns A quote that leads only to the identified US Apple Books page.
 */
function apple(row: Record<string, unknown>, format: Format, isbn: string): Offer | undefined {
  const audio = format === "audio";
  const kind = audio ? "audiobook" : "ebook";
  const id = audio ? row["collectionId"] : row["trackId"];
  const price = usd(audio ? row["collectionPrice"] : row["price"]);
  const country = row["country"];
  if (
    (row["kind"] === undefined && row["wrapperType"] !== kind) ||
    (row["kind"] !== undefined && row["kind"] !== kind) ||
    (row["wrapperType"] !== undefined &&
      row["wrapperType"] !== kind &&
      (audio || row["wrapperType"] !== "track")) ||
    row["currency"] !== "USD" ||
    (country !== undefined && country !== "US" && country !== "USA") ||
    (row["isbn"] !== undefined && row["isbn"] !== isbn) ||
    typeof id !== "number" ||
    !Number.isSafeInteger(id) ||
    id <= 0 ||
    !price
  )
    return undefined;
  return {
    store: "Apple Books",
    format,
    price,
    url: applePage(format, id),
  };
}

/**
 * Checks the exact ISBN and sale territory because Google also returns related volumes.
 *
 * @param row - A single matching volume.
 * @param isbn - Requested ISBN-13.
 * @returns A quote only for an ebook sold in the US.
 */
function google(row: Record<string, unknown>, isbn: string): Offer | undefined {
  const id = row["id"],
    info = row["volumeInfo"],
    sale = row["saleInfo"];
  if (
    typeof id !== "string" ||
    !/^[A-Za-z0-9_-]{1,64}$/.test(id) ||
    !isObject(info) ||
    !isObject(sale)
  )
    return undefined;
  const codes = info["industryIdentifiers"];
  if (!Array.isArray(codes)) return undefined;
  const identifiers = (codes as unknown[]).filter(isObject).filter((p) => p["type"] === "ISBN_13");
  if (identifiers.length !== 1 || identifiers[0]?.["identifier"] !== isbn) return undefined;
  const retail = sale["retailPrice"];
  if (
    sale["isEbook"] !== true ||
    sale["country"] !== "US" ||
    sale["saleability"] !== "FOR_SALE" ||
    !isObject(retail) ||
    retail["currencyCode"] !== "USD"
  )
    return undefined;
  const price = usd(retail["amount"]);
  if (!price) return undefined;
  return {
    store: "Google Play",
    format: "ebook",
    price,
    url: googlePage(id),
  };
}

/**
 * Decodes only unique, exact public lookup responses. Never reuse a web URL
 * returned by a search provider.
 *
 * @param text - Bounded, UTF-8 JSON response.
 * @param isbn - Public edition ISBN sent to the store.
 * @param format - Format of that edition.
 * @param source - Provider that answered.
 * @returns A verified offer, or undefined for ambiguous or malformed replies.
 */
export function parseOffer(
  text: string,
  isbn: string,
  format: Format,
  source: "apple" | "google",
): Offer | undefined {
  if (format === "print" || (source === "google" && format !== "ebook")) return undefined;
  let decoded: unknown;
  try {
    decoded = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(decoded)) return undefined;
  const rows = decoded[source === "apple" ? "results" : "items"];
  const count = decoded[source === "apple" ? "resultCount" : "totalItems"];
  if (count !== 1 || !Array.isArray(rows) || rows.length !== 1 || !isObject(rows[0]))
    return undefined;
  return source === "apple" ? apple(rows[0], format, isbn) : google(rows[0], isbn);
}

/**
 * Reads up to two matches so a second candidate prevents quoting a price.
 * The only secret is sent as a Google header, never as a URL parameter.
 *
 * @param isbn - Valid ISBN-13 for a public edition.
 * @param format - Selected edition format.
 * @param googleKey - If present, request Google Books instead of Apple Books.
 * @returns The public price, if verified in time.
 */
async function readOffer(
  isbn: string,
  format: Format,
  googleKey?: string,
): Promise<Offer | undefined> {
  const target = googleKey
    ? "https://www.googleapis.com/books/v1/volumes?q=isbn:" + isbn + "&country=US&maxResults=2"
    : "https://itunes.apple.com/lookup?isbn=" + isbn + "&country=us&limit=2";
  try {
    const response = await fetch(target, {
      redirect: "error",
      signal: AbortSignal.timeout(1300),
      ...(googleKey ? { headers: { "X-Goog-Api-Key": googleKey } } : {}),
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return undefined;
    }
    const body = await boundedBody(response, 96 * 1024);
    if (!body) return undefined;
    return parseOffer(
      new TextDecoder("utf-8", { fatal: true }).decode(body),
      isbn,
      format,
      googleKey ? "google" : "apple",
    );
  } catch {
    return undefined;
  }
}

/**
 * Fetches public prices only for eligible ISBNs of the selected edition.
 *
 * @param format - Positively identified format.
 * @param isbn - Public catalog ISBN-13. No private library identifiers.
 * @param googleKey - Optional Google Books key, scoped to its API.
 * @returns Matching public prices only, with an empty result on a miss.
 */
export async function publicOffers(
  format: Format | undefined,
  isbn: string | undefined,
  googleKey?: string,
): Promise<Offer[]> {
  if (!format || format === "print" || !validIsbn(isbn)) return [];
  const result = await Promise.all([
    readOffer(isbn, format),
    format === "ebook" && googleKey?.trim() ? readOffer(isbn, format, googleKey) : undefined,
  ]);
  return result.filter((o): o is Offer => o !== undefined);
}

/**
 * Price at most one public recording and one ebook concurrently. Each
 * must have its own exact ISBN. Print and unknown editions are search-only.
 *
 * @param details - Fresh public facts for an unheld work.
 * @param googleKey - Optional Google Books API key.
 * @returns Available quotes in audio, then ebook order.
 */
export async function publicOffersForWork(
  details: BookDetails | undefined,
  googleKey?: string,
): Promise<Offer[]> {
  const recording = editionOf(details, "audio").isbn;
  const ebook = editionOf(details, "ebook").isbn;
  const [audioOffers, ebookOffers] = await Promise.all([
    publicOffers("audio", recording),
    publicOffers("ebook", ebook, googleKey),
  ]);
  return [...audioOffers, ...ebookOffers];
}
