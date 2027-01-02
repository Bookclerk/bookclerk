// The signed-out catalog protocol used by source-libro. A match must be
// available to buy now and explicitly DRM-free. Never copy a returned URL.
import { isObject } from "./library-key.ts";
import { boundedBody } from "./public-media.ts";
import { validIsbn } from "./storefronts.ts";

/** Catalog version paired with the v12 details endpoint in source-libro. */
const APP_VERSION = "7.37.4";
/** Bound the full response, including unrelated titles and artwork. */
const MAX_BYTES = 96 * 1024;
/** Canonical storefront route for an exact audiobook ISBN. */
const AUDIOBOOKS = "https://libro.fm/audiobooks/";

/**
 * Check a direct ISBN destination. Only a verified library quote may include
 * a title slug. A public link must match an edition we sent for verification.
 *
 * @param url - Proposed destination.
 * @param editions - Public ISBNs or omitted for an independent library quote.
 * @returns Whether this is an exact Libro.fm recording link.
 */
export function isLibroPage(
  url: string | undefined,
  editions?: readonly (string | undefined)[],
): boolean {
  if (!url?.startsWith(AUDIOBOOKS)) return false;
  const id = url.slice(AUDIOBOOKS.length);
  return editions
    ? validIsbn(id) && editions.includes(id)
    : validIsbn(/^(\d{13})(?:-[a-z0-9-]+)?$/.exec(id)?.[1]);
}

/**
 * Check the requested ISBN against the primary recording and sale flags.
 * The catalog's decimal price omits the currency. Compare only within this
 * signed-out store lookup, never against another store or a personal quote.
 *
 * @param text - Bounded UTF-8 JSON for a single public recording.
 * @param isbn - Public catalog edition sent to Libro.fm.
 * @returns The comparable cost and an untracked link, or undefined on a miss.
 */
export function parseLibro(text: string, isbn: string) {
  if (!validIsbn(isbn) || text.length > MAX_BYTES) return undefined;
  let reply: unknown;
  try {
    reply = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(reply) || !isObject(reply["data"])) return undefined;
  const book = reply["data"]["audiobook"];
  const sale = reply["data"]["purchase_info"];
  if (
    !isObject(book) ||
    (book["isbn"] !== isbn && book["isbn"] !== Number(isbn)) ||
    !isObject(sale) ||
    sale["for_sale"] !== true ||
    sale["purchase_available"] !== true ||
    sale["requires_drm"] !== false ||
    typeof sale["price"] !== "string" ||
    !/^\d{1,5}\.\d\d$/.test(sale["price"])
  )
    return undefined;
  const currency = sale["currency"];
  if (currency !== undefined && (typeof currency !== "string" || !/^[A-Z]{3}$/.test(currency)))
    return undefined;
  return { url: AUDIOBOOKS + isbn, amount: Number(sale["price"].replace(".", "")), currency };
}

/**
 * Verify one public audiobook against the same signed-out API as the
 * library plugin. Send no cookies, account information or search text.
 *
 * @param isbn - Valid public ISBN-13, including its check digit.
 * @param signal - Shared time budget for all editions.
 * @returns A matched recording or undefined when unavailable.
 */
async function lookup(isbn: string, signal: AbortSignal) {
  try {
    const response = await fetch("https://libro.fm/api/v12/explore/audiobook_details/" + isbn, {
      headers: {
        "User-Agent": "Bookclerk (https://bookclerk.app)",
        Accept: "application/json",
        "X-LibroFm-AppVer": APP_VERSION,
      },
      redirect: "manual",
      signal,
      cf: { cacheEverything: true, cacheTtlByStatus: { "200": 600, "300-599": 0 } },
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return undefined;
    }
    const body = await boundedBody(response, MAX_BYTES);
    if (!body) return undefined;
    return parseLibro(new TextDecoder("utf-8", { fatal: true }).decode(body), isbn);
  } catch {
    return undefined;
  }
}

/**
 * Select one DRM-free product across at most three public recordings.
 *
 * @param isbn - Primary public audio ISBN, if known.
 * @param alternatives - Further public audio ISBNs for the selected work.
 * @returns An unpriced product destination, or undefined on a miss.
 */
export async function libro(
  isbn: string | undefined,
  alternatives: readonly string[] = [],
): Promise<string | undefined> {
  const codes = [...new Set([isbn, ...alternatives].filter(validIsbn))].slice(0, 3);
  if (!codes.length) return undefined;
  const signal = AbortSignal.timeout(1300);
  const found = await Promise.all(codes.map((code) => lookup(code, signal)));
  const matches = found.filter((item) => item !== undefined);
  const market = matches[0]?.currency;
  return matches.filter((item) => item.currency === market).sort((a, b) => a.amount - b.amount)[0]
    ?.url;
}
