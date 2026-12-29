import { useRef, useState } from "react";
import { coverSrc } from "@/lib/api";
import { useCoverSize } from "@/lib/coverSize";
import { coversFor, FALLBACK_COVER } from "@/lib/bookDetail";
import type { TitleDetail } from "@/lib/titleDetail";
import { cn } from "@/lib/utils";

/**
 * A book's cover, in the size that fills its square. While it loads, the
 * card-sized cover the shelf most likely already loaded shows under it, over
 * the mark, so the square is never blank.
 *
 * @param props - The book, and the classes that size the square.
 */
export function BookCover({ detail, className }: { detail: TitleDetail; className?: string }) {
  const frame = useRef<HTMLDivElement>(null);
  const { size, onPicture } = useCoverSize(frame);
  const candidates = size ? coversFor(detail, size) : [];
  const [failed, setFailed] = useState<readonly string[]>([]);
  const [loaded, setLoaded] = useState<string | null>(null);
  const small = coverSrc(detail.cover_path, 360) ?? null;
  const placeholder = small && !failed.includes(small) ? small : null;
  const next = candidates.find((src) => !failed.includes(src)) ?? FALLBACK_COVER;
  // A shown card-sized cover is better than the mark.
  const src = next === FALLBACK_COVER && placeholder ? placeholder : next;
  const isMark = src === FALLBACK_COVER;
  return (
    <div
      ref={frame}
      className={cn("relative aspect-square overflow-hidden rounded-xl bg-fold", className)}
    >
      {isMark ? null : (
        <img
          src={FALLBACK_COVER}
          alt=""
          className="absolute inset-0 h-full w-full object-contain p-[14%] opacity-40"
        />
      )}
      {placeholder && src !== placeholder ? (
        <img
          src={placeholder}
          alt=""
          className="absolute inset-0 h-full w-full object-cover"
          onError={() => setFailed((was) => [...was, placeholder])}
        />
      ) : null}
      <img
        key={src}
        src={src}
        alt={isMark ? "" : `Cover of ${detail.title}`}
        className={cn(
          "relative h-full w-full transition-opacity duration-200",
          isMark ? "object-contain p-[14%] opacity-80" : "object-cover",
          !isMark && loaded !== src && "opacity-0",
        )}
        onLoad={(event) => {
          setLoaded(src);
          const { naturalWidth: width, naturalHeight: height } = event.currentTarget;
          if (size && src === coverSrc(detail.cover_path, size)) onPicture({ width, height }, size);
        }}
        onError={() => setFailed((was) => (was.includes(src) ? was : [...was, src]))}
      />
    </div>
  );
}
