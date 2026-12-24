import { useCallback, useEffect, useState } from "react";
import type { AppNavProps } from "@/components/AppNav";
import { CoverThumb } from "@/components/CoverThumb";
import { ShelfHeading } from "@/components/LibraryShelf";
import { TasteMatch } from "@/components/TasteMatch";
import { CatalogTitleDetailModal, type TitleMetaSearchKind } from "@/components/TitleDetailModal";
import {
  createWishlistItem,
  fetchDiscoverFeed,
  fetchPurchaseHints,
  fetchWishlist,
  removeWishlistItem,
} from "@/lib/api";
import { discoverSearchFromMeta } from "@/lib/catalogTitle";
import { useLoad, useNewestRead } from "@/lib/hooks";
import { queueDiscoverSearch } from "@/lib/routes";
import { closestToTaste, type TasteFind } from "@/lib/storeTaste";
import type { TitleDetail } from "@/lib/titleDetail";
import { OPEN_BOOK_PARAM, openBookAddress, priceLines, wishBody } from "@/lib/wishlist";

/** Most books the shelf shows. */
const SHELF_BOOKS = 20;

/** The book the page's address names, if any. */
function openInAddress(): string | null {
  return new URLSearchParams(window.location.search).get(OPEN_BOOK_PARAM);
}

/**
 * The books Discover knows at the stores that match the viewer's taste
 * best, in a row that scrolls sideways. Renders nothing while there are
 * none: My taste is whole without it.
 *
 * @param props - The page's navigation, for a search started in a book's
 *   details.
 */
export function StoreTasteShelf({ nav }: { nav: AppNavProps }) {
  const [finds, setFinds] = useState<TasteFind[]>([]);
  const [prices, setPrices] = useState<ReadonlyMap<string, string>>(new Map());
  const [open, setOpen] = useState<string | null>(openInAddress);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const startRead = useNewestRead();

  const read = useCallback(async () => {
    const isNewest = startRead();
    try {
      const [feed, wishes] = await Promise.all([fetchDiscoverFeed(), fetchWishlist()]);
      if (!isNewest()) return;
      const found = closestToTaste(feed, wishes, SHELF_BOOKS);
      setFinds(found);
      const named = found.map(({ title }) => ({ ...title, entry_key: title.work_key }));
      const { lines } = await priceLines(named, fetchPurchaseHints);
      if (isNewest()) setPrices((shown) => new Map([...shown, ...lines]));
    } catch {
      // The rest of the page does not need the stores; the shelf stays away.
    }
  }, [startRead]);
  useLoad(read);
  // A page that is gone shows no late answer.
  useEffect(() => () => void startRead(), [startRead]);

  // Back and Forward open and close the details with the address.
  useEffect(() => {
    const follow = () => setOpen(openInAddress());
    window.addEventListener("popstate", follow);
    return () => window.removeEventListener("popstate", follow);
  }, []);

  /** Opens a book's details, in the address too. */
  function show(key: string) {
    setError(null);
    setOpen(key);
    window.history.pushState(null, "", openBookAddress(window.location, key));
  }

  /** Closes the details and takes the book out of the address. */
  function close() {
    setOpen(null);
    window.history.replaceState(window.history.state, "", openBookAddress(window.location, null));
  }

  /** Changes the viewer's wishes and reads the shelf again. */
  async function change(run: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await run();
      await read();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not change your wishlist");
    } finally {
      setBusy(false);
    }
  }

  if (finds.length === 0) return null;
  const selected = finds.find(({ title }) => title.work_key === open)?.title;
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
              onClick={() => show(title.work_key)}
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
      {selected ? (
        <CatalogTitleDetailModal
          title={selected}
          busy={busy}
          onClose={close}
          onWishlist={(title: TitleDetail) =>
            void change(() => createWishlistItem(wishBody(title, "Wishlisted from My taste")))
          }
          onRemoveWishlist={(title: TitleDetail) => {
            const uuid = title.wishlist_uuid;
            if (uuid) void change(() => removeWishlistItem(uuid));
          }}
          onMetaSearch={(kind: TitleMetaSearchKind, value: string) => {
            queueDiscoverSearch(discoverSearchFromMeta(kind, value));
            nav.onNavigate("discover");
          }}
        />
      ) : null}
    </section>
  );
}
