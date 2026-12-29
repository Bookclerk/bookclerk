import { useCallback, useEffect, useState } from "react";
import { CoverThumb } from "@/components/CoverThumb";
import { ShelfHeading } from "@/components/LibraryShelf";
import { TasteMatch } from "@/components/TasteMatch";
import { fetchDiscoverFeed, fetchPurchaseHints, fetchWishlist } from "@/lib/api";
import { useBookChanges, useOpenBook } from "@/lib/bookNav";
import { bookRouteFor } from "@/lib/bookRoute";
import type { CatalogTitle } from "@/lib/catalogTitle";
import { useLoad, useNewestRead } from "@/lib/hooks";
import { useLiveRefresh } from "@/lib/live";
import { closestToTaste, type TasteFind } from "@/lib/storeTaste";
import { followPrices } from "@/lib/wishlist";

/** Most books the shelf shows. */
const SHELF_BOOKS = 20;

/** Delay between re-reads of a feed the server is still building, in ms. */
const UNFINISHED_POLL_MS = 15_000;

/** The same delay while the live socket is open and tells of the feed itself. */
const UNFINISHED_OPEN_POLL_MS = 30_000;

/**
 * The books Discover knows at the stores that match the viewer's taste
 * best, in a row that scrolls sideways. Renders nothing while there are
 * none: My taste is whole without it.
 */
export function StoreTasteShelf() {
  const [finds, setFinds] = useState<TasteFind[]>([]);
  const [prices, setPrices] = useState<ReadonlyMap<string, string>>(new Map());
  // The server is still building the feed, or replacing the books shown.
  const [unfinished, setUnfinished] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const openBookPage = useOpenBook();
  const startRead = useNewestRead();

  const read = useCallback(async () => {
    const isNewest = startRead();
    try {
      const [feed, wishes] = await Promise.all([fetchDiscoverFeed(), fetchWishlist()]);
      if (!isNewest()) return;
      const found = closestToTaste(feed, wishes, SHELF_BOOKS);
      setFinds(found);
      setUnfinished(feed.state !== "ready");
      const named = found.map(({ title }) => ({ ...title, entry_key: title.work_key }));
      // Not awaited: slow stores must not hold up the next read of the feed.
      followPrices(named, fetchPurchaseHints, isNewest, (lines) =>
        setPrices((shown) => new Map([...shown, ...lines])),
      ).catch(() => {
        // A book without a price is shown without one.
      });
    } catch {
      // The rest of the page does not need the stores; the shelf stays away.
    }
  }, [startRead]);
  useLoad(read);
  useBookChanges(() => void read());
  useLiveRefresh(["discover"], read, {
    enabled: unfinished,
    pollMs: UNFINISHED_POLL_MS,
    openPollMs: UNFINISHED_OPEN_POLL_MS,
  });
  // A page that is gone shows no late answer.
  useEffect(() => () => void startRead(), [startRead]);

  /** Opens a book's page. */
  function open(title: CatalogTitle) {
    const book = bookRouteFor(title);
    setError(book ? null : `“${title.title}” has no page: nothing says which book it is.`);
    if (book) openBookPage(book, { title, commerce: true });
  }

  if (finds.length === 0) return null;
  return (
    <section aria-labelledby="taste-stores-heading">
      <ShelfHeading id="taste-stores-heading" title="Closest to your taste at the stores" />
      <p className="-mt-2 mb-3 text-sm text-ink/70">
        Books the library does not have, best match first.
      </p>
      {error ? (
        <p className="mb-3 text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      <ul className="-mx-3 flex gap-4 overflow-x-auto px-3 pb-3 sm:-mx-5 sm:gap-5 sm:px-5">
        {finds.map(({ title, match }) => (
          <li key={title.work_key} className="w-36 shrink-0 sm:w-[calc(10rem+var(--cover-growth))]">
            <button
              type="button"
              className="block aspect-square w-full overflow-hidden rounded-lg bg-fold shadow-sm focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal"
              onClick={() => open(title)}
              aria-label={`Open details for ${title.title}`}
            >
              <CoverThumb
                path={title.cover_path}
                size={360}
                className="h-full w-full rounded-none bg-transparent shadow-none"
              />
            </button>
            <h3 className="mt-2 truncate font-semibold leading-snug text-ink" title={title.title}>
              {title.title}
            </h3>
            <p className="truncate text-sm text-ink/70">{title.authors ?? "Unknown author"}</p>
            <p className="flex items-center justify-between gap-2 text-sm">
              <span className="truncate text-ink/70">
                {title.wishlist_uuid ? "Wished for" : prices.get(title.work_key)}
              </span>
              <TasteMatch match={match} />
            </p>
          </li>
        ))}
      </ul>
    </section>
  );
}
