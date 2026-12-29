/**
 * Picks the size of a cover to load from the size it is drawn at.
 *
 * The daemon serves each cover in the sizes of {@link COVER_EDGES}. A
 * component measures its frame with {@link useCoverSize} and asks for the
 * smallest one that covers the frame's pixels, so no caller has to know how
 * large its covers end up on a wide window or a high-density screen. A
 * picture of another shape than its frame is cropped to fill it, so it needs
 * more pixels; its shape is known once a first one has loaded.
 *
 * @module
 */

import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { COVER_EDGES, type CoverSize } from "@/lib/api";

/** The size where the browser cannot measure an element. */
const UNMEASURED: CoverSize = 360;

/**
 * The smallest cover size that covers a frame.
 *
 * @param edge - The longer side the picture is drawn with, in CSS pixels.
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

/** The width and height of a frame or a picture; only a picture's proportions matter. */
export interface Box {
  /** Width, in pixels. */
  width: number;
  /** Height, in pixels. */
  height: number;
}

/**
 * The longer side of a picture drawn so that it fills a frame, cropped where
 * their shapes differ (`object-fit: cover`).
 *
 * @param frame - The frame, in CSS pixels.
 * @param picture - The picture, or null while its shape is not known: it is
 *   then taken to have the frame's.
 * @returns The longer side, in CSS pixels.
 */
export function drawnEdge(frame: Box, picture: Box | null): number {
  if (!picture || picture.width <= 0 || picture.height <= 0) {
    return Math.max(frame.width, frame.height);
  }
  const scale = Math.max(frame.width / picture.width, frame.height / picture.height);
  return scale * Math.max(picture.width, picture.height);
}

/** Called with the size of a watched element, in CSS pixels. */
type OnFrame = (frame: Box) => void;

/** What each watched element's size is told to. */
const watched = new Map<Element, OnFrame>();

/** One observer for every cover: a page can have hundreds. */
let observer: ResizeObserver | null = null;

/**
 * Tells how large an element is laid out, now and whenever that changes. An
 * element that is not laid out (hidden) is reported once it is.
 *
 * @param el - The element.
 * @param onFrame - Told its size in CSS pixels, before it is painted.
 * @returns Stops watching.
 */
export function watchFrame(el: Element, onFrame: OnFrame): () => void {
  observer ??= new ResizeObserver((entries) => {
    for (const { target, contentRect } of entries) {
      const { width, height } = contentRect;
      if (Math.max(width, height) > 0) watched.get(target)?.({ width, height });
    }
  });
  watched.set(el, onFrame);
  observer.observe(el);
  return () => {
    watched.delete(el);
    observer?.unobserve(el);
  };
}

/** What {@link useCoverSize} tells a cover. */
interface FittedSize {
  /** The size to load, or null until the frame is laid out. */
  size: CoverSize | null;
  /**
   * Takes the shape of a picture that loaded, which can call for a larger
   * size. A picture smaller than the size asked for is the whole image, so
   * there is no larger one to ask for.
   *
   * @param picture - The picture's own width and height.
   * @param asked - The size it was asked for in.
   */
  onPicture: (picture: Box, asked: CoverSize) => void;
}

/**
 * The size of cover that fills a frame, measured on the page. It grows with
 * the frame and never shrinks.
 *
 * @param frame - The element the cover fills.
 * @returns The size, and what to tell when a picture loads.
 */
export function useCoverSize(frame: RefObject<Element | null>): FittedSize {
  const [size, setSize] = useState<CoverSize | null>(
    typeof ResizeObserver === "undefined" ? UNMEASURED : null,
  );
  const box = useRef<Box | null>(null);
  const shape = useRef<Box | null>(null);
  const fit = useCallback(() => {
    if (!box.current) return;
    const needed = coverSizeHere(drawnEdge(box.current, shape.current));
    setSize((was) => largerSize(was, needed));
  }, []);
  useEffect(() => {
    const el = frame.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    return watchFrame(el, (laidOut) => {
      box.current = laidOut;
      fit();
    });
  }, [frame, fit]);
  const onPicture = useCallback(
    (picture: Box, asked: CoverSize) => {
      if (Math.max(picture.width, picture.height) !== asked) return;
      shape.current = picture;
      fit();
    },
    [fit],
  );
  return { size, onPicture };
}
