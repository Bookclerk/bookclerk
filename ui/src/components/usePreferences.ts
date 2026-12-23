import { useContext, useEffect } from "react";
import { useLatest } from "@/lib/hooks";
import {
  PreferencesContext,
  ShelvesChangeRegistrationContext,
  type PreferencesContextValue,
  type ShelvesListener,
} from "@/components/preferencesContext";

/**
 * Reads the preferences context (must be under `PreferencesProvider`).
 *
 * @returns Preferences context value.
 * @throws When used outside `PreferencesProvider`.
 */
export function usePreferences(): PreferencesContextValue {
  const ctx = useContext(PreferencesContext);
  if (!ctx) {
    throw new Error("usePreferences must be used within PreferencesProvider");
  }
  return ctx;
}

/**
 * Registers a listener invoked when a preference changes the Discover shelves.
 *
 * @param listener - Callback, or `null` to clear.
 */
export function useRegisterShelvesChangeListener(listener: ShelvesListener | null) {
  const setOnShelvesChange = useContext(ShelvesChangeRegistrationContext);
  const listenerRef = useLatest(listener);

  useEffect(() => {
    if (!setOnShelvesChange) return;
    setOnShelvesChange((read) => listenerRef.current?.(read));
    return () => setOnShelvesChange(null);
  }, [setOnShelvesChange, listenerRef]);
}
