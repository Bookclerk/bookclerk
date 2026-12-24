import { lookupGeneration } from "@/lib/lookupCache";
import { useCallback, useEffect, useRef, useState } from "react";
import { fetchPreferences, patchPreferences, type LibraryLayout } from "@/lib/api";

/** Narrowest a cover may be in the Library's grid, in CSS pixels at 1440 px or less; a wider window adds to it. */
export const MIN_COVER_PX = 120;
/** Widest a cover may be in the Library's grid, in CSS pixels at 1440 px or less; a wider window adds to it. */
export const MAX_COVER_PX = 280;
/** A cover's width until the viewer picks another. */
const DEFAULT_COVER_PX = 160;
/** Where this browser keeps the width; a screen's size is the device's, not the person's. */
const COVER_KEY = "bookclerk.libraryCoverPx";

/**
 * The layout saves of this page, one after another. Shared by every visit
 * to the Library, so one made on an earlier visit cannot land after, and
 * undo, one made since.
 */
const saves = {
  /** How many choices were made; only the last one is worth saving. */
  made: 0,
  /** Settles once every save so far has. */
  done: Promise.resolve(),
};

/** How the viewer looks at the Library. */
export type LibraryLayoutState = {
  /** The layout shown; null until the stored one is read. */
  layout: LibraryLayout | null;
  /** Shows a layout at once and keeps it for the person's other devices. */
  choose: (next: LibraryLayout) => void;
  /** Whether the last choice could not be saved, so it holds for this visit only. */
  saveFailed: boolean;
};

/**
 * Holds the viewer's Library layout. A choice shows at once, and choices
 * save one after another so the last one made is the one kept; a read that
 * a choice overtakes is dropped.
 *
 * @returns The layout and the call that changes it.
 */
export function useLibraryLayoutState(): LibraryLayoutState {
  const [layout, setLayout] = useState<LibraryLayout | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);
  const chosen = useRef(false);

  useEffect(() => {
    let current = true;
    void saves.done
      .then(() => fetchPreferences())
      .then((prefs) => prefs.library_layout)
      // Without the stored choice the Library still opens, on its usual layout.
      .catch((): LibraryLayout => "shelves")
      .then((stored) => {
        if (current && !chosen.current) setLayout(stored);
      });
    return () => {
      current = false;
    };
  }, []);

  const choose = useCallback((next: LibraryLayout) => {
    const at = ++saves.made;
    // A save still waiting when the viewer signs out is not the next one's.
    const viewer = lookupGeneration();
    chosen.current = true;
    setLayout(next);
    setSaveFailed(false);
    saves.done = saves.done.then(async () => {
      if (saves.made !== at || lookupGeneration() !== viewer) return;
      try {
        await patchPreferences({ library_layout: next });
      } catch {
        if (saves.made === at) setSaveFailed(true);
      }
    });
  }, []);

  return { layout, choose, saveFailed };
}

/**
 * The cover width this browser remembers for the Library's grid.
 *
 * @returns The width in CSS pixels, and a setter that remembers it.
 */
export function useCoverWidth(): [number, (px: number) => void] {
  const [width, setWidth] = useState(() => {
    let stored = Number.NaN;
    try {
      stored = Number.parseInt(window.localStorage.getItem(COVER_KEY) ?? "", 10);
    } catch {
      // Storage can be turned off; the usual width stands.
    }
    return stored >= MIN_COVER_PX && stored <= MAX_COVER_PX ? stored : DEFAULT_COVER_PX;
  });
  const keep = useCallback((px: number) => {
    setWidth(px);
    try {
      window.localStorage.setItem(COVER_KEY, String(px));
    } catch {
      // It holds for this visit.
    }
  }, []);
  return [width, keep];
}
