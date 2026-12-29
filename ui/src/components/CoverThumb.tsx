import { useContext, useEffect, useRef, useState } from "react";
import { coverSrc, type CoverSize } from "@/lib/api";
import { coverRetryDelay } from "@/lib/coverRetry";
import { trackCoverLoad } from "@/lib/coverLoads";
import { largerSize, useCoverSize, type Box } from "@/lib/coverSize";
import { CoversNearScreen, watchNearScreen } from "@/lib/nearScreen";
import { cn } from "@/lib/utils";

const FALLBACK_COVER = "/bookclerk-mark.svg";

/**
 * How far from the screen a long list's covers load, in screens: the next
 * screenful is in before the viewer scrolls to it, and a cover they scroll
 * past is dropped once it is this far behind.
 */
const COVER_BUFFER_SCREENS = 1;

/**
 * Cover art from same-origin sources only, over a placeholder.
 *
 * The placeholder shows until an image loads, then the cover fades in. Each
 * candidate is tried in order and the next one replaces it on error; when
 * none loads, the placeholder stays and the candidates are tried again later
 * (see {@link coverRetryDelay}), once the cover is on screen. Images load
 * lazily, and one still loading when the cover leaves the page is cancelled.
 *
 * Under {@link CoversNearScreen} an image is asked for only within
 * {@link COVER_BUFFER_SCREENS} of the screen, and one still loading when it
 * goes further away is cancelled, so scrolling fast through a long list
 * loads the covers where the viewer stops and not every one passed. A cover
 * that did not load starts over when it comes near again.
 *
 * A cover from the API loads in the size that fills the frame (see
 * {@link useCoverSize}). When a larger one is needed, because the frame grew
 * or the picture is cropped to fill it, the picture stays until the larger
 * one is in, also when that one fails and is tried again.
 *
 * @param props - `path` is a `cover_path` from the API;
 *   `sources` are other same-origin URLs (a library sidecar), tried before
 *   `path` unless `sourcesLast` is set, then after it; `className` sizes
 *   the frame.
 */
export function CoverThumb({
  path,
  sources = [],
  sourcesLast = false,
  className = "h-12 w-12",
}: {
  path?: string | null;
  sources?: string[];
  sourcesLast?: boolean;
  className?: string;
}) {
  const frameRef = useRef<HTMLSpanElement>(null);
  const { size, onPicture } = useCoverSize(frameRef);
  // The full address stands for the cover, whichever size of it is loaded.
  const remote = coverSrc(path, "full");
  const candidates = remote ? (sourcesLast ? [remote, ...sources] : [...sources, remote]) : sources;
  const key = candidates.join("\n");
  const [state, setState] = useState<CoverState>(() => freshState(key));
  // A new set of candidates starts over from the first one.
  const current = state.key === key ? state : freshState(key);
  const candidate = candidates[current.index] ?? null;
  const exhausted = candidates.length > 0 && candidate === null;
  const sized = remote !== null && candidate === remote;
  // The size on screen, else the one to load first.
  const asked = (current.loaded ? current.size : null) ?? size;
  const src = sized && asked ? coverSrc(path, asked) : candidate;
  const larger =
    sized && current.loaded && size && asked && largerSize(asked, size) !== asked ? size : null;
  const largerSrc = larger ? coverSrc(path, larger) : null;
  const byDistance = useContext(CoversNearScreen);
  const [near, setNear] = useState(false);
  const wanted = size !== null && (!byDistance || near || current.loaded);

  useEffect(() => {
    const frame = frameRef.current;
    if (!byDistance || !frame) return;
    return watchNearScreen(frame, COVER_BUFFER_SCREENS, (isNear) => {
      setNear(isNear);
      if (!isNear) return;
      setState((prev) => (prev.loaded ? prev : { ...freshState(prev.key), round: prev.round + 1 }));
    });
  }, [byDistance]);

  useEffect(() => {
    if (!exhausted) return;
    const delay = coverRetryDelay(current.retry);
    const frame = frameRef.current;
    if (delay === null || !frame) return;
    let due = false;
    let visible = false;
    const retry = () =>
      setState({
        key,
        index: 0,
        loaded: false,
        size: null,
        retry: current.retry + 1,
        round: current.round + 1,
      });
    const timer = window.setTimeout(() => {
      due = true;
      if (visible) retry();
    }, delay);
    // Off screen, wait until it scrolls back in rather than load it unseen.
    const observer =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver((entries) => {
            visible = entries.some((entry) => entry.isIntersecting);
            if (visible && due) retry();
          });
    if (observer) observer.observe(frame);
    else visible = true;
    return () => {
      window.clearTimeout(timer);
      observer?.disconnect();
    };
  }, [exhausted, key, current.retry, current.round]);

  useEffect(() => {
    if (!larger || !largerSrc) return;
    return loadPicture(largerSrc, () =>
      setState((prev) => (prev.key === key && prev.loaded ? { ...prev, size: larger } : prev)),
    );
  }, [larger, largerSrc, key]);

  const frame = cn(
    "relative block shrink-0 overflow-hidden rounded-md bg-ink/5 shadow-sm",
    className,
  );
  return (
    <span ref={frameRef} className={frame} aria-hidden>
      {current.loaded ? null : (
        <img
          src={FALLBACK_COVER}
          alt=""
          className="absolute inset-0 h-full w-full object-contain p-[18%] opacity-70"
        />
      )}
      {src && wanted ? (
        <CoverLayer
          // A new round remounts the image so the browser asks again.
          key={`${current.round}\n${candidate}`}
          src={src}
          lazy={!byDistance}
          onLoad={(picture) => {
            setState({ ...current, loaded: true, size: sized ? asked : null, retry: 0 });
            if (sized && asked) onPicture(picture, asked);
          }}
          onError={() => setState({ ...current, index: current.index + 1, loaded: false })}
        />
      ) : null}
    </span>
  );
}

/** Where a {@link CoverThumb} is in trying its candidates. */
type CoverState = {
  /** The candidates these fields describe, joined. */
  key: string;
  /** The candidate being tried; past the end when all failed. */
  index: number;
  /** Whether a candidate has loaded. */
  loaded: boolean;
  /** The size of the API's cover on screen; null for another image or none. */
  size: CoverSize | null;
  /** Retry rounds made since the cover last loaded. */
  retry: number;
  /** Rounds started in all, so each one remounts the image. */
  round: number;
};

/**
 * The state for a new set of candidates.
 *
 * @param key - The candidates, joined.
 * @returns State that tries the first candidate.
 */
function freshState(key: string): CoverState {
  return { key, index: 0, loaded: false, size: null, retry: 0, round: 0 };
}

/**
 * Downloads a picture without showing it, trying again after each failure as
 * long as {@link coverRetryDelay} allows.
 *
 * @param src - The picture's address.
 * @param onLoad - Called once it is in the browser's cache.
 * @returns Stops, and cancels a download under way.
 */
function loadPicture(src: string, onLoad: () => void): () => void {
  let retry = 0;
  let timer: number | undefined;
  const picture = new Image();
  picture.onload = onLoad;
  picture.onerror = () => {
    const delay = coverRetryDelay(retry);
    retry += 1;
    if (delay !== null) timer = window.setTimeout(() => (picture.src = src), delay);
  };
  picture.src = src;
  return () => {
    window.clearTimeout(timer);
    picture.onload = null;
    picture.onerror = null;
    picture.removeAttribute("src");
  };
}

/**
 * One cover image that fades in once loaded and cancels its download when it
 * unmounts first.
 *
 * @param props - Image URL, whether the browser decides when to load it
 *   (`lazy`), and load/error callbacks; `onLoad` gets the picture's own size.
 */
function CoverLayer({
  src,
  lazy,
  onLoad,
  onError,
}: {
  src: string;
  lazy: boolean;
  onLoad: (picture: Box) => void;
  onError: () => void;
}) {
  const ref = useRef<HTMLImageElement>(null);
  const [shown, setShown] = useState(false);
  // Ends this image's entry in the on-screen loading count (coverLoads.ts).
  const settle = useRef<() => void>(() => {});
  useEffect(() => {
    const img = ref.current;
    // A remount (StrictMode runs effects twice) restores what the cleanup
    // below removed; React won't, since the `src` prop didn't change.
    if (img && img.getAttribute("src") !== src) img.setAttribute("src", src);
    // While it loads on screen, Discover's lookups wait for it.
    if (img && !img.complete) settle.current = trackCoverLoad(img);
    return () => {
      settle.current();
      // Dropping `src` aborts a request the browser has not finished.
      if (img && !img.complete) img.removeAttribute("src");
    };
  }, [src]);
  return (
    <img
      ref={ref}
      src={src}
      alt=""
      loading={lazy ? "lazy" : "eager"}
      decoding="async"
      className={cn(
        "absolute inset-0 h-full w-full object-cover motion-safe:transition-opacity motion-safe:duration-300",
        shown ? "opacity-100" : "opacity-0",
      )}
      onLoad={(event) => {
        settle.current();
        setShown(true);
        const { naturalWidth: width, naturalHeight: height } = event.currentTarget;
        onLoad({ width, height });
      }}
      onError={() => {
        settle.current();
        onError();
      }}
    />
  );
}
