import { useCallback, useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import {
  fetchWorks,
  type WorkFormat,
  type WorkSort,
  type WorkSummary,
  type WorksFilters,
} from "@/lib/api";
import { useLoad, useNewestRead } from "@/lib/hooks";
import { useLiveRefresh, type LiveTopic } from "@/lib/live";

/** Most books one shelf shows; See all has the rest. */
const SHELF_BOOKS = 20;

/** What changes a shelf: its books, and the progress each one shows. */
const SHELF_TOPICS: LiveTopic[] = ["library", "playback"];

/**
 * A shelf's name, and a button to everything on it.
 *
 * @param props - The heading's id and text, and `onSeeAll` when the shelf
 *   is the start of a longer list.
 */
export function ShelfHeading({
  id,
  title,
  onSeeAll,
}: {
  id: string;
  title: string;
  onSeeAll?: () => void;
}) {
  return (
    <div className="mb-3 flex items-baseline justify-between gap-4">
      <h2 id={id} className="font-display text-xl font-semibold tracking-tight text-ink">
        {title}
      </h2>
      {onSeeAll ? (
        <button
          type="button"
          onClick={onSeeAll}
          aria-label={`See all of ${title}`}
          className="flex shrink-0 items-center gap-1 rounded-md px-1 text-sm font-semibold text-ink hover:underline focus-visible:outline-2 focus-visible:outline-teal"
        >
          See all
          <ChevronRight className="h-4 w-4" aria-hidden />
        </button>
      ) : null}
    </div>
  );
}

/**
 * A row of the library's works that scrolls sideways: the first ones of
 * one order and filter, read again when the library or the person's
 * progress changes. Renders nothing while it has none.
 *
 * @param props - The shelf's id and name, which works it holds (`format`
 *   is `null` for every one, and `filters` must keep its identity between
 *   renders), how each one is shown, and
 *   what See all does. Give it a `key` with its format, so another format
 *   starts empty.
 */
export function LibraryShelf({
  id,
  title,
  sort,
  format,
  filters,
  children,
  onSeeAll,
}: {
  id: string;
  title: string;
  sort: WorkSort;
  format: WorkFormat | null;
  filters?: WorksFilters;
  children: (work: WorkSummary) => ReactNode;
  onSeeAll: () => void;
}) {
  const [works, setWorks] = useState<WorkSummary[]>([]);
  const startRead = useNewestRead();
  const refresh = useCallback(async () => {
    const isNewest = startRead();
    try {
      const page = await fetchWorks({
        sort,
        format: format ?? undefined,
        filters,
        limit: SHELF_BOOKS,
      });
      if (isNewest()) setWorks(page.works);
    } catch {
      // The full list below says when the library cannot be read.
    }
  }, [sort, format, filters, startRead]);
  useLoad(refresh);
  useLiveRefresh(SHELF_TOPICS, refresh, { pollMs: 0 });

  if (works.length === 0) return null;
  return (
    <section aria-labelledby={id}>
      <ShelfHeading id={id} title={title} onSeeAll={onSeeAll} />
      <ul className="-mx-3 flex gap-4 overflow-x-auto px-3 pb-3 sm:-mx-5 sm:gap-5 sm:px-5">
        {works.map((work) => (
          <li key={work.id} className="w-36 shrink-0 sm:w-[calc(10rem+var(--cover-growth))]">
            {children(work)}
          </li>
        ))}
      </ul>
    </section>
  );
}
