import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownAZ,
  ArrowLeft,
  ArrowUpAZ,
  ChevronRight,
  Bookmark,
  Check,
  Loader2,
  Search,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { CoverThumb } from "@/components/CoverThumb";
import { DiscoverFilterRail } from "@/components/DiscoverFilterRail";
import { StarRating } from "@/components/StarRating";
import { StoreLogo } from "@/components/StoreLogo";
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
import { Input } from "@/components/ui/input";
import { loadEnabledSources } from "@/lib/enabledSources";
import { cn, pageWidthClass } from "@/lib/utils";
import {
  applyTitleMeta,
  attachWishersFromQueue,
  buildCatalogSearchFilters,
  CATALOG_LANGUAGE_ALL,
  CATALOG_SORT_OPTIONS,
  catalogFilterValues,
  seriesKey,
  catalogLanguageSearchOpts,
  catalogLanguageSelectOptions,
  catalogTitleFromHit,
  catalogTitleFromRec,
  defaultSortDirFor,
  discoverSearchFromMeta,
  formatShelfBestPrice,
  formatSeriesLabel,
  preferCatalogLanguageOrder,
  preferredCatalogLanguage,
  splitGenres,
  storeLabel,
  titleNeedsMeta,
  titleNeedsShelfMeta,
  type CatalogFilterKind,
  type CatalogSortKey,
  type CatalogTitle,
  type RuntimeBucket,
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
import { myWishFor } from "@/lib/myWish";
import { LatestRead } from "@/lib/latestRead";
import { useLiveRefresh } from "@/lib/live";
import {
  createWishlistItem,
  fetchDiscoverFeed,
  fetchDiscoverShelf,
  fetchPreferences,
  fetchPurchaseHints,
  fetchRequestQueue,
  fetchTitleMeta,
  fetchTitleMetaBatch,
  fetchWishlist,
  removeWishlistItem,
  requestDiscoverRefresh,
  searchCatalog,
  signOut,
  userFacingApiError,
  ApiError,
  availableThroughLabel,
  inLibraryLabel,
  type BranchAvailability,
  type CatalogSearchHit,
  type CatalogSortDir,
  type DiscoverFeed,
  type DiscoverShelf,
  type ShelfSort,
  type LibraryCopy,
  type PurchaseHint,
  type Recommendation,
  type TitleMeta,
  type StoreEdition,
  type TitleRequest,
  type UserPreferences,
} from "@/lib/api";
import { formatDuration } from "@/lib/libraryFilters";
import { pathForView, takeQueuedDiscoverSearch, type DiscoverSearchHandoff } from "@/lib/routes";
import { descriptionPlainText } from "@/lib/safeHtml";
import { useKeyChanged, useLoadOn } from "@/lib/hooks";

/**
 * Cards a shelf adds at a time as it scrolls sideways. A shelf on screen
 * prices every card it has added in one go, so this is also the size of
 * the lookup batch a sideways scroll sends.
 */
const SHELF_CHUNK = 8;
const SHELVES_INITIAL = 6;
const RESULTS_PAGE_SIZE = 24;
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
/** Times a card asks again for prices the server had not finished. */
const PRICING_RETRIES = 2;
/** Wait before asking again for unfinished prices, in milliseconds. */
const PRICING_RETRY_MS = 15_000;

const selectClassName =
  "rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

function normalizeIsbn(raw: string): string {
  return raw.replace(/[^0-9Xx]/g, "").toUpperCase();
}

/**
 * Whether two lists of store editions share a listing: the same store and
 * product id (ids compared without case).
 */
function shareStoreEdition(a: StoreEdition[] | undefined, b: StoreEdition[] | undefined): boolean {
  if (!a?.length || !b?.length) return false;
  return a.some((x) =>
    b.some(
      (y) =>
        x.source === y.source &&
        x.product_id.trim().toUpperCase() === y.product_id.trim().toUpperCase(),
    ),
  );
}

/**
 * Whether a wish names the very edition of a card: same ASIN or ISBN, or a
 * store listing both carry. Such a wish is for the card's recording
 * whatever kind of recording that is.
 */
function sameEdition(
  req: TitleRequest,
  card: {
    asin: string | null;
    isbn: string | null;
    work_key?: string;
    store_editions?: StoreEdition[];
  },
): boolean {
  if (card.asin && req.asin && card.asin.toUpperCase() === req.asin.toUpperCase()) return true;
  if (card.isbn && req.isbn && normalizeIsbn(card.isbn) === normalizeIsbn(req.isbn)) return true;
  if (shareStoreEdition(req.store_editions, card.store_editions)) return true;
  if (!req.work_key) return false;
  if (card.asin && req.work_key === `asin:${card.asin.toUpperCase()}`) return true;
  return !!card.isbn && req.work_key === `isbn:${normalizeIsbn(card.isbn)}`;
}

/**
 * Whether the viewer's wish is behind a Discover card. A card from a
 * request-queue entry matches as the entry does ({@link myWishFor}): a wish
 * for another recording of the work is not behind it. A store card matches
 * a wish for its own edition, and otherwise only a wish for any recording of
 * its work, since the card does not say which recording it is.
 */
function wishMatchesRec(req: TitleRequest, rec: Recommendation): boolean {
  if (req.status !== "open") return false;
  if (rec.from_request && rec.work_id) {
    const entry = {
      work_id: rec.work_id,
      work_key: rec.work_key ?? "",
      recording: rec.recording,
      own_track_only: rec.own_track_only,
    };
    return myWishFor([req], entry) !== undefined;
  }
  if (sameEdition(req, rec)) return true;
  if (req.recording) return false;
  if (req.work_id && rec.work_id && req.work_id === rec.work_id) return true;
  if (req.work_key && rec.work_key && req.work_key === rec.work_key) return true;
  return req.title.trim().toLowerCase() === rec.title.trim().toLowerCase();
}

/**
 * Whether the viewer's wish is behind a catalog search row. Rows are one per
 * recording, so a wish for a named recording matches only its own edition;
 * a wish for any recording also matches by key or title.
 */
function wishMatchesHit(req: TitleRequest, hit: CatalogSearchHit): boolean {
  if (req.status !== "open") return false;
  if (sameEdition(req, hit)) return true;
  if (req.recording) return false;
  if (req.work_key && hit.work_key && req.work_key === hit.work_key) return true;
  return req.title.trim().toLowerCase() === hit.title.trim().toLowerCase();
}

function wishlistUuidForHit(wishlist: TitleRequest[], hit: CatalogSearchHit): string | null {
  return wishlist.find((r) => wishMatchesHit(r, hit))?.uuid ?? null;
}

/**
 * The viewer's wish for a card, from the wishlist as last read. The card's
 * own `request_uuid` comes first while that wish is still open on the list
 * and still covers the card's recording (shelves stay on screen across wish
 * changes); otherwise the first wish that matches the card and its
 * recording.
 */
function wishlistUuidForRec(wishlist: TitleRequest[], rec: Recommendation): string | null {
  const stored = rec.request_uuid;
  const own = stored ? wishlist.find((r) => r.uuid === stored) : undefined;
  if (own && wishMatchesRec(own, rec)) return own.uuid;
  return wishlist.find((r) => wishMatchesRec(r, rec))?.uuid ?? null;
}

function parseSortKey(raw: string | undefined): CatalogSortKey {
  switch (raw) {
    case "popularity":
    case "rating":
    case "title":
    case "author":
    case "price":
    case "length":
      return raw;
    default:
      return "relevance";
  }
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

  const [searchQ, setSearchQ] = useState("");
  const [suggestions, setSuggestions] = useState<CatalogSearchHit[]>([]);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchBusy, setSearchBusy] = useState(false);
  const searchWrapRef = useRef<HTMLDivElement | null>(null);
  const searchSeq = useRef(0);

  const [panel, setPanel] = useState<"shelves" | "results">("shelves");
  const [resultsQ, setResultsQ] = useState("");
  const [resultsField, setResultsField] = useState<
    "author" | "narrator" | "series" | "genre" | undefined
  >(undefined);
  const [results, setResults] = useState<CatalogSearchHit[]>([]);
  const [resultMeta, setResultMeta] = useState<Record<string, TitleMeta>>({});
  const [resultsBusy, setResultsBusy] = useState(false);
  const [resultsLoadingMore, setResultsLoadingMore] = useState(false);
  const [resultsHasMore, setResultsHasMore] = useState(false);
  const [resultsCursor, setResultsCursor] = useState<string | null>(null);
  const [sortKey, setSortKey] = useState<CatalogSortKey>("relevance");
  const [sortDir, setSortDir] = useState<CatalogSortDir>("desc");
  const [hideVirtualVoice, setHideVirtualVoice] = useState(true);
  const [filterLanguage, setFilterLanguage] = useState(() => preferredCatalogLanguage());
  const [filterAuthors, setFilterAuthors] = useState<string[]>([]);
  const [filterNarrators, setFilterNarrators] = useState<string[]>([]);
  const [filterSeries, setFilterSeries] = useState<string[]>([]);
  const [filterGenres, setFilterGenres] = useState<string[]>([]);
  const [excludedSources, setExcludedSources] = useState<string[]>([]);
  const [enabledSourceIds, setEnabledSourceIds] = useState<string[]>([]);
  const [minRating, setMinRating] = useState<number | null>(null);
  const [runtimeBucket, setRuntimeBucket] = useState<RuntimeBucket>("any");
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [prefsReady, setPrefsReady] = useState(false);
  const discoverPrefsRef = useRef<UserPreferences | null>(null);
  const [selected, setSelected] = useState<CatalogTitle | null>(null);
  const resultsSentinelRef = useRef<HTMLDivElement | null>(null);
  const resultsSeenKeys = useRef<Set<string>>(new Set());
  const resultsSeq = useRef(0);

  function applyDiscoverPrefs(prefs: UserPreferences) {
    setSortKey(parseSortKey(prefs.discover_sort));
    setSortDir(prefs.discover_sort_dir);
    setFilterLanguage(prefs.discover_language ?? preferredCatalogLanguage());
    setExcludedSources(prefs.discover_excluded_sources ?? []);
  }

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

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const prefs = await fetchPreferences();
        if (cancelled) return;
        discoverPrefsRef.current = prefs;
        applyDiscoverPrefs(prefs);
      } catch {
        // Keep browser/language defaults when prefs fail.
      } finally {
        if (!cancelled) setPrefsReady(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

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

  useEffect(() => {
    if (!prefsReady) return;
    const queued = takeQueuedDiscoverSearch();
    if (queued) void runResultsSearch(queued.q, queued);
    // Prefs-ready handoff from Wishlist / other views.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- intentional
  }, [prefsReady]);

  useRegisterShelvesChangeListener((read) => {
    // The preference is saved and a failed feed read is retried, so there
    // is nothing for the viewer to do about it.
    refreshFeed(read, true).catch(() => undefined);
  });

  // Suggestions follow the typed query once it has two characters, and not
  // on the results panel. A new query shows as searching (or clears) while
  // rendering; the effect waits for typing to pause, then asks.
  const suggestQ = searchQ.trim();
  const suggesting = panel !== "results" && suggestQ.length >= 2;
  const suggestChanged = useKeyChanged(suggesting ? suggestQ : null);
  if (suggestChanged) {
    if (!suggesting) setSuggestions([]);
    setSearchBusy(suggesting);
  }
  useEffect(() => {
    // A newer query (or none) drops an older one's late answer.
    const seq = ++searchSeq.current;
    if (!suggesting) return;
    const q = suggestQ;
    const t = window.setTimeout(() => {
      void (async () => {
        try {
          const page = await searchCatalog(q, {
            page_size: 10,
            rank: "store",
          });
          if (seq !== searchSeq.current) return;
          setSuggestions(page.items);
          setSearchOpen(true);
        } catch {
          if (seq !== searchSeq.current) return;
          setSuggestions([]);
        } finally {
          if (seq === searchSeq.current) setSearchBusy(false);
        }
      })();
    }, 280);
    return () => window.clearTimeout(t);
  }, [suggesting, suggestQ]);

  useEffect(() => {
    function onDocClick(e: MouseEvent) {
      if (!searchWrapRef.current?.contains(e.target as Node)) {
        setSearchOpen(false);
      }
    }
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, []);

  function handoffToFilterState(opts?: DiscoverSearchHandoff) {
    const prefs = discoverPrefsRef.current;
    const authors =
      opts?.authors ??
      (opts?.filterKind === "authors" && opts.filterValue ? [opts.filterValue] : []);
    const narrators =
      opts?.narrators ??
      (opts?.filterKind === "narrators" && opts.filterValue ? [opts.filterValue] : []);
    const series =
      opts?.series ?? (opts?.filterKind === "series" && opts.filterValue ? [opts.filterValue] : []);
    const genres =
      opts?.genres ?? (opts?.filterKind === "genres" && opts.filterValue ? [opts.filterValue] : []);
    setFilterAuthors(authors);
    setFilterNarrators(narrators);
    setFilterSeries(series);
    setFilterGenres(genres);
    const excluded =
      opts?.excludeSources ??
      (opts?.filterKind === "sources" && opts.filterValue
        ? [] // legacy include-only; leave prefs exclusions
        : prefs?.discover_excluded_sources) ??
      excludedSources;
    setExcludedSources(excluded);
    setMinRating(opts?.minRating ?? null);
    setRuntimeBucket(opts?.runtimeBucket ?? "any");
    setHideVirtualVoice(opts?.hideVirtualVoice ?? true);
    setFilterLanguage(opts?.language ?? prefs?.discover_language ?? preferredCatalogLanguage());
    const nextSort = parseSortKey(opts?.sort ?? opts?.sortKey ?? prefs?.discover_sort);
    setSortKey(nextSort);
    setSortDir(opts?.sortDir ?? prefs?.discover_sort_dir ?? defaultSortDirFor(nextSort));
    setResultsField(opts?.field);
  }

  async function enrichResultMeta(hits: CatalogSearchHit[]) {
    const sparse = hits.map((hit) => catalogTitleFromHit(hit)).filter(titleNeedsMeta);
    if (sparse.length === 0) return;
    try {
      const metas = await fetchTitleMetaBatch(
        sparse.map((t) => ({
          title: t.title,
          authors: t.authors,
          asin: t.asin,
          isbn: t.isbn,
          narrators: t.narrators,
          length_minutes: t.length_minutes,
          store_editions: t.store_editions,
        })),
      );
      setResultMeta((prev) => {
        const next = { ...prev };
        sparse.forEach((t, i) => {
          const meta = metas[i];
          if (meta) next[t.work_key] = meta;
        });
        return next;
      });
    } catch {
      // Enrichment is best-effort.
    }
  }

  async function runResultsSearch(q: string, opts?: DiscoverSearchHandoff) {
    const trimmed = q.trim();
    if (trimmed.length < 2) return;
    setSearchOpen(false);
    setSuggestions([]);
    setPanel("results");
    setResultsQ(trimmed);
    setSearchQ(trimmed);
    handoffToFilterState(opts);
    const prefs = discoverPrefsRef.current;
    const sort = parseSortKey(opts?.sort ?? opts?.sortKey ?? prefs?.discover_sort);
    const dir: CatalogSortDir =
      opts?.sortDir ?? prefs?.discover_sort_dir ?? defaultSortDirFor(sort);
    const hideVV = opts?.hideVirtualVoice ?? true;
    const language = opts?.language ?? prefs?.discover_language ?? preferredCatalogLanguage();
    const langOpts = catalogLanguageSearchOpts(language);
    const authors =
      opts?.authors ??
      (opts?.filterKind === "authors" && opts.filterValue ? [opts.filterValue] : []);
    const narrators =
      opts?.narrators ??
      (opts?.filterKind === "narrators" && opts.filterValue ? [opts.filterValue] : []);
    const series =
      opts?.series ?? (opts?.filterKind === "series" && opts.filterValue ? [opts.filterValue] : []);
    const genres =
      opts?.genres ?? (opts?.filterKind === "genres" && opts.filterValue ? [opts.filterValue] : []);
    const exclude = opts?.excludeSources ?? prefs?.discover_excluded_sources ?? [];
    const rating = opts?.minRating ?? null;
    const runtime = opts?.runtimeBucket ?? "any";
    const seq = ++resultsSeq.current;
    resultsSeenKeys.current = new Set();
    setResultsBusy(true);
    setResultsLoadingMore(false);
    setResults([]);
    setResultsCursor(null);
    setResultsHasMore(false);
    setResultMeta({});
    setError(null);
    try {
      const page = await searchCatalog(trimmed, {
        page_size: RESULTS_PAGE_SIZE,
        sort,
        sort_dir: dir,
        field: opts?.field,
        allLanguages: langOpts.allLanguages,
        filters: buildCatalogSearchFilters({
          authors,
          narrators,
          series,
          genres,
          excludeSources: exclude,
          languages: langOpts.languages,
          hideVirtualVoice: hideVV,
          minRating: rating,
          runtimeBucket: runtime,
        }),
      });
      if (seq !== resultsSeq.current) return;
      const items: CatalogSearchHit[] = [];
      for (const hit of page.items) {
        if (resultsSeenKeys.current.has(hit.work_key)) continue;
        resultsSeenKeys.current.add(hit.work_key);
        items.push(hit);
      }
      setResults(items);
      setResultsCursor(page.next_cursor ?? null);
      setResultsHasMore(Boolean(page.has_more && page.next_cursor));
      void enrichResultMeta(items);
    } catch (err) {
      if (seq !== resultsSeq.current) return;
      setResults([]);
      setResultMeta({});
      setError(
        userFacingApiError(err, "Couldn't search the catalog. Try again, or narrow your filters."),
      );
    } finally {
      if (seq === resultsSeq.current) setResultsBusy(false);
    }
  }

  async function loadMoreResults() {
    if (
      resultsBusy ||
      resultsLoadingMore ||
      !resultsHasMore ||
      !resultsCursor ||
      resultsQ.trim().length < 2
    ) {
      return;
    }
    const seq = resultsSeq.current;
    setResultsLoadingMore(true);
    setError(null);
    try {
      const langOpts = catalogLanguageSearchOpts(filterLanguage);
      const page = await searchCatalog(resultsQ, {
        page_size: RESULTS_PAGE_SIZE,
        cursor: resultsCursor,
        sort: sortKey,
        sort_dir: sortDir,
        field: resultsField,
        allLanguages: langOpts.allLanguages,
        filters: buildCatalogSearchFilters({
          authors: filterAuthors,
          narrators: filterNarrators,
          series: filterSeries,
          genres: filterGenres,
          excludeSources: excludedSources,
          languages: langOpts.languages,
          hideVirtualVoice,
          minRating,
          runtimeBucket,
        }),
      });
      if (seq !== resultsSeq.current) return;
      const appended: CatalogSearchHit[] = [];
      for (const hit of page.items) {
        if (resultsSeenKeys.current.has(hit.work_key)) continue;
        resultsSeenKeys.current.add(hit.work_key);
        appended.push(hit);
      }
      setResults((prev) => [...prev, ...appended]);
      setResultsCursor(page.next_cursor ?? null);
      setResultsHasMore(Boolean(page.has_more && page.next_cursor));
      void enrichResultMeta(appended);
    } catch (err) {
      if (seq !== resultsSeq.current) return;
      setError(
        userFacingApiError(
          err,
          "Couldn't load more results. Try narrowing with filters, or start a new search.",
        ),
      );
    } finally {
      if (seq === resultsSeq.current) setResultsLoadingMore(false);
    }
  }

  function refetchWithFilters(next: {
    sort?: CatalogSortKey;
    sortDir?: CatalogSortDir;
    hideVirtualVoice?: boolean;
    language?: string;
    authors?: string[];
    narrators?: string[];
    series?: string[];
    genres?: string[];
    excludeSources?: string[];
    minRating?: number | null;
    runtimeBucket?: RuntimeBucket;
  }) {
    void runResultsSearch(resultsQ, {
      q: resultsQ,
      field: resultsField,
      sort: next.sort ?? sortKey,
      sortDir: next.sortDir ?? sortDir,
      hideVirtualVoice: next.hideVirtualVoice ?? hideVirtualVoice,
      language: next.language ?? filterLanguage,
      authors: next.authors ?? filterAuthors,
      narrators: next.narrators ?? filterNarrators,
      series: next.series ?? filterSeries,
      genres: next.genres ?? filterGenres,
      excludeSources: next.excludeSources ?? excludedSources,
      minRating:
        next.minRating === undefined ? (minRating ?? undefined) : (next.minRating ?? undefined),
      runtimeBucket: next.runtimeBucket ?? runtimeBucket,
    });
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
    const url = `${window.location.pathname}${searchWithSeeAll(window.location.search, shelfId)}${window.location.hash}`;
    window.history.pushState(null, "", url);
    document.querySelector("[data-discover-scroll]")?.scrollTo({ top: 0 });
  }
  useEffect(() => {
    const onPop = () => setSeeAll(seeAllShelfFromSearch(window.location.search));
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, []);

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  const shownShelves = feed.shelves.slice(0, visibleShelves);

  useEffect(() => {
    const el = shelfSentinelRef.current;
    if (!el || panel !== "shelves") return;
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
  }, [feed.shelves.length, shownShelves.length, panel, seeAll]);

  const resultTitles = useMemo(
    () =>
      results.map((hit) =>
        applyTitleMeta(
          catalogTitleFromHit(hit, wishlistUuidForHit(wishlist, hit)),
          resultMeta[hit.work_key],
        ),
      ),
    [results, wishlist, resultMeta],
  );

  const facetOptions = useMemo(() => {
    const withSeed = (kind: CatalogFilterKind, selected: string[]) => {
      const opts = catalogFilterValues(resultTitles, kind);
      // A selected series stays one choice when the results spell it
      // differently (`King & Maxwell` for `King and Maxwell`).
      const same = (a: string, b: string) =>
        kind === "series" ? seriesKey(a) === seriesKey(b) : a === b;
      const missing = selected.filter((v) => !opts.some((o) => same(o.value, v)));
      return [...missing.map((v) => ({ value: v, label: v })), ...opts];
    };
    return {
      authors: withSeed("authors", filterAuthors),
      narrators: withSeed("narrators", filterNarrators),
      series: withSeed("series", filterSeries),
      genres: withSeed("genres", filterGenres),
      sources: catalogFilterValues(resultTitles, "sources"),
    };
  }, [resultTitles, filterAuthors, filterNarrators, filterSeries, filterGenres]);

  useEffect(() => {
    if (panel !== "results" || !resultsHasMore) return;
    const el = resultsSentinelRef.current;
    if (!el) return;
    const obs = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        void loadMoreResults();
      },
      { rootMargin: "240px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- sentinel reload when page state changes
  }, [panel, resultsHasMore, resultsCursor, resultsBusy, resultsLoadingMore, results.length]);

  return (
    <div className="flex h-full flex-col">
      <header className="sticky top-0 z-10 border-b border-ink/10 bg-paper/85 px-3 py-3 backdrop-blur-md sm:px-5">
        <div className={cn("flex flex-col gap-3", pageWidthClass)}>
          <AppTopBar
            nav={nav}
            onSignOut={onSignOut}
            actions={
              <>
                {/* Below `lg` the menu holds this link, under Discover. */}
                <a
                  href={pathForView("taste")}
                  onClick={(e) => {
                    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
                    e.preventDefault();
                    nav.onNavigate("taste");
                  }}
                  className="hidden items-center gap-1.5 rounded-md px-2 py-1 text-sm font-medium text-ink/70 hover:bg-ink/5 hover:text-ink lg:inline-flex"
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
                    <Sparkles className="h-4 w-4" />
                  )}
                  Refresh
                </Button>
              </>
            }
          />

          <div ref={searchWrapRef} className="relative">
            <div className="relative">
              <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-ink/70" />
              <Input
                value={searchQ}
                onChange={(e) => {
                  setSearchQ(e.target.value);
                  if (panel === "shelves") setSearchOpen(true);
                }}
                onFocus={() => {
                  if (panel === "shelves" && suggestions.length > 0) setSearchOpen(true);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    void runResultsSearch(searchQ);
                  }
                  if (e.key === "Escape") setSearchOpen(false);
                }}
                placeholder="Search Book Stores... (Enter for results)"
                className={cn("h-11 pl-9", searchBusy || resultsBusy ? "pr-10" : null)}
                role="combobox"
                aria-label="Search store catalogs"
                aria-autocomplete="list"
                aria-controls="discover-search-suggestions"
                aria-expanded={searchOpen}
                aria-busy={searchBusy || resultsBusy}
              />
              {searchBusy || resultsBusy ? (
                <Loader2
                  className="pointer-events-none absolute right-3 top-1/2 h-4 w-4 -translate-y-1/2 animate-spin text-teal-text"
                  aria-hidden
                />
              ) : null}
            </div>
            {panel === "shelves" &&
            searchOpen &&
            (searchBusy || suggestions.length > 0 || searchQ.trim().length >= 2) ? (
              <ul
                id="discover-search-suggestions"
                className="absolute z-20 mt-1 max-h-80 w-full overflow-auto border border-ink/10 bg-paper shadow-lg"
                role="listbox"
              >
                {searchBusy && suggestions.length === 0 ? (
                  <li
                    className="flex items-center gap-2 px-3 py-3 text-sm text-ink/70"
                    role="status"
                    aria-live="polite"
                  >
                    <Loader2 className="h-4 w-4 shrink-0 animate-spin text-teal-text" aria-hidden />
                    Searching catalogs…
                  </li>
                ) : null}
                {!searchBusy && suggestions.length === 0 && searchQ.trim().length >= 2 ? (
                  <li className="px-3 py-2 text-sm text-ink/70">
                    No quick matches — press Enter for a full results page.
                  </li>
                ) : null}
                {suggestions.map((hit) => {
                  const already = wishlist.some((r) => wishMatchesHit(r, hit));
                  return (
                    <li
                      key={hit.work_key}
                      role="option"
                      className="flex items-center justify-between gap-2 border-b border-ink/5 px-3 py-2 last:border-0"
                    >
                      <button
                        type="button"
                        className="flex min-w-0 flex-1 items-center gap-3 text-left"
                        onClick={() => {
                          setSearchOpen(false);
                          setSelected(catalogTitleFromHit(hit, wishlistUuidForHit(wishlist, hit)));
                        }}
                      >
                        <CoverThumb path={hit.cover_path} />
                        <div className="min-w-0">
                          <p className="truncate text-sm font-medium text-ink">{hit.title}</p>
                          <p className="truncate text-xs text-ink/70">
                            {hit.authors ?? "Unknown author"}
                            {formatSeriesLabel(hit.series, hit.series_index)
                              ? ` · ${formatSeriesLabel(hit.series, hit.series_index)}`
                              : ""}
                            {hit.sources.length
                              ? ` · ${hit.sources.map(storeLabel).join(", ")}`
                              : ""}
                          </p>
                        </div>
                      </button>
                      <Button
                        variant={already ? "secondary" : "ghost"}
                        className="h-8 shrink-0 gap-1 px-2 text-[11px]"
                        disabled={busy || already}
                        onClick={() =>
                          void onWishlistTitle(
                            catalogTitleFromHit(hit, wishlistUuidForHit(wishlist, hit)),
                          )
                        }
                      >
                        <Bookmark className={`h-3.5 w-3.5 ${already ? "fill-current" : ""}`} />
                        {already ? "Wishlisted" : "Wishlist"}
                      </Button>
                    </li>
                  );
                })}
                {searchQ.trim().length >= 2 ? (
                  <li className="border-t border-ink/10 px-3 py-2">
                    <button
                      type="button"
                      className="w-full text-left text-sm font-medium text-teal-text hover:underline"
                      onClick={() => void runResultsSearch(searchQ)}
                    >
                      See all results for “{searchQ.trim()}”
                    </button>
                  </li>
                ) : null}
              </ul>
            ) : null}
          </div>

          {panel === "results" ? (
            <div className="flex flex-col gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="ghost"
                  className="h-9 w-fit shrink-0 px-2"
                  onClick={() => {
                    setPanel("shelves");
                    setResults([]);
                    setResultsQ("");
                    setResultsCursor(null);
                    setResultsHasMore(false);
                    setFiltersOpen(false);
                  }}
                >
                  <ArrowLeft className="h-4 w-4" />
                  Shelves
                </Button>
                <select
                  value={sortKey}
                  onChange={(e) => {
                    const next = parseSortKey(e.target.value);
                    const nextDir = defaultSortDirFor(next);
                    setSortKey(next);
                    setSortDir(nextDir);
                    refetchWithFilters({ sort: next, sortDir: nextDir });
                  }}
                  className={selectClassName}
                  aria-label="Sort by"
                >
                  {CATALOG_SORT_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      Sort: {opt.label}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className={cn(
                    "inline-flex h-9 items-center gap-1.5 rounded-md border px-3 text-sm shadow-sm",
                    sortKey === "relevance"
                      ? "cursor-not-allowed border-ink/10 bg-card text-ink/70"
                      : "border-ink/15 bg-card-strong text-ink hover:bg-paper",
                  )}
                  disabled={sortKey === "relevance"}
                  aria-label={sortDir === "asc" ? "Sort ascending" : "Sort descending"}
                  title={
                    sortKey === "relevance"
                      ? "Relevance uses store ranking order"
                      : sortDir === "asc"
                        ? "Ascending — click for descending"
                        : "Descending — click for ascending"
                  }
                  onClick={() => {
                    const next: CatalogSortDir = sortDir === "asc" ? "desc" : "asc";
                    setSortDir(next);
                    refetchWithFilters({ sortDir: next });
                  }}
                >
                  {sortDir === "asc" ? (
                    <ArrowUpAZ className="h-4 w-4" />
                  ) : (
                    <ArrowDownAZ className="h-4 w-4" />
                  )}
                  <span className="hidden sm:inline">
                    {sortDir === "asc" ? "Ascending" : "Descending"}
                  </span>
                </button>
                <select
                  value={filterLanguage}
                  onChange={(e) => {
                    const next = e.target.value;
                    setFilterLanguage(next);
                    refetchWithFilters({ language: next });
                  }}
                  className={selectClassName}
                  aria-label="Language"
                >
                  {catalogLanguageSelectOptions(preferredCatalogLanguage()).map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.value === CATALOG_LANGUAGE_ALL ? opt.label : `Language: ${opt.label}`}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className={cn(
                    "h-9 rounded-md border px-3 text-sm shadow-sm",
                    hideVirtualVoice
                      ? "border-teal/40 bg-teal/10 text-ink"
                      : "border-ink/15 bg-card-strong text-ink/70",
                  )}
                  aria-pressed={hideVirtualVoice}
                  onClick={() => {
                    const next = !hideVirtualVoice;
                    setHideVirtualVoice(next);
                    refetchWithFilters({ hideVirtualVoice: next });
                  }}
                >
                  Hide Virtual Voice
                </button>
                <Button
                  variant="secondary"
                  className="h-9 lg:hidden"
                  aria-expanded={filtersOpen}
                  onClick={() => setFiltersOpen((v) => !v)}
                >
                  <SlidersHorizontal className="h-4 w-4" />
                  Filters
                </Button>
              </div>
              <p className="text-xs text-ink/70">
                Catalog browse across connected stores — shelves stay personalized.
              </p>
            </div>
          ) : null}
        </div>
      </header>

      <div data-discover-scroll className="min-h-0 flex-1 overflow-auto">
        <main className={cn("flex flex-col gap-8 px-4 py-6 sm:px-5", pageWidthClass)}>
          {panel === "results" ? (
            <div className="flex flex-col gap-6 lg:flex-row lg:items-start">
              <div
                className={cn(
                  // Header sits outside this scrollport (~13–15rem); keep the
                  // rail inside the visible area so overflow-y can scroll it.
                  // Keep alerts out of this column so they cannot shrink the
                  // sticky height and clip the bottom of the filter rail.
                  "min-h-0 lg:sticky lg:top-3 lg:block lg:h-[calc(100dvh-15rem)] lg:max-h-[calc(100dvh-15rem)] lg:self-start lg:w-56 xl:w-64",
                  filtersOpen ? "block max-h-[min(70vh,32rem)]" : "hidden lg:block",
                )}
              >
                <DiscoverFilterRail
                  authorOptions={facetOptions.authors}
                  narratorOptions={facetOptions.narrators}
                  seriesOptions={facetOptions.series}
                  genreOptions={facetOptions.genres}
                  sourceOptions={facetOptions.sources}
                  filterAuthors={filterAuthors}
                  filterNarrators={filterNarrators}
                  filterSeries={filterSeries}
                  filterGenres={filterGenres}
                  excludedSources={excludedSources}
                  enabledSourceIds={enabledSourceIds}
                  minRating={minRating}
                  runtimeBucket={runtimeBucket}
                  onAuthorsChange={(vals) => {
                    setFilterAuthors(vals);
                    refetchWithFilters({ authors: vals });
                  }}
                  onNarratorsChange={(vals) => {
                    setFilterNarrators(vals);
                    refetchWithFilters({ narrators: vals });
                  }}
                  onSeriesChange={(vals) => {
                    setFilterSeries(vals);
                    refetchWithFilters({ series: vals });
                  }}
                  onGenresChange={(vals) => {
                    setFilterGenres(vals);
                    refetchWithFilters({ genres: vals });
                  }}
                  onExcludedSourcesChange={(vals) => {
                    setExcludedSources(vals);
                    refetchWithFilters({ excludeSources: vals });
                  }}
                  onMinRatingChange={(val) => {
                    setMinRating(val);
                    refetchWithFilters({ minRating: val });
                  }}
                  onRuntimeBucketChange={(val) => {
                    setRuntimeBucket(val);
                    refetchWithFilters({ runtimeBucket: val });
                  }}
                />
              </div>

              <div className="min-w-0 flex-1 space-y-4">
                {error ? (
                  <p
                    className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
                    role="alert"
                  >
                    {error}
                  </p>
                ) : null}
                <div className="space-y-1">
                  <h1 className="font-display text-2xl font-semibold tracking-tight text-ink">
                    Results for “{resultsQ}”
                  </h1>
                  <p className="flex items-center gap-2 text-sm text-ink/70">
                    {resultsBusy ? (
                      <>
                        <WaveformThrobber size="sm" className="shrink-0" />
                        <span>Searching storefront catalogs…</span>
                      </>
                    ) : (
                      <span>
                        {`${resultTitles.length} title${resultTitles.length === 1 ? "" : "s"} · click for details`}
                        {resultsHasMore ? " · scroll for more" : ""}
                      </span>
                    )}
                  </p>
                </div>

                {resultsBusy && resultTitles.length === 0 ? (
                  <div
                    className="flex flex-col items-center justify-center gap-4 border border-dashed border-ink/15 bg-card px-4 py-16 text-center"
                    role="status"
                    aria-live="polite"
                    aria-busy="true"
                  >
                    <WaveformThrobber size="lg" />
                    <div className="space-y-1">
                      <p className="text-sm font-medium text-ink/70">Searching storefronts</p>
                      <p className="text-xs text-ink/70">
                        Querying enabled book stores — usually a few seconds
                      </p>
                    </div>
                  </div>
                ) : resultTitles.length === 0 ? (
                  <p className="text-sm text-ink/70">No catalog matches for this view.</p>
                ) : (
                  <>
                    <ul className="divide-y divide-ink/10 border border-ink/10 bg-card">
                      {resultTitles.map((title) => (
                        <ResultRow
                          key={title.work_key}
                          title={title}
                          busy={busy}
                          onOpen={() => setSelected(title)}
                          onWishlist={() => void onWishlistTitle(title)}
                        />
                      ))}
                    </ul>
                    {resultsHasMore ? (
                      <div
                        ref={resultsSentinelRef}
                        className="flex items-center justify-center gap-2 py-4 text-sm text-ink/70"
                      >
                        {resultsLoadingMore ? (
                          <>
                            <Loader2 className="h-4 w-4 animate-spin text-teal-text" aria-hidden />
                            <span>Loading more…</span>
                          </>
                        ) : (
                          <span>Scroll for more results</span>
                        )}
                      </div>
                    ) : null}
                  </>
                )}
              </div>
            </div>
          ) : (
            <>
              {error ? (
                <p
                  className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
                  role="alert"
                >
                  {error}
                </p>
              ) : null}
              <div className="space-y-1">
                <h1 className="font-display text-2xl font-semibold tracking-tight text-ink">
                  Discover
                </h1>
                <p className="text-sm text-ink/70">
                  Personalized shelves from your library, listening, and storefront catalogs.
                </p>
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
              </div>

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
                  onOpen={(title) => setSelected(title)}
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
                      onOpen={(title) => setSelected(title)}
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
          onClose={() => setSelected(null)}
          onWishlist={(t) => void onWishlistTitle(t)}
          onRemoveWishlist={(t) => void onRemoveWishlist(t)}
          library={library}
          onMetaSearch={(kind: TitleMetaSearchKind, value: string) => {
            setSelected(null);
            const composed = discoverSearchFromMeta(kind, value);
            void runResultsSearch(composed.q, composed);
          }}
        />
      ) : null}
    </div>
  );
}

const RESULT_GENRE_CAP_MOBILE = 1;
const RESULT_GENRE_CAP = 3;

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
 * "In your library" / "Another edition in your library" on a search row
 * for a title the library already holds. Renders nothing otherwise.
 */
function InLibrary({
  copy,
  languages,
  className,
}: {
  copy: LibraryCopy | null | undefined;
  languages?: string[];
  className?: string;
}) {
  const label = inLibraryLabel(copy, languages);
  if (!label) return null;
  return (
    <p className={cn("flex items-center gap-1 font-medium text-teal-text", className)}>
      <Check className="h-3.5 w-3.5 shrink-0" aria-hidden />
      <span className="line-clamp-1">{label}</span>
    </p>
  );
}

function ResultRow({
  title,
  busy,
  onOpen,
  onWishlist,
}: {
  title: CatalogTitle;
  busy: boolean;
  onOpen: () => void;
  onWishlist: () => void;
}) {
  const wishlisted = Boolean(title.wishlist_uuid);
  const authors = title.authors?.trim() || "Unknown author";
  const secondaryFacts = [
    title.narrators ? `narr. ${title.narrators}` : null,
    formatSeriesLabel(title.series, title.series_index),
    title.length_minutes ? formatDuration(title.length_minutes) : null,
    title.publisher,
  ].filter(Boolean) as string[];
  const genres = splitGenres(title.genres);
  const shownGenres = genres.slice(0, RESULT_GENRE_CAP);
  const extraGenres = genres.length - shownGenres.length;
  const sources = title.sources.length
    ? title.sources
    : (title.store_editions ?? []).map((e) => e.source);
  const uniqueSources = [...new Set(sources.map((s) => s.trim()).filter(Boolean))];

  return (
    <li className="grid grid-cols-[56px_1fr_auto] items-start gap-3 px-3 py-2.5 transition-colors hover:bg-card-strong/50 sm:grid-cols-[64px_1fr_auto] sm:gap-4 sm:px-4">
      <button
        type="button"
        className="overflow-hidden rounded-sm"
        onClick={onOpen}
        aria-label={`Open details for ${title.title}`}
      >
        <CoverThumb path={title.cover_path} className="h-14 w-14 sm:h-16 sm:w-16" />
      </button>
      <button type="button" className="min-w-0 text-left" onClick={onOpen}>
        <h2 className="line-clamp-2 font-display text-base font-semibold leading-tight text-ink hover:underline sm:line-clamp-1 sm:text-lg">
          {title.title}
        </h2>
        <p className="mt-0.5 line-clamp-2 text-xs text-ink/70 sm:line-clamp-1 sm:text-sm">
          {authors}
        </p>
        {secondaryFacts.length > 0 ? (
          <p className="mt-0.5 line-clamp-2 text-xs leading-snug text-ink/70 sm:line-clamp-1 sm:text-sm">
            {secondaryFacts.join(" · ")}
          </p>
        ) : null}
        <InLibrary
          copy={title.in_library}
          languages={title.library_languages}
          className="mt-0.5 text-xs"
        />
        <AvailableThrough through={title.available_through} className="mt-0.5 text-xs" />
        {uniqueSources.length > 0 || shownGenres.length > 0 ? (
          <div className="mt-1.5 flex items-center gap-1.5 overflow-hidden">
            {uniqueSources.map((source) => (
              <StoreLogo key={source} source={source} className="h-4 w-4 shrink-0" />
            ))}
            {shownGenres.map((genre, i) => (
              <span
                key={genre}
                className={cn(
                  "inline-flex max-w-[9rem] shrink-0 items-center truncate rounded-md bg-ink/8 px-2 py-0.5 text-[11px] font-medium normal-case tracking-normal text-ink/75 sm:max-w-none sm:text-xs",
                  i >= RESULT_GENRE_CAP_MOBILE && "hidden sm:inline-flex",
                )}
              >
                {genre}
              </span>
            ))}
            {extraGenres > 0 ? (
              <span className="hidden shrink-0 text-[11px] font-medium text-ink/70 sm:inline">
                +{extraGenres}
              </span>
            ) : null}
          </div>
        ) : null}
      </button>
      <Button
        variant={wishlisted ? "secondary" : "ghost"}
        className="h-9 shrink-0 gap-1 px-2 text-[11px]"
        disabled={busy || wishlisted}
        onClick={onWishlist}
        aria-label={wishlisted ? "Wishlisted" : "Add to wishlist"}
      >
        <Bookmark className={`h-3.5 w-3.5 ${wishlisted ? "fill-current" : ""}`} />
        <span className="hidden sm:inline">{wishlisted ? "Wishlisted" : "Wishlist"}</span>
      </Button>
    </li>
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
    // Measured against Discover's own scroll area, which would otherwise
    // clip the shelf before the margin applies.
    const root = el.closest<HTMLElement>("[data-discover-scroll]");
    let obs: IntersectionObserver | null = null;
    const watch = () => {
      obs?.disconnect();
      // Half a screen below the fold: the next shelf down is priced before
      // the viewer reaches it. In pixels, because a percentage margin is
      // taken from the root's width, not its height.
      const half = Math.round((root?.clientHeight || window.innerHeight) / 2);
      const next = new IntersectionObserver(
        (entries) => {
          if (entries.some((e) => e.isIntersecting)) {
            setActive(true);
            next.disconnect();
          }
        },
        { root, rootMargin: `${half}px 0px` },
      );
      next.observe(el);
      obs = next;
    };
    watch();
    // Re-measured when the scroll area changes height, which can happen
    // without a window resize (the header wrapping, for one).
    let lastHeight = root?.clientHeight;
    const resized =
      root && typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => {
            if (root.clientHeight === lastHeight) return;
            lastHeight = root.clientHeight;
            watch();
          })
        : null;
    if (resized && root) resized.observe(root);
    else window.addEventListener("resize", watch);
    return () => {
      resized?.disconnect();
      window.removeEventListener("resize", watch);
      obs?.disconnect();
    };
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
  const [, setHints] = useState<PurchaseHint[]>(rec.purchase_hints);
  const [best, setBest] = useState<PurchaseHint | null>(rec.purchase_hints[0] ?? null);
  // A card already near the screen looks its prices up as it mounts.
  const [pricing, setPricing] = useState<"idle" | "loading" | "done">(active ? "loading" : "idle");
  // Bumped to ask again when the server answered before every store did;
  // a new `rec` starts again from zero.
  const [retryState, setRetryState] = useState({ rec, n: 0 });
  const pricingAttempt = retryState.rec === rec ? retryState.n : 0;

  // A new recommendation or wishlist entry starts the card again, and each
  // price lookup the effect below makes shows as loading; both while
  // rendering, so the last card is never painted under the new one.
  const recChanged = useKeyChanged(rec);
  const wishChanged = useKeyChanged(wishlistUuid);
  const activeChanged = useKeyChanged(active);
  const attemptChanged = useKeyChanged(pricingAttempt);
  if (recChanged || wishChanged) setTitle(catalogTitleFromRec(rec, wishlistUuid));
  if (active && (recChanged || wishChanged || activeChanged || attemptChanged)) {
    if (pricingAttempt === 0) {
      setHints(rec.purchase_hints);
      setBest(rec.purchase_hints[0] ?? null);
    }
    setPricing("loading");
  }

  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    let retry: ReturnType<typeof setTimeout> | null = null;
    void (async () => {
      try {
        const [res, meta] = await Promise.all([
          fetchPurchaseHints({
            title: rec.title,
            authors: rec.authors,
            asin: rec.asin,
            isbn: rec.isbn,
            candidate_source: rec.candidate_source,
            candidate_product_id: rec.candidate_product_id,
            store_editions: rec.store_editions,
          }),
          titleNeedsShelfMeta(catalogTitleFromRec(rec, wishlistUuid))
            ? fetchTitleMeta({
                title: rec.title,
                authors: rec.authors,
                asin: rec.asin,
                isbn: rec.isbn,
                narrators: rec.narrators,
                length_minutes: rec.length_minutes,
                store_editions: rec.store_editions,
              })
            : Promise.resolve(null),
        ]);
        if (cancelled) return;
        if (res.incomplete && pricingAttempt < PRICING_RETRIES) {
          retry = setTimeout(() => setRetryState({ rec, n: pricingAttempt + 1 }), PRICING_RETRY_MS);
        }
        // An unfinished answer never replaces prices or links the card
        // already has: it keeps them when they are priced or when the answer
        // brings nothing in their place.
        const priced = (hints: PurchaseHint[]) => hints.some((h) => h.price_cents != null);
        const keep = <T,>(prev: T, next: T, prevWins: boolean) =>
          res.incomplete && prevWins ? prev : next;
        const keepHints = (prev: PurchaseHint[]) =>
          keep(prev, res.hints, priced(prev) || res.hints.length === 0);
        setHints(keepHints);
        setBest((prev) => keep(prev, res.best, prev?.price_cents != null || res.best == null));
        setTitle((prev) => {
          const next = { ...prev, purchase_hints: keepHints(prev.purchase_hints ?? []) };
          return meta ? applyTitleMeta(next, meta) : next;
        });
      } catch {
        // Keep seed links / sparse catalog fields from the feed.
      } finally {
        if (!cancelled) setPricing("done");
      }
    })();
    return () => {
      cancelled = true;
      if (retry) clearTimeout(retry);
    };
  }, [active, rec, wishlistUuid, pricingAttempt]);

  const blurb = descriptionPlainText(title.description);
  const seriesLabel = formatSeriesLabel(title.series, title.series_index);
  const bestPrice = best ? formatShelfBestPrice(best) : null;

  return (
    <article className="w-40 shrink-0 snap-start rounded-lg bg-card-mid p-2.5 shadow-sm ring-1 ring-ink/5 sm:w-44">
      <button type="button" className="w-full text-left" onClick={() => onOpen(title)}>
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

      {best || pricing === "loading" ? (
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
                {bestPrice ?? (pricing === "loading" ? "…" : "Open")}
              </span>
            </a>
          ) : (
            <p className="inline-flex max-w-full items-center gap-1.5 text-[12px] font-semibold text-ink/70">
              {best ? <StoreLogo source={best.source} className="h-4 w-4" /> : null}
              <span className="tabular-nums">
                {bestPrice ?? (pricing === "loading" ? "…" : "")}
              </span>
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
