import { useState } from "react";
import { measureLogo } from "@/lib/logoFit";
import { cn } from "@/lib/utils";

/**
 * A store's or plugin's logo in a rounded square, over its first two
 * letters when it has none that loads. Decorative: the name stands beside it.
 *
 * A square logo fills the tile to the edge; a round one, or one with a
 * clear background, sits on white with a little room.
 *
 * @param props - `sources` are the places the logo may be, best first;
 *   `name` gives the letters; `brand` colours them, house colours when
 *   unset; `className` sets the size.
 */
export function LogoTile({
  sources,
  name,
  brand,
  className,
}: {
  sources: readonly (string | null | undefined)[];
  name: string;
  brand?: { bg?: string | null; fg?: string | null } | null;
  className?: string;
}) {
  // By address, so another plugin's logo is tried and measured afresh.
  const [failed, setFailed] = useState<readonly string[]>([]);
  const [fit, setFit] = useState<{ src: string; padding: number } | null>(null);
  const src = sources.find((source) => source && !failed.includes(source));

  if (!src) {
    return (
      <span
        aria-hidden
        className={cn(
          "@container flex h-5 w-5 shrink-0 items-center justify-center overflow-hidden rounded-[25%] bg-fold text-ink",
          className,
        )}
        style={{ background: brand?.bg || undefined, color: brand?.fg || undefined }}
      >
        <span className="text-[42cqw] leading-none font-semibold uppercase">
          {name.slice(0, 2)}
        </span>
      </span>
    );
  }
  const measured = fit?.src === src;
  return (
    <span
      aria-hidden
      className={cn(
        "block h-5 w-5 shrink-0 overflow-hidden rounded-[25%] bg-white ring-1 ring-ink/10",
        className,
      )}
    >
      <img
        key={src}
        src={src}
        alt=""
        // Unseen until measured, so it never jumps from one fit to another.
        className={cn("h-full w-full object-contain", !measured && "opacity-0")}
        style={{ padding: measured ? `${fit.padding * 100}%` : undefined }}
        onLoad={(event) => setFit({ src, padding: measureLogo(event.currentTarget) })}
        onError={() => setFailed((before) => [...before, src])}
      />
    </span>
  );
}
