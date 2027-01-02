// Resolve product links only for a selected public work. No library records
// or search strings are inputs to any external lookup.
import { before } from "./answers.ts";
import type { BookDetails, CatalogBook } from "./catalog.ts";
import { downpour } from "./downpour.ts";
import type { Env } from "./env.ts";
import { libro } from "./libro.ts";
import { publicOffers, publicOffersForWork } from "./public-media.ts";
import { editionOf } from "./storefronts.ts";
import { thriftBooks } from "./thriftbooks.ts";

/**
 * Resolve unpriced store buttons for shared cards. Private full details
 * may also use a direct link when no quote is known. A price-only reply
 * never needs to request unpriced destinations.
 *
 * @param env - Public storefront lookup controls.
 * @param book - Display credit for local verification of the selected product.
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
  if (!details || env.PUBLIC_STORE_PRICES === "off") return details;
  const fallback = { ...details, stores: {} };
  return before(deadline - 100, async () => {
    const isbn = editionOf(details, "audio").isbn;
    const [recording, download, print, prices] = await Promise.all([
      view === "prices"
        ? undefined
        : downpour(isbn, book.title, book.authorNames ?? book.authors, details.audioIsbns),
      view === "prices" ? undefined : libro(isbn, details.audioIsbns),
      thriftBooks(editionOf(details, "print").isbn, details.printIsbns),
      view === "public"
        ? publicOffers("ebook", editionOf(details, "ebook").isbn)
        : publicOffersForWork(details),
    ]);
    const ebook = prices.find((offer) => offer.format === "ebook");
    return {
      ...details,
      stores: {
        ...(download ? { libro: download } : {}),
        ...(recording ? { downpour: recording } : {}),
        ...(ebook ? { appleEbook: ebook.url } : {}),
        ...(print ? { thriftBooks: print.url } : {}),
      },
      offers: view === "public" ? [] : print ? [...prices, print] : prices,
    };
  }).catch(() => fallback);
}
