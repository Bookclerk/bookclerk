import { useEffect, useState } from "react";
import {
  fetchLibraryStatus,
  isApiError,
  type ObservabilityAnswer,
  type ObservabilityPartialNode,
} from "@/lib/api";
import { branchName } from "@/lib/branches";
import { useLatest } from "@/lib/hooks";
import type { Chart, PanelUnit } from "@/lib/observability";

/** What a read of the observability store shows. */
export interface StoreRead<T> {
  /** The last answer; `null` before the first. It stays while the next is read. */
  value: T | null;
  /** Why the last read failed. */
  error: string | null;
  /** The answer does not belong to what is asked for now: one is on its way. */
  busy: boolean;
}

/** A chart, or why there is none. */
export type ChartOutcome =
  { chart: Chart; unit: PanelUnit | "value"; error: null } | { chart: null; error: string };

/** Records, or why there are none. */
export type ListOutcome =
  { answer: ObservabilityAnswer; error: null } | { answer: null; error: string };

/**
 * Words for a failed request.
 *
 * @param err - What was thrown. An expired sign-in is thrown again, for
 *   {@link useStoreRead} to end the session.
 * @returns A sentence for the page.
 */
export function failure(err: unknown): string {
  if (isApiError(err) && err.status === 401) throw err;
  if (isApiError(err) && err.status === 404) return "No observability store runs on this branch.";
  return err instanceof Error ? err.message : "The store did not answer.";
}

/**
 * Reads from the observability store whenever `key` changes. A newer read,
 * or leaving the page, ends the one in flight, so a late answer never lands.
 *
 * @param key - What the answer depends on; `null` reads nothing and keeps
 *   what was last shown, for a tab that is out of sight.
 * @param read - Asks the store; it sees the latest props and state.
 * @param onExpired - Called when nobody is signed in any more.
 * @returns What to show.
 */
export function useStoreRead<T>(
  key: string | null,
  read: (signal: AbortSignal) => Promise<T>,
  onExpired: () => void,
): StoreRead<T> {
  const [last, setLast] = useState<{ key: string | null; value: T | null; error: string | null }>({
    key: null,
    value: null,
    error: null,
  });
  const latest = useLatest({ read, onExpired });
  useEffect(() => {
    if (key === null) return;
    const controller = new AbortController();
    void (async () => {
      try {
        const value = await latest.current.read(controller.signal);
        if (!controller.signal.aborted) setLast({ key, value, error: null });
      } catch (err) {
        if (controller.signal.aborted) return;
        if (isApiError(err) && err.status === 401) {
          latest.current.onExpired();
          return;
        }
        const error = failure(err);
        setLast((before) => ({ key, value: before.value, error }));
      }
    })();
    return () => controller.abort();
  }, [key, latest]);
  const busy = key !== null && last.key !== key;
  return { value: last.value, error: busy ? null : last.error, busy };
}

/**
 * Puts the branches missing from several answers together.
 *
 * @param answers - The answers' missing branches.
 * @returns Each branch once, with the first reason given for it.
 */
export function missingFrom(
  answers: readonly (readonly ObservabilityPartialNode[])[],
): ObservabilityPartialNode[] {
  const missing = new Map<string, ObservabilityPartialNode>();
  for (const node of answers.flat()) if (!missing.has(node.node)) missing.set(node.node, node);
  return [...missing.values()];
}

/**
 * The names of the branches this session may see, read only when something
 * names one by its id.
 *
 * @param wanted - Whether a name is needed.
 * @returns Names by id; empty until read, and when they cannot be.
 */
export function useBranchNames(wanted: boolean): ReadonlyMap<string, string> {
  const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
  useEffect(() => {
    if (!wanted) return;
    let gone = false;
    fetchLibraryStatus().then(
      ({ nodes }) => {
        if (gone) return;
        setNames(
          new Map(
            nodes.map((node) => [
              node.node_id,
              branchName({ id: node.node_id, node, books: null, editable: false }),
            ]),
          ),
        );
      },
      // The ids are shown instead.
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [wanted]);
  return names;
}
