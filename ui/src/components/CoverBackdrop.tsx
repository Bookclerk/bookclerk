import { useState } from "react";
import { coverSrc } from "@/lib/api";
import { cn } from "@/lib/utils";

/**
 * A book's cover enlarged and blurred until only its colours are left,
 * filling the nearest positioned ancestor behind the sharp cover and the
 * text. Purely decorative, and nothing without a cover.
 *
 * Stores give square covers only, so a wide band takes its artwork from the
 * cover itself. The colours are strongest at the right edge and give way to
 * the page toward the left, where the text is, and at the bottom; the left
 * half stays clear. On an upright phone (`max-md:portrait:`) they cross the
 * top, behind a centred cover, and fade down.
 * The blur grows with the window, so the cover's shapes never read as smears
 * on a wide screen.
 *
 * @param props - The cover's same-origin path, and classes that soften it
 * where text reaches into the colours.
 */
export function CoverBackdrop({
  path,
  className,
}: {
  path: string | null | undefined;
  className?: string;
}) {
  const [failed, setFailed] = useState<string | null>(null);
  // The card-sized cover: blurred, a larger one looks the same.
  const src = coverSrc(path, 360);
  if (!src || failed === src) return null;
  return (
    <div
      className={cn(
        "pointer-events-none absolute inset-y-0 right-0 w-3/4 overflow-hidden mask-b-from-60% mask-l-from-10% mask-l-to-70% max-md:portrait:bottom-auto max-md:portrait:h-80 max-md:portrait:w-full max-md:portrait:mask-l-from-100% max-md:portrait:mask-l-to-100%",
        className,
      )}
      aria-hidden
    >
      <img
        src={src}
        alt=""
        className="h-full w-full scale-125 object-cover opacity-80 blur-[clamp(1.875rem,5vw,8rem)] saturate-125"
        onError={() => setFailed(src)}
      />
    </div>
  );
}
