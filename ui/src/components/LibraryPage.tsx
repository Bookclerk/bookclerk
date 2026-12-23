import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Download, RefreshCw, ScanSearch } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { ContinueListening } from "@/components/ContinueListening";
import { EntityBrowseGrid } from "@/components/EntityBrowseGrid";
import { LibraryTagsEditor } from "@/components/LibraryTagsEditor";
import { TitleDetailModal, type TitleMetaSearchKind } from "@/components/TitleDetailModal";
import { ConvertBookPanel } from "@/components/ConvertBookPanel";
import { RealignChaptersPanel } from "@/components/RealignChaptersPanel";
import { titleDetailFromWork } from "@/lib/titleDetail";
import { SimilarWorks } from "@/components/SimilarWorks";
import { WorkRow } from "@/components/WorkRow";
import { JobsStrip } from "@/components/JobsStrip";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import { ElsewhereNote, RemoteWorkRow } from "@/components/OtherLibraryRows";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  ApiError,
  acquirableEditions,
  fetchEventDeliveries,
  fetchFacetValues,
  fetchJobs,
  fetchMeaningStatus,
  fetchStatus,
  fetchWork,
  fetchWorks,
  signOut,
  storedEditions,
  triggerAcquire,
  triggerScan,
  type AcquireStatus,
  type AuthRole,
  type EntityKind,
  type EventDeliveryInfo,
  type JobInfo,
  type MeaningStatus,
  type MediaKind,
  type StatusResponse,
  type WorkDetail,
  type WorkFacet,
  type WorkSearchMode,
  type WorkSort,
  type WorkSummary,
} from "@/lib/api";
import {
  FACET_OPTIONS,
  facetQuery,
  metaSearchQuery,
  readFacetValues,
  facetOptionGroups,
  type FacetOption,
  readWorks,
  patchWorks,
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
import { useWindowBooks } from "@/lib/useWindowBooks";
import { canListenAs } from "@/lib/desktop";
import { useLiveRefresh } from "@/lib/live";
import { CoversNearScreen, watchNearScreen } from "@/lib/nearScreen";
import { playableEdition } from "@/lib/playTarget";
import { playWork } from "@/lib/webPlayer";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";

const PAGE_SIZE = 40;

/** What the Library lists: its titles, or the series, authors or narrators of them. */
type BrowseMode = "titles" | EntityKind;

/** The Library's browse modes, in the order the switch shows them. */
const BROWSE_MODES: { value: BrowseMode; label: string }[] = [
  { value: "titles", label: "Titles" },
  { value: "series", label: "Series" },
  { value: "authors", label: "Authors" },
  { value: "narrators", label: "Narrators" },
];

/**
 * The browse mode the address names (`?browse=series`), so Back from a
 * series or person page returns to the list it was opened from.
 *
 * @returns The mode, `titles` when the address names none.
 */
function browseFromLocation(): BrowseMode {
  const v = new URLSearchParams(window.location.search).get("browse");
  return v === "series" || v === "authors" || v === "narrators" ? v : "titles";
}

/**
 * Writes the browse mode into the address without a history entry.
 *
 * @param mode - The mode now shown.
 */
function rememberBrowse(mode: BrowseMode): void {
  const params = new URLSearchParams(window.location.search);
  if (mode === "titles") params.delete("browse");
  else params.set("browse", mode);
  const search = params.toString();
  window.history.replaceState(
    window.history.state,
    "",
    `${window.location.pathname}${search ? `?${search}` : ""}${window.location.hash}`,
  );
}

/** What a title load does; see `loadWorks` in {@link LibraryPage}. */
type LoadKind = "replace" | "reload" | "append";

/** Acquire-status filter options (`all` sends none). */
const STATUS_OPTIONS: { value: AcquireStatus | "all"; label: string }[] = [
  { value: "all", label: "Any status" },
  { value: "not_acquired", label: "Not acquired" },
  { value: "queued", label: "Queued" },
  { value: "downloading", label: "Downloading" },
  { value: "acquired", label: "Acquired" },
  { value: "error", label: "Error" },
];

/** Media-kind filter options (`all` sends none). */
const MEDIA_OPTIONS: { value: MediaKind | "all"; label: string }[] = [
  { value: "all", label: "Any format" },
  { value: "audio", label: "Audio" },
  { value: "ebook", label: "Ebook" },
  { value: "print", label: "Print" },
];

/** The two ways a search reads its text. */
const SEARCH_MODES: { value: WorkSearchMode; label: string; hint: string }[] = [
  { value: "words", label: "Words", hint: "Find titles, authors, narrators and series" },
  { value: "meaning", label: "Meaning", hint: "Find books about what you describe" },
];

/** Page orders; a search orders by relevance instead. */
const SORT_OPTIONS: { value: WorkSort; label: string }[] = [
  { value: "title", label: "Title" },
  { value: "author", label: "Author" },
  { value: "series", label: "Series" },
  { value: "purchased", label: "Purchase date" },
  { value: "added", label: "Date added" },
  { value: "length", label: "Duration" },
];

const selectClassName =
  "rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm shadow-sm focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30";

/**
 * Library view — the library's works, searchable and filterable, with
 * acquire actions. Each book or podcast is one row however many editions
 * and accounts hold it. For the operator or an Owner, the books of every
 * library this server is a branch of or holds a library card for are in
 * the same list: a book this library has too gets an "Also in" line, and
 * one only they hold gets a row of its own in the list's order.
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
  const [works, setWorks] = useState<WorkSummary[]>([]);
  // False until the first load answers, so the list shows that it is
  // loading rather than "no books".
  const [loaded, setLoaded] = useState(false);
  // Cursor of the page after those shown; null once the last is shown.
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [status, setStatus] = useState<StatusResponse | null>(null);
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const [deliveries, setDeliveries] = useState<EventDeliveryInfo[]>([]);
  const [q, setQ] = useState("");
  const [debouncedQ, setDebouncedQ] = useState("");
  // Whether the search reads the words of `q` or what it means; the
  // choice is offered once the library has an embedding model.
  const [searchMode, setSearchMode] = useState<WorkSearchMode>("words");
  const [meaning, setMeaning] = useState<MeaningStatus | null>(null);
  const byMeaning = searchMode === "meaning" && meaning?.search === "ready";
  const [statusFilter, setStatusFilter] = useState<AcquireStatus | "all">("all");
  const [mediaFilter, setMediaFilter] = useState<MediaKind | "all">("all");
  const [browse, setBrowseState] = useState<BrowseMode>(browseFromLocation);
  const setBrowse = (mode: BrowseMode) => {
    setBrowseState(mode);
    rememberBrowse(mode);
  };
  const [sortKey, setSortKey] = useState<WorkSort>("title");
  const [facet, setFacet] = useState<WorkFacet | "all">("all");
  // The chosen value of `facet`; null until one is chosen.
  const [facetValue, setFacetValue] = useState<string | null>(null);
  // The menu of `facet`'s values, with the facet it was read for.
  // The filter in force: a facet counts once a value is chosen, so picking
  // only the facet does not reload the list.
  const appliedFacet = facetValue === null ? "all" : facet;
  const appliedValue = appliedFacet === "all" ? null : facetValue;
  // Bumped by Refresh to read the facet menu again.
  const [facetReads, setFacetReads] = useState(0);
  const [facetMenu, setFacetMenu] = useState<{
    facet: WorkFacet;
    values: FacetOption[];
  } | null>(null);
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
  const pendingRef = useRef<"replace" | "reload" | null>(null);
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
  const [place, setPlace] = useState<LibraryPlace>("all");
  const [visibleIds, setVisibleIds] = useState("");
  const standalone = showsStandaloneLinkedBooks({
    place,
    status: statusFilter,
    media: mediaFilter,
    facetApplied: appliedFacet !== "all",
  });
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

  // Reads the value menu of the chosen facet, again on every Refresh (so a
  // failed read can be retried).
  useEffect(() => {
    if (facet === "all") return;
    let current = true;
    readFacetValues(fetchFacetValues, facet)
      .then((values) => {
        if (current) setFacetMenu({ facet, values });
      })
      .catch((err: unknown) => {
        if (current) setError(err instanceof Error ? err.message : "Failed to load filter values");
      });
    return () => {
      current = false;
    };
  }, [facet, facetReads]);
  const facetValues = facetMenu && facetMenu.facet === facet ? facetMenu.values : null;

  const clearWorks = useCallback(() => {
    const none: WorkSummary[] = [];
    worksRef.current = none;
    revisionRef.current = undefined;
    livePageRevisionRef.current = undefined;
    cursorRef.current = null;
    setWorks(none);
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
      const unversionedQuery =
        Boolean(debouncedQ) || appliedFacet === "tag" || appliedFacet === "progress";
      const wanted =
        kind === "reload" && unversionedQuery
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
            status: statusFilter,
            media_kind: mediaFilter === "all" ? undefined : mediaFilter,
            ...facetQuery(appliedFacet, appliedValue),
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
          worksRef.current = read.works;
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
    [
      debouncedQ,
      byMeaning,
      sortKey,
      statusFilter,
      mediaFilter,
      appliedFacet,
      appliedValue,
      clearWorks,
    ],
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
          status: statusFilter,
          media: mediaFilter,
          facetApplied: appliedFacet !== "all",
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
      statusFilter,
      mediaFilter,
      appliedFacet,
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
    items.length > 0
      ? "rows"
      : !loaded || (!attachmentsReady && !failure) || (standalone && otherLibraries.pending)
        ? "loading"
        : !attachmentsReady
          ? "failed"
          : nextCursor === null && !moreLinked
            ? "empty"
            : "rows";

  // The operator is no library user, so it has nothing to play as. In the
  // desktop window a patron who elevated keeps listening as themselves.
  const canListen = canListenAs(role, elevated);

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

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={cn("flex flex-col gap-3", pageWidthClass)}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
          <div className="flex items-center gap-3">
            <h1 className="sr-only font-display text-2xl font-semibold tracking-tight text-ink sm:not-sr-only">
              Library
            </h1>
            <div
              role="group"
              aria-label="Show"
              className="flex min-w-0 flex-1 overflow-hidden rounded-md border border-ink/15 bg-card-strong text-sm shadow-sm sm:flex-none"
            >
              {BROWSE_MODES.map((mode) => (
                <button
                  key={mode.value}
                  type="button"
                  aria-pressed={browse === mode.value}
                  onClick={() => setBrowse(mode.value)}
                  className={cn(
                    "flex-1 px-2 py-1.5 sm:px-3 focus:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/50",
                    browse === mode.value
                      ? "bg-teal/15 font-semibold text-ink"
                      : "text-ink hover:bg-card-mid",
                  )}
                >
                  {mode.label}
                </button>
              ))}
            </div>
            <div className="flex shrink-0 items-center gap-2 sm:ml-auto">
              {/* A phone shows the icons alone, so the row stays one line. */}
              {canAcquire ? (
                <>
                  <Button
                    variant="secondary"
                    className="px-2.5 sm:px-3.5"
                    onClick={() => void onScan()}
                    disabled={busyKey !== null}
                    aria-label="Scan"
                    title="Scan"
                  >
                    <ScanSearch className="h-4 w-4" aria-hidden />
                    <span className="hidden sm:inline">Scan</span>
                  </Button>
                  <Button
                    className="px-2.5 sm:px-3.5"
                    onClick={() => void onAcquirePending()}
                    disabled={busyKey !== null || pendingCount === 0}
                    aria-label="Acquire pending"
                    title="Acquire all pending"
                  >
                    <Download className="h-4 w-4" aria-hidden />
                    <span className="hidden sm:inline">Acquire pending</span>
                  </Button>
                </>
              ) : (
                <Button
                  variant="secondary"
                  className="px-2.5 sm:px-3.5"
                  onClick={() => {
                    setGridReloads((n) => n + 1);
                    void refresh();
                  }}
                  disabled={busyKey !== null}
                  aria-label="Refresh"
                  title="Refresh"
                >
                  <RefreshCw className="h-4 w-4" aria-hidden />
                  <span className="hidden sm:inline">Refresh</span>
                </Button>
              )}
            </div>
          </div>
          {browse === "titles" ? (
            <div className="flex flex-col gap-2">
              <div className="flex flex-col gap-2 sm:flex-row">
                <Input
                  value={q}
                  onChange={(e) => setQ(e.target.value)}
                  placeholder={
                    byMeaning
                      ? "Describe what you are looking for…"
                      : "Search title, author:, narrator:, series:, asin:…"
                  }
                />
                {meaning && meaning.search !== "no_model" ? (
                  <div
                    role="group"
                    aria-label="Search by"
                    className="flex shrink-0 overflow-hidden rounded-md border border-ink/15 bg-card-strong text-sm shadow-sm"
                  >
                    {SEARCH_MODES.map((mode) => {
                      const preparing = mode.value === "meaning" && meaning.search !== "ready";
                      const on = mode.value === (byMeaning ? "meaning" : "words");
                      return (
                        <button
                          key={mode.value}
                          type="button"
                          aria-pressed={on}
                          disabled={preparing}
                          title={
                            preparing
                              ? "The library is still being prepared for search by meaning"
                              : mode.hint
                          }
                          onClick={() => setSearchMode(mode.value)}
                          className={cn(
                            "flex-1 px-3 py-2 focus:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/50 disabled:cursor-not-allowed disabled:text-ink/70",
                            on ? "bg-teal/15 font-semibold text-ink" : "text-ink hover:bg-card-mid",
                          )}
                        >
                          {mode.label}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
              </div>
              <div
                className={cn(
                  "grid grid-cols-2 gap-2 sm:grid-cols-3",
                  otherHosts.length > 0 ? "lg:grid-cols-6" : "lg:grid-cols-5",
                )}
              >
                {otherHosts.length > 0 ? (
                  <select
                    value={shownPlace}
                    onChange={(e) => setPlace(e.target.value as LibraryPlace)}
                    className={selectClassName}
                    aria-label="Library"
                  >
                    <option value="all">Every library</option>
                    <option value="this">This library</option>
                    <option value="other">Other libraries</option>
                    <option value="yours">Yours in other libraries</option>
                    {otherHosts.length > 1 || shownPlace.startsWith("host:")
                      ? otherHosts.map((host) => (
                          <option key={host} value={`host:${host}`}>
                            {host}
                          </option>
                        ))
                      : null}
                  </select>
                ) : null}
                <select
                  value={facet}
                  onChange={(e) => {
                    setFacet(e.target.value as WorkFacet | "all");
                    setFacetValue(null);
                  }}
                  className={selectClassName}
                  aria-label="Filter by"
                >
                  {FACET_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.value === "all" ? opt.label : `Filter: ${opt.label}`}
                    </option>
                  ))}
                </select>
                {facet !== "all" ? (
                  <select
                    value={facetValue ?? ""}
                    onChange={(e) => setFacetValue(e.target.value === "" ? null : e.target.value)}
                    className={selectClassName}
                    aria-label="Filter value"
                    disabled={facetValues === null}
                  >
                    <option value="">{facetValues === null ? "Loading…" : "Any"}</option>
                    {facetOptionGroups(facetValues ?? []).map(({ group, options }) => {
                      const items = options.map((opt) => (
                        <option key={opt.value} value={opt.value}>
                          {opt.label}
                        </option>
                      ));
                      return group ? (
                        <optgroup key={group} label={group}>
                          {items}
                        </optgroup>
                      ) : (
                        items
                      );
                    })}
                  </select>
                ) : null}
                <select
                  value={statusFilter}
                  onChange={(e) => setStatusFilter(e.target.value as AcquireStatus | "all")}
                  className={selectClassName}
                  aria-label="Acquire status"
                >
                  {STATUS_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
                <select
                  value={mediaFilter}
                  onChange={(e) => setMediaFilter(e.target.value as MediaKind | "all")}
                  className={selectClassName}
                  aria-label="Format"
                >
                  {MEDIA_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
                <select
                  value={debouncedQ ? "relevance" : sortKey}
                  onChange={(e) => setSortKey(e.target.value as WorkSort)}
                  className={selectClassName}
                  aria-label="Sort by"
                  disabled={Boolean(debouncedQ)}
                >
                  {debouncedQ ? <option value="relevance">Sort: Best match</option> : null}
                  {SORT_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      Sort: {opt.label}
                    </option>
                  ))}
                </select>
              </div>
            </div>
          ) : null}
          {browse !== "titles" ? (
            // Scan and Acquire still report here while a browse list shows.
            error ? (
              <p className="text-sm font-medium text-brick-text" role="alert">
                {error}
              </p>
            ) : null
          ) : error ? (
            <div className="flex flex-wrap items-center gap-2">
              <p className="text-sm font-medium text-brick-text" role="alert">
                {error}
              </p>
              {/* After a reset the old rows and cursor are gone; read page one again. */}
              <Button
                variant="secondary"
                className="h-7 px-2 text-xs"
                onClick={() => void loadWorks("replace")}
              >
                Reload list
              </Button>
            </div>
          ) : (
            <p className="text-xs text-ink/70">
              Showing {items.length} {items.length === 1 ? "title" : "titles"}
              {nextCursor !== null || moreLinked ? " · scroll for more" : ""}
              {loadingMore ? " · loading more…" : ""}
            </p>
          )}
        </div>
      </header>

      <div data-page-scroll className="min-h-0 flex-1 overflow-auto">
        <main className={cn("w-full", pageWidthClass)}>
          {browse !== "titles" ? (
            <div className="bg-card shadow-[inset_0_1px_0_rgba(11,53,83,0.06)]">
              <CoversNearScreen value={true}>
                <EntityBrowseGrid key={browse} kind={browse} reload={gridReloads} />
              </CoversNearScreen>
            </div>
          ) : null}
          {browse !== "titles" ? null : (
            <>
              {/* Only on the unfiltered library: a search is for finding something else. */}
              {canListen && !debouncedQ && appliedFacet === "all" ? <ContinueListening /> : null}
              <div
                ref={rowsRef}
                className="animate-[rowIn_500ms_ease-out] bg-card shadow-[inset_0_1px_0_rgba(11,53,83,0.06)]"
              >
                {failure ? (
                  <div
                    className="flex flex-wrap items-center gap-2 border-b border-ink/10 px-3 py-2 text-xs text-ink/70 sm:px-4"
                    role="status"
                  >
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
                  </div>
                ) : null}
                {otherLibraries.stale ? (
                  <div
                    className="flex flex-wrap items-center gap-2 border-b border-ink/10 px-3 py-2 text-xs text-ink/70 sm:px-4"
                    role="status"
                  >
                    <span>
                      Couldn&apos;t refresh the books of {otherHosts.join(", ")}; showing the last
                      ones read.
                    </span>
                    <Button
                      variant="secondary"
                      className="h-7 px-2 text-xs"
                      onClick={() => void otherLibraries.reload()}
                    >
                      Try again
                    </Button>
                  </div>
                ) : null}
                {listState === "loading" ? (
                  <div className="flex justify-center px-4 py-16" role="status">
                    <WaveformThrobber size="sm" />
                    <span className="sr-only">Loading the library…</span>
                  </div>
                ) : listState === "failed" ? null : listState === "empty" ? (
                  <p className="px-4 py-16 text-center text-sm text-ink/70">
                    No books match this view.
                    {canAcquire
                      ? " Run a scan or adjust filters."
                      : " Link a store under Accounts."}
                  </p>
                ) : (
                  <CoversNearScreen value={true}>
                    {items.map((item) =>
                      item.kind === "remote" ? (
                        <RemoteWorkRow key={`elsewhere:${item.entry.key}`} entry={item.entry} />
                      ) : (
                        <WorkRow
                          key={item.work.id}
                          work={item.work}
                          busy={busyKey !== null}
                          showAcquire={canAcquire}
                          onOpen={setSelected}
                          onPlay={canListen ? (w) => void onPlayWork(w) : undefined}
                          onAcquire={(w) => void onAcquireWork(w)}
                          note={
                            item.elsewhere.length > 0 ? (
                              <ElsewhereNote entries={item.elsewhere} />
                            ) : undefined
                          }
                        />
                      ),
                    )}
                  </CoversNearScreen>
                )}
                <div ref={sentinelRef} data-load-more className="h-8" aria-hidden />
              </div>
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
              setFacet("genre");
              // The menu's values are concept ids; a raw label still filters.
              setFacetValue(conceptId ?? value);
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
      <style>{`
        @keyframes rowIn {
          from { opacity: 0; transform: translateY(6px); }
          to { opacity: 1; transform: translateY(0); }
        }
      `}</style>
    </div>
  );
}
