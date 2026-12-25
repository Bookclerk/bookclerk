import { useState } from "react";
import { ChevronRight } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { fetchSeriesPage, type EntityLink, type SeriesPage } from "@/lib/api";
import { useOpenEntity } from "@/lib/entityNav";
import { useLoadOn, useNewestRead } from "@/lib/hooks";
import { inAppClick } from "@/lib/links";
import { useLiveRefresh } from "@/lib/live";
import { pathForEntity } from "@/lib/routes";
import { cn } from "@/lib/utils";

/** Where each cover of the fan sits, the front one first. */
const FAN = [
  "left-0 top-1 z-20 -rotate-6",
  "left-5 top-0 z-10 rotate-3",
  "left-10 top-1.5 rotate-12",
] as const;

/**
 * "Book 2. 3 of 5 in your library."
 *
 * @param page - The series.
 * @param index - The book's number in it, when known.
 */
function placeLine(page: SeriesPage | null, index: string | null): string {
  const place = index ? `Book ${index}. ` : "";
  if (!page) return place.trim();
  // The store's count is for the series as a whole, so it only stands in
  // for the total when the series has a single recording.
  const total =
    page.tracks.length > 1
      ? page.entries.length
      : Math.max(page.store.book_count ?? 0, page.entries.length);
  return `${place}${page.held} of ${total} in your library.`;
}

/**
 * "Included in series": a fan of the series' covers, its name, and how much
 * of it the library holds, opening the series' page.
 *
 * @param props - The series, the book's number in it, and the book's own
 *   cover, which fronts the fan.
 */
export function BookSeries({
  series,
  index,
  coverPath,
}: {
  series: EntityLink;
  index: string | null;
  coverPath: string | null;
}) {
  const open = useOpenEntity();
  const [read, setRead] = useState<SeriesPage | null>(null);
  const newest = useNewestRead();
  const reread = async () => {
    const current = newest();
    try {
      const page = await fetchSeriesPage(series.id);
      if (current()) setRead(page);
    } catch {
      // Its name still opens it.
    }
  };
  useLoadOn(series.id, reread);
  // A scan can add another of its books.
  useLiveRefresh(["library"], reread, { pollMs: 0 });
  const others = (read?.entries ?? [])
    .map((e) => e.held?.cover_path ?? e.card?.cover_path ?? null)
    .filter((path): path is string => Boolean(path) && path !== coverPath);
  const covers = [coverPath, ...others].filter((path) => path !== null).slice(0, FAN.length);
  const route = { kind: "series" as const, id: series.id };
  return (
    <section className="space-y-3" aria-labelledby="book-series">
      <h2 id="book-series" className="font-display text-xl font-semibold">
        Included in series
      </h2>
      <a
        href={pathForEntity(route)}
        onClick={inAppClick(() => open(route))}
        className="group flex max-w-lg items-center gap-5 rounded-xl p-1.5 focus-visible:outline-2 focus-visible:outline-teal"
      >
        <span className="relative h-20 w-28 shrink-0" aria-hidden>
          {covers.map((path, i) => (
            <CoverThumb
              key={path}
              path={path}
              size={360}
              className={cn(
                "absolute h-[4.5rem] w-[4.5rem] rounded-md shadow-md ring-1 ring-paper",
                FAN[i],
              )}
            />
          ))}
        </span>
        <span className="min-w-0 flex-1">
          <span className="block font-semibold leading-snug group-hover:underline">
            {series.name}
          </span>
          <span className="block text-sm text-ink/70">{placeLine(read, index)}</span>
        </span>
        <ChevronRight className="h-5 w-5 shrink-0 text-ink/70" aria-hidden />
      </a>
    </section>
  );
}
