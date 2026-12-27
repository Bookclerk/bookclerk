import { useCallback, useEffect, useRef, useState } from "react";
import {
  fetchPreferences,
  patchPreferences,
  type DiscoverLayout,
  type LibraryLayout,
  type StoreSearchLayout,
  type UserPreferences,
} from "@/lib/api";
import { lookupGeneration } from "@/lib/lookupCache";

/** The preferences that hold how a page is laid out, with their values. */
export interface LayoutPreferences {
  /** The Library's titles. */
  library_layout: LibraryLayout;
  /** A store search's results. */
  store_search_layout: StoreSearchLayout;
  /** Discover's suggestions. */
  discover_layout: DiscoverLayout;
}

/** A page's layout until the stored one is read, or when it cannot be. */
const USUAL: LayoutPreferences = {
  library_layout: "shelves",
  store_search_layout: "covers",
  discover_layout: "spotlight",
};

/**
 * The layout saves of this page, one after another. Shared by every visit
 * to a page, so one made on an earlier visit cannot land after, and undo,
 * one made since.
 */
const saves = {
  /** How many choices were made for each page; only the last is worth saving. */
  made: { library_layout: 0, store_search_layout: 0, discover_layout: 0 } satisfies Record<
    keyof LayoutPreferences,
    number
  >,
  /** Settles once every save so far has. */
  done: Promise.resolve(),
};

/**
 * Reads the preferences once every layout choice made so far is saved, so
 * the answer never holds the layout from before one of them.
 *
 * @returns The viewer's preferences.
 */
export function readSavedPreferences(): Promise<UserPreferences> {
  return saves.done.then(() => fetchPreferences());
}

/** How the viewer looks at a page. */
export type LayoutState<L> = {
  /** The layout shown; null until the stored one is read. */
  layout: L | null;
  /** Shows a layout at once and keeps it for the person's other devices. */
  choose: (next: L) => void;
  /** Whether the last choice could not be saved, so it holds for this visit only. */
  saveFailed: boolean;
};

/**
 * Holds the viewer's layout of a page. A choice shows at once, and choices
 * save one after another so the last one made is the one kept; a read that
 * a choice overtakes is dropped.
 *
 * @param key - The preference that keeps it.
 * @param read - Reads the preferences, on mount only; a page that needs
 *   them for more passes its own read so they are asked for once.
 * @returns The layout and the call that changes it.
 */
export function useLayoutPreference<K extends keyof LayoutPreferences>(
  key: K,
  read: () => Promise<UserPreferences> = readSavedPreferences,
): LayoutState<LayoutPreferences[K]> {
  const [layout, setLayout] = useState<LayoutPreferences[K] | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);
  const chosen = useRef(false);
  const readRef = useRef(read);

  useEffect(() => {
    let current = true;
    void readRef
      .current()
      .then((prefs): LayoutPreferences[K] => prefs[key])
      // Without the stored choice the page still opens, on its usual layout.
      .catch(() => USUAL[key])
      .then((stored) => {
        if (current && !chosen.current) setLayout(stored);
      });
    return () => {
      current = false;
    };
  }, [key]);

  const choose = useCallback(
    (next: LayoutPreferences[K]) => {
      const at = ++saves.made[key];
      // A save still waiting when the viewer signs out is not the next one's.
      const viewer = lookupGeneration();
      chosen.current = true;
      setLayout(next);
      setSaveFailed(false);
      saves.done = saves.done.then(async () => {
        if (saves.made[key] !== at || lookupGeneration() !== viewer) return;
        try {
          await patchPreferences({ [key]: next });
        } catch {
          if (saves.made[key] === at) setSaveFailed(true);
        }
      });
    },
    [key],
  );

  return { layout, choose, saveFailed };
}
