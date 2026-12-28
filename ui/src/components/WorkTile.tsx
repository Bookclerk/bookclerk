import type { ReactNode } from "react";
import { Download, Play } from "lucide-react";
import { FormatMarks } from "@/components/FormatTabs";
import { TasteMatch } from "@/components/TasteMatch";
import { WorkCover } from "@/components/WorkCover";
import type { WorkSummary } from "@/lib/api";
import { formatDuration } from "@/lib/libraryFilters";
import { rowOffersAcquire, rowOffersPlay } from "@/lib/playTarget";
import type { WorkStatus } from "@/lib/workStatus";
import { cn } from "@/lib/utils";

/**
 * The round button over a cover's corner. A touch screen has no pointing at
 * a cover, so there it is left out rather than take taps unseen.
 */
const cornerClass =
  "[@media(hover:none)]:hidden absolute bottom-2 right-2 flex h-10 w-10 items-center justify-center rounded-full bg-ink text-paper opacity-0 shadow-md transition-opacity hover:bg-ink-soft focus-visible:opacity-100 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal group-hover:opacity-100 disabled:cursor-not-allowed";

/**
 * One work as a cover, for the Library's shelves and cover grid: the cover,
 * title, authors, its length or state, and how well it matches the viewer's
 * taste. Play (or Acquire) sits over the
 * cover's corner while it is pointed at or has the keyboard; pressing the
 * cover opens the details, which offer both too (a touch screen's only way).
 *
 * @param props - The work, its state line, and handlers. With `onPlay`, a
 *   work whose audio is here can be played; with `onAcquire`, one with
 *   something left to acquire can be; `listed` marks the tile as a row of
 *   the page's list; `note` is a last line (the other libraries with it);
 *   `marked` shows the formats the work exists in, level with those of the
 *   tiles beside it.
 */
export function WorkTile({
  work,
  status,
  onOpen,
  onPlay,
  onAcquire,
  busy,
  listed = false,
  marked,
  note,
}: {
  work: WorkSummary;
  status: WorkStatus;
  onOpen: (work: WorkSummary) => void;
  onPlay?: (work: WorkSummary) => void;
  onAcquire?: (work: WorkSummary) => void;
  busy: boolean;
  listed?: boolean;
  marked: boolean;
  note?: ReactNode;
}) {
  const untouched = status.label === "Not started" || status.label === "Acquired";
  const line =
    untouched && work.length_minutes ? formatDuration(work.length_minutes) : status.label;
  return (
    <div data-work-id={listed ? work.id : undefined} className="group flex h-full min-w-0 flex-col">
      <div className="relative aspect-square overflow-hidden rounded-lg bg-fold shadow-sm">
        <button
          type="button"
          className="block h-full w-full focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal"
          onClick={() => onOpen(work)}
          aria-label={`Open details for ${work.title}`}
        >
          <WorkCover work={work} size={360} />
        </button>
        {status.tone === "quiet" ? (
          <span className="pointer-events-none absolute bottom-2 left-2 rounded-md bg-ink px-2 py-0.5 text-xs font-semibold text-paper">
            {status.label}
          </span>
        ) : null}
        {onPlay && rowOffersPlay(work) ? (
          <button
            type="button"
            className={cornerClass}
            onClick={() => onPlay(work)}
            title="Play"
            aria-label={`Play ${work.title}`}
          >
            <Play className="h-5 w-5 fill-current" aria-hidden />
          </button>
        ) : onAcquire && rowOffersAcquire(work) && status.tone !== "quiet" ? (
          <button
            type="button"
            className={cornerClass}
            disabled={busy}
            onClick={() => onAcquire(work)}
            title="Acquire"
            aria-label={`Acquire ${work.title}`}
          >
            <Download className="h-5 w-5" aria-hidden />
          </button>
        ) : null}
      </div>
      <h3 className="mt-2 font-semibold leading-snug text-ink">
        <button
          type="button"
          tabIndex={-1}
          className="line-clamp-2 max-w-full break-words text-left hover:underline"
          onClick={() => onOpen(work)}
          title={work.title}
        >
          {work.title}
        </button>
      </h3>
      {work.authors ? <p className="truncate text-sm text-ink/70">{work.authors}</p> : null}
      <p className="flex items-center justify-between gap-2 text-sm">
        <span className={cn("truncate", status.tone === "bad" ? "text-brick-text" : "text-ink/70")}>
          {line}
        </span>
        <TasteMatch match={work.taste_match} progress={work.listening} />
      </p>
      {note}
      {marked ? <FormatMarks work={work} className="mt-auto pt-1.5" /> : null}
    </div>
  );
}
