import { type CSSProperties, useEffect, useState } from "react";
import { Bookmark, BookmarkCheck, Play, Trash2 } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { CoverThumb } from "@/components/CoverThumb";
import { CatalogTitleDetailModal, type TitleMetaSearchKind } from "@/components/TitleDetailModal";
import { PageHeading } from "@/components/PageHeading";
import { WisherAvatars } from "@/components/WisherAvatars";
import { type TitleDetail, titleDetailFromCatalog } from "@/lib/titleDetail";
import { Button } from "@/components/ui/button";
import {
  applyTitleMeta,
  attachWishersFromQueue,
  catalogTitleFromQueueEntry,
  catalogTitleFromRequest,
  discoverSearchFromMeta,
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
  signOut,
  type GlobalQueueEntry,
  type Wish,
} from "@/lib/api";
import { canListenAs } from "@/lib/desktop";
import { playWork } from "@/lib/webPlayer";
import {
  isReadyToPlay,
  openBookAddress,
  openBookIn,
  openBookKey,
  priceLines,
  wishArrival,
} from "@/lib/wishlist";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { formatDuration } from "@/lib/libraryFilters";
import { queueDiscoverSearch } from "@/lib/routes";
import { myWishFor } from "@/lib/myWish";
import { languagesDiffer, notableRecording } from "@/lib/recording";
import { useLoadOn, useNewestRead } from "@/lib/hooks";

/** The page's cover columns: as many as fit, at the Library's middle size. */
const coverGridClass =
  "grid grid-cols-[repeat(auto-fill,minmax(min(var(--cover),calc(50%-0.5rem)),1fr))] gap-x-4 gap-y-6 sm:gap-x-5";

/** Times the page asks again for prices some store had not answered yet. */
const PRICE_RETRIES = 2;

/** Wait before asking again for them, in milliseconds. */
const PRICE_RETRY_MS = 15_000;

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
        <CoverThumb
          path={title.cover_path}
          size={360}
          className="h-24 w-24 rounded-lg sm:h-32 sm:w-32"
        />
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
  busy,
  onOpen,
  onRemove,
}: {
  title: CatalogTitle;
  lines: (string | null)[];
  busy: boolean;
  onOpen: () => void;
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
          size={360}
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
        </div>
        <Button
          variant="ghost"
          className="-mr-2 h-11 w-11 shrink-0 p-0"
          disabled={busy || !title.wishlist_uuid}
          onClick={onRemove}
          title="Remove from wishlist"
          aria-label={`Remove ${title.title} from your wishlist`}
        >
          <Trash2 className="h-4 w-4" aria-hidden />
        </Button>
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
  const [selected, setSelected] = useState<CatalogTitle | null>(null);

  const canListen = canListenAs(nav.role, elevated);
  const newestPrices = useNewestRead();
  // A page that is gone asks no store again.
  useEffect(() => () => void newestPrices(), [newestPrices]);

  /** Opens a book's details, in the address too. */
  function open(title: CatalogTitle) {
    setSelected(title);
    window.history.pushState(null, "", openBookAddress(window.location, openBookKey(title)));
  }

  /** Closes the details and takes the book out of the address. */
  function close() {
    setSelected(null);
    window.history.replaceState(window.history.state, "", openBookAddress(window.location, null));
  }

  // Back and Forward open and close the details with the address.
  useEffect(() => {
    const follow = () =>
      setSelected(openBookIn([...mineTitles, ...queueTitles], window.location.search));
    window.addEventListener("popstate", follow);
    return () => window.removeEventListener("popstate", follow);
  }, [mineTitles, queueTitles]);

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

  /**
   * Shows what the titles cost, asking again for the ones whose stores had
   * not all answered. A price shown stays until a newer one replaces it.
   */
  async function readPrices(titles: CatalogTitle[]) {
    const current = newestPrices();
    let asked = titles;
    for (let again = 0; asked.length > 0; again += 1) {
      const { lines, unfinished } = await priceLines(asked, fetchPurchaseHints);
      if (!current()) return;
      setPrices((shown) => new Map([...shown, ...lines]));
      if (again === PRICE_RETRIES) return;
      asked = unfinished;
      if (asked.length > 0) await new Promise((done) => setTimeout(done, PRICE_RETRY_MS));
      if (!current()) return;
    }
  }

  async function read() {
    try {
      const [w, q] = await Promise.all([fetchWishlist(), fetchRequestQueue()]);
      setMine(w);
      setQueue(q);
      const baseMine = w.map((r) => attachWishersFromQueue(catalogTitleFromRequest(r), q, r));
      const baseQueue = q.map((entry) =>
        catalogTitleFromQueueEntry(entry, myWishFor(w, entry)?.uuid ?? null),
      );
      setMineTitles(baseMine);
      setQueueTitles(baseQueue);
      setLoaded(true);
      // The book the address names, on the page's first read.
      setSelected(
        (prev) => prev ?? openBookIn([...baseMine, ...baseQueue], window.location.search),
      );
      const [enrichedMine, enrichedQueue] = await Promise.all([
        enrichTitles(baseMine),
        enrichTitles(baseQueue),
      ]);
      setMineTitles(enrichedMine);
      setQueueTitles(enrichedQueue);
      const arrived = new Set(w.filter((wish) => wish.arrival).map((wish) => wish.uuid));
      const unbought = enrichedMine.filter((title) => !arrived.has(title.wishlist_uuid ?? ""));
      void readPrices([...unbought, ...enrichedQueue]);
      setSelected((prev) => {
        if (!prev) return prev;
        // The wish the dialog shows, by its uuid; without one, the queue
        // entry it shows, by its entry key (recordings of one work share a
        // work key, and enrichment can add an ASIN or ISBN to one title
        // only). A title with neither keeps showing as it is.
        const uuid = prev.wishlist_uuid;
        if (!uuid) {
          const entry = prev.entry_key;
          if (!entry) return prev;
          return enrichedQueue.find((r) => r.entry_key === entry) ?? prev;
        }
        const match =
          enrichedMine.find((r) => r.wishlist_uuid === uuid) ??
          enrichedQueue.find((r) => r.wishlist_uuid === uuid);
        return match ?? { ...prev, wishlist_uuid: null, wish_work_id: null };
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load wishlist");
      setLoaded(true);
    } finally {
      setBusy(false);
    }
  }

  /** Reads again, showing the read in progress. */
  function refresh() {
    setError(null);
    setBusy(true);
    return read();
  }

  useLoadOn(null, read);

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

  async function onWishlistFromDetail(title: TitleDetail) {
    if (title.wishlist_uuid) return;
    setBusy(true);
    setError(null);
    try {
      const created = await createWishlistItem({
        title: title.title,
        authors: title.authors ?? undefined,
        asin: title.asin ?? undefined,
        isbn: title.isbn ?? undefined,
        store_editions: title.store_editions ?? undefined,
        purchase_hints: title.purchase_hints ?? undefined,
        cover_url: title.cover_url ?? undefined,
        description: title.description ?? undefined,
        subtitle: title.subtitle ?? undefined,
        narrators: title.narrators ?? undefined,
        series: title.series ?? undefined,
        series_index: title.series_index ?? undefined,
        publisher: title.publisher ?? undefined,
        length_minutes: title.length_minutes ?? undefined,
        published_at: title.published_at ?? undefined,
        genres: title.categories ?? undefined,
        language: title.language ?? undefined,
        notes: "Wishlisted from global queue",
      });
      setSelected((prev) =>
        prev && (prev.work_key === title.work_key || prev.title === title.title)
          ? { ...prev, wishlist_uuid: created.uuid }
          : prev,
      );
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to wishlist title");
      setBusy(false);
    }
  }

  async function onRemoveFromDetail(title: TitleDetail) {
    if (!title.wishlist_uuid) return;
    await onRemove(title.wishlist_uuid);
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
  const waiting = rows.filter(({ wish }) => !wish || !isReadyToPlay(wish));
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
                    onPlay={canListen && wish?.work_id ? () => void onPlay(wish) : undefined}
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
                      wishArrival(wish) ?? prices.get(openBookKey(title) ?? "") ?? null,
                    ]}
                    busy={busy}
                    onOpen={() => open(title)}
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
                  const price = prices.get(openBookKey(title) ?? "");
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
                        onClick={() =>
                          wished
                            ? remove(title)
                            : void onWishlistFromDetail(titleDetailFromCatalog(title))
                        }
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

      {selected ? (
        <CatalogTitleDetailModal
          title={selected}
          // Only the wish already matched to this title: a title match could
          // otherwise attach a wish for another recording of the work.
          wishlist={mine.filter((r) => r.uuid === selected.wishlist_uuid)}
          busy={busy}
          onClose={close}
          onWishlist={(t) => void onWishlistFromDetail(t)}
          onRemoveWishlist={(t) => void onRemoveFromDetail(t)}
          onMetaSearch={(kind: TitleMetaSearchKind, value: string) => {
            setSelected(null);
            queueDiscoverSearch(discoverSearchFromMeta(kind, value));
            nav.onNavigate("discover");
          }}
        />
      ) : null}
    </div>
  );
}
