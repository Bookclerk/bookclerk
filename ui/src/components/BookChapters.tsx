import { useState } from "react";
import type { ChapterSpan, PlaybackManifest } from "@/lib/playback";
import { chapterAt, formatClock } from "@/lib/playerTimeline";
import { usePlayerState } from "@/lib/webPlayer";
import { cn } from "@/lib/utils";

/** Chapters shown before "All chapters". */
const SHOWN = 8;

/**
 * The part of the list to show folded: the first chapters, or those around
 * the one the listener is in.
 *
 * @param chapters - Every chapter.
 * @param current - The index of the one the listener is in, or -1.
 */
function near(chapters: ChapterSpan[], current: number): number {
  return Math.min(Math.max(0, current - 2), Math.max(0, chapters.length - SHOWN));
}

/**
 * A held book's chapters with their lengths, the one the patron is in
 * marked.
 *
 * @param props - The edition's manifest.
 */
export function BookChapters({ manifest }: { manifest: PlaybackManifest }) {
  const [all, setAll] = useState(false);
  const player = usePlayerState();
  const playing = player.target?.editionId === manifest.edition_id;
  // The player's are those of the language it plays, as its position is. Until
  // it has read them the page's stand in, unless they are another language's.
  const elsewhere =
    playing && player.language !== null && player.language !== (manifest.language ?? null);
  const chapters =
    playing && (elsewhere || player.chapters.length > 0) ? player.chapters : manifest.chapters;
  if (chapters.length === 0) return null;
  const position = playing ? player.positionMs : (manifest.progress?.position_ms ?? null);
  const current = position === null || position === 0 ? -1 : chapterAt(chapters, position);
  const from = all ? 0 : near(chapters, current);
  const shown = all ? chapters : chapters.slice(from, from + SHOWN);
  return (
    <section className="space-y-2" aria-labelledby="book-chapters">
      <h2 id="book-chapters" className="font-display text-xl font-semibold">
        Chapters
      </h2>
      <ol start={from + 1}>
        {shown.map((chapter, i) => {
          const here = from + i === current;
          return (
            <li
              key={`${chapter.start_ms}-${from + i}`}
              aria-current={here ? "true" : undefined}
              className={cn(
                "flex min-h-10 items-center justify-between gap-4 rounded-md px-2.5 py-1.5",
                here && "bg-teal/15 font-semibold",
              )}
            >
              <span
                className="min-w-0 break-words"
                style={
                  chapter.depth > 0
                    ? { paddingLeft: `${Math.min(chapter.depth, 4)}rem` }
                    : undefined
                }
              >
                {chapter.title}
              </span>
              <span className={cn("shrink-0 tabular-nums", here ? "text-ink" : "text-ink/70")}>
                {formatClock(chapter.end_ms - chapter.start_ms)}
              </span>
            </li>
          );
        })}
      </ol>
      {chapters.length > SHOWN ? (
        <button
          type="button"
          aria-expanded={all}
          onClick={() => setAll((v) => !v)}
          className="ml-2.5 rounded-sm font-semibold text-teal-text hover:underline focus-visible:outline-2 focus-visible:outline-teal"
        >
          {all ? "Fewer chapters" : `All ${chapters.length} chapters`}
        </button>
      ) : null}
    </section>
  );
}
