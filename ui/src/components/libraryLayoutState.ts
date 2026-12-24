import { useCallback, useState } from "react";

/** Narrowest a cover may be in the Library's grid, in CSS pixels at 1440 px or less; a wider window adds to it. */
export const MIN_COVER_PX = 120;
/** Widest a cover may be in the Library's grid, in CSS pixels at 1440 px or less; a wider window adds to it. */
export const MAX_COVER_PX = 280;
/** A cover's width until the viewer picks another. */
const DEFAULT_COVER_PX = 160;
/** Where this browser keeps the width; a screen's size is the device's, not the person's. */
const COVER_KEY = "bookclerk.libraryCoverPx";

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
