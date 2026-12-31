import { type CSSProperties, useEffect, useState } from "react";
import { Bell, BellRing, Bookmark, BookmarkCheck, Play, Trash2 } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { CoverThumb } from "@/components/CoverThumb";
import { PageHeading } from "@/components/PageHeading";
import { TargetPriceDialog } from "@/components/TargetPriceDialog";
import { TasteMatch } from "@/components/TasteMatch";
import { WisherAvatars } from "@/components/WisherAvatars";
import { titleDetailFromCatalog } from "@/lib/titleDetail";
import { Button } from "@/components/ui/button";
import {
  applyTitleMeta,
  attachWishersFromQueue,
  catalogTitleFromQueueEntry,
  catalogTitleFromRequest,
  formatSeriesLabel,
  titleNeedsShelfMeta,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import {
  createWishlistItem,
  fetchPurchaseHints,
  fetchRequestQueue,
  fetchTitleMetaBatch,
  fetchWishlist,
  removeWishlistItem,
  saveTargetPrice,
  signOut,
  type GlobalQueueEntry,
  type TargetPrice,
  type Wish,
} from "@/lib/api";
import { canListenAs } from "@/lib/desktop";
import { useServerCan } from "@/lib/serverCan";
import { playWork } from "@/lib/webPlayer";
import {
  followPrices,
  isReadyToPlay,
  onSaleFirst,
  saleLine,
  wishArrival,
  wishBody,
  wishRowKey,
} from "@/lib/wishlist";
import { formatMoney } from "@/lib/entityText";
import { pricesVisible } from "@/lib/pricesVisible";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { formatDuration } from "@/lib/libraryFilters";
import { useBookChanges, useOpenBook } from "@/lib/bookNav";
import { bookRouteFor } from "@/lib/bookRoute";
import { myWishFor } from "@/lib/myWish";
import { languagesDiffer, notableRecording } from "@/lib/recording";
import { useLoadOn, useNewestRead } from "@/lib/hooks";

/** The page's cover columns: as many as fit, at the Library's middle size. */
const coverGridClass =
  "grid grid-cols-[repeat(auto-fill,minmax(min(var(--cover),calc(50%-0.5rem)),1fr))] gap-x-4 gap-y-6 sm:gap-x-5";

/** The width of a cover column, growing with a very wide window. */
const COVER_WIDTH = { "--cover": "calc(10rem + var(--cover-growth))" } as CSSProperties;

/** The faces of the people who wish for a title, and how many they are. */
function Wishers({ title }: { title: CatalogTitle }) {
  const count = title.wish_count ?? title.wishers?.length ?? 0;
  if (count === 0) return null;
  return (
    <span className="flex shrink-0 items-center gap-1.5">
      <WisherAvatars wishers={title.wishers ?? []} wishCount={title.wish_count} />
      <span className="tabular-nums text-xs font-semibold text-teal-text" aria-hidden>
        ×{count}
      </span>
      <span className="sr-only">
        Wished for by {count} {count === 1 ? "person" : "people"}
      </span>
    </span>
  );
}

/**
 * A wished book that is in the library now and that the reader has not
 * started, with Play and a way to take it off the list.
 */
function ReadyCard({
  title,
  busy,
  onOpen,
  onPlay,
  onRemove,
}: {
  title: CatalogTitle;
  busy: boolean;
  onOpen: () => void;
  onPlay?: () => void;
  onRemove: () => void;
}) {
  return (
    <li className="flex min-w-0 items-center gap-4 rounded-xl bg-ink p-4 text-paper dark:bg-fold dark:text-ink sm:gap-6 sm:p-5">
      <button
        type="button"
        className="shrink-0 rounded-lg focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
        onClick={onOpen}
        aria-label={`Open details for ${title.title}`}
      >
        <CoverThumb path={title.cover_path} className="h-24 w-24 rounded-lg sm:h-32 sm:w-32" />
      </button>
      <div className="min-w-0 flex-1 space-y-1">
        <h3 className="line-clamp-2 font-display text-lg font-semibold leading-snug sm:text-xl">
          {title.title}
        </h3>
        <p className="text-sm">You wished for this. It is in the library now.</p>
        <div className="flex flex-wrap items-center gap-2 pt-2">
          {onPlay ? (
            <Button
              className="bg-paper text-ink hover:bg-paper/85 dark:bg-ink dark:text-paper dark:hover:bg-ink/85"
              onClick={onPlay}
              aria-label={`Play ${title.title}`}
            >
              <Play className="h-4 w-4 fill-current" aria-hidden />
              Play
            </Button>
          ) : null}
          <Button
            className="bg-transparent text-paper shadow-none hover:bg-paper/15 dark:text-ink dark:hover:bg-ink/15"
            disabled={busy}
            onClick={onRemove}
            aria-label={`Remove ${title.title} from your wishlist`}
          >
            Remove
          </Button>
        </div>
      </div>
    </li>
  );
}

/** One of the reader's wishes as a cover, with what it is a wish for. */
function WishTile({
  title,
  lines,
  sale,
  target,
  match,
  busy,
  onOpen,
  onTarget,
  onRemove,
}: {
  title: CatalogTitle;
  lines: (string | null)[];
  /** What it costs while it is on sale; shown in place of the usual price. */
  sale: string | null;
  /** The price its reader waits for. */
  target?: TargetPrice | null;
  match?: number;
  busy: boolean;
  onOpen: () => void;
  /** Asks for the price to wait for; absent for a reader who sees none. */
  onTarget?: () => void;
  onRemove: () => void;
}) {
  return (
    <li className="min-w-0">
      <button
        type="button"
        className="block aspect-square w-full overflow-hidden rounded-lg bg-fold shadow-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
        onClick={onOpen}
        aria-label={`Open details for ${title.title}`}
      >
        <CoverThumb
          path={title.cover_path}
          className="h-full w-full rounded-none bg-transparent shadow-none"
        />
      </button>
      <div className="mt-2 flex items-start gap-1">
        <div className="min-w-0 flex-1">
          <h3 className="truncate font-semibold leading-snug text-ink" title={title.title}>
            {title.title}
          </h3>
          <p className="truncate text-sm text-ink/70">{title.authors ?? "Unknown author"}</p>
          {lines.map((line) =>
            line ? (
              <p key={line} className="truncate text-sm text-ink/70" title={line}>
                {line}
              </p>
            ) : null,
          )}
          {sale ? (
            <p className="text-sm font-semibold text-teal-text">
              <span className="sr-only">Lower price: </span>
              {sale}
            </p>
          ) : null}
          {target ? (
            <p className="truncate text-sm text-ink/70">
              Waiting for {formatMoney(target.price_cents, target.currency)}
            </p>
          ) : null}
          <TasteMatch match={match} className="text-sm" />
        </div>
        {/* One above the other: side by side they leave a title no room. */}
        <div className="-mr-2 flex shrink-0 flex-col">
          {onTarget ? (
            <Button
              variant="ghost"
              className="h-11 w-11 p-0"
              disabled={busy}
              onClick={onTarget}
              title="Tell me at a price"
              aria-label={`Tell me at a price: ${title.title}`}
            >
              {target ? (
                <BellRing className="h-4 w-4" aria-hidden />
              ) : (
                <Bell className="h-4 w-4" aria-hidden />
              )}
            </Button>
          ) : null}
          <Button
            variant="ghost"
            className="h-11 w-11 p-0"
            disabled={busy || !title.wishlist_uuid}
            onClick={onRemove}
            title="Remove from wishlist"
            aria-label={`Remove ${title.title} from your wishlist`}
          >
            <Trash2 className="h-4 w-4" aria-hidden />
          </Button>
        </div>
      </div>
      <Wishers title={title} />
    </li>
  );
}

/**
 * The Wishlist: wished books that have arrived, the reader's own wishes, and
 * what everyone in the library wishes for, most wanted first.
 *
 * @param props - Logout handler, nav props, and whether the session is elevated,
 *   which lets the desktop window's owner play books.
 */
export function WishlistPage({
  onLogout,
  nav,
  elevated,
}: {
  onLogout: () => void;
  nav: AppNavProps;
  elevated?: boolean;
}) {
  const [mine, setMine] = useState<Wish[]>([]);
  const [mineTitles, setMineTitles] = useState<CatalogTitle[]>([]);
  const [queue, setQueue] = useState<GlobalQueueEntry[]>([]);
  const [queueTitles, setQueueTitles] = useState<CatalogTitle[]>([]);
  // What the best offer of each title costs this reader, as the stores answer.
  const [prices, setPrices] = useState<ReadonlyMap<string, string>>(new Map());
  const [error, setError] = useState<string | null>(null);
  // The first read starts as the panel mounts.
  const [busy, setBusy] = useState(true);
  // False until the first load answers, so the lists say they are loading
  // instead of showing their empty messages.
  const [loaded, setLoaded] = useState(false);
  // The wish whose reader is choosing a price to wait for.
  const [targeted, setTargeted] = useState<Wish | null>(null);
  const openBookPage = useOpenBook();

  const serverCan = useServerCan();
  const canPlay = canListenAs(nav.role, elevated) && serverCan.play;
  const newestPrices = useNewestRead();
  // A page that is gone asks no store again.
  useEffect(() => () => void newestPrices(), [newestPrices]);

  /** Opens a wished-for title's page. */
  function open(title: CatalogTitle) {
    const book = bookRouteFor(title);
    if (book) openBookPage(book, { title, commerce: true });
    else setError(`“${title.title}” has no page: nothing says which book it is.`);
  }

  async function enrichTitles(titles: CatalogTitle[]): Promise<CatalogTitle[]> {
    const sparse = titles
      .map((t, index) => ({ t, index }))
      .filter(({ t }) => titleNeedsShelfMeta(t));
    if (sparse.length === 0) return titles;
    try {
      const metas = await fetchTitleMetaBatch(
        sparse.map(({ t }) => ({
          title: t.title,
          authors: t.authors,
          asin: t.asin,
          isbn: t.isbn,
          narrators: t.narrators,
          length_minutes: t.length_minutes,
          store_editions: t.store_editions,
        })),
      );
      const next = [...titles];
      sparse.forEach(({ index }, i) => {
        next[index] = applyTitleMeta(next[index]!, metas[i]);
      });
      return next;
    } catch {
      return titles;
    }
  }

  /** Shows what the titles cost, as the stores answer. */
  function readPrices(titles: CatalogTitle[]) {
    return followPrices(titles, fetchPurchaseHints, newestPrices(), (lines) =>
      setPrices((shown) => new Map([...shown, ...lines])),
    );
  }

  const newest = useNewestRead();
  async function read() {
    const current = newest();
    try {
      const [w, q] = await Promise.all([fetchWishlist(), fetchRequestQueue()]);
      if (!current()) return;
      setMine(w);
      setQueue(q);
      const baseMine = w.map((r) => attachWishersFromQueue(catalogTitleFromRequest(r), q, r));
      const baseQueue = q.map((entry) =>
        catalogTitleFromQueueEntry(entry, myWishFor(w, entry)?.uuid ?? null),
      );
      setMineTitles(baseMine);
      setQueueTitles(baseQueue);
      setLoaded(true);
      const [enrichedMine, enrichedQueue] = await Promise.all([
        enrichTitles(baseMine),
        enrichTitles(baseQueue),
      ]);
      if (!current()) return;
      setMineTitles(enrichedMine);
      setQueueTitles(enrichedQueue);
      const arrived = new Set(w.filter((wish) => wish.arrival).map((wish) => wish.uuid));
      const unbought = enrichedMine.filter((title) => !arrived.has(title.wishlist_uuid ?? ""));
      void readPrices([...unbought, ...enrichedQueue]);
    } catch (err) {
      if (!current()) return;
      setError(err instanceof Error ? err.message : "Failed to load wishlist");
      setLoaded(true);
    } finally {
      if (current()) setBusy(false);
    }
  }

  /** Reads again, showing the read in progress. */
  function refresh() {
    setError(null);
    setBusy(true);
    return read();
  }

  useLoadOn(null, read);
  useBookChanges(() => void refresh());

  async function onRemove(uuid: string) {
    setBusy(true);
    setError(null);
    try {
      await removeWishlistItem(uuid);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to remove wishlist item");
      setBusy(false);
    }
  }

  /** Keeps the price a wish waits for, or says why it could not. */
  async function onTarget(wish: Wish, target: TargetPrice | null): Promise<string | null> {
    try {
      await saveTargetPrice(wish.uuid, target);
    } catch (err) {
      return err instanceof Error ? err.message : "Could not save the price";
    }
    void refresh();
    return null;
  }

  /** Adds a book others wished for to the reader's own wishes. */
  async function onWish(title: CatalogTitle) {
    setBusy(true);
    setError(null);
    try {
      const detail = titleDetailFromCatalog(title);
      await createWishlistItem(wishBody(detail, "Wishlisted from global queue"));
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to wishlist title");
      setBusy(false);
    }
  }

  /** Plays an arrived book, saying so when its audio is not on this server. */
  async function onPlay(wish: Wish) {
    if (!wish.work_id) return;
    try {
      setError(await playWork(wish.work_id, null, wish.arrival?.play_edition_id));
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not play this book");
    }
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  const wishOf = new Map(mine.map((wish) => [wish.uuid, wish]));
  const rows = mineTitles.map((title) => ({
    title,
    wish: wishOf.get(title.wishlist_uuid ?? ""),
  }));
  const ready = rows.filter(({ wish }) => wish && isReadyToPlay(wish));
  const waiting = onSaleFirst(rows.filter(({ wish }) => !wish || !isReadyToPlay(wish)));
  const remove = (title: CatalogTitle) => {
    if (title.wishlist_uuid) void onRemove(title.wishlist_uuid);
  };

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      <div className="flex-1 overflow-y-auto px-3 py-5 sm:px-5">
        <main className={cn("space-y-8", pageWidthClass)}>
          <PageHeading title="Wishlist">
            <p className="text-sm text-ink/70">
              Books you want in the library, and what everyone else wants.
            </p>
          </PageHeading>

          {error ? (
            <p className="text-sm font-medium text-brick-text" role="alert">
              {error}
            </p>
          ) : null}

          {ready.length > 0 ? (
            <section aria-labelledby="ready-heading" className="space-y-3">
              <h2 id="ready-heading" className="font-display text-xl font-semibold text-ink">
                Ready to play
              </h2>
              <ul className="grid grid-cols-[repeat(auto-fit,minmax(min(24rem,100%),1fr))] gap-4">
                {ready.map(({ title, wish }) => (
                  <ReadyCard
                    key={title.wishlist_uuid}
                    title={title}
                    busy={busy}
                    onOpen={() => open(title)}
                    onPlay={canPlay && wish?.work_id ? () => void onPlay(wish) : undefined}
                    onRemove={() => remove(title)}
                  />
                ))}
              </ul>
            </section>
          ) : null}

          <section aria-labelledby="mine-heading" className="space-y-3">
            <h2 id="mine-heading" className="font-display text-xl font-semibold text-ink">
              Your wishlist
            </h2>
            {waiting.length === 0 ? (
              <p className="text-sm text-ink/70">
                {!loaded
                  ? "Loading…"
                  : ready.length > 0
                    ? "Everything you wished for is in the library."
                    : "Nothing yet. Add books from Discover or a store search."}
              </p>
            ) : (
              <ul className={coverGridClass} style={COVER_WIDTH}>
                {waiting.map(({ title, wish }) => (
                  <WishTile
                    key={title.wishlist_uuid ?? title.work_key}
                    title={title}
                    lines={[
                      [
                        notableRecording(
                          wish?.recording,
                          undefined,
                          languagesDiffer(mine, wish?.work_id),
                        ),
                        title.length_minutes ? formatDuration(title.length_minutes) : null,
                      ]
                        .filter(Boolean)
                        .join(" · "),
                      wishArrival(wish) ??
                        (wish?.sale ? null : prices.get(wishRowKey(title) ?? "")) ??
                        null,
                    ]}
                    sale={saleLine(wish?.sale)}
                    target={wish?.target_price}
                    match={wish?.taste_match}
                    busy={busy}
                    onOpen={() => open(title)}
                    onTarget={
                      // The operator's own wishes have no identity, and nobody to tell.
                      wish && wish.identity_id != null && !wish.arrival && pricesVisible()
                        ? () => setTargeted(wish)
                        : undefined
                    }
                    onRemove={() => remove(title)}
                  />
                ))}
              </ul>
            )}
          </section>

          <section aria-labelledby="everyone-heading" className="space-y-3">
            <div>
              <h2 id="everyone-heading" className="font-display text-xl font-semibold text-ink">
                Wished for by everyone
              </h2>
              <p className="text-sm text-ink/70">
                The most wanted books in this library, in order. A book leaves the list once the
                library has the recording people wished for.
              </p>
            </div>
            {queueTitles.length === 0 ? (
              <p className="text-sm text-ink/70">
                {loaded ? "Nobody is waiting for a book." : "Loading…"}
              </p>
            ) : (
              <ol className="grid grid-cols-[repeat(auto-fill,minmax(min(34rem,100%),1fr))] gap-x-12">
                {queueTitles.map((title, i) => {
                  const entry = queue[i];
                  const price = prices.get(wishRowKey(title) ?? "");
                  const wished = Boolean(title.wishlist_uuid);
                  return (
                    <li
                      key={title.entry_key ?? title.work_key}
                      className="flex min-w-0 items-center gap-3 border-t border-ink/10 py-3"
                    >
                      <span className="w-6 shrink-0 text-right font-semibold tabular-nums text-ink/70">
                        {i + 1}
                      </span>
                      <button
                        type="button"
                        className="group flex min-w-0 flex-1 items-center gap-3 text-left focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
                        onClick={() => open(title)}
                      >
                        <CoverThumb path={title.cover_path} className="h-14 w-14" />
                        <span className="min-w-0 flex-1">
                          <span className="block truncate font-semibold text-ink group-hover:underline">
                            {title.title}
                          </span>
                          <span className="block text-sm text-ink/70">
                            {[
                              title.authors ?? "Unknown author",
                              notableRecording(
                                entry?.recording,
                                undefined,
                                languagesDiffer(queue, entry?.work_id),
                              ),
                              formatSeriesLabel(title.series, title.series_index),
                              title.length_minutes ? formatDuration(title.length_minutes) : null,
                              price,
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                          </span>
                          {title.reasons?.[0] ? (
                            <span className="block text-sm text-ink/70">{title.reasons[0]}</span>
                          ) : null}
                          <TasteMatch match={entry?.taste_match} className="text-sm" />
                        </span>
                        <Wishers title={title} />
                      </button>
                      <Button
                        variant="secondary"
                        className="h-11 min-w-11 shrink-0 px-3"
                        disabled={busy}
                        aria-label={
                          wished
                            ? `On your wishlist: ${title.title}. Remove it`
                            : `Wishlist: add ${title.title}`
                        }
                        onClick={() => (wished ? remove(title) : void onWish(title))}
                      >
                        {wished ? (
                          <BookmarkCheck className="h-4 w-4" aria-hidden />
                        ) : (
                          <Bookmark className="h-4 w-4" aria-hidden />
                        )}
                        <span className="hidden sm:inline">
                          {wished ? "On your wishlist" : "Wishlist"}
                        </span>
                      </Button>
                    </li>
                  );
                })}
              </ol>
            )}
          </section>
        </main>
      </div>
      {targeted ? (
        <TargetPriceDialog
          wish={targeted}
          onSave={(target) => onTarget(targeted, target)}
          onClose={() => setTargeted(null)}
        />
      ) : null}
    </div>
  );
}
