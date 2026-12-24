import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { ChevronLeft } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { ContinueListening } from "@/components/ContinueListening";
import { EntityBrowseGrid } from "@/components/EntityBrowseGrid";
import { LibraryTagsEditor } from "@/components/LibraryTagsEditor";
import { TitleDetailModal, type TitleMetaSearchKind } from "@/components/TitleDetailModal";
import { ConvertBookPanel } from "@/components/ConvertBookPanel";
import { RealignChaptersPanel } from "@/components/RealignChaptersPanel";
import { titleDetailFromWork } from "@/lib/titleDetail";
import { PlayNextButton } from "@/components/PlayNextButton";
import { SimilarWorks } from "@/components/SimilarWorks";
import { LibraryFilters, FiltersScreen } from "@/components/LibraryFilters";
import { useCoverWidth, useLibraryLayoutState } from "@/components/libraryLayoutState";
import { LibraryShelf } from "@/components/LibraryShelf";
import { LibraryHeading, LibraryToolbar } from "@/components/LibraryToolbar";
import { WorkListHeading, WorkRow } from "@/components/WorkRow";
import { WorkTile } from "@/components/WorkTile";
import { JobsStrip } from "@/components/JobsStrip";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { ElsewhereNote, RemoteWorkRow, RemoteWorkTile } from "@/components/OtherLibraryRows";
import { Button } from "@/components/ui/button";
import {
  ApiError,
  acquirableEditions,
  fetchEventDeliveries,
  fetchJobs,
  fetchMeaningStatus,
  fetchStatus,
  fetchWork,
  fetchWorks,
  signOut,
  storedEditions,
  triggerAcquire,
  triggerScan,
  type AuthRole,
  type EventDeliveryInfo,
  type JobInfo,
  type MeaningStatus,
  type LibraryLayout,
  type ListeningStage,
  type StatusResponse,
  type WorkDetail,
  type WorkSearchMode,
  type WorkSort,
  type WorkSummary,
  type WorksFilters,
} from "@/lib/api";
import {
  filterCount,
  isPersonalFilter,
  metaSearchQuery,
  readWorks,
  keepUnchanged,
  patchWorks,
  filtersFit,
  withFilter,
  withoutPersonal,
} from "@/lib/libraryWorks";
import {
  canChangeBranchSharing,
  fetchWindowBooks,
  windowLibraries,
  type WindowBooks,
  type WindowEntryView,
} from "@/lib/join";
import {
  comparePageEnds,
  mergeLibraryList,
  showsStandaloneLinkedBooks,
  type LibraryPlace,
} from "@/lib/libraryMerge";
import { readLibraryAddress, writeLibraryAddress, type BrowseMode } from "@/lib/libraryAddress";
import { useWindowBooks } from "@/lib/useWindowBooks";
import { canListenAs } from "@/lib/desktop";
import { useLiveRefresh } from "@/lib/live";
import { CoversNearScreen, watchNearScreen } from "@/lib/nearScreen";
import { playableEdition } from "@/lib/playTarget";
import { playWork, usePlayerState } from "@/lib/webPlayer";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { workStatus } from "@/lib/workStatus";
import { useMedia } from "@/lib/useMedia";

const PAGE_SIZE = 40;

/** What a title load does; see `loadWorks` in {@link LibraryPage}. */
type LoadKind = "replace" | "reread" | "reload" | "append";

/** No filters, one object so a load does not see a change in it. */
const NO_FILTERS: WorksFilters = {};

/** No values of a filter. */
const NO_VALUES: readonly string[] = [];

/** Books that are here and not started: the shelf of what to listen to next. */
const NOT_STARTED: WorksFilters = {
  status: ["acquired"],
  media_kind: ["audio"],
  progress: ["not_started"],
};

/** Books a store has that nobody downloaded yet. */
const WAITING: WorksFilters = { status: ["not_acquired"] };

/** The quick progress choices; any other set of values is none of them. */
const QUICK_STAGES: readonly ListeningStage[] = ["listening", "not_started", "finished"];

/** What the Library shows its titles as now; see `layout` in {@link LibraryPage}. */
type ShownAs = LibraryLayout | null;

/**
 * Library view — the library's works, searchable and filterable, with
 * acquire actions. Each book or podcast is one row however many editions
 * and accounts hold it. For the operator or an Owner, the books of every
 * library this server is a branch of or holds a library card for are in
 * the same list: a book this library has too gets an "Also in" line, and
 * one only they hold gets a row of its own in the list's order.
 *
 * The titles show as the viewer likes: shelves by theme over all of them,
 * covers, or a list. A search or a filter always answers with one list, so
 * the shelves step aside for it.
 *
 * @param props - Logout, acquire permission, nav, optional role, and
 *   whether a patron elevated to the operator.
 */
export function LibraryPage({
  onLogout,
  canAcquire,
  nav,
  role,
  elevated = false,
}: {
  onLogout: () => void;
  canAcquire: boolean;
  nav: AppNavProps;
  role?: AuthRole;
  /** Whether the caller is a patron elevated to the operator. */
  elevated?: boolean;
}) {
  // What the address asked for when the page opened.
  const [opened] = useState(() => readLibraryAddress(window.location.search));
  const [works, setWorks] = useState<WorkSummary[]>([]);
  // False until the first load answers, so the list shows that it is
  // loading rather than "no books".
  const [loaded, setLoaded] = useState(false);
  // Cursor of the page after those shown; null once the last is shown.
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [status, setStatus] = useState<StatusResponse | null>(null);
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const [deliveries, setDeliveries] = useState<EventDeliveryInfo[]>([]);
  const [q, setQ] = useState(opened.q);
  const [debouncedQ, setDebouncedQ] = useState(opened.q.trim());
  // Whether the search reads the words of `q` or what it means; the
  // choice is offered once the library has an embedding model.
  const [searchMode, setSearchMode] = useState<WorkSearchMode>(opened.searchMode);
  const [meaning, setMeaning] = useState<MeaningStatus | null>(null);
  const byMeaning = searchMode === "meaning" && meaning?.search === "ready";
  // The operator is no library user, so it has nothing to play as. In the
  // desktop window a patron who elevated keeps listening as themselves.
  const canListen = canListenAs(role, elevated);
  const [picked, setFilters] = useState<WorksFilters>(opened.filters);
  // A shared address can name tags or progress that the viewer has none of.
  const filters = useMemo(
    () => (canListen ? picked : withoutPersonal(picked)),
    [canListen, picked],
  );
  const [filtersOpen, setFiltersOpen] = useState(false);
  const wide = useMedia("(min-width: 64rem)");
  const { layout, choose: chooseLayout, saveFailed: layoutUnsaved } = useLibraryLayoutState();
  const [coverPx, setCoverPx] = useCoverWidth();
  // Set by See all on Recently added: every title, in the shelf's order.
  const [everything, setEverything] = useState(opened.everything);
  // How many works pass the filters; null while the server has not said.
  const [total, setTotal] = useState<number | null>(null);
  const [browse, setBrowse] = useState<BrowseMode>(opened.browse);
  const [sortKey, setSortKey] = useState<WorkSort>(opened.sort);
  // Bumped by Refresh to read the filters' values again.
  const [facetReads, setFacetReads] = useState(0);
  const [selected, setSelected] = useState<WorkSummary | null>(null);
  // The detail read for an opened work, with the id it was read for.
  const [loadedDetail, setLoadedDetail] = useState<WorkDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  // One load runs at a time; a request made meanwhile waits in
  // `pendingRef` and runs when it finishes (see `loadWorks`).
  const loadingRef = useRef(false);
  const pendingRef = useRef<Exclude<LoadKind, "append"> | null>(null);
  // Bumped by every load that replaces the list, so an answer for a
  // previous search or filter never lands on top of it.
  const generationRef = useRef(0);
  // Works shown and the cursor after them, kept in step with every write
  // so the next load reads from the right place before React re-renders.
  const worksRef = useRef<WorkSummary[]>(works);
  const worksQuery = useRef("");
  const revisionRef = useRef<string | undefined>(undefined);
  const livePageRevisionRef = useRef<string | undefined>(undefined);
  const cursorRef = useRef<string | null>(null);
  const loadWorksRef = useRef<(kind: LoadKind) => Promise<void>>(async () => {});
  // Bumped after each successful load so the scroll sentinel checks again
  // whether it is still in view (the list may not have grown).
  const [sentinelCheck, setSentinelCheck] = useState(0);
  // Books of the libraries this server is a branch of or holds a card for.
  const [place, setPlace] = useState<LibraryPlace>(opened.place);
  // The address follows without history entries, so Back leaves the Library.
  useEffect(() => {
    const { pathname, search, hash } = window.location;
    const next = writeLibraryAddress(search, {
      browse,
      q: debouncedQ,
      searchMode,
      filters,
      place,
      sort: sortKey,
      everything,
    });
    if (next !== search) {
      window.history.replaceState(window.history.state, "", `${pathname}${next}${hash}`);
    }
  }, [browse, debouncedQ, searchMode, filters, place, sortKey, everything]);
  const [visibleIds, setVisibleIds] = useState("");
  const media = filters.media_kind ?? NO_VALUES;
  const narrowed = filterCount(filters) > media.length;
  const standalone = showsStandaloneLinkedBooks({ place, media, narrowed });
  // A local search hit may have a linked edition with a different title.
  // Check candidate ids before hiding rows the visibility observer cannot see.
  const filterByAttachment =
    place !== "all" && place !== "this" && (!standalone || Boolean(debouncedQ));
  const otherLibraries = useWindowBooks(
    role,
    standalone ? place : "this",
    debouncedQ ? "title" : sortKey,
    standalone && debouncedQ ? debouncedQ : undefined,
    filterByAttachment ? "" : visibleIds,
  );
  const view = otherLibraries.view;
  const attachmentLinks =
    filterByAttachment && view && (view.libraries.length > 0 || view.cards.length > 0)
      ? view.libraries
      : null;
  const cards = view?.cards;
  // Keep the loaded list on screen while the same links refresh. Changes
  // to a branch, card, or viewer invalidate previously visible attachments.
  const attachmentScope = useMemo(
    () => (attachmentLinks ? JSON.stringify([role, elevated, attachmentLinks, cards]) : null),
    [role, elevated, attachmentLinks, cards],
  );
  const [pageAttachments, setPageAttachments] = useState<{
    links: WindowBooks["libraries"];
    scope: string | null;
    works: WorkSummary[];
    entries: WindowEntryView[];
  } | null>(null);
  const attachmentCache = useRef<typeof pageAttachments>(null);
  const [attachmentFailure, setAttachmentFailure] = useState<{
    links: WindowBooks["libraries"];
    scope: string | null;
    message: string;
    denied: boolean;
  } | null>(null);
  const failure =
    attachmentFailure?.links === attachmentLinks && attachmentFailure.scope === attachmentScope
      ? attachmentFailure
      : null;
  const denied = failure?.denied === true;
  const [attachmentAttempt, setAttachmentAttempt] = useState(0);
  const retryPageAttachments = useCallback(() => setAttachmentAttempt((n) => n + 1), []);
  useEffect(() => {
    if (!failure || failure.denied) return;
    const timer = window.setTimeout(retryPageAttachments, 60_000);
    return () => window.clearTimeout(timer);
  }, [failure, retryPageAttachments]);
  // Finish checking local candidates before the sentinel advances or
  // standalone search results are shown after them in relevance order.
  const attachmentsReady =
    !attachmentLinks ||
    (pageAttachments?.links === attachmentLinks &&
      pageAttachments.scope === attachmentScope &&
      pageAttachments.works === works);
  // The list whose linked matches are known, when they decide what shows.
  const checkedWorks = attachmentLinks ? pageAttachments?.works : undefined;
  useEffect(() => {
    let current = true;
    const refreshAttachments = async () => {
      if (denied) return;
      setAttachmentFailure(null);
      if (!attachmentLinks) {
        attachmentCache.current = null;
        setPageAttachments(null);
        return;
      }
      const before = attachmentCache.current;
      const known = new Set(
        before?.links === attachmentLinks && before.scope === attachmentScope ? before.works : [],
      );
      const missing = works.filter((work) => !known.has(work));
      const confirmed = works.filter((work) => known.has(work));
      const retained = new Set(confirmed.map((work) => work.id));
      const entries = (before?.entries ?? []).filter(
        (entry) => entry.work_id && retained.has(entry.work_id),
      );
      try {
        for (let i = 0; i < missing.length; i += PAGE_SIZE) {
          const batch = missing.slice(i, i + PAGE_SIZE);
          const workIds = batch.map((work) => work.id).join(",");
          const page = await fetchWindowBooks({ workIds });
          if (!current) return;
          entries.push(...page.books);
          confirmed.push(...batch);
        }
        const snapshot = { links: attachmentLinks, scope: attachmentScope, works, entries };
        attachmentCache.current = snapshot;
        setPageAttachments(snapshot);
      } catch (err) {
        if (!current) return;
        const forbidden = err instanceof ApiError && (err.status === 401 || err.status === 403);
        if (forbidden) {
          attachmentCache.current = null;
          setPageAttachments(null);
        } else {
          // Resume from the failing batch. Keep the displayed snapshot for
          // this scope while the remaining attachments retry.
          attachmentCache.current = {
            links: attachmentLinks,
            scope: attachmentScope,
            works: confirmed,
            entries,
          };
        }
        setAttachmentFailure({
          links: attachmentLinks,
          scope: attachmentScope,
          denied: forbidden,
          message: err instanceof Error ? err.message : "Failed to load linked books",
        });
      }
    };
    // Coalesce a discarded render before starting its requests.
    queueMicrotask(() => {
      if (current) void refreshAttachments();
    });
    return () => {
      current = false;
    };
  }, [attachmentLinks, attachmentScope, works, attachmentAttempt, denied]);
  const rowsRef = useRef<HTMLDivElement | null>(null);
  const appendLinked = otherLibraries.append;
  const moreLinked = standalone && otherLibraries.more;
  const lastWork = works.at(-1);
  const pageOrder = debouncedQ
    ? -1
    : lastWork && otherLibraries.through
      ? comparePageEnds(sortKey, lastWork, otherLibraries.through)
      : 0;

  useEffect(() => {
    // A search by meaning runs the model once per query, so it waits for
    // a longer pause in typing.
    const t = window.setTimeout(() => setDebouncedQ(q.trim()), byMeaning ? 600 : 250);
    return () => window.clearTimeout(t);
  }, [q, byMeaning]);

  // Whether the library can be searched by meaning. A daemon that cannot
  // say (an older one, or a failed read) offers the search by words only.
  // Read again on Refresh and whenever the library changes, so the switch
  // turns on when the library's embedding ends.
  const refreshMeaning = useCallback(async () => {
    try {
      setMeaning(await fetchMeaningStatus());
    } catch {
      setMeaning(null);
    }
  }, []);

  // The end of the embedding changes nothing in the library, so while it
  // runs the state is asked for again every few seconds.
  const preparing = meaning?.search === "embedding" || meaning?.similar === "embedding";
  useEffect(() => {
    if (!preparing) return;
    const t = window.setTimeout(() => void refreshMeaning(), 15_000);
    return () => window.clearTimeout(t);
  }, [preparing, meaning, refreshMeaning]);

  const clearWorks = useCallback(() => {
    const none: WorkSummary[] = [];
    worksRef.current = none;
    revisionRef.current = undefined;
    livePageRevisionRef.current = undefined;
    cursorRef.current = null;
    setWorks(none);
    setTotal(null);
    setNextCursor(null);
  }, []);

  /**
   * Loads works for the current search, filters and order.
   *
   * `replace` reads the first page (a new search or filter, or an explicit
   * refresh) and supersedes a load in flight. `reload` re-reads the works
   * conditionally and keeps the loaded list at an unchanged revision. A
   * changed revision starts at a new first page in the current order. Search
   * and personal facets reread their loaded range since they have no revision.
   * `reread` reads the loaded range whatever its revision, for what rows say
   * of the caller alone.
   * `append` reads the next page and is dropped while another load runs
   * (the sentinel asks again afterwards).
   */
  const loadWorks = useCallback(
    async (kind: LoadKind) => {
      if (kind === "replace" && worksQuery.current !== debouncedQ) {
        // A linked search may finish before the local one. Never recheck
        // the previous search's candidates against the new linked view.
        worksQuery.current = debouncedQ;
        clearWorks();
        setLoaded(false);
      }
      if (loadingRef.current) {
        if (kind === "replace") {
          ++generationRef.current;
          pendingRef.current = "replace";
        } else if (kind === "reread" && pendingRef.current !== "replace") {
          pendingRef.current = "reread";
        } else if (kind === "reload" && pendingRef.current === null) {
          pendingRef.current = "reload";
        }
        return;
      }
      if (kind === "append" && cursorRef.current === null) return;
      loadingRef.current = true;
      const generation = kind === "append" ? generationRef.current : ++generationRef.current;
      // A changed order or expired revision starts a new bounded page. An
      // unchanged reply retains every loaded row and the current cursor.
      const unversionedQuery = Boolean(debouncedQ) || isPersonalFilter(filters);
      const wanted =
        kind === "reread" || (kind === "reload" && unversionedQuery)
          ? Math.max(PAGE_SIZE, worksRef.current.length)
          : PAGE_SIZE;
      if (kind === "append") setLoadingMore(true);
      let succeeded = false;
      try {
        const read = await readWorks(
          fetchWorks,
          {
            since: kind === "reload" ? (revisionRef.current ?? "") : "",
            q: debouncedQ || undefined,
            search: byMeaning ? "meaning" : undefined,
            sort: sortKey,
            filters,
          },
          wanted,
          kind === "append" && cursorRef.current !== null
            ? {
                cursor: cursorRef.current,
                revision: revisionRef.current,
                livePageRevision: livePageRevisionRef.current,
              }
            : undefined,
          () => generation === generationRef.current,
          clearWorks,
          unversionedQuery ? undefined : PAGE_SIZE,
        );
        if (generation !== generationRef.current) return;
        if (read.unchanged) {
          succeeded = true;
          setError(null);
          return;
        }
        if (read.delta) {
          const patched = patchWorks(worksRef.current, read.works);
          if (patched) {
            succeeded = true;
            worksRef.current = patched;
            setWorks(patched);
            if (read.total !== undefined) setTotal(read.total);
            revisionRef.current = read.revision;
            setError(null);
          } else {
            pendingRef.current = "replace";
          }
          return;
        }
        if (kind === "append" && !read.replaced) {
          worksRef.current = [...worksRef.current, ...read.works];
        } else {
          worksRef.current =
            kind === "reread" ? keepUnchanged(worksRef.current, read.works) : read.works;
          setTotal(read.total ?? null);
        }
        revisionRef.current = read.revision;
        livePageRevisionRef.current = read.livePageRevision;
        setWorks(worksRef.current);
        cursorRef.current = read.next;
        setNextCursor(read.next);
        setLoaded(true);
        setError(null);
        succeeded = true;
      } catch (err) {
        if (generation !== generationRef.current) return;
        if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
          clearWorks();
        }
        setError(err instanceof Error ? err.message : "Failed to load library");
        setLoaded(true);
      } finally {
        loadingRef.current = false;
        setLoadingMore(false);
        const next = pendingRef.current;
        pendingRef.current = null;
        if (next) {
          // The latest search and filter (a replace may have been asked
          // for by a newer render).
          void loadWorksRef.current(next);
        } else if (succeeded) {
          // Not after a failure, which would retry in a loop.
          setSentinelCheck((n) => n + 1);
        }
      }
    },
    [debouncedQ, byMeaning, sortKey, filters, clearWorks],
  );
  // Declared before the effects that load, so a queued load runs the
  // version for the current search and filter.
  useEffect(() => {
    loadWorksRef.current = loadWorks;
  }, [loadWorks]);

  const reloadWorks = useCallback(async () => {
    await Promise.all([loadWorks("reload"), refreshMeaning()]);
  }, [loadWorks, refreshMeaning]);

  const refreshMeta = useCallback(async () => {
    if (!canAcquire) return;
    try {
      const [statusRes, jobsRes, deliveriesRes] = await Promise.all([
        fetchStatus(),
        fetchJobs(),
        fetchEventDeliveries(),
      ]);
      setStatus(statusRes);
      setJobs(jobsRes);
      setDeliveries(deliveriesRes);
    } catch {
      // operator-only endpoints; ignore for portal
    }
  }, [canAcquire]);

  // Bumped by the header's Refresh so a series, author or narrator list
  // reads its first page again.
  const [gridReloads, setGridReloads] = useState(0);

  const refresh = useCallback(async () => {
    setFacetReads((n) => n + 1);
    await Promise.all([loadWorks("replace"), refreshMeta(), refreshMeaning()]);
  }, [loadWorks, refreshMeta, refreshMeaning]);

  useEffect(() => {
    let current = true;
    queueMicrotask(() => {
      if (current) void refresh();
    });
    return () => {
      current = false;
    };
  }, [refresh]);

  // Job and delivery strips follow the live socket; while it is down they
  // poll as before. While it is up a slow poll still runs, so a refresh
  // that failed once (it keeps the last snapshot) is retried even when no
  // watched topic changes again.
  useLiveRefresh(["jobs", "deliveries", "library"], refreshMeta, {
    pollMs: 4000,
    openPollMs: 30_000,
    enabled: canAcquire,
  });
  // An idle tab sends its last authorized revision. Reconnection after a
  // missed change or a backend switch starts from the current first page.
  useLiveRefresh(["library"], reloadWorks, { pollMs: 0, openPollMs: 120_000 });

  useEffect(() => {
    const el = sentinelRef.current;
    if (!el || !attachmentsReady) return;
    // A new watch reports whether the sentinel is near right away, so
    // starting one after each load keeps pagination going. It is a screen
    // ahead, so the next rows and their covers load before they are reached.
    return watchNearScreen(el, 1, (near) => {
      if (!near) return;
      // The browser can call this between a load's answer and the render
      // that replaces this watch. The new works' linked matches are not
      // known yet then; the next watch asks again once they are.
      if (checkedWorks && checkedWorks !== worksRef.current) return;
      const moreHere = cursorRef.current !== null;
      if (moreHere && (!moreLinked || pageOrder <= 0)) void loadWorks("append");
      if (moreLinked && (!moreHere || pageOrder > 0)) void appendLinked();
    });
  }, [
    works.length,
    nextCursor,
    loadWorks,
    attachmentsReady,
    checkedWorks,
    sentinelCheck,
    appendLinked,
    moreLinked,
    pageOrder,
    otherLibraries.view?.books.length,
    otherLibraries.refreshGeneration,
    // The title list's sentinel is mounted only in the Titles view.
    browse,
  ]);

  useEffect(() => {
    const container = rowsRef.current;
    if (!container || !canChangeBranchSharing(role)) return;
    // Every row being observed, and the ones of those now in view.
    const observed = new Set<Element>();
    const visible = new Set<Element>();
    const publish = () => {
      const ids = Array.from(visible, (row) => row.getAttribute("data-work-id") ?? "");
      setVisibleIds(ids.filter(Boolean).sort().slice(0, 200).join(","));
    };
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (entry.isIntersecting && container.contains(entry.target)) visible.add(entry.target);
        else visible.delete(entry.target);
      }
      publish();
    });
    const sync = () => {
      container.querySelectorAll("[data-work-id]").forEach((row) => {
        if (observed.has(row)) return;
        observed.add(row);
        observer.observe(row);
      });
      // A removed element stays observed until unobserved, offscreen or not.
      for (const row of observed) {
        if (!container.contains(row)) {
          observed.delete(row);
          visible.delete(row);
          observer.unobserve(row);
        }
      }
      publish();
    };
    sync();
    const changes = new MutationObserver(sync);
    changes.observe(container, { childList: true });
    return () => {
      changes.disconnect();
      observer.disconnect();
    };
    // The rows container is mounted only in the Titles view.
  }, [role, browse]);

  // The open work's detail, read when a row is opened; a detail read for
  // another work is never shown.
  const selectedId = selected?.id ?? null;
  const selectedDetail = loadedDetail?.id === selectedId ? loadedDetail : null;
  useEffect(() => {
    if (selectedId === null) return;
    let cancelled = false;
    void (async () => {
      try {
        const detail = await fetchWork(selectedId);
        if (!cancelled) setLoadedDetail(detail);
      } catch (err) {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : "Failed to load the title");
        setSelected(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedId]);

  const pendingCount = useMemo(
    () => status?.pending ?? works.filter((w) => w.acquire_status === "not_acquired").length,
    [status, works],
  );

  const otherHosts = useMemo(
    () => (otherLibraries.view ? windowLibraries(otherLibraries.view) : []),
    [otherLibraries.view],
  );
  // A place that no longer exists (the library left) shows everything.
  const shownPlace: LibraryPlace =
    otherHosts.length === 0 ||
    (place.startsWith("host:") && !otherHosts.includes(place.slice("host:".length)))
      ? "all"
      : place;
  // Once the inventory shows the selected place is gone, select everything
  // so the request, the selector and the merge use the same place (state
  // adjusted while rendering, before the stale place is committed).
  if (otherLibraries.view != null && shownPlace !== place) setPlace("all");
  const items = useMemo(
    () =>
      mergeLibraryList(
        works,
        otherLibraries.view?.books ?? [],
        {
          sort: sortKey,
          q: debouncedQ,
          media,
          narrowed,
          place: shownPlace,
          complete: loaded && nextCursor === null && attachmentsReady,
          remoteThrough: otherLibraries.through,
        },
        attachmentLinks
          ? pageAttachments?.scope === attachmentScope
            ? pageAttachments.entries
            : []
          : undefined,
      ),
    [
      works,
      attachmentLinks,
      attachmentScope,
      attachmentsReady,
      pageAttachments,
      otherLibraries.view,
      otherLibraries.through,
      sortKey,
      debouncedQ,
      media,
      narrowed,
      shownPlace,
      loaded,
      nextCursor,
    ],
  );

  // What the list area shows when it has no rows: linked matches still
  // pending (including a linked read that has not answered this search yet)
  // are not zero matches, and a failed attachment read keeps its
  // notice instead of an empty state.
  const listState: "rows" | "loading" | "failed" | "empty" =
    items.length > 0 && layout !== null
      ? "rows"
      : !loaded ||
          layout === null ||
          (!attachmentsReady && !failure) ||
          (standalone && otherLibraries.pending)
        ? "loading"
        : !attachmentsReady
          ? "failed"
          : nextCursor === null && !moreLinked
            ? "empty"
            : "rows";

  // Where the listener is in the loaded books, and which of them pass a
  // filter by progress, moves on without a new revision of the works.
  useLiveRefresh(["playback"], () => loadWorks("reread"), { pollMs: 0, enabled: canListen });

  const { speed } = usePlayerState();
  const statusOf = (work: WorkSummary) =>
    workStatus(work, work.listening, { personal: canListen, speed });

  const searching = Boolean(debouncedQ);
  const filtersOn = filterCount(filters) + (shownPlace === "all" ? 0 : 1);
  const results = searching || filtersOn > 0 || everything;
  const shownAs: ShownAs = layout === "shelves" && results ? "covers" : layout;
  const clearFilters = () => {
    setFilters(NO_FILTERS);
    setPlace("all");
  };
  /** Leaves a search, filters or See all for the shelves they came from. */
  const backToShelves = () => {
    clearFilters();
    setQ("");
    setDebouncedQ("");
    setSortKey("title");
    setEverything(false);
  };
  const progress = filters.progress ?? NO_VALUES;
  const stage =
    progress.length === 0
      ? null
      : progress.length === 1
        ? QUICK_STAGES.find((quick) => quick === progress[0])
        : undefined;

  // Of the other libraries' books only the ones read so far are known.
  const elsewhere = items.filter((item) => item.kind === "remote").length;
  // The server counts this library's books, whoever else has them.
  const counted = shownPlace === "all" || shownPlace === "this" ? total : null;
  const here = counted ?? items.length - elsewhere;
  const more = nextCursor !== null || moreLinked;
  const count =
    listState === "loading" ? null : (
      <>
        {counted === null && more
          ? `${items.length} shown, more as you scroll`
          : `${here} ${here === 1 ? "book" : "books"}`}
        {counted !== null || !more
          ? elsewhere > 0
            ? moreLinked
              ? ", and more in other libraries"
              : `, and ${elsewhere} ${otherHosts.length === 1 ? `at ${otherHosts[0]}` : "in other libraries"}`
            : ""
          : ""}
        {loadingMore ? " · loading more…" : ""}
      </>
    );

  async function onScan() {
    setBusyKey("scan");
    try {
      await triggerScan();
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Scan failed");
    } finally {
      setBusyKey(null);
    }
  }

  async function onAcquirePending() {
    setBusyKey("acquire-all");
    try {
      await triggerAcquire({});
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Acquire failed");
    } finally {
      setBusyKey(null);
    }
  }

  /** Queues every held edition of `work` that is not acquired yet. */
  async function onAcquireWork(work: WorkSummary, known?: WorkDetail | null) {
    setBusyKey(work.id);
    try {
      const detail = known ?? (await fetchWork(work.id));
      const editions = acquirableEditions(detail);
      if (editions.length === 0) {
        setError(`Nothing of “${work.title}” is waiting to be acquired.`);
        return;
      }
      await triggerAcquire({ editions });
      await refresh();
      setSelected((prev) => (prev?.id === work.id ? { ...prev, acquire_status: "queued" } : prev));
    } catch (err) {
      setError(err instanceof Error ? err.message : "Acquire failed");
    } finally {
      setBusyKey(null);
    }
  }

  /** Plays the audio of `work`, saying so when none is on this server. */
  async function onPlayWork(work: WorkSummary, known?: WorkDetail | null) {
    try {
      const refusal = await playWork(work.id, known);
      setError(refusal);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not play this book");
    }
  }

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  const handlers = {
    busy: busyKey !== null,
    onOpen: setSelected,
    onPlay: canListen ? (work: WorkSummary) => void onPlayWork(work) : undefined,
    onAcquire: canAcquire ? (work: WorkSummary) => void onAcquireWork(work) : undefined,
  };
  const tile = (work: WorkSummary) => (
    <WorkTile {...handlers} work={work} status={statusOf(work)} />
  );
  const elsewhereNote = (entries: WindowEntryView[]) =>
    entries.length > 0 ? <ElsewhereNote entries={entries} /> : undefined;
  const filterPanel = (
    <LibraryFilters
      filters={filters}
      onChange={setFilters}
      place={shownPlace}
      onPlace={setPlace}
      hosts={otherHosts}
      personal={canListen}
      reads={facetReads}
      onClear={clearFilters}
    />
  );

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      <div data-page-scroll className="min-h-0 flex-1 overflow-auto px-3 py-5 sm:px-5">
        <main className={cn("flex flex-col gap-4", pageWidthClass)}>
          <LibraryHeading
            browse={browse}
            onBrowse={setBrowse}
            layout={layout}
            onLayout={(next) => {
              if (next === "shelves") backToShelves();
              chooseLayout(next);
            }}
            busy={busyKey !== null}
            pending={pendingCount}
            canAcquire={canAcquire}
            onScan={() => void onScan()}
            onAcquirePending={() => void onAcquirePending()}
            onRefresh={() => {
              setGridReloads((n) => n + 1);
              void refresh();
            }}
          />
          {layoutUnsaved ? (
            <p className="text-sm text-brick-text" role="alert">
              Changed for this visit only. It could not be saved to your account.
            </p>
          ) : null}
          {error ? (
            <div className="flex flex-wrap items-center gap-2">
              <p className="text-sm font-medium text-brick-text" role="alert">
                {error}
              </p>
              {/* After a reset the old rows and cursor are gone; read page one again. */}
              {browse === "titles" ? (
                <Button
                  variant="secondary"
                  className="h-7 px-2 text-xs"
                  onClick={() => void loadWorks("replace")}
                >
                  Reload list
                </Button>
              ) : null}
            </div>
          ) : null}
          {browse !== "titles" ? (
            <CoversNearScreen value={true}>
              <EntityBrowseGrid key={browse} kind={browse} reload={gridReloads} />
            </CoversNearScreen>
          ) : (
            <>
              <LibraryToolbar
                q={q}
                onQ={setQ}
                byMeaning={byMeaning}
                meaning={meaning}
                onSearchMode={setSearchMode}
                filtersOn={filtersOn}
                filtersOpen={filtersOpen}
                onFilters={() => setFiltersOpen((open) => !open)}
                sort={shownAs === "shelves" ? null : sortKey}
                onSort={setSortKey}
                searching={searching}
                stage={stage}
                onStage={
                  canListen
                    ? (next) =>
                        setFilters((prev) => withFilter(prev, "progress", next ? [next] : []))
                    : undefined
                }
                stageFits={filtersFit(withFilter(filters, "progress", ["listening"]))}
                count={count}
                coverWidth={
                  shownAs === "list" || shownAs === null
                    ? null
                    : { px: coverPx, onChange: setCoverPx }
                }
              />
              <div className="flex items-start gap-8">
                {filtersOpen && wide ? (
                  <aside
                    aria-label="Filters"
                    className="sticky top-0 max-h-[calc(100dvh-7rem)] w-60 shrink-0 overflow-y-auto pb-4 pr-1"
                  >
                    {filterPanel}
                  </aside>
                ) : null}
                <div className="min-w-0 flex-1">
                  {shownAs === "shelves" ? (
                    <div className="mb-6 flex flex-col gap-6">
                      {canListen ? <ContinueListening /> : null}
                      <LibraryShelf
                        id="shelf-added"
                        title="Recently added"
                        sort="added"
                        onSeeAll={() => {
                          setSortKey("added");
                          setEverything(true);
                        }}
                      >
                        {tile}
                      </LibraryShelf>
                      {canListen ? (
                        <LibraryShelf
                          id="shelf-not-started"
                          title="Not started"
                          sort="added"
                          filters={NOT_STARTED}
                          onSeeAll={() => {
                            setSortKey("added");
                            setFilters(NOT_STARTED);
                          }}
                        >
                          {tile}
                        </LibraryShelf>
                      ) : null}
                      {canAcquire ? (
                        <LibraryShelf
                          id="shelf-waiting"
                          title="Waiting to be acquired"
                          sort="added"
                          filters={WAITING}
                          onSeeAll={() => {
                            setSortKey("added");
                            setFilters(WAITING);
                          }}
                        >
                          {tile}
                        </LibraryShelf>
                      ) : null}
                      <h2 className="-mb-3 font-display text-xl font-semibold tracking-tight text-ink">
                        All books
                      </h2>
                    </div>
                  ) : layout === "shelves" ? (
                    <Button
                      variant="ghost"
                      className="-ml-2 mb-3 px-2 py-1"
                      onClick={backToShelves}
                    >
                      <ChevronLeft className="h-4 w-4" aria-hidden />
                      Back to shelves
                    </Button>
                  ) : null}
                  <div className="@container">
                    <div
                      ref={rowsRef}
                      className={cn(
                        shownAs !== "list" &&
                          "grid grid-cols-[repeat(auto-fill,minmax(min(var(--cover),calc(50%-0.5rem)),1fr))] gap-x-4 gap-y-6 sm:gap-x-5",
                      )}
                      style={{ "--cover": `${coverPx}px` } as CSSProperties}
                    >
                      {failure ? (
                        <ListNotice>
                          <span>Couldn&apos;t load linked matches. {failure.message}</span>
                          {failure.denied ? null : (
                            <Button
                              variant="secondary"
                              className="h-7 px-2 text-xs"
                              onClick={retryPageAttachments}
                            >
                              Retry linked matches
                            </Button>
                          )}
                        </ListNotice>
                      ) : null}
                      {otherLibraries.stale ? (
                        <ListNotice>
                          <span>
                            Couldn&apos;t refresh the books of {otherHosts.join(", ")}; showing the
                            last ones read.
                          </span>
                          <Button
                            variant="secondary"
                            className="h-7 px-2 text-xs"
                            onClick={() => void otherLibraries.reload()}
                          >
                            Try again
                          </Button>
                        </ListNotice>
                      ) : null}
                      {listState === "loading" ? (
                        <div className="col-span-full flex justify-center px-4 py-16" role="status">
                          <WaveformThrobber size="sm" />
                          <span className="sr-only">Loading the library…</span>
                        </div>
                      ) : listState === "failed" ? null : listState === "empty" ? (
                        <p className="col-span-full px-4 py-16 text-center text-sm text-ink/70">
                          No books match this view.
                          {canAcquire
                            ? " Run a scan or adjust filters."
                            : " Link a store under Accounts."}
                        </p>
                      ) : (
                        <CoversNearScreen value={true}>
                          {shownAs === "list" ? <WorkListHeading /> : null}
                          {items.map((item) =>
                            item.kind === "remote" ? (
                              shownAs === "list" ? (
                                <RemoteWorkRow
                                  key={`elsewhere:${item.entry.key}`}
                                  entry={item.entry}
                                />
                              ) : (
                                <RemoteWorkTile
                                  key={`elsewhere:${item.entry.key}`}
                                  entry={item.entry}
                                />
                              )
                            ) : shownAs === "list" ? (
                              <WorkRow
                                key={item.work.id}
                                {...handlers}
                                work={item.work}
                                status={statusOf(item.work)}
                                note={elsewhereNote(item.elsewhere)}
                              />
                            ) : (
                              <WorkTile
                                key={item.work.id}
                                {...handlers}
                                listed
                                work={item.work}
                                status={statusOf(item.work)}
                                note={elsewhereNote(item.elsewhere)}
                              />
                            ),
                          )}
                        </CoversNearScreen>
                      )}
                      <div
                        ref={sentinelRef}
                        data-load-more
                        className="col-span-full h-8"
                        aria-hidden
                      />
                    </div>
                  </div>
                </div>
              </div>
              {filtersOpen && !wide ? (
                <FiltersScreen
                  done={
                    counted === null
                      ? "Show books"
                      : `Show ${counted} ${counted === 1 ? "book" : "books"}`
                  }
                  onClose={() => setFiltersOpen(false)}
                >
                  {filterPanel}
                </FiltersScreen>
              ) : null}
            </>
          )}
        </main>
      </div>

      {selected && selectedDetail ? (
        <TitleDetailModal
          key={selected.id}
          detail={titleDetailFromWork(selectedDetail, selected.acquire_status)}
          busy={busyKey !== null}
          showAcquire={canAcquire}
          // A book opened from the radar's nearest books plays and is
          // acquired as the Library does, by its own record.
          library={{ canAcquire, canListen }}
          onClose={() => {
            setSelected(null);
            setLoadedDetail(null);
          }}
          onAcquire={() => void onAcquireWork(selected, selectedDetail)}
          onPlay={
            canListen && playableEdition(selectedDetail)
              ? () => void onPlayWork(selected, selectedDetail)
              : undefined
          }
          extra={
            <>
              {canListen && playableEdition(selectedDetail) ? (
                <PlayNextButton workId={selected.id} title={selected.title} />
              ) : null}
              <SimilarWorks
                workId={selected.id}
                onOpen={(work) => {
                  setLoadedDetail(null);
                  setSelected(work);
                }}
              />
              {role === "operator" || role === "owner" || role === "administrator" ? (
                <>
                  <LibraryTagsEditor workId={selected.id} />
                  {storedEditions(selectedDetail).length > 0 ? (
                    <>
                      <ConvertBookPanel
                        editions={storedEditions(selectedDetail)}
                        onQueued={() => void refreshMeta()}
                      />
                      <RealignChaptersPanel editions={storedEditions(selectedDetail)} />
                    </>
                  ) : null}
                </>
              ) : null}
            </>
          }
          onMetaSearch={(kind: TitleMetaSearchKind, value: string, conceptId?: string) => {
            setSelected(null);
            setLoadedDetail(null);
            if (kind === "genres") {
              // Genres are not in the search index: filter by the genre.
              setQ("");
              // The filter's values are concept ids; a raw label still filters.
              setFilters({ genre: [conceptId ?? value] });
            } else {
              // A field query (`author:"…"`) is read by its words.
              setSearchMode("words");
              setQ(metaSearchQuery(kind, value));
            }
          }}
        />
      ) : null}

      {canAcquire ? (
        <JobsStrip
          status={status}
          jobs={jobs}
          deliveries={deliveries}
          onChanged={() => void refreshMeta()}
        />
      ) : null}
    </div>
  );
}

/**
 * A line over the Library's books about a part of them that did not load.
 *
 * @param props - The text and its button.
 */
function ListNotice({ children }: { children: ReactNode }) {
  return (
    <div
      className="col-span-full flex flex-wrap items-center gap-2 border-b border-ink/10 pb-2 text-xs text-ink/70"
      role="status"
    >
      {children}
    </div>
  );
}
