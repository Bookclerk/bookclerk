import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError, type WorkSort } from "@/lib/api";
import { fetchWindowBooks, type WindowBooks, type WindowEntryView } from "@/lib/join";
import type { LibraryPlace } from "@/lib/libraryMerge";
import { useLiveRefresh } from "@/lib/live";

/** The books of other libraries the Library list merges in. */
export interface WindowBooksState {
  /** The last view read; `null` before the first read or when not allowed. */
  view: WindowBooks | null;
  /** True when the last refresh failed and `view` is the one before it. */
  stale: boolean;
  /** Reads the view again. */
  reload: () => Promise<void>;
  /** Whether the current linked view has another page. */
  more: boolean;
  /** Last ordered remote entry while more pages remain. */
  through?: WindowEntryView;
  /** Appends the next stable keyset page. */
  append: () => Promise<void>;
}

/**
 * Reads the books of every library this server is a branch of or holds a
 * library card for (`GET /api/config/join/window`), again whenever the
 * `libraries` live topic changes, and every minute while the live socket
 * is down.
 *
 * A caller who may not read the view (only the operator or an Owner may)
 * gets `view: null`. A refresh that fails for another reason keeps the
 * view it has and sets `stale`.
 *
 * @param enabled - False to read nothing (the caller may not read it).
 * @param place - Which linked books are needed for the current view.
 * @param sort - Order in the current Library view.
 * @param visibleIds - Visible local work ids requested for their attachments.
 * @returns The view, whether it is stale, and a reload.
 */
export function useWindowBooks(
  enabled: boolean,
  place: LibraryPlace,
  sort: WorkSort,
  visibleIds: string,
): WindowBooksState {
  const [loaded, setLoaded] = useState<{
    place: LibraryPlace;
    sort: WorkSort;
    view: WindowBooks;
  } | null>(null);
  const view = enabled && loaded?.place === place && loaded.sort === sort ? loaded.view : null;
  const [stale, setStale] = useState(false);
  // Only the latest refresh may change the view, so an older answer that
  // arrives late never replaces a newer one.
  const latest = useRef(0);

  const cursor = useRef<string | undefined>(undefined);
  const pageBusy = useRef(false);
  const local = place === "this";
  const yours = place === "yours";
  const host = place.startsWith("host:") ? place.slice(5) : undefined;
  const [attachments, setAttachments] = useState<{
    ids: string;
    view: WindowBooks;
    owner: WindowBooks;
  } | null>(null);
  const reload = useCallback(async () => {
    const request = ++latest.current;
    cursor.current = undefined;
    if (!enabled) return;
    try {
      const next = local
        ? await fetchWindowBooks({ workIds: "" })
        : await fetchWindowBooks({ limit: 40, yours, host, sort });
      if (request !== latest.current) return;
      setLoaded({ place, sort, view: next });
      cursor.current = next.next_cursor;
      setStale(false);
    } catch (err) {
      if (request !== latest.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        setLoaded(null);
        setAttachments(null);
        setStale(false);
      } else {
        setStale(true);
      }
    }
  }, [enabled, local, yours, host, place, sort]);

  const append = useCallback(async () => {
    const after = cursor.current;
    if (!enabled || local || !after || pageBusy.current) return;
    pageBusy.current = true;
    const request = latest.current;
    try {
      const page = await fetchWindowBooks({ after, limit: 40, yours, host, sort });
      if (request !== latest.current) return;
      cursor.current = page.next_cursor;
      setLoaded((prev) => ({
        place,
        sort,
        view: { ...page, books: [...(prev?.view.books ?? []), ...page.books] },
      }));
      setStale(false);
    } catch (err) {
      if (request !== latest.current) return;
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        cursor.current = undefined;
        setLoaded(null);
        setAttachments(null);
      } else {
        setStale(true);
      }
    } finally {
      pageBusy.current = false;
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
    };
  }, [reload]);
  const linked = Boolean(view?.libraries.length || view?.cards.length);
  useEffect(() => {
    let active = true;
    if (enabled && linked && visibleIds && view) {
      void fetchWindowBooks({ workIds: visibleIds })
        .then((next) => {
          if (active) setAttachments({ ids: visibleIds, view: next, owner: view });
        })
        .catch(() => {
          if (active) setAttachments(null);
        });
    }
    return () => {
      active = false;
    };
  }, [enabled, linked, visibleIds, view]);
  useLiveRefresh(["libraries"], reload, { pollMs: 60_000, enabled });
  const books = new Map((local ? [] : (view?.books ?? [])).map((entry) => [entry.key, entry]));
  if (attachments?.owner === view && attachments.ids === visibleIds) {
    for (const entry of attachments.view.books) books.set(entry.key, entry);
  }
  return {
    view: enabled && view ? { ...view, books: [...books.values()] } : null,
    stale: enabled && stale,
    reload,
    append,
    more: enabled && !local && Boolean(view?.next_cursor),
    through: view?.next_cursor ? view.books.at(-1) : undefined,
  };
}
