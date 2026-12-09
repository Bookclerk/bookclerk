import { createContext } from "react";

import type { TasteChartState } from "@/components/tasteChartState";

export type ShelvesListener = () => void;

export type PreferencesContextValue = {
  openPreferences: () => void;
  preferencesOpen: boolean;
  /** The viewer's My Taste chart, shared with the Taste page. */
  tasteChart: TasteChartState;
};

export const PreferencesContext = createContext<PreferencesContextValue | null>(null);

export const ShelvesChangeRegistrationContext = createContext<
  ((fn: ShelvesListener | null) => void) | null
>(null);
