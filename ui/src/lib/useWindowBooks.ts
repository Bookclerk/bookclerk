import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError, type AuthRole, type WorkSort } from "@/lib/api";
import {
  canChangeBranchSharing,
  fetchWindowBooks,
  type WindowBooks,
  type WindowEntryView,
} from "@/lib/join";
import type { LibraryPlace } from "@/lib/libraryMerge";
import { useLiveRefresh } from "@/lib/live";

/** The books of other libraries the Library list merges in. */
export interface WindowBooksState {
  /** The last view read; `null` before the first read or when not allowed. */
  view: WindowBooks | null;
  /** True when the last refresh failed and `view` is the one before it. */
  stale: boolean;
  /** Retries the failed page or refreshes the view. */
  reload: () => Promise<void>;
  /** Whether the current linked view has another page. */
  more: boolean;
  /** Changes when a successful refresh replaces the linked pages. */
  refreshGeneration?: number;
  /** Last ordered remote entry while more pages remain. */
  through?: WindowEntryView;
  /** Appends the next stable keyset page. */
  append: () => Promise<void>;
}

/**
 * Entries to ask for in one linked page: the usual 40, up to the daemon's
 * 200 cap.
 *
 * @param remaining - Entries still to read to reach what is already loaded.
 * @returns The page's `limit`.
 */
function pageLimit(remaining: number): number {
  return Math.min(200, Math.max(40, remaining));
}

/**
 * Reads the books of every library this server is a branch of or holds a
 * library card for (`GET /api/config/join/window`), again whenever the
 * operator’s `libraries` live topic changes. Owner sessions reconcile every
 * five minutes because their socket omits this topic. Failed reads and
 * disconnected sessions retry every minute.
 *
 * A caller who may not read the view (only the operator or an Owner may)
 * gets `view: null`. A refresh that fails for another reason keeps the
 * view it has and sets `stale`.
 *
 * @param role - The signed-in role that determines access and live updates.
 * @param place - Which linked books are needed for the current view.
 * @param sort - Order in the current Library view.
 * @param visibleIds - Visible local work ids requested for their attachments.
 * @returns The view, whether it is stale, and a reload.
 */
export function useWindowBooks(
  role: AuthRole | undefined,
  place: LibraryPlace,
  sort: WorkSort,
  visibleIds: string,
): WindowBooksState {
  const enabled = canChangeBranchSharing(role);
  const [loaded, setLoaded] = useState<{
    place: LibraryPlace;
    sort: WorkSort;
    generation: number;
    view: WindowBooks;
  } | null>(null);
  const view = enabled && loaded?.place === place && loaded.sort === sort ? loaded.view : null;
  const attachmentOwner = view ? loaded?.generation : undefined;
  const [failure, setFailure] = useState<"refresh" | "append" | null>(null);
  // Only the latest refresh may change the view, so an older answer that
  // arrives late never replaces a newer one.
  const latest = useRef(0);

  const current = useRef<typeof loaded>(null);
  const refreshing = useRef(false);
  const appending = useRef(false);
  const local = place === "this";
  const yours = place === "yours";
  const host = place.startsWith("host:") ? place.slice(5) : undefined;
  const [attachments, setAttachments] = useState<{
    ids: string;
    view: WindowBooks | null;
    owner: number;
  } | null>(null);
  const reload = useCallback(async () => {
    const request = ++latest.current;
    refreshing.current = enabled;
    appending.current = false;
    if (!enabled) {
      current.current = null;
      setLoaded(null);
      setAttachments(null);
      setFailure(null);
      return;
    }
    try {
      // A refresh of the same view reads as far as the reader already
      // scrolled, so a background refresh never shortens the list or loses
      // its cursor; the pages are replaced together once all are read.
      const before = current.current;
      const through =
        !local && before?.place === place && before.sort === sort ? before.view.books.length : 0;
      let next = local
        ? await fetchWindowBooks({ workIds: "" })
        : await fetchWindowBooks({ limit: pageLimit(through), yours, host, sort });
      while (!local && next.next_cursor && next.books.length < through) {
        if (request !== latest.current) return;
        const page = await fetchWindowBooks({
          after: next.next_cursor,
          limit: pageLimit(through - next.books.length),
          yours,
          host,
          sort,
        });
        next = { ...page, books: [...next.books, ...page.books] };
      }
      if (request !== latest.current) return;
      current.current = { place, sort, generation: request, view: next };
      setLoaded(current.current);
      setFailure(null);
    } catch (err) {
      if (request !== latest.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        current.current = null;
        setLoaded(null);
        setAttachments(null);
        setFailure(null);
      } else {
        setFailure("refresh");
      }
    } finally {
      if (request === latest.current) refreshing.current = false;
    }
  }, [enabled, local, yours, host, place, sort]);

  const append = useCallback(async () => {
    const base = current.current;
    if (!enabled || local || refreshing.current || appending.current) return;
    if (base?.place !== place || base.sort !== sort || !base.view.next_cursor) return;
    const after = base.view.next_cursor;
    appending.current = true;
    const request = latest.current;
    try {
      const page = await fetchWindowBooks({ after, limit: 40, yours, host, sort });
      if (request !== latest.current) return;
      current.current = {
        ...base,
        view: { ...page, books: [...base.view.books, ...page.books] },
      };
      setLoaded(current.current);
      setFailure((prev) => (prev === "refresh" ? prev : null));
    } catch (err) {
      if (request !== latest.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        current.current = null;
        setLoaded(null);
        setAttachments(null);
        setFailure(null);
      } else {
        setFailure((prev) => prev ?? "append");
      }
    } finally {
      if (request === latest.current) appending.current = false;
    }
  }, [enabled, local, yours, host, place, sort]);
  useEffect(() => {
    // Coalesce strict-mode's cleanup/remount pair before starting network I/O.
    let active = true;
    queueMicrotask(() => {
      if (active) void reload();
    });
    return () => {
      active = false;
      ++latest.current;
    };
  }, [reload]);
  const linked = Boolean(view?.libraries.length || view?.cards.length);
  const attachmentRequest = useRef(0);
  const attachmentPending = useRef(false);
  const readAttachments = useCallback(async () => {
    if (!linked || !visibleIds || attachmentOwner === undefined || attachmentPending.current)
      return;
    const request = ++attachmentRequest.current;
    attachmentPending.current = true;
    try {
      const next = await fetchWindowBooks({ workIds: visibleIds });
      if (
        request === attachmentRequest.current &&
        current.current?.generation === attachmentOwner
      ) {
        setAttachments({ ids: visibleIds, view: next, owner: attachmentOwner });
      }
    } catch (err) {
      if (request !== attachmentRequest.current || current.current?.generation !== attachmentOwner)
        return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        ++latest.current;
        refreshing.current = false;
        appending.current = false;
        current.current = null;
        setLoaded(null);
        setAttachments(null);
        setFailure(null);
      } else {
        setAttachments({ ids: visibleIds, owner: attachmentOwner, view: null });
      }
    } finally {
      if (request === attachmentRequest.current) attachmentPending.current = false;
    }
  }, [linked, visibleIds, attachmentOwner]);
  useEffect(() => {
    void readAttachments();
    return () => {
      ++attachmentRequest.current;
      attachmentPending.current = false;
    };
  }, [readAttachments]);
  const live = useLiveRefresh(["libraries"], reload, { pollMs: 0, enabled });
  const visibleAttachments =
    attachments && attachments.owner === attachmentOwner && attachments.ids === visibleIds
      ? attachments
      : null;
  const missingAttachments = visibleAttachments?.view === null;
  const retry =
    failure === "append"
      ? append
      : failure === "refresh" || !missingAttachments
        ? reload
        : readAttachments;
  const stale = enabled && (failure !== null || missingAttachments);
  const pollMs = live !== "open" || stale ? 60_000 : role === "owner" ? 300_000 : 0;
  useEffect(() => {
    if (!enabled || !pollMs) return;
    // Keep the existing subscription while the retry timer starts and stops.
    const timer = setInterval(() => {
      if (!refreshing.current && !appending.current) void retry();
    }, pollMs);
    return () => clearInterval(timer);
  }, [enabled, pollMs, retry]);
  const books = new Map((local ? [] : (view?.books ?? [])).map((entry) => [entry.key, entry]));
  if (visibleAttachments?.view) {
    for (const entry of visibleAttachments.view.books) books.set(entry.key, entry);
  }
  return {
    view: enabled && view ? { ...view, books: [...books.values()] } : null,
    stale,
    reload: retry,
    append,
    refreshGeneration: attachmentOwner,
    more: enabled && !local && Boolean(view?.next_cursor),
    through: view?.next_cursor ? view.books.at(-1) : undefined,
  };
}
