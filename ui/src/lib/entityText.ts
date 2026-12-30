/**
 * The words series and person pages use for counts and prices.
 *
 * @module
 */
import type { EntityKind, MissingPrice, PersonRole, PurchaseHint, Recommendation } from "@/lib/api";
import { formatShelfBestPrice, storeLabel } from "@/lib/catalogTitle";
import { formatDuration } from "@/lib/libraryFilters";

/** The singular noun for a page kind, inside a sentence. */
export const ENTITY_NOUN: Record<EntityKind, string> = {
  series: "series",
  people: "person",
};

/**
 * What a person is called over their name.
 *
 * @param roles - Their part in each work of their page.
 * @returns For example "Narrator", or "Author and narrator" for someone who
 *   wrote at least as much as they read; empty when nothing is listed.
 */
export function personTitle(roles: readonly (readonly PersonRole[])[]): string {
  const wrote = roles.filter((r) => r.includes("author")).length;
  const read = roles.filter((r) => r.includes("narrator")).length;
  if (wrote === 0) return read === 0 ? "" : "Narrator";
  if (read === 0) return "Author";
  return wrote >= read ? "Author and narrator" : "Narrator and author";
}

/** ISO 4217 currencies with no minor unit: one yen is one minor unit. */
const NO_MINOR_UNIT = "BIF CLP DJF GNF ISK JPY KMF KRW PYG RWF UGX VND VUV XAF XOF XPF".split(" ");

/** ISO 4217 currencies whose minor unit is a thousandth. */
const THOUSANDTHS = "BHD IQD JOD KWD LYD OMR TND".split(" ");

/**
 * How many decimals the minor units of a currency stand for: two for USD,
 * none for JPY. The server counts them the same way (`minor_digits` in
 * `bookclerk-storefront`); a browser's own number is how many are usually
 * shown, which is fewer for a few currencies.
 *
 * @param currency - ISO 4217 code.
 * @returns The decimals; two for a code nobody knows.
 */
export function minorDigits(currency: string): number {
  if (NO_MINOR_UNIT.includes(currency)) return 0;
  return THOUSANDTHS.includes(currency) ? 3 : 2;
}

/**
 * Formats minor units of a currency for display.
 *
 * @param cents - Amount in minor units.
 * @param currency - ISO 4217 code.
 * @returns Text such as `$44.97`.
 */
export function formatMoney(cents: number, currency: string): string {
  try {
    const digits = minorDigits(currency);
    const format = new Intl.NumberFormat(undefined, {
      style: "currency",
      currency,
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    });
    return format.format(cents / 10 ** digits);
  } catch {
    return `${(cents / 100).toFixed(2)} ${currency}`;
  }
}

/**
 * What the books the library lacks of a series cost.
 *
 * @param missing - The sum, from the page.
 * @returns A sentence such as "The other 3 cost $44.97 on Audible."
 */
export function missingLine(missing: MissingPrice): string {
  const count = missing.priced + missing.unpriced;
  const books = count === 1 ? "The other one costs" : `The other ${count} cost`;
  const where = missing.source
    ? `on ${storeLabel(missing.source)}`
    : "at the cheapest store for each";
  const unpriced = missing.unpriced > 0 ? `, not counting ${missing.unpriced} with no price` : "";
  return `${books} ${formatMoney(missing.total_cents, missing.currency)} ${where}${unpriced}.`;
}

/**
 * How many books something has and how many of them are here.
 *
 * @param books - All of them.
 * @param held - The library's.
 * @returns For example "6 books, 2 in your library".
 */
export function countHeld(books: number, held: number): string {
  const all = books === 1 ? "1 book" : `${books} books`;
  return `${all}, ${held === 0 ? "none" : held} in your library`;
}

/**
 * What a book the library lacks costs at the cheapest store, and how long
 * it is.
 *
 * @param card - The store card.
 * @param best - The best offer known; null when no store has one.
 * @param wished - Whether the patron already wishes for it.
 * @returns For example "$12.99 on Libro.fm, 4h 30m".
 */
export function storeNote(
  card: Pick<Recommendation, "length_minutes">,
  best: PurchaseHint | null,
  wished: boolean,
): string {
  const price = best ? formatShelfBestPrice(best) : null;
  const parts = [
    wished ? "On your wishlist" : null,
    best && price ? `${price} on ${storeLabel(best.source)}` : null,
    card.length_minutes ? formatDuration(card.length_minutes) : null,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(", ") : "Not in your library";
}
