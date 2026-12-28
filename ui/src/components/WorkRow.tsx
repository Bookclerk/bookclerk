import type { ReactNode } from "react";
import { Download, Play } from "lucide-react";
import { FormatMarks } from "@/components/FormatTabs";
import { StoreLogo } from "@/components/StoreLogo";
import { TasteMatch } from "@/components/TasteMatch";
import { WorkCover } from "@/components/WorkCover";
import { Button } from "@/components/ui/button";
import type { WorkSummary } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { formatMarks, formatName, marksInWords, type TitleTraits } from "@/lib/formats";
import { formatDuration } from "@/lib/libraryFilters";
import { rowOffersAcquire, rowOffersPlay } from "@/lib/playTarget";
import { workSeries, type WorkStatus } from "@/lib/workStatus";
import { cn } from "@/lib/utils";

/**
 * The columns of the Library's list, shared by its heading and every row,
 * from `listColumns`. They need the list to be wide; a narrower one
 * keeps cover, title and buttons and says the rest under the title.
 */
export const listColumnsClass =
  "grid grid-cols-[3.25rem_minmax(0,1fr)_auto] items-center gap-x-3 @4xl:grid-cols-[var(--list-columns)]";

/** A cell only a wide list has a column for. */
export const wideCellClass = "hidden min-w-0 truncate text-sm text-ink/75 @4xl:block";

/**
 * The names of the list's columns, over a wide list.
 *
 * @param props - What the titles have to tell, and what one is called.
 */
export function WorkListHeading({ traits, noun }: { traits: TitleTraits; noun: string }) {
  return (
    <div
      aria-hidden
      className={cn(
        listColumnsClass,
        "hidden border-b border-ink/15 px-2 py-2 text-xs font-semibold text-ink/70 @4xl:grid",
      )}
    >
      <span className="col-span-2 first-letter:uppercase">{noun}</span>
      {traits.narrated ? <span>Narrator</span> : null}
      {traits.inSeries ? <span>Series</span> : null}
      {traits.narrated ? <span className="text-right">Length</span> : null}
      <span>Format</span>
      <span>Store</span>
      <span>Status</span>
    </div>
  );
}

const dotStyles: Record<WorkStatus["tone"], string> = {
  good: "bg-teal",
  bad: "bg-brick",
  quiet: "bg-ink/50",
};

/**
 * A work's state: a coloured dot and the words for it.
 *
 * @param props - The state.
 */
function StatusLine({ status }: { status: WorkStatus }) {
  return (
    <span className="flex min-w-0 items-center gap-2 text-sm">
      <span className={cn("h-2 w-2 shrink-0 rounded-full", dotStyles[status.tone])} aria-hidden />
      <span className={cn("truncate", status.tone === "bad" ? "text-brick-text" : "text-ink/75")}>
        {status.label}
      </span>
    </span>
  );
}

/**
 * One row of the Library's list: a work's cover, title, people, what it
 * comes as and where from, its state, how well it matches the viewer's
 * taste, and its play or acquire button.
 *
 * @param props - The work, its state line, handlers and busy flag. With
 *   `onPlay`, a work whose audio is acquired shows a play button; with
 *   `onAcquire`, one with something left to acquire shows Acquire; `note`
 *   is a last line under the people (such as the other libraries that
 *   hold the work too); `marked` shows a narrow list's formats too, which a
 *   wide one has a column for; `traits` are the columns there are.
 */
export function WorkRow({
  work,
  status,
  onAcquire,
  onOpen,
  onPlay,
  busy,
  marked,
  traits,
  note,
}: {
  work: WorkSummary;
  status: WorkStatus;
  onAcquire?: (work: WorkSummary) => void;
  onOpen: (work: WorkSummary) => void;
  onPlay?: (work: WorkSummary) => void;
  busy: boolean;
  marked: boolean;
  traits: TitleTraits;
  note?: ReactNode;
}) {
  const match = <TasteMatch match={work.taste_match} progress={work.listening} />;
  const series = workSeries(work);
  const marks = formatMarks(work);
  const only = marks.length === 1 ? formatName(marks[0]!.format) : null;
  const narrators = work.narrators?.join(", ");
  const length = work.length_minutes ? formatDuration(work.length_minutes) : null;
  const stores = work.stores ?? [];

  return (
    <div
      data-work-id={work.id}
      className={cn(
        listColumnsClass,
        "border-b border-ink/10 px-2 py-2 transition-colors hover:bg-card-mid",
      )}
    >
      <button
        type="button"
        tabIndex={-1}
        className="relative h-13 w-13 overflow-hidden rounded-md bg-fold shadow-sm @4xl:h-12 @4xl:w-12"
        onClick={() => onOpen(work)}
        aria-label={`Open details for ${work.title}`}
      >
        <WorkCover work={work} />
      </button>
      <div className="min-w-0">
        <h2 className="truncate font-semibold leading-snug text-ink">
          <button
            type="button"
            className="max-w-full truncate rounded-sm text-left hover:underline focus-visible:outline-2 focus-visible:outline-teal"
            onClick={() => onOpen(work)}
            title={work.title}
          >
            {work.title}
          </button>
        </h2>
        {work.authors ? <p className="truncate text-sm text-ink/70">{work.authors}</p> : null}
        <p className="truncate text-xs text-ink/70 empty:hidden @4xl:hidden">{series}</p>
        {marked ? <FormatMarks work={work} className="mt-1 @4xl:hidden" /> : null}
        <span className="mt-0.5 flex items-center gap-3 text-sm @4xl:hidden">
          <StatusLine status={status} />
          {match}
        </span>
        {note}
      </div>
      {traits.narrated ? (
        <span className={wideCellClass} title={narrators}>
          {narrators}
        </span>
      ) : null}
      {traits.inSeries ? (
        <span className={wideCellClass} title={series ?? undefined}>
          {series}
        </span>
      ) : null}
      {traits.narrated ? (
        <span className={cn(wideCellClass, "text-right tabular-nums")}>{length}</span>
      ) : null}
      <span className={wideCellClass}>
        {only ?? (
          <button
            type="button"
            className="rounded-md focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal"
            onClick={() => onOpen(work)}
            aria-label={`Formats and versions of ${work.title}: ${marksInWords(marks)}`}
          >
            <FormatMarks work={work} />
          </button>
        )}
      </span>
      <span className={wideCellClass}>
        {stores.map((store) => (
          <span key={store} className="flex items-center gap-1.5">
            <StoreLogo source={store} className="h-4 w-4" />
            <span className="truncate">{storeLabel(store)}</span>
          </span>
        ))}
      </span>
      <span className="hidden min-w-0 flex-wrap items-center gap-x-3 text-sm @4xl:flex">
        <StatusLine status={status} />
        {match}
      </span>
      <div className="flex shrink-0 items-center justify-end gap-1">
        {onPlay && rowOffersPlay(work) ? (
          <Button
            variant="ghost"
            className="px-2.5"
            onClick={() => onPlay(work)}
            title="Play"
            aria-label={`Play ${work.title}`}
          >
            <Play className="h-4 w-4 fill-current" aria-hidden />
          </Button>
        ) : null}
        {onAcquire && rowOffersAcquire(work) ? (
          <Button
            variant="secondary"
            className="px-2.5 py-1.5"
            disabled={busy || work.acquire_status === "downloading"}
            onClick={() => onAcquire(work)}
            aria-label={`Acquire ${work.title}`}
          >
            {onPlay && rowOffersPlay(work) ? (
              <Download className="h-4 w-4" aria-hidden />
            ) : (
              "Acquire"
            )}
          </Button>
        ) : null}
      </div>
    </div>
  );
}
