import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { Button } from "@/components/ui/button";
import { ThemeContext } from "@/components/useTheme";
import {
  applyResolvedTheme,
  osPrefersDark,
  readStoredTheme,
  resolveTheme,
  writeStoredTheme,
  type ThemePreference,
} from "@/lib/theme";

/** Follows the OS appearance setting while subscribed. */
function subscribeOsDark(onChange: () => void): () => void {
  const mq = window.matchMedia("(prefers-color-scheme: dark)");
  mq.addEventListener("change", onChange);
  return () => mq.removeEventListener("change", onChange);
}

/**
 * Applies the stored theme preference to `<html>` and follows OS changes
 * when the preference is `system`.
 *
 * @param props - App tree to wrap.
 */
export function ThemeProvider({ children }: { children: ReactNode }) {
  const [preference, setPreferenceState] = useState<ThemePreference>(readStoredTheme);
  const osDark = useSyncExternalStore(subscribeOsDark, osPrefersDark);

  const resolved = useMemo(() => resolveTheme(preference, osDark), [preference, osDark]);

  useEffect(() => {
    applyResolvedTheme(resolved);
  }, [resolved]);

  const setPreference = useCallback((pref: ThemePreference) => {
    writeStoredTheme(pref);
    setPreferenceState(pref);
  }, []);

  const value = useMemo(
    () => ({ preference, resolved, setPreference }),
    [preference, resolved, setPreference],
  );

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

const THEME_OPTIONS: { id: ThemePreference; label: string }[] = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

/**
 * System / Light / Dark control that writes the local (and caller-synced) preference.
 *
 * @param props - Current value, change handler, and optional compact layout.
 */
export function ThemePreferenceControl({
  value,
  onChange,
  disabled,
  compact = false,
  id,
}: {
  value: ThemePreference;
  onChange: (pref: ThemePreference) => void;
  disabled?: boolean;
  compact?: boolean;
  id?: string;
}) {
  return (
    <div id={id} role="radiogroup" aria-label="Appearance" className="flex flex-wrap gap-2">
      {THEME_OPTIONS.map((opt) => (
        <Button
          key={opt.id}
          type="button"
          role="radio"
          aria-checked={value === opt.id}
          variant={value === opt.id ? "secondary" : "ghost"}
          disabled={disabled}
          className={compact ? "h-8 px-2.5 text-xs" : undefined}
          onClick={() => onChange(opt.id)}
        >
          {opt.label}
        </Button>
      ))}
    </div>
  );
}
