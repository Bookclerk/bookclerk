/**
 * What the Wishlist page shows for each wish: which wished books the library
 * now holds and can play, and what a row says about its price.
 *
 * @module
 */
import type {
  createWishlistItem,
  PurchaseHint,
  PurchaseHintsQuery,
  PurchaseHintsResponse,
  Wish,
  WishSale,
} from "@/lib/api";
import { type CatalogTitle, formatShelfBestPrice, storeLabel } from "@/lib/catalogTitle";
import { PRICE_RETRY_DELAYS_MS } from "@/lib/priceRetries";
import type { TitleDetail } from "@/lib/titleDetail";

/**
 * Whether a wished book has arrived and waits to be heard: its recording is
 * in the library, its audio is acquired, and the reader never started it.
 *
 * @param wish - One of the reader's wishes.
 * @returns True when the page announces it as ready to play.
 */
export function isReadyToPlay(wish: Wish): boolean {
  const arrival = wish.arrival;
  return Boolean(arrival?.play_edition_id) && !arrival?.is_started;
}

/**
 * What a wish's tile says about its place in the library.
 *
 * @param wish - One of the reader's wishes.
 * @returns A short line, or `null` while the library does not hold it.
 */
export function wishArrival(wish: Wish | undefined): string | null {
  const arrival = wish?.arrival;
  if (!arrival) return null;
  switch (arrival.acquire_status) {
    case "acquired":
      return "In the library";
    case "queued":
    case "downloading":
      return "Downloading";
    case "not_acquired":
    case "error":
      return "Not downloaded yet";
  }
}

/**
 * A store's price for a title, with the store's name.
 *
 * @param hint - The offer, if there is one.
 * @returns For example `$12.99 at Audible`, or `null` without a price.
 */
export function priceLine(
  hint:
    | Pick<PurchaseHint, "source" | "price_label" | "member_price_label" | "list_price_label">
    | null
    | undefined,
): string | null {
  const price = hint ? formatShelfBestPrice(hint) : null;
  return hint && price ? `${price} at ${storeLabel(hint.source)}` : null;
}

/**
 * What a wish's tile says while its book is on sale.
 *
 * @param sale - The lower price, if there is one.
 * @returns For example `$4.99 at Libro.fm, usually $14.99`, or `null`.
 */
export function saleLine(sale: WishSale | null | undefined): string | null {
  if (!sale) return null;
  const now = `${sale.price_cents === 0 ? "Free" : sale.price_label} at ${sale.store}`;
  return sale.usual_label ? `${now}, usually ${sale.usual_label}` : now;
}

/**
 * Puts the wishes on sale first, each part in the order it had.
 *
 * @param rows - Rows with the wish each shows.
 * @returns The rows in the order the page shows them.
 */
export function onSaleFirst<T extends { wish?: Pick<Wish, "sale"> }>(rows: readonly T[]): T[] {
  return [...rows.filter((row) => row.wish?.sale), ...rows.filter((row) => !row.wish?.sale)];
}

/**
 * The currency a wish's price is asked for in: the one it waits in already,
 * else the one the stores ask.
 *
 * @param wish - One of the reader's wishes.
 * @returns An ISO 4217 code; US dollars when no store named one.
 */
export function wishCurrency(wish: Pick<Wish, "target_price" | "sale" | "purchase_hints">): string {
  const hinted = wish.purchase_hints?.find((hint) => hint.currency)?.currency;
  return wish.target_price?.currency ?? wish.sale?.currency ?? hinted ?? "USD";
}

/**
 * How many decimals a currency has: two for USD, none for JPY.
 *
 * @param currency - ISO 4217 code.
 * @returns The decimals; two for a code nobody knows.
 */
function decimalsOf(currency: string): number {
  try {
    const format = new Intl.NumberFormat("en", { style: "currency", currency });
    return format.resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    return 2;
  }
}

/**
 * An amount as it is typed, without the currency.
 *
 * @param cents - Minor units.
 * @param currency - ISO 4217 code.
 * @returns For example `4.99`.
 */
export function amountText(cents: number, currency: string): string {
  const decimals = decimalsOf(currency);
  return (cents / 10 ** decimals).toFixed(decimals);
}

/**
 * Reads a typed amount.
 *
 * @param text - Digits, with a point or a comma before the decimals.
 * @param currency - ISO 4217 code.
 * @returns Minor units, or `null` for anything else.
 */
export function readAmount(text: string, currency: string): number | null {
  const decimals = decimalsOf(currency);
  const typed = /^(\d{1,6})(?:[.,](\d+))?$/.exec(text.trim());
  if (!typed) return null;
  const part = typed[2] ?? "";
  if (part.length > decimals) return null;
  return Number(typed[1] + part.padEnd(decimals, "0"));
}

/** What the stores answered for a list of titles. */
export interface PriceLines {
  /** {@link wishRowKey} to what the page shows. */
  lines: Map<string, string>;
  /** Titles some store had not answered for yet, to be asked again. */
  unfinished: CatalogTitle[];
}

/**
 * Asks the stores for the best price of each title, as this reader would pay
 * it. A reader who may not see prices, and a title no store answered for,
 * get none.
 *
 * @param titles - Wished titles.
 * @param ask - Looks one title's offers up.
 * @returns The prices, and the titles worth asking for again.
 */
export async function priceLines(
  titles: readonly CatalogTitle[],
  ask: (query: PurchaseHintsQuery) => Promise<Pick<PurchaseHintsResponse, "best" | "incomplete">>,
): Promise<PriceLines> {
  const unfinished: CatalogTitle[] = [];
  const lines = await Promise.all(
    titles.map(async (title): Promise<[string, string][]> => {
      const key = wishRowKey(title);
      if (!key) return [];
      try {
        const { best, incomplete } = await ask({
          title: title.title,
          authors: title.authors,
          asin: title.asin,
          isbn: title.isbn,
          store_editions: title.store_editions,
        });
        if (incomplete) unfinished.push(title);
        const line = priceLine(best);
        return line ? [[key, line]] : [];
      } catch {
        // A store that does not answer leaves the row without a price.
        return [];
      }
    }),
  );
  return { lines: new Map(lines.flat()), unfinished };
}

/**
 * Shows what titles cost, asking again for the ones whose stores had not all
 * answered ({@link PRICE_RETRY_DELAYS_MS}).
 *
 * @param titles - Titles, each with a {@link wishRowKey}.
 * @param ask - Looks one title's offers up.
 * @param current - Whether the page still wants the answer.
 * @param show - Takes each round's prices, by key. A price of an earlier
 *   round stays until a newer one replaces it.
 */
export async function followPrices(
  titles: readonly CatalogTitle[],
  ask: Parameters<typeof priceLines>[1],
  current: () => boolean,
  show: (lines: ReadonlyMap<string, string>) => void,
): Promise<void> {
  let asked = titles;
  for (let again = 0; asked.length > 0; again += 1) {
    const { lines, unfinished } = await priceLines(asked, ask);
    if (!current()) return;
    show(lines);
    const wait = PRICE_RETRY_DELAYS_MS[again];
    if (wait === undefined || unfinished.length === 0) return;
    asked = unfinished;
    await new Promise((done) => setTimeout(done, wait));
    if (!current()) return;
  }
}

/**
 * The key a title's price is kept under: its queue entry's when it is a
 * row of everyone's wishes, else the reader's own wish.
 *
 * @param title - A wished title.
 * @returns The key, or `null` for a title with neither.
 */
export function wishRowKey(
  title: Pick<CatalogTitle, "entry_key" | "wishlist_uuid">,
): string | null {
  return title.entry_key ?? title.wishlist_uuid ?? null;
}

/**
 * What a new wish says about the book a row shows.
 *
 * @param detail - The book.
 * @param notes - Where the wish was made.
 * @returns The body of the request that makes the wish.
 */
export function wishBody(
  detail: TitleDetail,
  notes: string,
): Parameters<typeof createWishlistItem>[0] {
  return {
    title: detail.title,
    authors: detail.authors ?? undefined,
    asin: detail.asin ?? undefined,
    isbn: detail.isbn ?? undefined,
    store_editions: detail.store_editions ?? undefined,
    purchase_hints: detail.purchase_hints ?? undefined,
    cover_url: detail.cover_url ?? undefined,
    description: detail.description ?? undefined,
    subtitle: detail.subtitle ?? undefined,
    narrators: detail.narrators ?? undefined,
    series: detail.series ?? undefined,
    series_index: detail.series_index ?? undefined,
    publisher: detail.publisher ?? undefined,
    length_minutes: detail.length_minutes ?? undefined,
    published_at: detail.published_at ?? undefined,
    genres: detail.categories ?? undefined,
    language: detail.language ?? undefined,
    queue_entry: detail.queue_entry ?? undefined,
    notes,
  };
}
