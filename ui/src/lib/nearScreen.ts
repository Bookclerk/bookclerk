/**
 * Tells when an element comes within a set distance of the screen, inside a
 * page whose content scrolls in its own area.
 *
 * An `IntersectionObserver` with the viewport as its root is clipped by a
 * nested scroll area before its margin applies, so a plain `rootMargin`
 * gives no buffer there. The watch here uses the page's scroll area (marked
 * {@link PAGE_SCROLL_ATTRIBUTE}) as the root instead, with a margin measured
 * from its height, and measures again when that height changes.
 *
 * @module
 */

import { createContext } from "react";

/** The attribute that marks a page's own vertical scroll area. */
export const PAGE_SCROLL_ATTRIBUTE = "data-page-scroll";

/**
 * Whether the covers below load by distance from the screen
 * ({@link watchNearScreen}) instead of the browser's own lazy loading. A
 * long vertical list sets it; a shelf that scrolls sideways does not, since
 * its own scroller would clip the cards past its edge.
 */
export const CoversNearScreen = createContext(false);

/** One watched element. */
type Watched = {
  /** Called when the element comes near or goes away. */
  onChange: (near: boolean) => void;
  /** The last answer given, or null before the first one. */
  near: boolean | null;
};

/** The elements watched against one scroll area at one distance. */
type Watch = {
  /** Watched elements and their callbacks. */
  targets: Map<Element, Watched>;
  /** The observer at the current height. */
  observer: IntersectionObserver;
  /** Stops listening for height changes. */
  stop: () => void;
};

/** Watches by scroll area (null for the viewport), then by screens. */
const watches = new Map<Element | null, Map<number, Watch>>();

/**
 * The height of a scroll area.
 *
 * @param root - The scroll area, or null for the viewport.
 * @returns Its visible height in CSS pixels.
 */
function heightOf(root: Element | null): number {
  return root?.clientHeight || window.innerHeight;
}

/**
 * Starts a watch with no elements yet.
 *
 * @param root - The scroll area, or null for the viewport.
 * @param screens - The distance, as a fraction of the area's height.
 * @returns The watch.
 */
function startWatch(root: Element | null, screens: number): Watch {
  const targets = new Map<Element, Watched>();
  const observe = () => {
    // In pixels: a percentage margin is taken from the root's width.
    const margin = Math.round(heightOf(root) * screens);
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const watched = targets.get(entry.target);
          if (!watched || watched.near === entry.isIntersecting) continue;
          watched.near = entry.isIntersecting;
          watched.onChange(entry.isIntersecting);
        }
      },
      { root, rootMargin: `${margin}px 0px` },
    );
    for (const el of targets.keys()) observer.observe(el);
    return observer;
  };
  let height = heightOf(root);
  const measure = () => {
    const now = heightOf(root);
    if (now === height) return;
    height = now;
    watch.observer.disconnect();
    watch.observer = observe();
  };
  // The area can change height without a window resize (a header that
  // wraps, for one).
  const resized =
    root && typeof ResizeObserver !== "undefined" ? new ResizeObserver(measure) : null;
  if (resized && root) resized.observe(root);
  else window.addEventListener("resize", measure);
  const watch: Watch = {
    targets,
    observer: observe(),
    stop: () => {
      resized?.disconnect();
      window.removeEventListener("resize", measure);
    },
  };
  return watch;
}

/**
 * Watches whether an element is on screen or close to it.
 *
 * Elements in one scroll area at one distance share an observer, so a list
 * of thousands of rows costs one. An element has one watch per distance.
 *
 * @param el - The element.
 * @param screens - How far past the scroll area's edges still counts, as a
 *   fraction of its height (1 is one screen above and below).
 * @param onChange - Called with the first answer and then whenever it
 *   changes. Without `IntersectionObserver` it is called once with true.
 * @returns A function that ends the watch.
 */
export function watchNearScreen(
  el: Element,
  screens: number,
  onChange: (near: boolean) => void,
): () => void {
  if (typeof IntersectionObserver === "undefined") {
    onChange(true);
    return () => {};
  }
  const root = el.closest(`[${PAGE_SCROLL_ATTRIBUTE}]`);
  const byScreens = watches.get(root) ?? new Map<number, Watch>();
  watches.set(root, byScreens);
  const watch = byScreens.get(screens) ?? startWatch(root, screens);
  byScreens.set(screens, watch);
  const watched: Watched = { onChange, near: null };
  watch.targets.set(el, watched);
  watch.observer.observe(el);
  return () => {
    if (watch.targets.get(el) !== watched) return;
    watch.targets.delete(el);
    watch.observer.unobserve(el);
    if (watch.targets.size > 0) return;
    watch.observer.disconnect();
    watch.stop();
    byScreens.delete(screens);
    if (byScreens.size === 0) watches.delete(root);
  };
}
