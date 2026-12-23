import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ChevronRight,
  Bookmark,
  Loader2,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { inAppClick } from "@/lib/links";
import { AppTopBar } from "@/components/AppTopBar";
import { LayoutSwitch } from "@/components/LayoutSwitch";
import { readSavedPreferences, useLayoutPreference } from "@/components/layoutPreference";
import { CoverThumb } from "@/components/CoverThumb";
import { StarRating } from "@/components/StarRating";
import { StoreLogo } from "@/components/StoreLogo";
import { StoreSearch } from "@/components/StoreSearch";
import { STORE_LAYOUT_OPTIONS } from "@/components/storeSearchLayouts";
import { StoreSearchBox } from "@/components/StoreSearchBox";
import { useTitlePrices } from "@/components/titlePrices";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { WisherAvatars } from "@/components/WisherAvatars";
import { useRegisterShelvesChangeListener } from "@/components/usePreferences";
import {
  CatalogTitleDetailModal,
  type LibraryActions,
  type TitleMetaSearchKind,
} from "@/components/TitleDetailModal";
import { type TitleDetail } from "@/lib/titleDetail";
import { Button } from "@/components/ui/button";
import { loadEnabledSources } from "@/lib/enabledSources";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import {
  applyTitleMeta,
  attachWishersFromQueue,
  catalogTitleFromRec,
  discoverSearchFromMeta,
  formatShelfBestPrice,
  formatSeriesLabel,
  preferCatalogLanguageOrder,
  titleNeedsShelfMeta,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import {
  appendShelfPage,
  applyFeedRead,
  EMPTY_SHOWN_FEED,
  FeedReadIntent,
  orderRowKeepingFirstScreen,
  searchWithSeeAll,
  seeAllShelfFromSearch,
  shelfHasMore,
  type FeedRead,
  type ShownFeed,
} from "@/lib/discoverShelves";
import { LatestRead } from "@/lib/latestRead";
import { useLiveRefresh } from "@/lib/live";
import { watchNearScreen } from "@/lib/nearScreen";
import {
  createWishlistItem,
  fetchDiscoverFeed,
  fetchDiscoverShelf,
  fetchRequestQueue,
  fetchTitleMeta,
  fetchWishlist,
  removeWishlistItem,
  requestDiscoverRefresh,
  signOut,
  userFacingApiError,
  ApiError,
  availableThroughLabel,
  type BranchAvailability,
  type DiscoverFeed,
  type DiscoverShelf,
  type ShelfSort,
  type Recommendation,
  type TitleRequest,
} from "@/lib/api";
import { formatDuration } from "@/lib/libraryFilters";
import { pathForView, takeQueuedDiscoverSearch } from "@/lib/routes";
import { descriptionPlainText } from "@/lib/safeHtml";
import { useKeyChanged, useLatest, useLoadOn } from "@/lib/hooks";
import { pricesVisible } from "@/lib/pricesVisible";
import { USUAL_SEARCH_DEFAULTS, type StoreSearchDefaults } from "@/lib/storeSearch";
import {
  MIN_SEARCH_LENGTH,
  openBookFrom,
  readStoreSearchAddress,
  searchForText,
  storeSearchFromHandoff,
  withOpenBook,
  writeStoreSearchAddress,
  type StoreSearchAddress,
} from "@/lib/storeSearchAddress";
import { playWork } from "@/lib/webPlayer";
import { wishlistUuidForRec } from "@/lib/wishMatch";

/**
 * Cards a shelf adds at a time as it scrolls sideways. A shelf on screen
 * prices every card it has added in one go, so this is also the size of
 * the lookup batch a sideways scroll sends.
 */
const SHELF_CHUNK = 8;
const SHELVES_INITIAL = 6;
/** Delay between re-reads of a Discover feed that is still being prepared. */
const FEED_POLL_MS = 4_000;
/** Quick re-reads of an unfinished feed before slowing to {@link FEED_POLL_SLOW_MS}. */
const FEED_POLL_LIMIT = 15;
/**
 * Delay between slow re-reads: once {@link FEED_POLL_LIMIT} is spent while the
 * feed is still preparing, while an unfinished feed waits on the live socket,
 * and before retrying a live re-read that failed.
 */
const FEED_POLL_SLOW_MS = 30_000;
/** How long typing pauses on the results page before it searches, in milliseconds. */
const TYPING_PAUSE_MS = 400;
/** Marks a history entry made by opening a book's details on this page. */
const OPENED_HERE = "bookclerk.book";

const selectClassName =
  "rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

/**
 * Puts a query into the page's address.
 *
 * @param query - The query with its `?`, or an empty string.
 * @param mode - A new history entry, or the current one changed.
 * @param state - What the entry remembers.
 */
function writeAddress(query: string, mode: "push" | "replace", state: string | null = null) {
  const url = `${window.location.pathname}${query}${window.location.hash}`;
  if (mode === "push") window.history.pushState(state, "", url);
  else window.history.replaceState(state ?? window.history.state, "", url);
}

/**
 * Makes a read that asks once and gives everyone the same answer.
 *
 * @param read - The read.
 * @returns The shared read.
 */
function once<T>(read: () => Promise<T>): () => Promise<T> {
  let answer: Promise<T> | null = null;
  return () => (answer ??= read());
}

/**
 * Discover view — recommendation shelves and catalog search.
 *
 * @param props - Logout handler and nav props.
 */
export function DiscoverPage({
  onLogout,
  nav,
  library,
}: {
  onLogout: () => void;
  nav: AppNavProps;
  /** What the viewer may do with a title the library holds, in its dialog. */
  library?: LibraryActions;
}) {
  const [shown, setShown] = useState<ShownFeed>(EMPTY_SHOWN_FEED);
  const feed: DiscoverFeed = shown.feed;
  // The shelf open in See all (`?shelf=` in the URL), or null for the rows.
  const [seeAll, setSeeAll] = useState<string | null>(() =>
    seeAllShelfFromSearch(window.location.search),
  );
  // False until the first feed read answers, so the page shows placeholders
  // rather than "No recommendations yet" while it loads.
  const [feedLoaded, setFeedLoaded] = useState(false);
  // True when the last full refresh could not read the feed, so the page
  // stops showing loading placeholders beside the error.
  const [feedFailed, setFeedFailed] = useState(false);
  const [wishlist, setWishlist] = useState<TitleRequest[]>([]);
  const [error, setError] = useState<string | null>(null);
  // The first read starts as the page mounts.
  const [busy, setBusy] = useState(true);
  const [visibleShelves, setVisibleShelvesCount] = useState(SHELVES_INITIAL);
  const shelfSentinelRef = useRef<HTMLDivElement | null>(null);

  // The store search in the address (`?q=`), or null for the shelves.
  const [search, setSearch] = useState<StoreSearchAddress | null>(() =>
    readStoreSearchAddress(window.location.search),
  );
  const [searchText, setSearchText] = useState(search?.q ?? "");
  // The search page and the layout switch both follow the preferences,
  // which are asked for once.
  const [readPrefs] = useState(() => once(readSavedPreferences));
  const storeLayout = useLayoutPreference("store_search_layout", readPrefs);
  const [searchDefaults, setSearchDefaults] = useState<StoreSearchDefaults | null>(null);
  const [enabledSourceIds, setEnabledSourceIds] = useState<string[]>([]);
  const [selected, setSelected] = useState<CatalogTitle | null>(null);
  // The book whose details the address names, until it is found.
  const [wantedBook, setWantedBook] = useState(() => openBookFrom(window.location.search));
  // Books opened on this visit, so Back and Forward reopen them.
  const openedBooks = useRef(new Map<string, CatalogTitle>());

  // With `retry`, a feed read that fails is tried again as a live read is,
  // and still counts as what the viewer asked for.
  async function refreshFeed(read: FeedRead = "load", retry = false) {
    // Every feed read (this refresh, a poll, a live update) takes a ticket,
    // so a read that answers late never replaces a newer one's shelves.
    // The feed and the wishlist are applied independently, so a failed
    // wishlist read never hides shelves that did load; the first failure is
    // still thrown for the caller to report.
    const ticket = feedReads.current.begin();
    if (read !== "live") feedIntent.current.ask(read, ticket);
    const [f, w] = await Promise.allSettled([fetchDiscoverFeed(), fetchWishlist()]);
    if (f.status === "fulfilled") {
      if (feedReads.current.accept(ticket)) applyAcceptedRead(ticket, f.value, read);
      setFeedFailed(false);
      setVisibleShelvesCount(SHELVES_INITIAL);
    } else {
      if (retry) retryLiveRead(ticket);
      else feedIntent.current.failed(ticket);
      setFeedFailed(true);
    }
    if (w.status === "fulfilled") setWishlist(w.value);
    if (f.status === "rejected") throw f.reason;
    if (w.status === "rejected") throw w.reason;
  }

  // A ranking job that writes someone's shelves moves the live socket's
  // `discover` topic; re-read the stored feed then. Shelves on screen stay
  // as they are (see applyFeedRead): newer ones show on Refresh or reload.
  // A live re-read that fails is retried after FEED_POLL_SLOW_MS whatever
  // the feed shows, so ready shelves never stay stale until the next change.
  const feedReads = useRef(new LatestRead());
  // The newest Refresh or load not applied yet. A live read that started
  // after it and answers first wins the ticket race, so it is applied
  // with that intent instead, and the viewer need not press Refresh again.
  const feedIntent = useRef(new FeedReadIntent());
  function applyAcceptedRead(ticket: number, next: DiscoverFeed, read: FeedRead) {
    const effective = feedIntent.current.accepted(ticket, read);
    setShown((prev) => applyFeedRead(prev, next, effective));
    setFeedLoaded(true);
  }
  // Only a read that started after the newest failed one clears the retry,
  // so an older read answering late cannot cancel it.
  const [liveRetry, setLiveRetry] = useState(0);
  const lastFailedLiveRead = useRef(0);
  function retryLiveRead(failedTicket: number) {
    lastFailedLiveRead.current = Math.max(lastFailedLiveRead.current, failedTicket);
    setLiveRetry((n) => n + 1);
  }
  const readLiveFeed = () => {
    const ticket = feedReads.current.begin();
    return fetchDiscoverFeed()
      .then((next) => {
        if (feedReads.current.accept(ticket)) applyAcceptedRead(ticket, next, "live");
        if (ticket > lastFailedLiveRead.current) setLiveRetry(0);
      })
      .catch(() => retryLiveRead(ticket));
  };
  const liveState = useLiveRefresh(["discover"], readLiveFeed, { pollMs: 0 });
  useEffect(() => {
    if (liveRetry === 0) return;
    const timer = window.setTimeout(() => void readLiveFeed(), FEED_POLL_SLOW_MS);
    return () => window.clearTimeout(timer);
  }, [liveRetry]);

  // While the daemon is still building the caller's shelves, re-read the
  // stored feed so they appear without a reload: quickly at first, then
  // slowly for as long as there are no shelves yet. With the live socket
  // open the topic brings the update, so only the slow re-read runs while
  // the feed is unfinished, as a safety net for a write the revision missed
  // or a live re-read that failed. A failed read counts as a poll and tries
  // again.
  const feedState = feed.state;
  const feedPolls = useRef(0);
  const [pollRetry, setPollRetry] = useState(0);
  useEffect(() => {
    if (feedState !== "preparing" && feedState !== "refreshing") {
      feedPolls.current = 0;
      return;
    }
    const quick = liveState !== "open" && feedPolls.current < FEED_POLL_LIMIT;
    if (!quick && feedState !== "preparing" && liveState !== "open") return;
    const timer = window.setTimeout(
      () => {
        feedPolls.current += 1;
        const ticket = feedReads.current.begin();
        void fetchDiscoverFeed()
          .then((next) => {
            if (feedReads.current.accept(ticket)) applyAcceptedRead(ticket, next, "live");
            // A newer read was applied first; run the effect again so
            // polling continues from what it showed.
            else setPollRetry((n) => n + 1);
          })
          .catch(() => setPollRetry((n) => n + 1));
      },
      quick ? FEED_POLL_MS : FEED_POLL_SLOW_MS,
    );
    return () => window.clearTimeout(timer);
  }, [feed, feedState, pollRetry, liveState]);

  async function refresh() {
    try {
      await refreshFeed();
    } catch (err) {
      setError(userFacingApiError(err, "Couldn't load Discover shelves. Try again."));
    } finally {
      setBusy(false);
    }
  }

  // The Refresh button shows newer stored shelves when there are some;
  // otherwise it asks the daemon to rebuild the caller's shelves and
  // re-reads them, and the feed reports `refreshing` until the jobs land and
  // the live socket brings the new shelves, which then replace these.
  async function rebuild() {
    setError(null);
    setBusy(true);
    try {
      if (!shown.newerReady) await requestDiscoverRefresh();
      await refreshFeed("refresh");
    } catch (err) {
      setError(userFacingApiError(err, "Couldn't refresh Discover shelves. Try again."));
    } finally {
      setBusy(false);
    }
  }

  useLoadOn(null, refresh);

  // A name pressed on another page (a wish's author, say) opens its search.
  useEffect(() => {
    let current = true;
    void readPrefs()
      // Without them a search still works, in its usual order.
      .catch(() => USUAL_SEARCH_DEFAULTS)
      .then((prefs) => {
        if (current) setSearchDefaults(prefs);
      });
    return () => {
      current = false;
    };
  }, [readPrefs]);
  useLoadOn(null, async () => {
    const queued = takeQueuedDiscoverSearch();
    const asked = queued ? storeSearchFromHandoff(queued) : null;
    if (asked) showSearch(asked, "replace");
  });

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const sources = await loadEnabledSources();
      if (!cancelled) {
        setEnabledSourceIds(sources.map((s) => s.id));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  useRegisterShelvesChangeListener((read) => {
    // The preference is saved and a failed feed read is retried, so there
    // is nothing for the viewer to do about it.
    refreshFeed(read, true).catch(() => undefined);
  });

  /**
   * Shows a store search, or the shelves for null, and puts it in the
   * address: a new entry for something the viewer opened, the same entry
   * for a search they are still changing.
   */
  function showSearch(next: StoreSearchAddress | null, mode: "push" | "replace") {
    setSearch(next);
    setSearchText(next?.q ?? "");
    setError(null);
    writeAddress(writeStoreSearchAddress(window.location.search, next), mode);
    if (mode === "push" || next?.q !== search?.q) {
      document.querySelector("[data-page-scroll]")?.scrollTo({ top: 0 });
    }
  }

  /** Searches for the text in the box, from the shelves or over the last results. */
  function searchTyped() {
    if (searchText.trim().length < MIN_SEARCH_LENGTH) return;
    const next = searchForText(search, searchText);
    if (!search) {
      setSeeAll(null);
      const url = searchWithSeeAll(window.location.search, null);
      setSearch(next);
      setSearchText(next.q);
      writeAddress(writeStoreSearchAddress(url, next), "push");
      document.querySelector("[data-page-scroll]")?.scrollTo({ top: 0 });
    } else if (next !== search) {
      showSearch(next, "replace");
    }
  }

  // On the results page the results follow the text once typing pauses.
  const typed = searchText.trim();
  const follows = search !== null && typed.length >= MIN_SEARCH_LENGTH && typed !== search.q;
  const searchTypedRef = useLatest(searchTyped);
  useEffect(() => {
    if (!follows) return;
    const timer = window.setTimeout(() => searchTypedRef.current(), TYPING_PAUSE_MS);
    return () => window.clearTimeout(timer);
  }, [follows, typed, searchTypedRef]);

  /** Opens a book's details, which the address then names. */
  function openBook(title: CatalogTitle) {
    setSelected(title);
    setWantedBook(null);
    if (!title.work_key) return;
    openedBooks.current.set(title.work_key, title);
    writeAddress(withOpenBook(window.location.search, title.work_key), "push", OPENED_HERE);
  }

  /** Closes the details; one opened here goes back to the entry before it. */
  function closeBook() {
    setSelected(null);
    setWantedBook(null);
    if (openBookFrom(window.location.search) === null) return;
    if (window.history.state === OPENED_HERE) window.history.back();
    else writeAddress(withOpenBook(window.location.search, null), "replace");
  }

  async function onWishlistTitle(title: CatalogTitle | TitleDetail) {
    if (title.wishlist_uuid) return;
    setBusy(true);
    setError(null);
    try {
      const workKey = "work_key" in title && title.work_key ? title.work_key : undefined;
      const editions = "store_editions" in title ? (title.store_editions ?? undefined) : undefined;
      const created = await createWishlistItem({
        title: title.title,
        authors: title.authors ?? undefined,
        asin: title.asin ?? undefined,
        isbn: title.isbn ?? undefined,
        store_editions: editions,
        purchase_hints: "purchase_hints" in title ? (title.purchase_hints ?? undefined) : undefined,
        cover_url: title.cover_url ?? undefined,
        description: title.description ?? undefined,
        subtitle: title.subtitle ?? undefined,
        narrators: title.narrators ?? undefined,
        series: title.series ?? undefined,
        series_index: title.series_index ?? undefined,
        publisher: title.publisher ?? undefined,
        length_minutes: title.length_minutes ?? undefined,
        published_at: title.published_at ?? undefined,
        genres:
          ("genres" in title ? title.genres : null) ??
          ("categories" in title ? title.categories : null) ??
          undefined,
        language: title.language ?? undefined,
        notes: "Wishlisted from Discover",
      });
      const queue = await rereadWishes();
      setSelected((prev) => {
        if (!prev || !(prev.work_key === workKey || prev.title === title.title)) {
          return prev;
        }
        const next = { ...prev, wishlist_uuid: created.uuid };
        return queue ? attachWishersFromQueue(next, queue, created) : next;
      });
    } catch (err) {
      setError(userFacingApiError(err, "Couldn't add that title to your wishlist."));
    } finally {
      setBusy(false);
    }
  }

  /**
   * Re-reads the wishlist and the request queue after a wish changed. The
   * shelves stay as they are; cards show the wish from the list. The list
   * is applied even when the queue read fails, since the wish did change.
   *
   * @returns The queue, or `null` when it could not be read.
   */
  async function rereadWishes() {
    const [wishes, queue] = await Promise.allSettled([fetchWishlist(), fetchRequestQueue()]);
    if (wishes.status === "fulfilled") setWishlist(wishes.value);
    return queue.status === "fulfilled" ? queue.value : null;
  }

  async function onRemoveWishlist(title: CatalogTitle | TitleDetail) {
    if (!title.wishlist_uuid) return;
    setBusy(true);
    setError(null);
    try {
      await removeWishlistItem(title.wishlist_uuid);
      const queue = await rereadWishes();
      setSelected((prev) => {
        if (!prev || prev.wishlist_uuid !== title.wishlist_uuid) return prev;
        const next = { ...prev, wishlist_uuid: null, wish_work_id: null };
        return queue ? attachWishersFromQueue(next, queue) : next;
      });
    } catch (err) {
      setError(userFacingApiError(err, "Couldn't remove that title from your wishlist."));
    } finally {
      setBusy(false);
    }
  }

  // See all keeps its shelf in the URL, so Back returns to the rows and a
  // reload reopens it.
  function openSeeAll(shelfId: string | null) {
    setSeeAll(shelfId);
    writeAddress(searchWithSeeAll(window.location.search, shelfId), "push");
    document.querySelector("[data-page-scroll]")?.scrollTo({ top: 0 });
  }
  useEffect(() => {
    const onPop = () => {
      const { search: query } = window.location;
      const next = readStoreSearchAddress(query);
      const book = openBookFrom(query);
      const known = book === null ? undefined : openedBooks.current.get(book);
      setSeeAll(seeAllShelfFromSearch(query));
      setSearch(next);
      setSearchText(next?.q ?? "");
      setSelected(known ?? null);
      setWantedBook(known ? null : book);
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, []);

  /** Leaves a store search or a See all for the shelves. */
  function showShelves() {
    if (search === null && seeAll === null) return;
    setSeeAll(null);
    setSearch(null);
    setSearchText("");
    setSelected(null);
    const rest = searchWithSeeAll(window.location.search, null);
    writeAddress(writeStoreSearchAddress(rest, null), "push");
    document.querySelector("[data-page-scroll]")?.scrollTo({ top: 0 });
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  /** Plays the library's copy of a search result. */
  async function onPlayHeld(title: CatalogTitle) {
    if (!title.library_work_id) return;
    setError(null);
    try {
      setError(await playWork(title.library_work_id));
    } catch (err) {
      setError(userFacingApiError(err, "Couldn't play that book."));
    }
  }

  // Someone who may not see prices has no use for the price table.
  const searchLayout =
    storeLayout.layout === "prices" && !pricesVisible() ? "list" : storeLayout.layout;

  const shownShelves = feed.shelves.slice(0, visibleShelves);

  useEffect(() => {
    const el = shelfSentinelRef.current;
    if (!el || search) return;
    const obs = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        setVisibleShelvesCount((n) => Math.min(n + SHELVES_INITIAL, feed.shelves.length));
      },
      { rootMargin: "160px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
    // Leaving See all mounts a new sentinel, so the observer follows it.
  }, [feed.shelves.length, shownShelves.length, search, seeAll]);

  // An address opened afresh names a book; it is one of the shelves' until
  // a search is showing, whose results bring their own.
  const wantedRec =
    wantedBook !== null && !search
      ? feed.shelves.flatMap((shelf) => shelf.items).find((rec) => rec.work_key === wantedBook)
      : undefined;
  if (wantedRec) {
    setWantedBook(null);
    setSelected(catalogTitleFromRec(wantedRec, wishlistUuidForRec(wishlist, wantedRec)));
  }

  const alert = error ? (
    <p
      className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
      role="alert"
    >
      {error}
    </p>
  ) : null;

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar
            nav={{
              ...nav,
              // Discover pressed on a search goes back to its shelves.
              onNavigate: (view) => (view === "discover" ? showShelves() : nav.onNavigate(view)),
            }}
            onSignOut={onSignOut}
          />
        </div>
      </header>

      <div data-page-scroll className="min-h-0 flex-1 overflow-auto px-3 py-5 sm:px-5">
        <main className={cn("flex flex-col gap-5", pageWidthClass)}>
          <div className="flex flex-wrap items-center gap-x-2 gap-y-3 sm:gap-x-4 lg:gap-x-6">
            <div className="flex min-w-0 items-center gap-1">
              {search ? (
                <a
                  href={pathForView("discover")}
                  onClick={inAppClick(showShelves)}
                  aria-label="Back to Discover"
                  title="Back to Discover"
                  className="-ml-2 rounded-md p-2 text-ink/70 hover:bg-ink/5 hover:text-ink focus-visible:outline-2 focus-visible:outline-teal"
                >
                  <ArrowLeft className="h-5 w-5" aria-hidden />
                </a>
              ) : null}
              <h1 className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-3xl">
                {search ? "Store search" : "Discover"}
              </h1>
            </div>
            <div className="order-last w-full md:order-none md:w-auto md:min-w-48 md:max-w-160 md:flex-1">
              <StoreSearchBox
                text={searchText}
                onText={setSearchText}
                onSearch={searchTyped}
                busy={search !== null && follows}
                quick={
                  search
                    ? null
                    : {
                        defaults: searchDefaults ?? USUAL_SEARCH_DEFAULTS,
                        wishlist,
                        busy,
                        onOpen: openBook,
                        onWishlist: (title) => void onWishlistTitle(title),
                        onRemoveWishlist: (title) => void onRemoveWishlist(title),
                      }
                }
              />
            </div>
            <div className="ml-auto flex shrink-0 items-center gap-2">
              {search ? (
                <LayoutSwitch
                  options={
                    pricesVisible()
                      ? STORE_LAYOUT_OPTIONS
                      : STORE_LAYOUT_OPTIONS.filter((option) => option.value !== "prices")
                  }
                  layout={searchLayout}
                  onLayout={storeLayout.choose}
                />
              ) : (
                <>
                  <a
                    href={pathForView("taste")}
                    onClick={inAppClick(() => nav.onNavigate("taste"))}
                    className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-sm font-medium text-ink/70 hover:bg-ink/5 hover:text-ink"
                  >
                    <SlidersHorizontal className="h-4 w-4" aria-hidden />
                    My taste
                  </a>
                  <Button
                    variant="secondary"
                    onClick={() => void rebuild()}
                    disabled={busy || feed.state === "refreshing"}
                  >
                    {feed.state === "refreshing" ? (
                      <Loader2 className="h-4 w-4 animate-spin" aria-hidden />
                    ) : (
                      <Sparkles className="h-4 w-4" aria-hidden />
                    )}
                    Refresh
                  </Button>
                </>
              )}
            </div>
          </div>
          {alert}
          {search ? (
            <>
              {storeLayout.saveFailed ? (
                <p className="text-sm text-brick-text" role="alert">
                  Changed for this visit only. It could not be saved to your account.
                </p>
              ) : null}
              <StoreSearch
                search={search}
                onSearch={(next) => showSearch(next, "replace")}
                defaults={searchDefaults}
                wishlist={wishlist}
                layout={searchLayout}
                stores={enabledSourceIds}
                wantedBook={wantedBook}
                onWantedBook={(title) => {
                  setWantedBook(null);
                  setSelected(title);
                }}
                handlers={{
                  onOpen: openBook,
                  onWishlist: (title) => void onWishlistTitle(title),
                  onRemoveWishlist: (title) => void onRemoveWishlist(title),
                  onPlay: library?.canListen ? (title) => void onPlayHeld(title) : undefined,
                  busy,
                }}
              />
            </>
          ) : (
            <>
              {feed.state === "refreshing" && feed.shelves.length > 0 ? (
                <p
                  className="flex items-center gap-2 text-sm text-teal-text"
                  role="status"
                  aria-live="polite"
                >
                  <WaveformThrobber size="sm" className="shrink-0" />
                  <span>Updating shelves from your latest changes…</span>
                </p>
              ) : shown.newerReady ? (
                <p className="text-sm text-teal-text" role="status" aria-live="polite">
                  New shelves are ready. Press Refresh to see them.
                </p>
              ) : null}

              {seeAll ? (
                <ShelfSeeAll
                  // Refresh that shows newer shelves reloads the open shelf
                  // too, and so does a change in what the viewer may see.
                  key={`${seeAll}@${feed.computed_at ?? ""}@${feed.visibility ?? ""}`}
                  shelfId={seeAll}
                  fallbackTitle={feed.shelves.find((s) => s.id === seeAll)?.title}
                  wishlist={wishlist}
                  busy={busy}
                  onBack={() => openSeeAll(null)}
                  onOpen={openBook}
                  onWishlist={(title) => void onWishlistTitle(title)}
                />
              ) : feed.shelves.length === 0 &&
                ((!feedLoaded && !feedFailed) || feed.state === "preparing") ? (
                <div aria-busy="true" className="space-y-3">
                  <p className="text-sm text-ink/70" role="status">
                    {feedLoaded ? "Preparing your shelves…" : "Loading your shelves…"}
                  </p>
                  {[0, 1, 2].map((row) => (
                    <div key={row} className="flex gap-3 overflow-hidden" aria-hidden="true">
                      {[0, 1, 2, 3, 4, 5].map((card) => (
                        <div
                          key={card}
                          className="h-40 w-28 shrink-0 animate-pulse rounded-md bg-ink/5"
                        />
                      ))}
                    </div>
                  ))}
                </div>
              ) : feed.shelves.length === 0 ? (
                <p className="text-sm text-ink/70">
                  No recommendations yet — finish or rate a few titles.
                </p>
              ) : (
                <>
                  {shownShelves.map((shelf) => (
                    <ShelfSection
                      key={shelf.id}
                      shelf={shelf}
                      wishlist={wishlist}
                      busy={busy}
                      onOpen={openBook}
                      onWishlist={(title) => void onWishlistTitle(title)}
                      onSeeAll={() => openSeeAll(shelf.id)}
                    />
                  ))}
                  {shownShelves.length < feed.shelves.length ? (
                    <div ref={shelfSentinelRef} className="h-6" aria-hidden />
                  ) : null}
                </>
              )}
            </>
          )}
        </main>
      </div>

      {selected ? (
        <CatalogTitleDetailModal
          title={selected}
          // Only the wish already matched to this title: a title match could
          // otherwise attach a wish for another recording of the work.
          wishlist={wishlist.filter((r) => r.uuid === selected.wishlist_uuid)}
          busy={busy}
          onClose={closeBook}
          onWishlist={(t) => void onWishlistTitle(t)}
          onRemoveWishlist={(t) => void onRemoveWishlist(t)}
          library={library}
          onMetaSearch={(kind: TitleMetaSearchKind, value: string) => {
            setSelected(null);
            const asked = storeSearchFromHandoff(discoverSearchFromMeta(kind, value));
            if (!asked) return;
            setSeeAll(null);
            showSearch(asked, "push");
          }}
        />
      ) : null}
    </div>
  );
}

/**
 * "Available through Riley's branch": the branches of this library that
 * currently list a title. Renders nothing when none does.
 */
function AvailableThrough({
  through,
  className,
}: {
  through: BranchAvailability[] | undefined;
  className?: string;
}) {
  const label = availableThroughLabel(through);
  if (!label) return null;
  return (
    <p className={cn("line-clamp-1 font-medium text-teal-text", className)} title={label}>
      {label}
    </p>
  );
}

/**
 * One Discover row: the first titles of a shelf, scrolled sideways, and a
 * See all link when the shelf holds more.
 */
function ShelfSection({
  shelf,
  wishlist,
  busy,
  onOpen,
  onWishlist,
  onSeeAll,
}: {
  shelf: DiscoverShelf;
  wishlist: TitleRequest[];
  busy: boolean;
  onOpen: (title: CatalogTitle) => void;
  onWishlist: (title: CatalogTitle) => void;
  /** Opens the shelf's See all view. */
  onSeeAll: () => void;
}) {
  const more = shelfHasMore(shelf);
  const [visible, setVisible] = useState(SHELF_CHUNK);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const sectionRef = useRef<HTMLElement | null>(null);
  // Once the shelf comes near the screen, every card it has added looks up
  // its prices and details at the same moment, so they share one batch
  // instead of one request per card as each slides into view.
  // (Without IntersectionObserver every shelf is active from the start.)
  const [active, setActive] = useState(() => typeof IntersectionObserver === "undefined");

  useEffect(() => {
    const el = sectionRef.current;
    if (!el || active) return;
    // Half a screen below the fold: the next shelf down is priced before
    // the viewer reaches it.
    return watchNearScreen(el, 0.5, (near) => {
      if (near) setActive(true);
    });
  }, [active]);

  // The preferred language first, without moving a title across the row's
  // first screen, which the server kept unique across rows.
  const orderedItems = useMemo(
    () => orderRowKeepingFirstScreen(shelf.items, (items) => preferCatalogLanguageOrder(items)),
    [shelf.items],
  );

  // Another shelf, or one that grew or shrank, shows its first chunk again.
  const chunkReset = useKeyChanged(`${shelf.id}|${orderedItems.length}`);
  if (chunkReset) setVisible(SHELF_CHUNK);

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    // Keep at least a screen's width of cards past the visible ones: add the
    // next chunk (and so send its lookup batch) once less than that is left,
    // so its prices are in before it slides into view.
    const onScroll = () => {
      if (el.scrollLeft + 2 * el.clientWidth >= el.scrollWidth) {
        setVisible((n) => Math.min(n + SHELF_CHUNK, orderedItems.length));
      }
    };
    // A wide screen may show the whole first chunk; top the buffer up now.
    onScroll();
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, [orderedItems.length, visible]);

  const items = orderedItems.slice(0, visible);

  return (
    <section ref={sectionRef} className="space-y-3">
      <div className="flex items-end justify-between gap-3">
        <div className="min-w-0">
          <h2 className="text-lg font-semibold text-ink">{shelf.title}</h2>
          {shelf.subtitle ? <p className="text-sm text-ink/70">{shelf.subtitle}</p> : null}
        </div>
        {more ? (
          <button
            type="button"
            onClick={onSeeAll}
            className="inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-1 text-sm font-medium text-teal-text hover:bg-teal/10"
            aria-label={`See all ${shelf.total ?? ""} in ${shelf.title}`}
          >
            See all
            <ChevronRight className="h-4 w-4" aria-hidden />
          </button>
        ) : null}
      </div>
      <div ref={scrollerRef} className="-mx-4 flex gap-3 overflow-x-auto px-4 pb-2 snap-x">
        {items.map((r, i) => (
          <ShelfCard
            key={`${shelf.id}-${r.asin ?? r.isbn ?? r.title}-${i}`}
            rec={r}
            wishlistUuid={wishlistUuidForRec(wishlist, r)}
            wishlisted={wishlistUuidForRec(wishlist, r) !== null}
            busy={busy}
            active={active}
            onOpen={onOpen}
            onWishlist={onWishlist}
          />
        ))}
        {visible < orderedItems.length ? (
          <div className="flex w-8 shrink-0 items-center justify-center text-xs text-ink/35">…</div>
        ) : more ? (
          <button
            type="button"
            onClick={onSeeAll}
            className="flex w-28 shrink-0 snap-start flex-col items-center justify-center gap-1 rounded-md border border-dashed border-ink/20 text-sm font-medium text-teal-text hover:bg-teal/5"
          >
            <ChevronRight className="h-5 w-5" aria-hidden />
            See all {shelf.total}
          </button>
        ) : null}
      </div>
    </section>
  );
}

/** Titles a See all view loads at a time. */
const SEE_ALL_PAGE = 48;

/** The orders a See all view offers, in menu order. */
const SHELF_SORTS: { value: ShelfSort; label: string }[] = [
  { value: "best", label: "Best match" },
  { value: "newest", label: "Newest" },
  { value: "price", label: "Lowest price" },
  { value: "shortest", label: "Shortest" },
  { value: "longest", label: "Longest" },
];

/**
 * A shelf's See all view: every title it holds as a grid, in pages, in the
 * order the viewer picks.
 */
function ShelfSeeAll({
  shelfId,
  fallbackTitle,
  wishlist,
  busy,
  onBack,
  onOpen,
  onWishlist,
}: {
  shelfId: string;
  /** The row's heading, shown until the first page answers. */
  fallbackTitle: string | undefined;
  wishlist: TitleRequest[];
  busy: boolean;
  onBack: () => void;
  onOpen: (title: CatalogTitle) => void;
  onWishlist: (title: CatalogTitle) => void;
}) {
  const [sort, setSort] = useState<ShelfSort>("best");
  const [shelf, setShelf] = useState<DiscoverShelf | null>(null);
  const [items, setItems] = useState<Recommendation[]>([]);
  const [nextOffset, setNextOffset] = useState<number | null>(0);
  // Page zero is read as the view opens.
  const [loading, setLoading] = useState(true);
  const [failure, setFailure] = useState<"missing" | "error" | "changed" | null>(null);
  // Each start from page zero (opening, a new sort, "Show the new shelf")
  // is a new view; an answer for an older view changes nothing, not even
  // `loading`, so a page of an old sort never lands in a new one.
  const view = useRef(0);
  // The view a page is being read for, so the sentinel never asks twice.
  const reading = useRef<number | null>(null);
  // The shelf order page zero came from; a later page in another order
  // stops the list rather than skipping or repeating titles.
  const revision = useRef<string | undefined>(undefined);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const recKey = (r: Recommendation) => r.work_key ?? r.asin ?? r.isbn ?? r.title;

  async function loadPage(offset: number, order: ShelfSort, at: number) {
    if (reading.current === at) return;
    reading.current = at;
    setLoading(true);
    try {
      const page = await fetchDiscoverShelf(shelfId, { offset, limit: SEE_ALL_PAGE, sort: order });
      if (at !== view.current) return;
      const pageRevision = page.revision ?? page.computed_at;
      if (offset === 0) {
        revision.current = pageRevision;
      } else if (pageRevision !== revision.current) {
        setFailure("changed");
        setNextOffset(null);
        return;
      }
      setShelf(page.shelf);
      setItems((prev) =>
        offset === 0 ? page.shelf.items : appendShelfPage(prev, page.shelf.items, recKey),
      );
      setNextOffset(page.next_offset ?? null);
      setFailure(null);
    } catch (err) {
      if (at !== view.current) return;
      setFailure(err instanceof ApiError && err.status === 404 ? "missing" : "error");
      setNextOffset(null);
    } finally {
      if (at === view.current) {
        reading.current = null;
        setLoading(false);
      }
    }
  }

  /** Starts the list again from page zero in `order`, as a new view. */
  function startView(order: ShelfSort) {
    view.current += 1;
    reading.current = null;
    revision.current = undefined;
    setItems([]);
    setNextOffset(null);
    setFailure(null);
    void loadPage(0, order, view.current);
  }

  // The opening view; a new order starts again from its select.
  useLoadOn(null, () => loadPage(0, sort, view.current));

  useEffect(() => {
    const el = sentinelRef.current;
    if (!el || nextOffset === null || loading) return;
    const at = view.current;
    const obs = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) void loadPage(nextOffset, sort, at);
      },
      { rootMargin: "240px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- re-armed per page
  }, [nextOffset, loading, sort]);

  const heading = shelf?.title ?? fallbackTitle ?? "Shelf";
  return (
    <section className="space-y-4" aria-busy={loading}>
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <button
            type="button"
            onClick={onBack}
            className="inline-flex items-center gap-1 text-sm font-medium text-ink/70 hover:text-ink"
          >
            <ArrowLeft className="h-4 w-4" aria-hidden />
            All shelves
          </button>
          <h2 className="font-display text-2xl font-semibold tracking-tight text-ink">{heading}</h2>
          {shelf?.subtitle ? <p className="text-sm text-ink/70">{shelf.subtitle}</p> : null}
          {shelf ? (
            <p className="text-sm text-ink/70">
              {shelf.total ?? items.length}{" "}
              {(shelf.total ?? items.length) === 1 ? "title" : "titles"}
            </p>
          ) : null}
        </div>
        <label className="flex items-center gap-2 text-sm text-ink/70">
          Sort
          <select
            className={selectClassName}
            value={sort}
            onChange={(e) => {
              const next = e.target.value as ShelfSort;
              setSort(next);
              startView(next);
            }}
          >
            {SHELF_SORTS.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
      </div>
      {failure === "missing" ? (
        <p className="text-sm text-ink/70">
          This shelf is no longer in your Discover feed. Go back to see your current shelves.
        </p>
      ) : failure === "changed" ? (
        <p className="flex flex-wrap items-center gap-2 text-sm text-ink/70" role="status">
          This shelf was updated while you browsed.
          <button
            type="button"
            className="font-medium text-teal-text hover:underline"
            onClick={() => startView(sort)}
          >
            Show the new shelf
          </button>
        </p>
      ) : failure === "error" ? (
        <p
          className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
          role="alert"
        >
          Couldn't load this shelf. Try again.
        </p>
      ) : null}
      <div className="flex flex-wrap gap-3">
        {items.map((r, i) => (
          <ShelfCard
            key={`${shelfId}-${recKey(r)}-${i}`}
            rec={r}
            wishlistUuid={wishlistUuidForRec(wishlist, r)}
            wishlisted={wishlistUuidForRec(wishlist, r) !== null}
            busy={busy}
            active
            onOpen={onOpen}
            onWishlist={onWishlist}
          />
        ))}
      </div>
      {loading ? (
        <p className="flex items-center gap-2 text-sm text-ink/70" role="status">
          <Loader2 className="h-4 w-4 animate-spin text-teal-text" aria-hidden />
          Loading…
        </p>
      ) : null}
      {nextOffset !== null && !loading ? (
        <div ref={sentinelRef} className="h-6" aria-hidden />
      ) : null}
    </section>
  );
}

function ShelfCard({
  rec,
  wishlistUuid,
  wishlisted,
  busy,
  active,
  onOpen,
  onWishlist,
}: {
  rec: Recommendation;
  wishlistUuid: string | null;
  wishlisted: boolean;
  busy: boolean;
  /** True once the card's shelf is near the screen: look up prices and details. */
  active: boolean;
  onOpen: (title: CatalogTitle) => void;
  onWishlist: (title: CatalogTitle) => void;
}) {
  const [title, setTitle] = useState(() => catalogTitleFromRec(rec, wishlistUuid));
  // A new recommendation or wishlist entry starts the card again while
  // rendering, so the last card is never painted under the new one.
  const recChanged = useKeyChanged(rec);
  const wishChanged = useKeyChanged(wishlistUuid);
  if (recChanged || wishChanged) setTitle(catalogTitleFromRec(rec, wishlistUuid));

  const query = useMemo(
    () => ({
      title: rec.title,
      authors: rec.authors,
      asin: rec.asin,
      isbn: rec.isbn,
      candidate_source: rec.candidate_source,
      candidate_product_id: rec.candidate_product_id,
      store_editions: rec.store_editions,
    }),
    [rec],
  );
  const { hints, best, loading } = useTitlePrices(query, rec.purchase_hints, active);

  useEffect(() => {
    if (!active || !titleNeedsShelfMeta(catalogTitleFromRec(rec, wishlistUuid))) return;
    let cancelled = false;
    fetchTitleMeta({
      title: rec.title,
      authors: rec.authors,
      asin: rec.asin,
      isbn: rec.isbn,
      narrators: rec.narrators,
      length_minutes: rec.length_minutes,
      store_editions: rec.store_editions,
    })
      .then((meta) => {
        if (!cancelled && meta) setTitle((prev) => applyTitleMeta(prev, meta));
      })
      .catch(() => {
        // The card keeps what the feed said.
      });
    return () => {
      cancelled = true;
    };
  }, [active, rec, wishlistUuid]);

  const blurb = descriptionPlainText(title.description);
  const seriesLabel = formatSeriesLabel(title.series, title.series_index);
  const bestPrice = best ? formatShelfBestPrice(best) : null;

  return (
    <article className="w-40 shrink-0 snap-start rounded-lg bg-card-mid p-2.5 shadow-sm ring-1 ring-ink/5 sm:w-44">
      <button
        type="button"
        className="w-full text-left"
        onClick={() => onOpen({ ...title, purchase_hints: hints })}
      >
        <CoverThumb
          path={title.cover_path}
          size={360}
          className="aspect-square w-full rounded-md shadow-sm"
        />
        <p className="mt-2.5 line-clamp-2 text-sm font-semibold leading-snug text-ink hover:underline">
          {title.title}
        </p>
        <p className="mt-1 line-clamp-1 text-xs text-ink/70">{title.authors ?? "Unknown author"}</p>
        {seriesLabel || title.length_minutes ? (
          <p className="mt-0.5 line-clamp-1 text-[11px] text-ink/70">
            {[seriesLabel, title.length_minutes ? formatDuration(title.length_minutes) : null]
              .filter(Boolean)
              .join(" · ")}
          </p>
        ) : null}
        <AvailableThrough through={title.available_through} className="mt-1 text-[11px]" />
        {!title.cover_path && (blurb || rec.reasons[0]) ? (
          <p className="mt-1.5 line-clamp-2 text-[11px] leading-snug text-ink/70">
            {blurb || rec.reasons[0]}
          </p>
        ) : null}
      </button>

      {(title.wishers?.length ?? 0) > 0 ? (
        <div className="mt-1.5">
          <WisherAvatars
            wishers={title.wishers ?? []}
            wishCount={title.wish_count}
            max={4}
            avatarClassName="h-4 w-4 text-[8px]"
          />
        </div>
      ) : null}

      {title.rating_overall != null ? (
        <div
          className={cn(
            "flex items-center gap-1",
            (title.wishers?.length ?? 0) > 0 ? "mt-1" : "mt-1.5",
          )}
        >
          <StarRating value={title.rating_overall} starClassName="h-3 w-3" />
          <span className="text-[11px] tabular-nums text-ink/70">
            {title.rating_overall.toFixed(1)}
          </span>
        </div>
      ) : null}

      {best || (active && loading) ? (
        <div
          className={
            title.rating_overall != null || (title.wishers?.length ?? 0) > 0 ? "mt-1" : "mt-2"
          }
        >
          {best?.url ? (
            <a
              href={best.url}
              target="_blank"
              rel="noreferrer"
              className="inline-flex max-w-full items-center gap-1.5 text-[12px] font-semibold text-teal-text hover:underline"
              onClick={(e) => e.stopPropagation()}
              aria-label={`Best price at ${best.source}${bestPrice ? `: ${bestPrice}` : ""}`}
            >
              <StoreLogo source={best.source} className="h-4 w-4" />
              <span className="tabular-nums">
                {bestPrice ?? (active && loading ? "…" : "Open")}
              </span>
            </a>
          ) : (
            <p className="inline-flex max-w-full items-center gap-1.5 text-[12px] font-semibold text-ink/70">
              {best ? <StoreLogo source={best.source} className="h-4 w-4" /> : null}
              <span className="tabular-nums">{bestPrice ?? (active && loading ? "…" : "")}</span>
            </p>
          )}
        </div>
      ) : null}

      <div className="mt-2.5">
        <Button
          variant={wishlisted ? "secondary" : "ghost"}
          className="h-8 w-full justify-center gap-1.5 px-2 text-[11px]"
          disabled={busy || wishlisted}
          onClick={(e) => {
            e.stopPropagation();
            onWishlist(title);
          }}
          aria-label={`${wishlisted ? "Wishlisted" : "Wishlist"} ${title.title}`}
        >
          <Bookmark className={`h-3.5 w-3.5 ${wishlisted ? "fill-current" : ""}`} />
          {wishlisted ? "Wishlisted" : "Wishlist"}
        </Button>
      </div>
    </article>
  );
}
