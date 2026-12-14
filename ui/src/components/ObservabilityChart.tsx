import { useEffect, useId, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import {
  formatValue,
  axisFraction,
  axisGrid,
  valueAxis,
  type Chart,
  type ChartSeries,
  type PanelUnit,
} from "@/lib/observability";
import { cn } from "@/lib/utils";

/** The chart's width until its box is measured, in pixels. */
const DEFAULT_WIDTH = 720;
/** The chart's height, in pixels. */
const HEIGHT = 220;
/** Room for the value labels on the left. */
const LEFT = 64;
/** Room above the plot. */
const TOP = 12;
/** Room for the time labels below. */
const BOTTOM = 28;
/** Room on the right. */
const RIGHT = 12;

/**
 * The colour of a series: its tone's colour when its name has a meaning
 * (an error is red wherever it appears), else one of the six chart colours
 * by slot, or muted ink for "Other".
 *
 * @param series - The series.
 * @returns A CSS colour.
 */
function seriesColour(series: Pick<ChartSeries, "slot" | "tone">): string {
  if (series.tone) return `var(--color-tone-${series.tone})`;
  return series.slot >= 1 && series.slot <= 6
    ? `var(--color-series-${series.slot})`
    : "color-mix(in srgb, var(--color-ink) 45%, transparent)";
}

/**
 * The dash pattern of a series' line. Errors are dashed and warnings
 * dotted, so they stay apart from successes without telling red from
 * green.
 *
 * @param series - The series.
 * @param short - Whether it is the legend's short sample, which needs
 *   shorter dashes to show the pattern.
 * @returns An SVG `stroke-dasharray`, or `undefined` for a solid line.
 */
function seriesDash(series: Pick<ChartSeries, "tone">, short = false): string | undefined {
  if (series.tone === "critical") return short ? "4 3" : "6 4";
  if (series.tone === "warning") return short ? "0.5 3" : "0.5 4";
  return undefined;
}

/**
 * A bucket's time for an axis or tooltip.
 *
 * @param ms - Milliseconds since the epoch.
 * @param long - Whether the range spans days, so the date is shown.
 * @param seconds - Whether buckets are shorter than a minute, so seconds are shown.
 * @returns Local time such as `14:05`, `14:05:30`, or `Dec 13, 14:00`.
 */
function timeLabel(ms: number, long: boolean, seconds = false): string {
  const date = new Date(ms);
  return long
    ? date.toLocaleString("en-US", {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      })
    : date.toLocaleTimeString("en-US", {
        hour: "2-digit",
        minute: "2-digit",
        ...(seconds ? { second: "2-digit" as const } : {}),
        hour12: false,
      });
}

/** What a chart says when its answer was cut at a row or size cap. */
const TRUNCATED =
  "The answer hit its size limit, so the latest times are missing; narrow the range or add a filter.";

/** Most grid lines the value axis draws. */
const MAX_GRID_LINES = 20;

/**
 * The SVG path of one series: straight segments, broken where a bucket
 * has no value.
 *
 * @param series - The series.
 * @param x - A bucket's x.
 * @param y - A value's y.
 * @returns The path's `d`.
 */
function linePath(series: ChartSeries, x: (i: number) => number, y: (v: number) => number): string {
  let d = "";
  let drawing = false;
  series.values.forEach((value, i) => {
    if (value === null) {
      drawing = false;
      return;
    }
    d += `${drawing ? "L" : "M"}${x(i).toFixed(1)},${y(value).toFixed(1)}`;
    drawing = true;
  });
  return d;
}

/**
 * A time series chart: one line per series, a legend that names them,
 * a crosshair with every value at the bucket under the pointer (or chosen
 * with the arrow keys), and the same numbers as a table.
 *
 * @param props - The chart, what its values count, and its title.
 */
export function TimeSeriesChart({
  chart,
  unit,
  title,
  className,
}: {
  chart: Chart;
  unit: PanelUnit | "value";
  title: string;
  className?: string;
}) {
  // A bucket picked on one answer means nothing on the next: the pick
  // remembers its chart, and a new chart starts with none.
  const [picked, setPicked] = useState<{ chart: Chart; index: number } | null>(null);
  const active = picked?.chart === chart ? picked.index : null;
  const setActive = (index: number | null) => setPicked(index === null ? null : { chart, index });
  const [width, setWidth] = useState(DEFAULT_WIDTH);
  const frame = useRef<HTMLDivElement>(null);
  const id = useId();
  const long = chart.buckets.length > 1 && chart.buckets.at(-1)! - chart.buckets[0]! > 86_400_000;
  const values = chart.series.flatMap((s) => s.values).filter((v): v is number => v !== null);
  const fine = chart.buckets.length > 1 && chart.buckets[1]! - chart.buckets[0]! < 60_000;
  const drawn = chart.buckets.length > 0 && values.length > 0;
  // Draw at the box's own width, so text stays its size on any screen.
  useEffect(() => {
    const box = frame.current;
    if (!drawn || !box) return;
    const observer = new ResizeObserver(([entry]) => {
      const measured = Math.round(entry?.contentRect.width ?? 0);
      if (measured > 0) setWidth(measured);
    });
    observer.observe(box);
    return () => observer.disconnect();
  }, [drawn]);
  if (!drawn) {
    // Series with no values are buckets the query could not work out, not
    // an empty range.
    const unknown = chart.buckets.length > 0 && chart.series.length > 0;
    return (
      <div
        className={cn(
          "space-y-1 rounded-lg border border-ink/10 bg-card px-4 py-8 text-center text-sm text-ink/70",
          className,
        )}
      >
        <p>
          {unknown
            ? "Records came back, but no value can be worked out for this range yet."
            : "Nothing recorded in this range."}
        </p>
        {chart.truncated ? <p className="text-xs">{TRUNCATED}</p> : null}
      </div>
    );
  }
  const axis = valueAxis(values);
  const plotW = width - LEFT - RIGHT;
  const plotH = HEIGHT - TOP - BOTTOM;
  const count = chart.buckets.length;
  const x = (i: number) => LEFT + (count === 1 ? plotW / 2 : (i / (count - 1)) * plotW);
  const y = (v: number) => TOP + plotH - axisFraction(axis, v) * plotH;
  // Counted in steps, so the lines land on round values (and 0).
  const grid = axisGrid(axis, MAX_GRID_LINES);
  const ticks = Array.from(
    new Set([0, Math.round((count - 1) / 3), Math.round((2 * (count - 1)) / 3), count - 1]),
  );

  const pick = (event: PointerEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const at = ((event.clientX - box.left) / box.width) * width;
    const i = count === 1 ? 0 : Math.round(((at - LEFT) / plotW) * (count - 1));
    setActive(Math.min(count - 1, Math.max(0, i)));
  };
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const from = active ?? (event.key === "ArrowLeft" ? count : -1);
    setActive(Math.min(count - 1, Math.max(0, from + (event.key === "ArrowLeft" ? -1 : 1))));
  };
  const shown =
    active === null
      ? []
      : chart.series
          .map((s) => ({ series: s, value: s.values[active] ?? null }))
          .filter((row) => row.value !== null)
          .sort((a, b) => (b.value ?? 0) - (a.value ?? 0));

  return (
    <figure className={cn("space-y-2", className)}>
      {chart.series.length > 1 ? (
        <ul
          className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-ink/80"
          aria-label={`${title} series`}
        >
          {chart.series.map((s) => (
            <li key={s.key} className="flex items-center gap-1.5">
              <svg aria-hidden="true" width="16" height="4" className="shrink-0">
                <line
                  x1="1"
                  x2="15"
                  y1="2"
                  y2="2"
                  stroke={seriesColour(s)}
                  strokeWidth={2}
                  strokeLinecap="round"
                  strokeDasharray={seriesDash(s, true)}
                />
              </svg>
              {s.label}
            </li>
          ))}
        </ul>
      ) : null}
      <div
        ref={frame}
        className="relative rounded-lg border border-ink/10 bg-card focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-teal/40"
        tabIndex={0}
        role="group"
        aria-label={`${title}: use the arrow keys to read each time`}
        aria-describedby={`${id}-reading`}
        onKeyDown={keys}
        onBlur={() => setActive(null)}
      >
        <svg
          viewBox={`0 0 ${width} ${HEIGHT}`}
          className="block h-auto w-full touch-none"
          role="img"
          aria-label={title}
          onPointerMove={pick}
          onPointerLeave={() => setActive(null)}
        >
          {grid.map((v) => (
            <g key={v}>
              <line
                x1={LEFT}
                x2={width - RIGHT}
                y1={y(v)}
                y2={y(v)}
                className="stroke-ink/10"
                strokeWidth={1}
              />
              <text x={LEFT - 8} y={y(v) + 4} textAnchor="end" className="fill-ink/70 text-[11px]">
                {formatValue(v, unit)}
              </text>
            </g>
          ))}
          {ticks.map((i) => (
            <text
              key={i}
              x={x(i)}
              y={HEIGHT - 8}
              textAnchor={i === 0 ? "start" : i === count - 1 ? "end" : "middle"}
              className="fill-ink/70 text-[11px]"
            >
              {timeLabel(chart.buckets[i]!, long)}
            </text>
          ))}
          {chart.series.map((s) => (
            <g key={s.key} style={{ color: seriesColour(s) }}>
              <path
                d={linePath(s, x, y)}
                fill="none"
                stroke="currentColor"
                strokeWidth={2}
                strokeDasharray={seriesDash(s)}
                strokeLinejoin="round"
                strokeLinecap="round"
              />
              {s.values.map((v, i) =>
                v !== null && s.values[i - 1] == null && s.values[i + 1] == null ? (
                  <circle
                    key={i}
                    cx={x(i)}
                    cy={y(v)}
                    r={4}
                    fill="currentColor"
                    className="stroke-paper"
                    strokeWidth={2}
                  />
                ) : null,
              )}
            </g>
          ))}
          {active !== null ? (
            <g>
              <line
                x1={x(active)}
                x2={x(active)}
                y1={TOP}
                y2={TOP + plotH}
                className="stroke-ink/40"
                strokeWidth={1}
              />
              {shown.map(({ series, value }) => (
                <circle
                  key={series.key}
                  cx={x(active)}
                  cy={y(value ?? 0)}
                  r={4}
                  fill={seriesColour(series)}
                  className="stroke-paper"
                  strokeWidth={2}
                />
              ))}
            </g>
          ) : null}
        </svg>
        <div
          id={`${id}-reading`}
          aria-live="polite"
          className={cn(
            "pointer-events-none absolute top-2 max-w-[16rem] rounded-md border border-ink/10 bg-paper px-3 py-2 text-xs text-ink shadow-md",
            active === null && "sr-only",
            active !== null && x(active) > width / 2 ? "left-16" : "right-3",
          )}
        >
          {active !== null ? (
            <>
              <p className="font-semibold">{timeLabel(chart.buckets[active]!, long, fine)}</p>
              {shown.length ? (
                <ul className="mt-1 space-y-0.5">
                  {shown.map(({ series, value }) => (
                    <li key={series.key} className="flex items-center gap-2">
                      <span
                        aria-hidden="true"
                        className="inline-block h-2 w-2 rounded-full"
                        style={{ background: seriesColour(series) }}
                      />
                      <span className="min-w-0 flex-1 truncate">{series.label}</span>
                      <span className="tabular-nums">{formatValue(value ?? 0, unit)}</span>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="mt-1 text-ink/70">Nothing recorded.</p>
              )}
            </>
          ) : null}
        </div>
      </div>
      {chart.truncated ? <p className="text-xs text-ink/70">{TRUNCATED}</p> : null}
      {chart.hidden > 0 ? (
        <p className="text-xs text-ink/70">
          {chart.hidden} smaller series not shown; filter to see them.
        </p>
      ) : null}
      <details className="text-xs text-ink/80">
        <summary className="cursor-pointer select-none text-ink/70 hover:text-ink">
          Show as a table
        </summary>
        <div
          className="mt-2 max-h-64 overflow-auto rounded-md border border-ink/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-teal/40"
          tabIndex={0}
          role="region"
          aria-label={`${title} as a table`}
        >
          <table className="w-full text-left tabular-nums">
            <caption className="sr-only">{title}</caption>
            <thead className="sticky top-0 bg-paper">
              <tr>
                <th scope="col" className="px-2 py-1 font-semibold">
                  Time
                </th>
                {chart.series.map((s) => (
                  <th key={s.key} scope="col" className="px-2 py-1 font-semibold">
                    {s.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {chart.buckets.map((at, i) => (
                <tr key={at} className="border-t border-ink/5">
                  <th scope="row" className="px-2 py-1 font-normal">
                    {timeLabel(at, long, fine)}
                  </th>
                  {chart.series.map((s) => (
                    <td key={s.key} className="px-2 py-1">
                      {s.values[i] === null ? "—" : formatValue(s.values[i] ?? 0, unit)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
    </figure>
  );
}
