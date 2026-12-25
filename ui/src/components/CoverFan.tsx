import { CoverThumb } from "@/components/CoverThumb";
import { cn } from "@/lib/utils";

/** Most covers a fan shows. */
const FANNED = 5;

/** How each cover lies, the first in front and the rest to either side. */
const PLACES = [
  "left-1/2 z-50 w-[57.7%]",
  "left-[73%] z-40 w-[46.2%]",
  "left-[27%] z-40 w-[46.2%]",
  "left-[82%] z-30 w-[36%]",
  "left-[18%] z-30 w-[36%]",
];

/**
 * A series' first covers, spread like a hand of cards. Decorative: the
 * books themselves are listed on the page.
 *
 * @param props - The covers' paths, first book first, and `className`,
 *   which sets the width.
 */
export function CoverFan({ paths, className }: { paths: readonly string[]; className?: string }) {
  return (
    <div aria-hidden className={cn("relative isolate aspect-[13/8] shrink-0", className)}>
      {paths.slice(0, FANNED).map((path, i) => (
        <CoverThumb
          key={path}
          path={path}
          size={360}
          className={cn(
            "absolute top-1/2 aspect-square -translate-x-1/2 -translate-y-1/2 rounded-xl bg-fold shadow-lg",
            PLACES[i],
          )}
        />
      ))}
    </div>
  );
}

/**
 * Up to three covers lying one behind the other, for a series or person in
 * a list. Decorative: the name stands beside it.
 *
 * @param props - The covers' paths, the front one first, `books` for how
 *   many blank ones lie behind when covers are missing, and `className`,
 *   which sets the size.
 */
export function CoverStack({
  paths,
  books,
  className,
}: {
  paths: readonly string[];
  books: number;
  className?: string;
}) {
  const shown = Math.max(1, Math.min(3, books));
  const places = [
    "left-0 z-20 h-[91%]",
    "left-[14%] bottom-[3.5%] z-10 h-[84%]",
    "left-[29%] bottom-[7%] z-0 h-[77%]",
  ];
  return (
    <span aria-hidden className={cn("relative isolate block shrink-0", className)}>
      {places.slice(0, shown).map((place, i) => (
        <CoverThumb
          key={i}
          path={paths[i]}
          size={360}
          className={cn("absolute bottom-0 aspect-square w-auto bg-fold shadow-md", place)}
        />
      ))}
    </span>
  );
}
