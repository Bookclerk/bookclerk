// Resolve product links only for a selected public work. No library records
// or search strings are inputs to any external lookup.
import { before } from "./answers.ts";
import { appleRecording } from "./apple-work.ts";
import type { BookDetails, CatalogBook } from "./catalog.ts";
import { downpour } from "./downpour.ts";
import type { Env } from "./env.ts";
import { isWorkId } from "./interactions.ts";
import { libro } from "./libro.ts";
import { publicOffers, publicOffersForWork } from "./public-media.ts";
import { hasFormat, workIsbns } from "./storefronts.ts";
import { thriftBooks } from "./thriftbooks.ts";

/**
 * Resolve unpriced store buttons for shared cards. Private full details
 * may also use a direct link when no quote is known. A price-only reply
 * never needs to request unpriced destinations.
 *
 * @param env - Public storefront lookup controls.
 * @param book - Public catalog credit, never the query or the library's byline.
 * @param details - Parsed public catalog editions, never library offers.
 * @param deadline - Original command deadline in Unix milliseconds.
 * @param view - Public, full private, or lowest-price links only.
 * @returns Work metadata with untracked links and private-only public quotes.
 */
export async function withStores(
  env: Pick<Env, "PUBLIC_STORE_PRICES">,
  book: CatalogBook,
  details: BookDetails | undefined,
  deadline: number,
  view: "public" | "private" | "prices",
): Promise<BookDetails | undefined> {
  if (!details || !isWorkId(book.work) || env.PUBLIC_STORE_PRICES === "off") return details;
  const audio = workIsbns(details, "audio");
  const paper = workIsbns(details, "print");
  // One slow store must not erase a price already verified at another.
  const lookup = <T>(read: () => Promise<T>) => before(deadline - 100, read).catch(() => undefined);
  const price: typeof publicOffers = (format, isbn) =>
    before(deadline - 200, () => publicOffers(format, isbn), 900).catch(() => []);
  const search = hasFormat(details, "audio")
    ? () => before(deadline - 200, () => appleRecording(book)).catch(() => undefined)
    : undefined;
  const [prices = [], print, download, recording] = await Promise.all([
    lookup(() => publicOffersForWork(details, search, price)),
    lookup(() => thriftBooks(paper[0], paper)),
    view === "prices" ? undefined : lookup(() => libro(audio[0], audio)),
    view === "prices"
      ? undefined
      : lookup(() => downpour(audio[0], book.title, book.authorNames ?? book.authors, audio)),
  ]);
  const ebook = prices.find((offer) => offer.format === "ebook");
  const spoken = prices.find((offer) => offer.format === "audio");
  return {
    ...details,
    stores: {
      ...(download ? { libro: download } : {}),
      ...(recording ? { downpour: recording } : {}),
      ...(ebook ? { appleEbook: ebook.url } : {}),
      ...(spoken ? { appleAudio: spoken.url } : {}),
      ...(print ? { thriftBooks: print.url } : {}),
    },
    offers: view === "public" ? [] : print ? [...prices, print] : prices,
  };
}
