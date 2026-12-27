import { useCallback, useEffect, useMemo, useState } from "react";
import {
  isApiError,
  listConfigNodes,
  listUsers,
  type ConfigNodeView,
  type ListedUser,
  type NodeCapabilities,
} from "@/lib/api";
import { mergeBranches, type Branch } from "@/lib/branches";
import { useLatest, useLoad } from "@/lib/hooks";
import {
  fetchBranchSettings,
  joinErrorMessage,
  listSharedBranches,
  type BranchSettingsView,
} from "@/lib/join";
import { useLiveRefresh } from "@/lib/live";
import type { SettingsAccess } from "@/lib/settingsPages";

/** How often to read again while the live socket is down: branches report every 15 s. */
const REFRESH_MS = 15_000;

/** Read again while the socket is up too, so a branch that went quiet shows as offline. */
const OPEN_REFRESH_MS = 60_000;

/** This library's branches and what may be done with them. */
export interface Branches {
  /** Every branch this session may see; `null` until the first answer. */
  branches: Branch[] | null;
  /** What this session may change on the branches it manages. */
  capabilities: NodeCapabilities | null;
  /** How new branches join; `null` when this session may not see it. */
  settings: BranchSettingsView | null;
  /** Active patrons who may be made an owner. */
  owners: ListedUser[];
  /** While a change is being saved. */
  busy: boolean;
  /** What went wrong with the last change, or with reading. */
  error: string | null;
  /** Reads everything again. */
  refresh: () => Promise<void>;
  /**
   * Makes a change and reads everything again.
   *
   * @param change - The request.
   * @param refused - Says what a 401 means where it does not end the session.
   */
  run: (change: () => Promise<unknown>, refused?: string) => Promise<void>;
}

/**
 * Reads this library's branches and keeps them current.
 *
 * @param access - What the session may see.
 * @param onSessionExpired - Called when the session has ended.
 * @returns See {@link Branches}.
 */
export function useBranches(access: SettingsAccess, onSessionExpired: () => void): Branches {
  const { hasNodes, ownsLibrary } = access;
  const [managed, setManaged] = useState<ConfigNodeView[] | null>(null);
  const [shared, setShared] = useState<ConfigNodeView[]>([]);
  const [settings, setSettings] = useState<BranchSettingsView | null>(null);
  const [capabilities, setCapabilities] = useState<NodeCapabilities | null>(null);
  const [owners, setOwners] = useState<ListedUser[]>([]);
  const [busy, setBusy] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const expired = useLatest(onSessionExpired);

  const refresh = useCallback(async () => {
    // Each list stands on its own: one that fails leaves the others shown.
    const [nodes, sharedNodes, joining] = await Promise.allSettled([
      hasNodes ? listConfigNodes() : null,
      ownsLibrary ? listSharedBranches() : null,
      ownsLibrary ? fetchBranchSettings() : null,
    ]);
    const failures = [nodes, sharedNodes, joining].flatMap((result): unknown[] =>
      result.status === "rejected" ? [result.reason] : [],
    );
    if (failures.some((failure) => isApiError(failure) && failure.status === 401)) {
      expired.current();
      return;
    }
    if (nodes.status === "fulfilled") {
      setManaged(nodes.value?.nodes ?? []);
      setCapabilities(nodes.value?.capabilities ?? null);
    } else if (ownsLibrary && failures.length < 3) {
      // Show what the other lists know; an earlier answer stays.
      setManaged((known) => known ?? []);
    }
    if (sharedNodes.status === "fulfilled") setShared(sharedNodes.value?.nodes ?? []);
    if (joining.status === "fulfilled") setSettings(joining.value);
    setLoadError(
      failures.length > 0
        ? joinErrorMessage(failures[0], "Some of the branches could not be read.")
        : null,
    );
  }, [expired, hasNodes, ownsLibrary]);

  useLoad(refresh);
  useLiveRefresh(["nodes"], refresh, { pollMs: REFRESH_MS, openPollMs: OPEN_REFRESH_MS });

  // Any active patron may own a branch; the server refuses one turned off.
  const assigns = capabilities?.can_assign_owner ?? false;
  useEffect(() => {
    if (!assigns) return;
    listUsers()
      .then((users) => setOwners(users.filter((user) => user.status === "active")))
      .catch(() => setOwners([]));
  }, [assigns]);

  const run = useCallback(
    async (change: () => Promise<unknown>, refused?: string) => {
      setBusy(true);
      setActionError(null);
      try {
        await change();
        await refresh();
      } catch (err) {
        if (isApiError(err) && err.status === 401) {
          // Reading again signs out only when the session itself has ended.
          if (refused === undefined) expired.current();
          else {
            await refresh();
            setActionError(refused);
          }
          return;
        }
        // A change of two parts may have stored the first: show what holds now.
        await refresh();
        setActionError(joinErrorMessage(err, "That could not be saved."));
      } finally {
        setBusy(false);
      }
    },
    [expired, refresh],
  );

  const branches = useMemo(
    () => (managed === null ? null : mergeBranches(managed, shared, settings?.branches ?? [])),
    [managed, shared, settings],
  );
  return {
    branches,
    capabilities,
    settings,
    owners,
    busy,
    error: actionError ?? loadError,
    refresh,
    run,
  };
}
