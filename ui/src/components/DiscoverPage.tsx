import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowLeft, RefreshCw } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { inAppClick } from "@/lib/links";
import { AppTopBar } from "@/components/AppTopBar";
import { DISCOVER_LAYOUT_OPTIONS } from "@/components/discoverLayouts";
import { ShelfSection, ShelfSeeAll, ShelvesPlaceholder } from "@/components/DiscoverShelves";
import { DiscoverSpotlight } from "@/components/DiscoverSpotlight";
import { LayoutSwitch } from "@/components/LayoutSwitch";
import { readSavedPreferences, useLayoutPreference } from "@/components/layoutPreference";
import { StoreSearch } from "@/components/StoreSearch";
import { STORE_LAYOUT_OPTIONS } from "@/components/storeSearchLayouts";
import { StoreSearchBox } from "@/components/StoreSearchBox";
import type { ResultHandlers } from "@/components/TitleCard";
import { WaveformThrobber } from "@/components/WaveformThrobber";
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
  attachWishersFromQueue,
  catalogTitleFromRec,
  discoverSearchFromMeta,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import {
  applyFeedRead,
  EMPTY_SHOWN_FEED,
  FeedReadIntent,
  searchWithSeeAll,
  seeAllShelfFromSearch,
  seeAllSortFromSearch,
  shelvesUnder,
  spotlightPick,
  type FeedRead,
  type ShownFeed,
} from "@/lib/discoverShelves";
import { LatestRead } from "@/lib/latestRead";
import { useLiveRefresh } from "@/lib/live";
import {
  createWishlistItem,
  fetchDiscoverFeed,
  fetchRequestQueue,
  fetchWishlist,
  removeWishlistItem,
  requestDiscoverRefresh,
  signOut,
  userFacingApiError,
  type DiscoverFeed,
  type ShelfSort,
  type TitleRequest,
} from "@/lib/api";
import { pathForView, takeQueuedDiscoverSearch } from "@/lib/routes";
import { useLatest, useLoadOn } from "@/lib/hooks";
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

/** Shelves added at a time as the page scrolls. */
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
  const [seeAllSort, setSeeAllSort] = useState<ShelfSort>(() =>
    seeAllSortFromSearch(window.location.search),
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
  const discoverLayout = useLayoutPreference("discover_layout", readPrefs);
  const [searchDefaults, setSearchDefaults] = useState<StoreSearchDefaults | null>(null);
  const [enabledSourceIds, setEnabledSourceIds] = useState<string[]>([]);
  const [selected, setSelected] = useState<CatalogTitle | null>(null);
  // The book whose details the address names, until it is found.
  const [wantedBook, setWantedBook] = useState(() => openBookFrom(window.location.search));
  // Until the wishes are read, a book found would open without its own.
  const [wishesRead, setWishesRead] = useState(false);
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
    setWishesRead(true);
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
    // A change of order or filters keeps text still being typed.
    if (mode === "push" || next?.q !== search?.q) setSearchText(next?.q ?? "");
    setWantedBook(null);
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
      setWantedBook(null);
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

  /**
   * Opens the book an address named, or drops it from the address when it
   * is not to be found, so it does not open by itself later on.
   */
  function openWantedBook(title: CatalogTitle | null) {
    setWantedBook(null);
    if (title) setSelected(title);
    else writeAddress(withOpenBook(window.location.search, null), "replace");
  }

  /** Has a change of the viewer's wish show on books reopened with Back and Forward. */
  function rememberWish(isIt: (title: CatalogTitle) => boolean, wishlist_uuid: string | null) {
    for (const [key, title] of openedBooks.current) {
      if (!isIt(title)) continue;
      const wish_work_id = wishlist_uuid ? title.wish_work_id : null;
      openedBooks.current.set(key, { ...title, wishlist_uuid, wish_work_id });
    }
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
      rememberWish((opened) => opened.work_key === workKey, created.uuid);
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
      rememberWish((opened) => opened.wishlist_uuid === title.wishlist_uuid, null);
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
    setSeeAllSort("best");
    setWantedBook(null);
    const rest = withOpenBook(window.location.search, null);
    writeAddress(searchWithSeeAll(rest, shelfId), "push");
    document.querySelector("[data-page-scroll]")?.scrollTo({ top: 0 });
  }
  useEffect(() => {
    const onPop = () => {
      const { search: query } = window.location;
      const next = readStoreSearchAddress(query);
      const book = openBookFrom(query);
      const known = book === null ? undefined : openedBooks.current.get(book);
      setSeeAll(seeAllShelfFromSearch(query));
      setSeeAllSort(seeAllSortFromSearch(query));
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
    setWantedBook(null);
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

  const spotlight = useMemo(
    () => (discoverLayout.layout === "spotlight" ? spotlightPick(feed.shelves) : null),
    [discoverLayout.layout, feed.shelves],
  );
  const shelves = useMemo(() => shelvesUnder(feed.shelves, spotlight), [feed.shelves, spotlight]);
  const shownShelves = shelves.slice(0, visibleShelves);

  useEffect(() => {
    const el = shelfSentinelRef.current;
    if (!el || search) return;
    const obs = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        setVisibleShelvesCount((n) => Math.min(n + SHELVES_INITIAL, shelves.length));
      },
      { rootMargin: "160px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
    // Leaving See all mounts a new sentinel, so the observer follows it.
  }, [shelves.length, shownShelves.length, search, seeAll]);

  // An address opened afresh names a book. A search and a See all look for
  // it among their own; here it is one of the shelves', or not to be found.
  const wantedRec =
    wantedBook !== null && wishesRead && !search && !seeAll
      ? feed.shelves.flatMap((shelf) => shelf.items).find((rec) => rec.work_key === wantedBook)
      : undefined;
  if (wantedRec) {
    setWantedBook(null);
    setSelected(catalogTitleFromRec(wantedRec, wishlistUuidForRec(wishlist, wantedRec)));
  }

  const lost =
    wantedBook !== null &&
    wishesRead &&
    !search &&
    !seeAll &&
    !wantedRec &&
    feed.shelves.length > 0;
  const openWantedRef = useLatest(openWantedBook);
  useEffect(() => {
    if (lost) openWantedRef.current(null);
  }, [lost, openWantedRef]);

  const handlers: ResultHandlers = {
    onOpen: openBook,
    onWishlist: (title) => void onWishlistTitle(title),
    onRemoveWishlist: (title) => void onRemoveWishlist(title),
    onPlay: library?.canListen ? (title) => void onPlayHeld(title) : undefined,
    busy,
  };
  const waiting =
    discoverLayout.layout === null ||
    (feed.shelves.length === 0 && ((!feedLoaded && !feedFailed) || feed.state === "preparing"));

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
          {spotlight && !search && !seeAll ? (
            <DiscoverSpotlight pick={spotlight} wishlist={wishlist} {...handlers} />
          ) : null}
          {search || !seeAll ? (
            <div className="flex flex-wrap items-center gap-x-2 gap-y-3 sm:gap-x-4 lg:gap-x-6">
              <div
                className={cn("flex min-w-0 items-center gap-1", spotlight && !search && "sr-only")}
              >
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
                <h1 className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-3xl short:text-xl">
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
                      className="rounded-md px-2 py-1.5 text-sm font-semibold text-ink/75 hover:bg-ink/5 hover:text-ink"
                    >
                      My taste
                    </a>
                    <button
                      type="button"
                      onClick={() => void rebuild()}
                      disabled={busy || feed.state === "refreshing"}
                      aria-label="Refresh"
                      title="Look for new shelves"
                      className="rounded-md p-2 text-ink/70 hover:bg-ink/5 hover:text-ink focus-visible:outline-2 focus-visible:outline-teal disabled:opacity-60 pointer-coarse:p-3"
                    >
                      <RefreshCw
                        className={cn(
                          "h-4.5 w-4.5",
                          feed.state === "refreshing" && "animate-spin motion-reduce:animate-none",
                        )}
                        aria-hidden
                      />
                    </button>
                    <LayoutSwitch
                      options={DISCOVER_LAYOUT_OPTIONS}
                      layout={discoverLayout.layout}
                      onLayout={discoverLayout.choose}
                    />
                  </>
                )}
              </div>
            </div>
          ) : null}
          {alert}
          {(search ? storeLayout : discoverLayout).saveFailed ? (
            <p className="text-sm text-brick-text" role="alert">
              Changed for this visit only. It could not be saved to your account.
            </p>
          ) : null}
          {search ? (
            <>
              <StoreSearch
                search={search}
                onSearch={(next) => showSearch(next, "replace")}
                defaults={searchDefaults}
                wishlist={wishlist}
                layout={searchLayout}
                stores={enabledSourceIds}
                wantedBook={wishesRead ? wantedBook : null}
                onWantedBook={openWantedBook}
                handlers={handlers}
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
                <div
                  className="flex items-center justify-between gap-3 rounded-lg bg-teal/15 py-1.5 pr-1.5 pl-4 text-ink"
                  role="status"
                >
                  New shelves are ready.
                  <Button variant="ghost" disabled={busy} onClick={() => void rebuild()}>
                    Show them
                  </Button>
                </div>
              ) : null}

              {seeAll ? (
                <ShelfSeeAll
                  // Refresh that shows newer shelves reloads the open shelf
                  // too, and so does a change in what the viewer may see.
                  key={`${seeAll}@${feed.computed_at ?? ""}@${feed.visibility ?? ""}`}
                  shelfId={seeAll}
                  fallbackTitle={feed.shelves.find((s) => s.id === seeAll)?.title}
                  wishlist={wishlist}
                  sort={seeAllSort}
                  onSort={(next) => {
                    setSeeAllSort(next);
                    writeAddress(searchWithSeeAll(window.location.search, seeAll, next), "replace");
                  }}
                  onBack={() => openSeeAll(null)}
                  wantedBook={wishesRead ? wantedBook : null}
                  onWantedBook={(rec) =>
                    openWantedBook(
                      rec && catalogTitleFromRec(rec, wishlistUuidForRec(wishlist, rec)),
                    )
                  }
                  handlers={handlers}
                />
              ) : waiting ? (
                <ShelvesPlaceholder layout={discoverLayout.layout ?? "spotlight"}>
                  {feedLoaded && feed.state === "preparing"
                    ? "Preparing your shelves…"
                    : "Loading your shelves…"}
                </ShelvesPlaceholder>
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
                      handlers={handlers}
                      onSeeAll={() => openSeeAll(shelf.id)}
                    />
                  ))}
                  {shownShelves.length < shelves.length ? (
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
