import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { usePluginNames } from "@/components/usePluginNames";
import type { ChartOutcome } from "@/components/observability/useStoreRead";
import {
  formatValue,
  axisFraction,
  axisGrid,
  valueAxis,
  type Chart,
  type ChartSeries,
  type PanelUnit,
} from "@/lib/observability";
import { namePluginKeys } from "@/lib/pluginNames";
import { cn } from "@/lib/utils";

/** The chart's width until its box is measured, in pixels. */
const DEFAULT_WIDTH = 720;
/** The browser's usual text size, in pixels; the chart grows with the page's. */
const ROOT_TEXT = 16;
/** The chart's height at that size. */
const HEIGHT = 240;
/** Room above the plot. */
const TOP = 12;
/** Room for the time labels below. */
const BOTTOM = 30;
/** Room on the right. */
const RIGHT = 12;
/** The width of one letter of a label, on the safe side. */
const LETTER = 8;
/** The most room the value labels take on the left. */
const MAX_LEFT = 112;
/** The width a time label needs, with its gap: a time of day, and one with its date. */
const TICK_WIDTH = { day: 72, date: 118 };

/**
 * The colour of a series: its tone's colour when its name has a meaning
 * (an error is burnt orange wherever it appears), else its identity slot's
 * colour, or muted ink for "Other".
 *
 * @param series - The series.
 * @returns A CSS colour.
 */
function seriesColour(series: Pick<ChartSeries, "slot" | "tone">): string {
  if (series.tone) return `var(--color-tone-${series.tone})`;
  return series.slot >= 1 && series.slot <= 12
    ? `var(--color-series-${series.slot})`
    : "color-mix(in srgb, var(--color-ink) 45%, transparent)";
}

/**
 * The dash pattern of a series' line. Errors are dashed and warnings
 * dotted, so the two stay apart without telling orange from amber.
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
 * @param props - The chart, what its values count, and its title, which the
 *   card around it already shows.
 */
export function TimeSeriesChart({
  chart,
  unit,
  title,
}: {
  chart: Chart;
  unit: PanelUnit | "value";
  title: string;
}) {
  const names = usePluginNames();
  // A bucket picked on one answer means nothing on the next: the pick
  // remembers its chart, and a new chart starts with none.
  const [picked, setPicked] = useState<{ chart: Chart; index: number } | null>(null);
  const active = picked?.chart === chart ? picked.index : null;
  const setActive = (index: number | null) => setPicked(index === null ? null : { chart, index });
  const [{ width, scale }, setSize] = useState({ width: DEFAULT_WIDTH, scale: 1 });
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
      const text = Number.parseFloat(getComputedStyle(document.documentElement).fontSize);
      if (measured > 0) setSize({ width: measured, scale: text > 0 ? text / ROOT_TEXT : 1 });
    });
    observer.observe(box);
    return () => observer.disconnect();
  }, [drawn]);
  if (!drawn) {
    // Series with no values are buckets the query could not work out, not
    // an empty range.
    const unknown = chart.buckets.length > 0 && chart.series.length > 0;
    return (
      <div className="space-y-1 py-8 text-center text-ink/70">
        <p>
          {unknown
            ? "Records came back, but no value can be worked out for this range yet."
            : "Nothing recorded in this range."}
        </p>
        {chart.truncated ? <p>{TRUNCATED}</p> : null}
      </div>
    );
  }
  const axis = valueAxis(values);
  // Counted in steps, so the lines land on round values (and 0).
  const grid = axisGrid(axis, MAX_GRID_LINES);
  const letters = Math.max(...grid.map((v) => formatValue(v, unit).length));
  const left = Math.min(MAX_LEFT, 14 + letters * LETTER) * scale;
  const right = RIGHT * scale;
  const top = TOP * scale;
  const height = HEIGHT * scale;
  const plotW = Math.max(1, width - left - right);
  const plotH = height - top - BOTTOM * scale;
  const count = chart.buckets.length;
  const x = (i: number) => left + (count === 1 ? plotW / 2 : (i / (count - 1)) * plotW);
  const y = (v: number) => top + plotH - axisFraction(axis, v) * plotH;
  // As many times as fit without touching, the first and the last always.
  const steps = Math.min(
    3,
    Math.max(1, Math.floor(plotW / (scale * (long ? TICK_WIDTH.date : TICK_WIDTH.day))) - 1),
  );
  const ticks = Array.from(
    new Set(Array.from({ length: steps + 1 }, (_, i) => Math.round((i * (count - 1)) / steps))),
  );

  const pick = (event: PointerEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const at = ((event.clientX - box.left) / box.width) * width;
    const i = count === 1 ? 0 : Math.round(((at - left) / plotW) * (count - 1));
    setActive(Math.min(count - 1, Math.max(0, i)));
  };
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    // Alt and an arrow is the browser's Back.
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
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
    <figure className="min-w-0 space-y-3">
      {chart.series.length > 1 ? (
        <ul
          className="flex flex-wrap gap-x-4.5 gap-y-1 text-[0.9375rem]/5 text-ink"
          aria-label={`${title} series`}
        >
          {chart.series.map((s) => (
            <li key={s.key} className="flex min-w-0 items-center gap-2 [overflow-wrap:anywhere]">
              <svg aria-hidden="true" viewBox="0 0 16 4" className="h-1.5 w-6 shrink-0">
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
              {namePluginKeys(s.label, names)}
            </li>
          ))}
        </ul>
      ) : null}
      <div
        ref={frame}
        className="relative rounded-md focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-teal"
        tabIndex={0}
        role="group"
        aria-label={`${title}: use the arrow keys to read each time`}
        aria-describedby={`${id}-reading`}
        onKeyDown={keys}
        onBlur={() => setActive(null)}
      >
        <svg
          viewBox={`0 0 ${width} ${height}`}
          // A finger along the chart reads it; up or down still scrolls the page.
          className="block h-auto w-full touch-pan-y"
          role="img"
          aria-label={title}
          onPointerDown={pick}
          onPointerMove={pick}
          onPointerCancel={() => setActive(null)}
          onPointerLeave={() => setActive(null)}
        >
          {grid.map((v) => (
            <g key={v}>
              <line
                x1={left}
                x2={width - right}
                y1={y(v)}
                y2={y(v)}
                className="stroke-ink/10"
                strokeWidth={1}
              />
              <text
                x={left - 8 * scale}
                y={y(v) + 5 * scale}
                textAnchor="end"
                className="fill-ink/70 text-[0.875rem]"
              >
                {formatValue(v, unit)}
              </text>
            </g>
          ))}
          {ticks.map((i) => (
            <text
              key={i}
              x={x(i)}
              y={height - 8 * scale}
              textAnchor={i === 0 ? "start" : i === count - 1 ? "end" : "middle"}
              className="fill-ink/70 text-[0.875rem]"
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
                strokeWidth={2.5 * scale}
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
                    r={4.5 * scale}
                    fill="currentColor"
                    className="stroke-card"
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
                y1={top}
                y2={top + plotH}
                className="stroke-ink/40"
                strokeWidth={1}
              />
              {shown.map(({ series, value }) => (
                <circle
                  key={series.key}
                  cx={x(active)}
                  cy={y(value ?? 0)}
                  r={4.5 * scale}
                  fill={seriesColour(series)}
                  className="stroke-card"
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
            "pointer-events-none absolute top-2 max-w-[min(20rem,75%)] rounded-lg bg-paper px-3.5 py-2.5 text-[0.9375rem]/5.5 text-ink shadow-lg ring-1 ring-ink/10",
            active === null && "sr-only",
            active !== null && x(active) > width / 2 ? "left-1" : "right-1",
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
                        className="h-2.5 w-2.5 shrink-0 rounded-full"
                        style={{ background: seriesColour(series) }}
                      />
                      <span className="min-w-0 flex-1 truncate">
                        {namePluginKeys(series.label, names)}
                      </span>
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
      {chart.truncated ? <p className="text-ink/70">{TRUNCATED}</p> : null}
      {chart.hidden > 0 ? (
        <p className="text-ink/70">{chart.hidden} smaller series not shown; filter to see them.</p>
      ) : null}
      <details className="text-[0.9375rem]/5 text-ink">
        <summary className="w-fit cursor-pointer select-none rounded-sm py-1 text-ink/70 hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal">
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
            <thead className="sticky top-0 bg-card">
              <tr>
                <th scope="col" className="whitespace-nowrap px-2.5 py-1.5 font-semibold">
                  Time
                </th>
                {chart.series.map((s) => (
                  <th
                    key={s.key}
                    scope="col"
                    className="whitespace-nowrap px-2.5 py-1.5 font-semibold"
                  >
                    {namePluginKeys(s.label, names)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {chart.buckets.map((at, i) => (
                <tr key={at} className="border-t border-ink/5">
                  <th scope="row" className="whitespace-nowrap px-2.5 py-1.5 font-normal">
                    {timeLabel(at, long, fine)}
                  </th>
                  {chart.series.map((s) => (
                    <td key={s.key} className="px-2.5 py-1.5">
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

/**
 * A chart with its name and what it shows, or why there is none.
 *
 * @param props - `outcome` is `null` until the first answer; `busy` is true
 *   while the next one is read.
 */
export function ChartCard({
  title,
  sub,
  outcome,
  busy,
}: {
  title: string;
  sub?: ReactNode;
  outcome: ChartOutcome | null;
  busy: boolean;
}) {
  const id = useId();
  return (
    <section
      aria-labelledby={id}
      aria-busy={busy}
      className="flex min-w-0 flex-col gap-3 rounded-xl bg-card px-3.5 py-4 shadow-sm ring-1 ring-ink/5 md:px-5"
    >
      <div>
        <h2 id={id} className="font-display text-xl font-semibold text-ink">
          {title}
        </h2>
        {sub ? <p className="max-w-[75ch] text-ink/70">{sub}</p> : null}
      </div>
      {outcome === null ? (
        <p className="py-8 text-center text-ink/70">Loading…</p>
      ) : outcome.chart === null ? (
        <p className="text-brick-text">{outcome.error}</p>
      ) : (
        <div
          className={cn("transition-opacity motion-reduce:transition-none", busy && "opacity-60")}
        >
          <TimeSeriesChart chart={outcome.chart} unit={outcome.unit} title={title} />
        </div>
      )}
    </section>
  );
}
