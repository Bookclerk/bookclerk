import { useEffect, useId, useState } from "react";
import { CoverThumb } from "@/components/CoverThumb";
import {
  fetchTasteRadar,
  type TasteRadarAxis,
  type TasteRadarExample,
  type TasteRadarQuery,
} from "@/lib/api";
import { labelLines } from "@/lib/tasteLabel";
import { cn } from "@/lib/utils";

/** How long the book's details must hold still before the radar is asked for. */
const SETTLE_MS = 300;

/**
 * Waits before asking about the book again, one per retry, while the
 * answer is that its text or the taste is still being embedded, or the
 * ask failed (the first ask about a store title embeds its text, which a
 * busy server may not finish in time).
 */
const RETRY_MS = [2_000, 5_000, 10_000] as const;

/**
 * Whether a radar answer in `state` may change shortly, so the dialog asks
 * again: the library or the book is being embedded, or the taste rebuilt.
 */
function radarWorthRetry(state: string): boolean {
  return state === "embedding" || state === "rebuilding";
}

/** Width of the chart's drawing area, in SVG units: room for a label on each side. */
const WIDTH = 380;

/** Height of the chart's drawing area, in SVG units. */
const HEIGHT = 236;

/** Height of one line of a label, in SVG units. */
const LABEL_LINE_HEIGHT = 12;

/** Distance from the centre to a score of 1. */
const RADIUS = 78;

/** The share drawn at the centre: none of the taste or of the book. */
const LOWEST = 0;

/** Distance from the centre to an axis label. */
const LABEL_RADIUS = 96;

/** Distance from the centre a wedge answers a pointer to: the chart's edge. */
const REACH = HEIGHT / 2 - 2;

/** The rings drawn behind the shape, as positions. */
const RINGS = [0.25, 0.5, 0.75, 1];

/**
 * How far from the centre a share is drawn: `LOWEST` at the centre, `top`
 * at `RADIUS`.
 *
 * @param value - The share, of the taste or of the book.
 * @param top - The share drawn at the rim: the largest on the chart, at
 *   least 1.
 */
function reach(value: number, top: number): number {
  return (RADIUS * (Math.min(Math.max(value, LOWEST), top) - LOWEST)) / (top - LOWEST);
}

/** A point `distance` from the centre toward `turn` (0 is up, 1 a full turn). */
function point(turn: number, distance: number): [number, number] {
  const angle = turn * 2 * Math.PI - Math.PI / 2;
  return [WIDTH / 2 + distance * Math.cos(angle), HEIGHT / 2 + distance * Math.sin(angle)];
}

/** `points` as the `points` attribute of a polygon. */
function polygon(points: [number, number][]): string {
  return points.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
}

/**
 * Says a score in words.
 *
 * @param score - How close the book is to an axis, 0 to 1.
 * @returns The start of a sentence, such as "Very close to".
 */
function closeness(score: number): string {
  if (score >= 0.75) return "Very close to";
  if (score >= 0.5) return "Close to";
  if (score >= 0.25) return "Some overlap with";
  // Little similarity was found; that is not a reason to expect dislike.
  return "Little overlap with";
}

/**
 * What is said under a radar on which the book is close to no part of the
 * taste. A score says how alike the book is to the viewer's books and
 * wishes; it is not a chance that they would enjoy it, and an empty
 * chart is not a prediction that they would not.
 */
const FAR_FROM_ALL =
  "This book is unlike your books and wishes so far. That is how alike they are, not a guess at whether you would enjoy it.";

/**
 * Whether the book has little overlap with every axis, so the chart is
 * nearly empty and {@link FAR_FROM_ALL} is said under it.
 *
 * @param axes - The axes, each with the book placed on it.
 * @returns `true` when every score is under the "some overlap" mark.
 */
function isFarFromAll(axes: TasteRadarAxis[]): boolean {
  // A genre spoke has the book on it in full by definition: it says what
  // the book is, not how alike it is to the viewer's books.
  const measured = axes.filter((axis) => axis.picked !== "genre");
  return measured.length > 0 && measured.every((axis) => axis.score < 0.25);
}

/**
 * "these 6 books and wishes of yours", for an axis made by its works; an
 * axis of the library's books is not called the viewer's.
 */
function yourBooks(axis: TasteRadarAxis): string {
  const { books } = axis;
  if (axis.provenance === "library") {
    return books === 1
      ? "this book on the library's shelves"
      : `these ${books} books on the library's shelves`;
  }
  if (axis.provenance === "mixed") {
    return `these ${books} books and wishes, yours and the library's`;
  }
  return books === 1 ? "this book or wish of yours" : `these ${books} books and wishes of yours`;
}

/** The heading over an axis's examples: "of yours" only when all of them are the viewer's own. */
function nearestHeading(axis: TasteRadarAxis): string {
  const own = axis.examples.every((e) => e.evidence.some((kind) => kind !== "household"));
  return own ? "Nearest of yours" : "Nearest on the shelves";
}

/**
 * Says in words how much an axis weighs in the viewer's taste: a property
 * of the taste, never of the book.
 *
 * @param share - How much of the taste the axis carries, against the heaviest
 *   interest (1).
 * @returns A sentence such as "One of the strongest parts of your taste".
 */
function weighs(share: number): string {
  if (share >= 0.75) return "One of the strongest parts of your taste";
  if (share >= 0.4) return "A steady part of your taste";
  return "A smaller part of your taste";
}

/** What is said of a spoke shown because the book is near it, not for its weight in the taste. */
const PICKED_FOR_BOOK = "Shown because this book is near it";

/** What is said of a spoke that is one of the book's genres and none of the taste's parts. */
const PICKED_GENRE = "A genre of this book";

/**
 * How much of the viewer's taste carries a genre spoke's genre: none, or
 * how many of its books do, said as whose they are (`provenance`). The
 * server counts the taste's books other than the one shown.
 */
function genreInTaste(axis: TasteRadarAxis): string {
  const { books } = axis;
  const short = "not enough to make a part of your taste";
  if (axis.provenance === "library") {
    return books === 1
      ? `One book on the library's shelves in your taste is in it, ${short}`
      : `${books} books on the library's shelves in your taste are in it, ${short}`;
  }
  if (axis.provenance === "mixed") {
    return `${books} books and wishes in your taste, yours and the library's, are in it, ${short}`;
  }
  if (books === 0) return "None of your other books or wishes are in it";
  return books === 1
    ? `One of your other books or wishes is in it, ${short}`
    : `${books} of your other books and wishes are in it, ${short}`;
}

/** One line a screen reader hears for an axis. */
function spoken(axis: TasteRadarAxis): string {
  const like =
    axis.examples.length > 0
      ? ` ${nearestHeading(axis)}: ${axis.examples.map((e) => e.title).join(", ")}.`
      : "";
  const closest = axis.interests > 1 ? ` Closest to ${axis.interest_name}.` : "";
  if (axis.picked === "genre") return `${axis.name}: ${PICKED_GENRE}. ${genreInTaste(axis)}.`;
  const picked = axis.picked === "book" ? ` ${PICKED_FOR_BOOK}.` : "";
  return `${axis.name}: ${closeness(axis.score).toLowerCase()} ${yourBooks(axis)}. ${weighs(axis.share)}.${picked}${closest}${like}`;
}

/** Props of {@link TasteRadarChart}. */
export interface TasteRadarChartProps {
  /** Three to six axes, each with the book placed on it; fewer draw nothing. */
  axes: TasteRadarAxis[];
  /** Opens the details of one of the nearest books; without it they are not links. */
  onOpenWork?: OpenWork;
}

/** Opens the details of a book the library holds, from an axis's nearest books. */
export type OpenWork = (example: TasteRadarExample) => void;

/**
 * The radar itself: one wedge for each axis of a person's taste (their
 * books and wishes, grouped by meaning). The brick shape is how much of
 * the taste each axis holds and the teal shape how much of the book it
 * holds, measured the same way and drawn on one scale, so the two compare
 * directly: where they overlap the fill is deeper, and the book reaches
 * past the taste where it is more of that part than the taste is. A spoke that is a genre of the book no part of
 * the taste carries holds a full part of the book, so a mismatch shows.
 * Pointing at a wedge, focusing it or tapping it shows that axis's tile:
 * how close the book is and which of the person's own books are nearest.
 * A tap keeps the tile until another wedge is tapped, so it also works
 * without a pointer. The tile sits beside the chart, or under it where the
 * `@container` around both is narrow.
 */
export function TasteRadarChart({ axes, onOpenWork }: TasteRadarChartProps) {
  const [hovered, setHovered] = useState<number | null>(null);
  const [pinned, setPinned] = useState<number | null>(null);
  const tileId = useId();
  const tasteClipId = useId();
  if (axes.length < 3) return null;
  // The interest the book fits best opens the tile: a genre spoke always
  // reads a full fit, and says nothing of where it sits in the taste.
  const strongest = axes.reduce(
    (best, axis, i) =>
      axis.picked !== "genre" && (axes[best]!.picked === "genre" || axis.score > axes[best]!.score)
        ? i
        : best,
    0,
  );
  const shownIndex = hovered ?? pinned ?? strongest;
  const shown = axes[Math.min(shownIndex, axes.length - 1)]!;
  const step = 1 / axes.length;
  // The book and the taste on one scale, out to the largest share either
  // reaches: a book that is more of a part than the taste is reaches past
  // its outline.
  const top = Math.max(1, ...axes.map((axis) => Math.max(axis.book_share, axis.share)));
  const shape = axes.map((axis, i) => point(i * step, reach(axis.book_share, top)));
  const weights = axes.map((axis, i) => point(i * step, reach(axis.share, top)));
  return (
    <div className="flex flex-col items-center gap-3 @lg:flex-row @lg:items-start">
      <svg
        viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
        className="h-auto w-full max-w-[22.5rem] shrink-0"
        role="group"
        aria-label="How close this book is to each part of your taste"
      >
        {RINGS.map((ring) => (
          <polygon
            key={ring}
            points={polygon(axes.map((_, i) => point(i * step, reach(ring * top, top))))}
            className="fill-none stroke-ink/15"
            strokeWidth={1}
          />
        ))}
        {axes.map((axis, i) => {
          const [x, y] = point(i * step, RADIUS);
          return (
            <line
              key={axis.id}
              x1={WIDTH / 2}
              y1={HEIGHT / 2}
              x2={x}
              y2={y}
              className="stroke-ink/15"
              strokeWidth={1}
            />
          );
        })}
        <defs>
          <clipPath id={tasteClipId}>
            <polygon points={polygon(weights)} />
          </clipPath>
        </defs>
        <polygon
          points={polygon(weights)}
          className="fill-brick/45 stroke-brick"
          strokeWidth={1.5}
          strokeDasharray="4 3"
          strokeLinejoin="round"
          aria-hidden="true"
        />
        <polygon points={polygon(shape)} className="fill-teal/45" aria-hidden="true" />
        {/* Where the book and the taste overlap, a step deeper, so the
            match reads at a glance. */}
        <polygon
          points={polygon(shape)}
          clipPath={`url(#${tasteClipId})`}
          className="fill-teal/80"
          aria-hidden="true"
        />
        <polygon
          points={polygon(shape)}
          className="fill-none stroke-teal"
          strokeWidth={2}
          strokeLinejoin="round"
          aria-hidden="true"
        />
        {axes.map((axis, i) => {
          const active = i === shownIndex;
          const [dotX, dotY] = shape[i]!;
          // The wedge reaches half a step to each side of its axis and out to
          // the chart's edge, so the whole slice answers a pointer.
          const [left, tip, right] = [i - 1, i, i + 1].map((at) => point(at * step, RADIUS));
          const between = (a: [number, number], b: [number, number]): [number, number] => [
            (a[0] + b[0]) / 2,
            (a[1] + b[1]) / 2,
          ];
          // What lights up: the axis's share of the outer ring.
          const lit = polygon([
            [WIDTH / 2, HEIGHT / 2],
            between(left!, tip!),
            tip!,
            between(tip!, right!),
          ]);
          const wedge = polygon([
            [WIDTH / 2, HEIGHT / 2],
            point((i - 0.5) * step, REACH),
            point(i * step, REACH),
            point((i + 0.5) * step, REACH),
          ]);
          return (
            <g
              key={axis.id}
              role="button"
              tabIndex={0}
              aria-label={spoken(axis)}
              aria-pressed={pinned === i}
              aria-describedby={tileId}
              className="cursor-pointer focus:outline-none [&:focus-visible>.lit]:stroke-teal"
              onPointerEnter={(e) => {
                if (e.pointerType === "mouse") setHovered(i);
              }}
              onPointerLeave={() => setHovered(null)}
              onFocus={() => setHovered(i)}
              onBlur={() => setHovered(null)}
              onClick={() => setPinned(i)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  setPinned(i);
                }
              }}
            >
              <polygon points={wedge} className="fill-transparent" />
              <polygon
                points={lit}
                className={cn("lit", active ? "fill-teal/10" : "fill-transparent")}
                strokeWidth={1.5}
              />
              {axis.book_share > LOWEST ? (
                <circle
                  cx={dotX}
                  cy={dotY}
                  r={active ? 4.5 : 3}
                  className="fill-teal stroke-paper"
                  strokeWidth={1.5}
                />
              ) : null}
            </g>
          );
        })}
        {/*
         * The labels sit outside the wedges' buttons: a long name is cut
         * short on the chart, and a button's name must hold the text it
         * shows. Each button already says its axis's whole name.
         */}
        <g aria-hidden="true" className="pointer-events-none">
          {axes.map((axis, i) => {
            const active = i === shownIndex;
            const [labelX, labelY] = point(i * step, LABEL_RADIUS);
            const anchor =
              Math.abs(labelX - WIDTH / 2) < 1 ? "middle" : labelX > WIDTH / 2 ? "start" : "end";
            const lines = labelLines(axis.name);
            // A label's lines sit around its point, not under it.
            const firstLineY = labelY - ((lines.length - 1) * LABEL_LINE_HEIGHT) / 2;
            return (
              <text
                key={axis.id}
                x={labelX}
                y={firstLineY}
                textAnchor={anchor}
                dominantBaseline="middle"
                className={cn(
                  "text-[11px]",
                  active ? "fill-ink font-semibold" : "fill-ink/70 font-medium",
                )}
              >
                {lines.map((line, at) => (
                  <tspan key={at} x={labelX} dy={at === 0 ? 0 : LABEL_LINE_HEIGHT}>
                    {/* The space keeps the label's text the name as it is read;
                        a hyphenated word runs on without one. */}
                    {at + 1 < lines.length && !line.endsWith("-") ? `${line} ` : line}
                  </tspan>
                ))}
              </text>
            );
          })}
        </g>
      </svg>
      <div className="w-full min-w-0 space-y-2 @lg:mt-6 @lg:flex-1">
        {/* Every axis's summary shares one grid cell, so the tile is as
            tall as the longest of them and the page under it stays put
            as the shown axis changes; only the shown one is visible. */}
        <div
          id={tileId}
          aria-live="polite"
          className="grid rounded-md bg-card-mid px-3 py-2 ring-1 ring-ink/5"
        >
          {axes.map((axis) => (
            <div
              key={axis.id}
              className={cn("[grid-area:1/1] min-w-0", axis === shown ? null : "invisible")}
              aria-hidden={axis === shown ? undefined : true}
              inert={axis !== shown}
            >
              <AxisSummary axis={axis} onOpenWork={onOpenWork} />
            </div>
          ))}
        </div>
        <Legend />
      </div>
    </div>
  );
}

/** `value` held between 0 and 1. */
function clamp(value: number): number {
  return Math.min(Math.max(value, 0), 1);
}

/** What the shapes of the radar and their overlap stand for. */
function Legend() {
  return (
    <ul className="space-y-0.5 text-xs text-ink/70">
      <li className="flex items-center gap-2">
        <svg width="18" height="8" aria-hidden="true">
          <rect x="1" y="1" width="16" height="6" className="fill-teal/45 stroke-teal" />
        </svg>
        How much of this book falls in each part
      </li>
      <li className="flex items-center gap-2">
        <svg width="18" height="8" aria-hidden="true">
          <rect
            x="1"
            y="1"
            width="16"
            height="6"
            className="fill-brick/45 stroke-brick"
            strokeWidth={1.5}
            strokeDasharray="3 2"
          />
        </svg>
        How much of your taste falls in each part
      </li>
      <li className="flex items-center gap-2">
        <svg width="18" height="8" aria-hidden="true">
          <rect x="1" y="1" width="16" height="6" className="fill-brick/45" />
          <rect x="1" y="1" width="16" height="6" className="fill-teal/80" />
        </svg>
        Where they overlap
      </li>
    </ul>
  );
}

function RowsLegend() {
  return (
    <ul className="space-y-0.5 text-xs text-ink/70">
      <li className="flex items-center gap-2">
        <svg width="18" height="8" aria-hidden="true">
          <rect x="1" y="2" width="16" height="4" rx="2" className="fill-teal" />
        </svg>
        How much of this book falls in each part
      </li>
      <li className="flex items-center gap-2">
        <svg width="18" height="10" aria-hidden="true">
          <rect x="8" y="0" width="2" height="10" rx="1" className="fill-ink/50" />
        </svg>
        How much of your taste falls in each part
      </li>
    </ul>
  );
}

/** What is said of one axis: its name, how close the book is, and the nearest of the person's own. */
function AxisSummary({ axis, onOpenWork }: { axis: TasteRadarAxis; onOpenWork?: OpenWork }) {
  if (axis.picked === "genre") {
    return (
      <>
        <p className="text-sm font-semibold text-ink">{axis.name}</p>
        <p className="text-sm text-teal-text">{PICKED_GENRE}</p>
        <p className="text-xs text-ink/70">{genreInTaste(axis)}</p>
      </>
    );
  }
  return (
    <>
      <p className="text-sm font-semibold text-ink">{axis.name}</p>
      <p className="text-sm text-teal-text">
        {closeness(axis.score)}
        <span className="text-ink/70"> {yourBooks(axis)}</span>
      </p>
      <p className="text-xs text-ink/70">{weighs(axis.share)}</p>
      {axis.picked === "book" ? <p className="text-xs text-ink/70">{PICKED_FOR_BOOK}</p> : null}
      {axis.interests > 1 ? (
        <p className="text-xs text-ink/70">Closest to {axis.interest_name}</p>
      ) : null}
      {axis.examples.length > 0 ? (
        <>
          <p className="mt-2 text-xs font-semibold uppercase tracking-wide text-ink/70">
            {nearestHeading(axis)}
          </p>
          <ul className="mt-1 space-y-1">
            {axis.examples.map((example) => (
              <li key={example.work_id} className="min-w-0">
                <NearestBook example={example} onOpenWork={onOpenWork} />
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </>
  );
}

/**
 * One of an axis's nearest books: a small cover, then its title proper
 * (its subtitle is left off). A book the library holds opens its details
 * when `onOpenWork` is given; a wish for one it does not is plain text.
 */
function NearestBook({
  example,
  onOpenWork,
}: {
  example: TasteRadarExample;
  onOpenWork?: OpenWork;
}) {
  const body = (
    <>
      <CoverThumb path={example.cover_path} className="h-8 w-8 shrink-0 rounded-sm" />
      <span className="line-clamp-2 min-w-0">{example.title}</span>
    </>
  );
  if (!example.held || !onOpenWork) {
    return <span className="flex items-center gap-2 text-sm text-ink">{body}</span>;
  }
  return (
    <button
      type="button"
      onClick={() => onOpenWork(example)}
      title={example.subtitle ? `${example.title}: ${example.subtitle}` : example.title}
      className="flex w-full min-w-0 items-center gap-2 rounded-sm text-left text-sm text-ink hover:text-teal-text hover:underline focus-visible:outline-2 focus-visible:outline-teal"
    >
      {body}
    </button>
  );
}

/** Props of {@link TasteAxisRows}. */
export interface TasteAxisRowsProps {
  /** One or two axes, each with the book placed on it. */
  axes: TasteRadarAxis[];
  /** Opens the details of one of the nearest books; without it they are not links. */
  onOpenWork?: OpenWork;
}

/**
 * A taste of one or two axes, which make no shape on a radar: a tile for
 * each axis with a bar for how much of the book falls in that group
 * (`book_share`) and a mark for how much of the taste does (`share`), on
 * one scale as the radar draws them: the larger of 1 and the largest of
 * either at the full width.
 */
export function TasteAxisRows({ axes, onOpenWork }: TasteAxisRowsProps) {
  const top = Math.max(1, ...axes.map((axis) => Math.max(axis.book_share, axis.share)));
  const width = (value: number) => `${Math.round(clamp(value / top) * 100)}%`;
  return (
    <div className="space-y-2">
      <ul className="grid gap-2 @lg:grid-cols-2">
        {axes.map((axis) => (
          <li
            key={axis.id}
            aria-label={spoken(axis)}
            className="min-w-0 rounded-md bg-card-mid px-3 py-2 ring-1 ring-ink/5"
          >
            <AxisSummary axis={axis} onOpenWork={onOpenWork} />
            <div className="relative mt-2 h-1.5 rounded-full bg-ink/10" aria-hidden="true">
              <div
                className="h-full rounded-full bg-teal"
                style={{ width: width(axis.book_share) }}
              />
              <div
                className="absolute -top-0.5 h-2.5 w-0.5 -translate-x-1/2 rounded-full bg-ink/50"
                style={{ left: width(axis.share) }}
              />
            </div>
          </li>
        ))}
      </ul>
      <RowsLegend />
    </div>
  );
}

/** Props of {@link TasteRadar}. */
export interface TasteRadarProps {
  /** The library work shown, when the dialog shows one. */
  workId?: string | null;
  /**
   * The library work a store title is known to be: from the viewer's
   * wish, a holding, or the catalog. The radar measures the title as that
   * work, without itself when it is one of the taste's own (anyone's wish
   * the taste counts), and falls back to the title's own text while the
   * work has no vector or the viewer may not see it.
   */
  knownWorkId?: string | null;
  /** Display title; a store title is read from this and the fields below. */
  title: string;
  /** Authors, as one comma-separated line. */
  authors?: string | null;
  /** Series names, as one comma-separated line. */
  series?: string | null;
  /** Genres or categories, as one line. */
  genres?: string | null;
  /** Synopsis. */
  description?: string | null;
  /** Opens the details of one of an axis's nearest books the library holds. */
  onOpenWork?: OpenWork;
}

/**
 * "How it fits your taste": the radar of the book a page shows. Asks for
 * it once the book's details have held still for a moment, since a page
 * fills them in as stores answer. A taste of one or two groups is shown as
 * a row for each ({@link TasteAxisRows}). Renders nothing while it loads,
 * when the library has no embedding model, when the viewer has fewer than
 * two books and wishes to measure against, or while their taste profile
 * is being built again: a book is never drawn at zero for lack of one.
 */
export function TasteRadar({
  workId,
  knownWorkId,
  title,
  authors,
  series,
  genres,
  description,
  onOpenWork,
}: TasteRadarProps) {
  // What to ask about: the work alone when there is one; a store title as
  // the work it is known to be, with its text for while that has no vector.
  const query: TasteRadarQuery = workId
    ? { work_id: workId }
    : { work_id: knownWorkId ?? null, title, authors, series, genres, description };
  const key = JSON.stringify(query);
  // The book, whatever is known of it so far.
  const book = workId ?? title;
  // The axes read, with the book they place.
  const [read, setRead] = useState<{ book: string; axes: TasteRadarAxis[] } | null>(null);

  useEffect(() => {
    let current = true;
    let timer = 0;
    const ask = (attempt: number) => {
      fetchTasteRadar(JSON.parse(key) as TasteRadarQuery)
        .then((res) => {
          if (!current) return;
          if (res.state === "ready") {
            setRead({ book, axes: res.axes });
            return;
          }
          // The book's text or the taste is still being embedded: ask again.
          if (radarWorthRetry(res.state)) retry(attempt);
          else setRead({ book, axes: [] });
        })
        .catch(() => {
          // The model or the server was too busy to answer in time (the
          // first ask about a store title embeds its text). An extra of
          // the page: without it the page is complete.
          if (current) retry(attempt);
        });
    };
    const retry = (attempt: number) => {
      const wait = RETRY_MS[attempt];
      if (wait === undefined) {
        setRead({ book, axes: [] });
        return;
      }
      timer = window.setTimeout(() => ask(attempt + 1), wait);
    };
    timer = window.setTimeout(() => ask(0), SETTLE_MS);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [key, book]);

  // While more details of the same book are on their way, the radar
  // already drawn stays.
  const axes = read?.book === book ? read.axes : [];
  if (axes.length === 0) return null;
  return (
    <section id="taste-fit" className="@container space-y-3" aria-labelledby="taste-fit-heading">
      <h2 id="taste-fit-heading" className="font-display text-xl font-semibold text-ink">
        How it fits your taste
      </h2>
      {axes.length < 3 ? (
        <TasteAxisRows axes={axes} onOpenWork={onOpenWork} />
      ) : (
        <TasteRadarChart axes={axes} onOpenWork={onOpenWork} />
      )}
      {isFarFromAll(axes) ? <p className="text-xs text-ink/70">{FAR_FROM_ALL}</p> : null}
    </section>
  );
}
