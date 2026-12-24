/**
 * What the Wishlist page shows for each wish: which wished books the library
 * now holds and can play, what a row says about its price, and the address
 * of the book that is open.
 *
 * @module
 */
import type {
  createWishlistItem,
  PurchaseHint,
  PurchaseHintsQuery,
  PurchaseHintsResponse,
  Wish,
} from "@/lib/api";
import { type CatalogTitle, formatShelfBestPrice, storeLabel } from "@/lib/catalogTitle";
import type { TitleDetail } from "@/lib/titleDetail";

/** The address parameter that names the open book. */
export const OPEN_BOOK_PARAM = "book";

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

/** What the stores answered for a list of titles. */
export interface PriceLines {
  /** {@link openBookKey} to what the page shows. */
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
      const key = openBookKey(title);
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
 * The name a title has in the page's address: its queue entry's when it is a
 * row of everyone's wishes, else the reader's own wish.
 *
 * @param title - A wished title.
 * @returns The name, or `null` for a title with neither.
 */
export function openBookKey(
  title: Pick<CatalogTitle, "entry_key" | "wishlist_uuid">,
): string | null {
  return title.entry_key ?? title.wishlist_uuid ?? null;
}

/**
 * The title an address names.
 *
 * @param titles - The page's titles, the reader's own first.
 * @param search - The address's query, `location.search`.
 * @returns The title, or `null` when it names none that is listed.
 */
export function openBookIn(titles: readonly CatalogTitle[], search: string): CatalogTitle | null {
  const key = new URLSearchParams(search).get(OPEN_BOOK_PARAM);
  if (!key) return null;
  return titles.find((title) => title.entry_key === key || title.wishlist_uuid === key) ?? null;
}

/**
 * The page's address with a book open, or with none.
 *
 * @param location - The address now.
 * @param key - The book's {@link openBookKey}, or `null` for none.
 * @returns Path and query.
 */
export function openBookAddress(
  location: Pick<Location, "pathname" | "search">,
  key: string | null,
): string {
  const params = new URLSearchParams(location.search);
  if (key) params.set(OPEN_BOOK_PARAM, key);
  else params.delete(OPEN_BOOK_PARAM);
  const search = params.toString();
  return `${location.pathname}${search ? `?${search}` : ""}`;
}

/**
 * What a new wish says about the book a details window shows.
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
    notes,
  };
}
