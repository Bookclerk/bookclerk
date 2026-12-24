import { createContext } from "react";

import type { TasteChartState } from "@/components/tasteChartState";

/**
 * Told why the Discover shelves should be read again: `load` when only which
 * rows show changed, `refresh` when the daemon ranks them again.
 */
export type ShelvesListener = (read: "load" | "refresh") => void;

export type PreferencesContextValue = {
  openPreferences: () => void;
  preferencesOpen: boolean;
  /** The viewer's My Taste chart, shared with the Taste page. */
  tasteChart: TasteChartState;
  /** Whether books show their taste match; false too until that is known. */
  tasteMatchShown: boolean;
};

export const PreferencesContext = createContext<PreferencesContextValue | null>(null);

export const ShelvesChangeRegistrationContext = createContext<
  ((fn: ShelvesListener | null) => void) | null
>(null);
