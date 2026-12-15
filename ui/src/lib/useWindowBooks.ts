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
import { useLoad } from "./hooks";

/**
 * @param previous - A page in the displayed linked view.
 * @param next - A newly fetched page of the same selection.
 * @returns Whether both pages report the same inventory revision and sharing settings.
 */
function sameWindowScope(previous: WindowBooks, next: WindowBooks): boolean {
  return (
    previous.revision === next.revision &&
    JSON.stringify(previous.libraries) === JSON.stringify(next.libraries) &&
    JSON.stringify(previous.cards) === JSON.stringify(next.cards)
  );
}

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
  /**
   * True while no read has answered the current role, place, sort and
   * search yet, so an empty `view` means "not known", not "no matches".
   */
  pending: boolean;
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
 * @param q - Search applied before paging standalone linked books.
 * @param visibleIds - Visible local work ids requested for their attachments.
 * @returns The view, whether it is stale, and a reload.
 */
export function useWindowBooks(
  role: AuthRole | undefined,
  place: LibraryPlace,
  sort: WorkSort,
  q: string | undefined,
  visibleIds: string,
): WindowBooksState {
  const enabled = canChangeBranchSharing(role);
  const [loaded, setLoaded] = useState<{
    role: AuthRole | undefined;
    place: LibraryPlace;
    sort: WorkSort;
    q: string | undefined;
    generation: number;
    view: WindowBooks;
  } | null>(null);
  const view =
    enabled &&
    loaded &&
    loaded.role === role &&
    loaded.place === place &&
    loaded.sort === sort &&
    loaded.q === q
      ? loaded.view
      : null;
  const attachmentOwner = view ? loaded?.generation : undefined;
  // The request a read last finished answering (with a view, a denial or a
  // failure); a different current request is still pending.
  const asked = JSON.stringify([role, place, sort, q ?? null]);
  const [settled, setSettled] = useState<string | null>(null);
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
  const clearView = useCallback(() => {
    current.current = null;
    setLoaded(null);
    setAttachments(null);
    setSettled(null);
  }, []);
  const reload = useCallback(async () => {
    const answers = JSON.stringify([role, place, sort, q ?? null]);
    const request = ++latest.current;
    const previous = current.current;
    const base =
      previous?.place === place &&
      previous.sort === sort &&
      previous.role === role &&
      previous.q === q
        ? previous
        : null;
    const interruptedAppend = appending.current;
    refreshing.current = enabled;
    appending.current = false;
    if (!enabled) {
      clearView();
      setFailure(null);
      setSettled(answers);
      return;
    }
    try {
      const through = local ? 0 : (base?.view.books.length ?? 0);
      // Revision-aware views need only the first 40 rows to check freshness.
      // A legacy view still reads back to its previous scroll position.
      const readFirst = (limit: number) =>
        fetchWindowBooks(local ? { workIds: "" } : { limit, yours, host, sort, q });
      let next = await readFirst(base?.view.revision ? 40 : pageLimit(through));
      if (request !== latest.current) return;
      if (base && next.revision && sameWindowScope(base.view, next)) {
        // All appended pages belong to this snapshot. An interrupted append
        // still needs to wake the sentinel so it can retry the retained cursor.
        if (interruptedAppend) {
          current.current = { ...base, generation: request };
          setLoaded(current.current);
        }
        setFailure((prev) => (prev === "append" ? prev : null));
        setSettled(answers);
        return;
      }
      if (base && !sameWindowScope(base.view, next)) clearView();
      while (next.next_cursor && next.books.length < through) {
        const page = await fetchWindowBooks({
          after: next.next_cursor,
          limit: pageLimit(through - next.books.length),
          yours,
          host,
          sort,
          q,
        });
        if (request !== latest.current) return;
        if (!sameWindowScope(next, page)) {
          // A writer or a link change overtook the replay. Start once from
          // a fresh authorized first page instead of combining snapshots.
          clearView();
          next = await readFirst(40);
          if (request !== latest.current) return;
          break;
        }
        next = { ...page, books: [...next.books, ...page.books] };
      }
      current.current = { role, place, sort, q, generation: request, view: next };
      setLoaded(current.current);
      setFailure(null);
      setSettled(answers);
    } catch (err) {
      if (request !== latest.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        clearView();
        setFailure(null);
      } else {
        setFailure("refresh");
      }
      setSettled(answers);
    } finally {
      if (request === latest.current) refreshing.current = false;
    }
  }, [enabled, role, local, yours, host, place, sort, q, clearView]);

  const append = useCallback(async () => {
    const base = current.current;
    if (!enabled || local || refreshing.current || appending.current) return;
    if (
      base?.place !== place ||
      base.role !== role ||
      base.sort !== sort ||
      base.q !== q ||
      !base.view.next_cursor
    )
      return;
    const after = base.view.next_cursor;
    appending.current = true;
    const request = latest.current;
    try {
      const page = await fetchWindowBooks({ after, limit: 40, yours, host, sort, q });
      if (request !== latest.current) return;
      if (!sameWindowScope(base.view, page)) {
        // This cursor belongs to a different inventory or access context.
        clearView();
        await reload();
        return;
      }
      current.current = {
        ...base,
        // Membership is unchanged, so keep the link arrays used to scope
        // local-candidate attachment lookups across this append.
        view: {
          ...base.view,
          next_cursor: page.next_cursor,
          books: [...base.view.books, ...page.books],
        },
      };
      setLoaded(current.current);
      setFailure((prev) => (prev === "refresh" ? prev : null));
    } catch (err) {
      if (request !== latest.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        clearView();
        setFailure(null);
      } else {
        setFailure((prev) => prev ?? "append");
      }
    } finally {
      if (request === latest.current) appending.current = false;
    }
  }, [enabled, role, local, yours, host, place, sort, q, clearView, reload]);
  useEffect(() => {
    // Coalesce strict-mode's cleanup/remount pair before starting network I/O.
    let active = true;
    queueMicrotask(() => {
      if (active) void reload();
    });
    // A request counter, not a DOM node: the cleanup bumps the live count so
    // an answer still in flight is dropped.
    const requests = latest;
    return () => {
      active = false;
      ++requests.current;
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
        clearView();
        setFailure(null);
      } else {
        setAttachments({ ids: visibleIds, owner: attachmentOwner, view: null });
      }
    } finally {
      if (request === attachmentRequest.current) attachmentPending.current = false;
    }
  }, [linked, visibleIds, attachmentOwner, clearView]);
  // A new read drops the last one's answer (the counter is not a DOM node,
  // so the cleanup bumps the live count). Declared before the read, whose
  // effect it must not outlive.
  useEffect(() => {
    const requests = attachmentRequest;
    const pending = attachmentPending;
    return () => {
      ++requests.current;
      pending.current = false;
    };
  }, [readAttachments]);
  useLoad(readAttachments);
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
    pending: enabled && !local && settled !== asked,
  };
}
