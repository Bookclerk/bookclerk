import { useEffect, useState } from "react";
import { CoverThumb } from "@/components/CoverThumb";
import { editionCoverUrl, fetchSimilarWorks, type WorkSummary } from "@/lib/api";

/** Most works the row shows. */
const SHOWN = 16;

/** Props of {@link SimilarWorks}. */
export interface SimilarWorksProps {
  /** The work to find others like. */
  workId: string;
  /** Opens one of the listed works. */
  onOpen: (work: WorkSummary) => void;
}

/**
 * "More like this": the library's works closest in meaning to one work,
 * most alike first. Renders nothing while it loads, when the library has
 * no embedding model, or when nothing is alike enough to list.
 */
export function SimilarWorks({ workId, onOpen }: SimilarWorksProps) {
  // The works read, with the work they were read for.
  const [read, setRead] = useState<{ workId: string; works: WorkSummary[] } | null>(null);

  useEffect(() => {
    let current = true;
    fetchSimilarWorks(workId, SHOWN)
      .then((res) => {
        if (current) setRead({ workId, works: res.state === "ready" ? res.works : [] });
      })
      .catch(() => {
        // An extra of the page: without it the page is complete.
        if (current) setRead({ workId, works: [] });
      });
    return () => {
      current = false;
    };
  }, [workId]);

  const works = read?.workId === workId ? read.works : [];
  if (works.length === 0) return null;
  return (
    <section className="space-y-4 border-t border-ink/15 pt-6" aria-labelledby="similar-works">
      <h2 id="similar-works" className="font-display text-2xl font-semibold">
        More like this
      </h2>
      <ul className="-mx-1 flex gap-4 overflow-x-auto px-1 pb-2 pt-1">
        {works.map((work) => (
          <li key={work.id} className="w-32 shrink-0 sm:w-40">
            <button
              type="button"
              className="group flex w-full flex-col gap-1.5 rounded-md text-left focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/50"
              onClick={() => onOpen(work)}
            >
              <CoverThumb
                path={work.cover_path}
                sources={
                  work.cover_edition_id && work.acquire_status === "acquired"
                    ? [editionCoverUrl(work.cover_edition_id)]
                    : []
                }
                sourcesLast
                size={360}
                className="aspect-square h-auto w-full rounded-md shadow-sm"
              />
              <span className="line-clamp-2 text-sm font-medium leading-snug text-ink group-hover:underline">
                {work.title}
              </span>
              {work.authors ? (
                <span className="truncate text-xs text-ink/70">{work.authors}</span>
              ) : null}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
