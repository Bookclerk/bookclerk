import { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Check } from "lucide-react";
import { Face } from "@/components/player/parts";
import { playerFocus } from "@/components/player/playerClasses";
import type { EditionPatrons } from "@/lib/playback";
import { faceMarks } from "@/lib/patronPlaces";
import type { Player, PlayerState } from "@/lib/player";
import type { PlayerNow } from "@/lib/playerNow";
import { formatClock, shareOf, spreadMarkers } from "@/lib/playerTimeline";
import { cn } from "@/lib/utils";

/** Most faces under a timeline; the rest are in the Patrons list. */
const MOST_FACES = 8;

/** The room one face needs, in rem. */
const FACE_ROOM = 1.625;

/**
 * The room the arrow beside a face off the line needs, in rem, where the
 * line runs from one edge of the window to the other.
 */
const ARROW_ROOM = 1;

/** The timeline's width in rem before it is measured. */
const WIDTH_GUESS = 24;

/** What a drag to the end of a chapter stops short of, so it stays in it. */
const CHAPTER_EDGE_MS = 500;

/**
 * The width of an element in rem, followed as it changes.
 *
 * @returns A ref for the element and its width.
 */
function useWidth() {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(WIDTH_GUESS);
  useEffect(() => {
    const element = ref.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
      if (element.clientWidth > 0) setWidth(element.clientWidth / rem);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, width] as const;
}

/** The commands a timeline gives. */
export type TimelinePlayer = Pick<Player, "jump">;

/** What a timeline shows. */
export type TimelineState = Pick<PlayerState, "positionMs" | "chapters" | "bookmarks">;

/**
 * A player's timeline: how far the listener is in the chapter or the whole
 * book, a bar at each chapter's start in the whole book, a flag at each
 * bookmark, and the other patrons' faces under it.
 *
 * @param props - `edge` draws it along the top of the small player rather
 *   than inside the full one; `seekable` is off where a finger could not
 *   help pressing it; `onPatrons` opens the list of patrons.
 */
export function PlayerTimeline({
  player,
  state,
  now,
  patrons = null,
  edge = false,
  seekable = true,
  onPatrons = () => {},
}: {
  player: TimelinePlayer;
  state: TimelineState;
  now: PlayerNow;
  patrons?: EditionPatrons | null;
  edge?: boolean;
  seekable?: boolean;
  onPatrons?: () => void;
}) {
  const { stretch } = now;
  const [ref, width] = useWidth();
  const length = stretch.endMs - stretch.startMs;
  const share = shareOf(stretch, state.positionMs);
  const heard = `${(share * 100).toFixed(2)}%`;
  const within = (at: number) =>
    at >= stretch.startMs && (at < stretch.endMs || stretch.chapter === null);
  const flags = length > 0 ? state.bookmarks.filter((mark) => within(mark.position_ms)) : [];
  const bars =
    stretch.chapter === null && length > 0
      ? state.chapters.filter((chapter) => chapter.start_ms > 0 && chapter.start_ms < stretch.endMs)
      : [];
  const faces = patrons && length > 0 ? nearest(faceMarks(patrons, stretch), share) : [];
  const places = spreadMarkers(
    faces.map((face) => face.share),
    FACE_ROOM / width,
    {
      before: edge && faces[0]?.off === "before" ? ARROW_ROOM / width : 0,
      after: edge && faces.at(-1)?.off === "after" ? ARROW_ROOM / width : 0,
    },
  );
  return (
    <div className={cn("relative", edge ? "h-4.5" : "mx-2 h-11", faces.length > 0 && "mb-4.5")}>
      <div
        ref={ref}
        aria-hidden="true"
        className={cn("absolute inset-x-0", edge ? "top-0" : "top-6.5")}
      >
        <span
          className={cn(
            "absolute inset-x-0 bg-player-text/25",
            edge ? "h-1.75" : "-inset-x-1 h-1.5 rounded-full",
          )}
        />
        <span
          className={cn(
            "absolute bg-player-accent",
            edge ? "left-0 h-1.75" : "-left-1 h-1.5 rounded-full",
          )}
          style={{ width: edge ? heard : `calc(${heard} + 0.25rem)` }}
        />
        {bars.map((chapter, index) => (
          <span
            key={`${index}-${chapter.start_ms}`}
            data-chapter-bar=""
            className={cn(
              "absolute -ml-px w-0.5 rounded-full bg-player-text",
              edge ? "h-3 opacity-80" : "-top-1 h-3.5",
            )}
            style={{ left: `${(shareOf(stretch, chapter.start_ms) * 100).toFixed(2)}%` }}
          />
        ))}
      </div>
      {seekable ? (
        <input
          type="range"
          className={cn(
            "player-range absolute cursor-pointer appearance-none bg-transparent disabled:cursor-default",
            playerFocus,
            edge ? "-top-2 left-0 h-6.5 w-full" : "top-4 -left-2 h-7 w-[calc(100%+1rem)]",
          )}
          min={0}
          max={Math.max(1, Math.round(length / 1000))}
          step={1}
          // With no length known yet the thumb stays at the start rather
          // than at the end of a one-second range.
          value={length > 0 ? Math.round((state.positionMs - stretch.startMs) / 1000) : 0}
          disabled={length <= 0}
          onChange={(event) => {
            const wanted = stretch.startMs + Number(event.target.value) * 1000;
            const last = stretch.chapter === null ? stretch.endMs : stretch.endMs - CHAPTER_EDGE_MS;
            player.jump(Math.max(stretch.startMs, Math.min(wanted, last)), "timeline");
          }}
          aria-label={stretch.chapter === null ? "Place in the book" : "Place in this chapter"}
          aria-valuetext={now.spoken}
        />
      ) : null}
      {flags.map((mark) => {
        const where = `${formatClock(mark.position_ms)}${mark.title ? `, ${mark.title}` : ""}`;
        return (
          <button
            key={mark.id}
            type="button"
            className={cn(
              "absolute -ml-3 flex h-6 w-6 items-center justify-center rounded-sm text-player-mark drop-shadow",
              playerFocus,
              edge ? "-top-3.5" : "-top-0.5",
            )}
            style={{ left: `${(shareOf(stretch, mark.position_ms) * 100).toFixed(2)}%` }}
            aria-label={`Go to bookmark at ${where}`}
            title={where}
            onClick={() => player.jump(mark.position_ms, "bookmark")}
          >
            <svg aria-hidden="true" viewBox="0 0 13 16" fill="currentColor" className="h-3.5 w-3">
              <path d="M1.5 0h10A1.5 1.5 0 0 1 13 1.5V16l-6.5-4.6L0 16V1.5A1.5 1.5 0 0 1 1.5 0z" />
            </svg>
          </button>
        );
      })}
      {faces.length > 0 ? (
        <div
          className={cn("absolute isolate h-0", edge ? "inset-x-1 top-2.25" : "inset-x-0 top-9.5")}
        >
          {faces.map((face, index) => (
            <button
              key={face.one.patron.user_id ?? index}
              type="button"
              className={cn(
                "absolute -ml-3 flex h-6 w-6 items-center justify-center rounded-full before:absolute before:-top-1.25 before:left-2.75 before:h-2 before:w-0.5 before:bg-player-text",
                playerFocus,
              )}
              style={{
                left: `${(places[index] * 100).toFixed(2)}%`,
                zIndex: index + 1,
              }}
              aria-label={face.label}
              title={face.label}
              onClick={onPatrons}
            >
              <Face one={face.one} className="h-5.5 w-5.5 text-xs" />
              {face.one.place.finished ? (
                <span className="absolute -right-1 -bottom-0.75 flex h-3.25 w-3.25 items-center justify-center rounded-full bg-player-text text-player-panel">
                  <Check aria-hidden="true" className="h-2.5 w-2.5" strokeWidth={3.5} />
                </span>
              ) : null}
              {face.off === "after" && index === faces.length - 1 ? (
                <ChevronRight aria-hidden="true" className="absolute left-full h-4 w-4" />
              ) : null}
              {face.off === "before" && index === 0 ? (
                <ChevronLeft aria-hidden="true" className="absolute right-full h-4 w-4" />
              ) : null}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}

/**
 * The faces nearest the listener, when there are too many to draw.
 *
 * @param faces - All of them, in order along the line.
 * @param share - Where the listener is.
 * @returns At most {@link MOST_FACES}, still in order.
 */
function nearest<T extends { share: number }>(faces: T[], share: number): T[] {
  if (faces.length <= MOST_FACES) return faces;
  const kept = new Set(
    [...faces]
      .sort((a, b) => Math.abs(a.share - share) - Math.abs(b.share - share))
      .slice(0, MOST_FACES),
  );
  return faces.filter((face) => kept.has(face));
}
