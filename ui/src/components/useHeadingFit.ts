import { useLayoutEffect, useRef, type RefObject } from "react";
import { headingFit } from "@/lib/headingFit";

/**
 * Places a page's tabs by the room there is: beside its name while they fit
 * there, else under it, and the layouts' names only where they fit too. The
 * heading (a `group/heading`) carries the answer as `data-tabs` (`beside` or
 * `below`) and `data-labels` (`full` or `icons`), set before the browser
 * paints. A phone keeps its tabs out of the heading, and there is
 * nothing to place. The heading holds the name, the tabs and the actions, in that order.
 *
 * @param tabs - The tabs, as text that changes when they do.
 * @returns The ref of the heading.
 */
export function useHeadingFit(tabs: string): RefObject<HTMLDivElement | null> {
  const ref = useRef<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    void tabs;
    const heading = ref.current;
    const [name, row, actions] = heading?.children ?? [];
    if (!heading || !name || !row || !actions) return;
    const width = (element: Element) => element.getBoundingClientRect().width;
    const fit = () => {
      // Nothing to measure while another page covers this one.
      if (heading.clientWidth === 0) return;
      // Each part takes the width it needs while it is measured, and the
      // heading keeps its height, so what is under it does not scroll.
      heading.style.height = `${heading.offsetHeight}px`;
      heading.dataset.tabs = "beside";
      heading.dataset.labels = "icons";
      const icons = width(actions);
      heading.dataset.labels = "full";
      const next = headingFit({
        room: heading.clientWidth,
        gap: Number.parseFloat(getComputedStyle(heading).columnGap) || 0,
        name: width(name),
        tabs: width(row),
        actions: { full: width(actions), icons },
      });
      heading.dataset.tabs = next.tabs;
      heading.dataset.labels = next.labels;
      heading.style.height = "";
    };
    fit();
    // The heading's width follows the window; the others change with their
    // words and once the page's typeface has loaded.
    const observer = new ResizeObserver(fit);
    for (const element of [heading, name, actions]) observer.observe(element);
    return () => observer.disconnect();
  }, [tabs]);
  return ref;
}
