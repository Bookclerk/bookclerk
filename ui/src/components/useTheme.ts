import { createContext, useContext } from "react";
import type { ResolvedTheme, ThemePreference } from "@/lib/theme";

/** What `ThemeProvider` shares with the app. */
export type ThemeContextValue = {
  /** The stored choice: `system`, `light` or `dark`. */
  preference: ThemePreference;
  /** The appearance in effect after resolving `system` against the OS. */
  resolved: ResolvedTheme;
  /** Stores a new choice and applies it. */
  setPreference: (pref: ThemePreference) => void;
};

/** The theme context `ThemeProvider` fills; `null` outside it. */
export const ThemeContext = createContext<ThemeContextValue | null>(null);

/**
 * Reads the theme context (must be under `ThemeProvider`).
 *
 * @returns Preference, resolved appearance, and setter.
 * @throws When used outside `ThemeProvider`.
 */
export function useTheme(): ThemeContextValue {
  const ctx = useContext(ThemeContext);
  if (!ctx) {
    throw new Error("useTheme must be used within ThemeProvider");
  }
  return ctx;
}

/**
 * True when the SPA has resolved to the dark appearance.
 *
 * @returns Whether `html.dark` should be active.
 */
export function useResolvedDark(): boolean {
  return useTheme().resolved === "dark";
}
