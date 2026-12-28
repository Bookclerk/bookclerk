/**
 * Picks the size of a cover to load from the size it is drawn at.
 *
 * The daemon serves each cover in the sizes of {@link COVER_EDGES}. A
 * component measures its frame with {@link useCoverSize} and asks for the
 * smallest one that covers the frame's pixels, so no caller has to know how
 * large its covers end up on a wide window or a high-density screen.
 *
 * @module
 */

import { useEffect, useState, type RefObject } from "react";
import { COVER_EDGES, type CoverSize } from "@/lib/api";

/** The size where the browser cannot measure an element. */
const UNMEASURED: CoverSize = 360;

/**
 * The smallest cover size that covers a frame.
 *
 * @param edge - The frame's longer side, in CSS pixels.
 * @param density - Screen pixels per CSS pixel.
 * @returns The size to load; the full image beyond the largest fixed one.
 */
export function coverSizeFor(edge: number, density: number): CoverSize {
  // Zoomed-out windows have fractional sizes; half a pixel over is not blur.
  const pixels = edge * density - 0.5;
  return COVER_EDGES.find((size) => size >= pixels) ?? "full";
}

/**
 * The cover size for an element of this page.
 *
 * @param edge - The element's longer side, in CSS pixels.
 * @returns The size to load on this screen.
 */
export function coverSizeHere(edge: number): CoverSize {
  return coverSizeFor(edge, typeof window === "undefined" ? 1 : window.devicePixelRatio || 1);
}

/**
 * The larger of two sizes, so a frame that shrinks keeps its picture.
 *
 * @param a - One size, or null for none yet.
 * @param b - The other size.
 * @returns The larger one.
 */
export function largerSize(a: CoverSize | null, b: CoverSize): CoverSize {
  if (a === "full" || b === "full") return "full";
  return a !== null && a > b ? a : b;
}

/** Called with the longer side of a watched element, in CSS pixels. */
type OnEdge = (edge: number) => void;

/** What each watched element's size is told to. */
const watched = new Map<Element, OnEdge>();

/** One observer for every cover: a page can have hundreds. */
let observer: ResizeObserver | null = null;

/**
 * Tells how large an element is laid out, now and whenever that changes. An
 * element that is not laid out (hidden) is reported once it is.
 *
 * @param el - The element.
 * @param onEdge - Told its longer side in CSS pixels, before it is painted.
 * @returns Stops watching.
 */
export function watchEdge(el: Element, onEdge: OnEdge): () => void {
  observer ??= new ResizeObserver((entries) => {
    for (const { target, contentRect } of entries) {
      const edge = Math.max(contentRect.width, contentRect.height);
      if (edge > 0) watched.get(target)?.(edge);
    }
  });
  watched.set(el, onEdge);
  observer.observe(el);
  return () => {
    watched.delete(el);
    observer?.unobserve(el);
  };
}

/**
 * The size of cover that fills a frame, measured on the page. It grows with
 * the frame and never shrinks.
 *
 * @param frame - The element the cover fills.
 * @returns The size, or null until the frame is laid out.
 */
export function useCoverSize(frame: RefObject<Element | null>): CoverSize | null {
  const [size, setSize] = useState<CoverSize | null>(
    typeof ResizeObserver === "undefined" ? UNMEASURED : null,
  );
  useEffect(() => {
    const el = frame.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    return watchEdge(el, (edge) => setSize((was) => largerSize(was, coverSizeHere(edge))));
  }, [frame]);
  return size;
}
