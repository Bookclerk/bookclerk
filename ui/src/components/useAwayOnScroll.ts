import { useEffect, useRef, useState, type RefObject } from "react";
import { scrolledPast } from "@/lib/scrolledPast";

/**
 * Follows the page an element scrolls in (`data-page-scroll`), for a bar at
 * the start of the element that leaves while the page moves on.
 *
 * @param on - Whether there is such a bar.
 * @returns The ref of the element, whose first child is the bar; whether the
 *   bar is away; and what brings it back, for when the keyboard gets there.
 */
export function useAwayOnScroll(on: boolean): {
  ref: RefObject<HTMLDivElement | null>;
  away: boolean;
  show: () => void;
} {
  const ref = useRef<HTMLDivElement | null>(null);
  const state = useRef({ at: 0, away: false });
  const [away, setAway] = useState(false);
  useEffect(() => {
    const page = ref.current?.closest("[data-page-scroll]");
    if (!on || !page) return;
    const follow = () => {
      const bar = ref.current?.firstElementChild?.clientHeight ?? 0;
      state.current = scrolledPast(state.current, page.scrollTop, bar);
      setAway(state.current.away);
    };
    page.addEventListener("scroll", follow, { passive: true });
    return () => page.removeEventListener("scroll", follow);
  }, [on]);
  const show = () => {
    state.current = { ...state.current, away: false };
    setAway(false);
  };
  return { ref, away: on && away, show };
}
