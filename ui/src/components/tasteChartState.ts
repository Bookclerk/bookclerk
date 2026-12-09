import { useCallback, useMemo, useRef, useState } from "react";

import { fetchPreferences, patchPreferences, type TasteChart } from "@/lib/api";

/** The viewer's My Taste chart, shared by every control that shows or sets it. */
export type TasteChartState = {
  /** The chart shown: the last one chosen, or the stored one once read. */
  chart: TasteChart;
  /** Whether a chosen chart is still being saved. */
  saving: boolean;
  /** Reads the stored chart; a read that a choice overtakes is dropped. */
  load: () => void;
  /**
   * Shows `next` at once and saves it. Only the newest choice settles what
   * is shown; a failed save puts back what was shown before it.
   *
   * @throws The save's error, after rolling back.
   */
  choose: (next: TasteChart) => Promise<void>;
};

/**
 * Holds the viewer's chart so that choices and reads from the Taste page
 * and from Preferences settle in the order they were made: a read started
 * before or during a save never shows the old chart over the new one, and
 * an older save that finishes late never replaces a newer choice.
 *
 * @returns The chart and the calls that read and change it.
 */
export function useTasteChartState(): TasteChartState {
  const [chart, setChart] = useState<TasteChart>("treemap");
  const [saves, setSaves] = useState(0);
  const shown = useRef<TasteChart>("treemap");
  /** Bumped by each choice, so a reply can tell whether one came after it. */
  const choices = useRef(0);
  /** Saves still in flight; a read taken during one may be stale. */
  const pending = useRef(0);

  const show = useCallback((next: TasteChart) => {
    shown.current = next;
    setChart(next);
  }, []);

  const load = useCallback(() => {
    const at = choices.current;
    if (pending.current > 0) return;
    void fetchPreferences()
      .then((prefs) => {
        if (choices.current === at && pending.current === 0) show(prefs.taste_chart);
      })
      .catch(() => {
        // The chart shown stands.
      });
  }, [show]);

  const choose = useCallback(
    async (next: TasteChart) => {
      choices.current += 1;
      const at = choices.current;
      const prev = shown.current;
      pending.current += 1;
      setSaves((n) => n + 1);
      show(next);
      try {
        const saved = (await patchPreferences({ taste_chart: next })).taste_chart;
        if (choices.current === at) show(saved);
      } catch (err) {
        if (choices.current === at) show(prev);
        throw err;
      } finally {
        pending.current -= 1;
        setSaves((n) => n - 1);
      }
    },
    [show],
  );

  return useMemo(() => ({ chart, saving: saves > 0, load, choose }), [chart, saves, load, choose]);
}
