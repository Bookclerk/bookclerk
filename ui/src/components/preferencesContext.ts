import { createContext } from "react";

import type { TasteChart } from "@/lib/api";

export type ShelvesListener = () => void;

export type PreferencesContextValue = {
  openPreferences: () => void;
  preferencesOpen: boolean;
  /**
   * The chart Preferences last saved, a new object on each save (null
   * before any), so My Taste follows a save that finishes after the
   * dialog has closed.
   */
  savedTasteChart: { chart: TasteChart } | null;
};

export const PreferencesContext = createContext<PreferencesContextValue | null>(null);

export const ShelvesChangeRegistrationContext = createContext<
  ((fn: ShelvesListener | null) => void) | null
>(null);
