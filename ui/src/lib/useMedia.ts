import { useCallback, useSyncExternalStore } from "react";

/**
 * Whether a media query matches now, following it as the window changes.
 *
 * For the few places that mount something else on a narrow screen; what
 * only looks different belongs in CSS.
 *
 * @param query - The query, such as `(min-width: 64rem)`.
 * @returns True while it matches.
 */
export function useMedia(query: string): boolean {
  const subscribe = useCallback(
    (onChange: () => void) => {
      const media = window.matchMedia(query);
      media.addEventListener("change", onChange);
      return () => media.removeEventListener("change", onChange);
    },
    [query],
  );
  return useSyncExternalStore(subscribe, () => window.matchMedia(query).matches);
}
