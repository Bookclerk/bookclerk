import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import {
  fetchPriceHistory,
  type PriceHistory as History,
  type PricePeriod,
  type PurchaseHintsQuery,
} from "@/lib/api";
import { formatMoney } from "@/lib/entityText";
import { axisFraction, axisGrid, valueAxis } from "@/lib/observability";
import {
  dayLabel,
  lowestLine,
  priceAt,
  priceChart,
  stepPath,
  type PriceChart,
  type PriceLine,
} from "@/lib/priceHistory";
import { cn } from "@/lib/utils";

/** The chart's width until its box is measured, in pixels. */
const DEFAULT_WIDTH = 360;
/** The browser's usual text size, in pixels; the chart grows with the page's. */
const ROOT_TEXT = 16;
/** The chart's height at that size. */
const HEIGHT = 190;
/** Room above and below the plot, and on its right. */
const ROOM = { top: 10, bottom: 28, right: 10 };
/** The width of one letter of a price, on the safe side. */
const LETTER = 8;
/** Most grid lines the price axis draws. */
const MAX_GRID_LINES = 8;

/** A line's colour. */
function colourOf(line: PriceLine): string {
  return line.slot === null
    ? "color-mix(in srgb, var(--color-ink) 45%, transparent)"
    : `var(--color-series-${line.slot})`;
}

/** A price, with the usual one struck through while it was a sale. */
function PeriodPrice({ period }: { period: PricePeriod }) {
  return (
    <span className="whitespace-nowrap tabular-nums">
      {period.price_label}
      {period.regular_price_label ? (
        <>
          <span className="sr-only">, usually </span>
          <s className="ml-1.5 text-ink/70">{period.regular_price_label}</s>
        </>
      ) : null}
    </span>
  );
}

/** Every price as a table. */
function PriceTable({ chart }: { chart: PriceChart }) {
  const cell = "px-2.5 py-1.5";
  return (
    <details className="text-[0.9375rem]/5 text-ink">
      <summary className="w-fit cursor-pointer select-none rounded-sm py-1 text-ink/70 hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal">
        Show as a table
      </summary>
      <div
        className="mt-2 max-h-64 overflow-auto rounded-md border border-ink/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-teal/40"
        tabIndex={0}
        role="region"
        aria-label="Price history as a table"
      >
        <table className="w-full text-left">
          <caption className="sr-only">Price history</caption>
          <thead className="sticky top-0 bg-card">
            <tr>
              {["Store", "Since", "Price"].map((name) => (
                <th key={name} scope="col" className={cn(cell, "font-semibold")}>
                  {name}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {chart.lines.flatMap((line) =>
              line.steps
                .map((step) => (
                  <tr key={`${line.source}-${step.at}`} className="border-t border-ink/5">
                    <th scope="row" className={cn(cell, "font-normal")}>
                      {line.label}
                    </th>
                    <td className={cn(cell, "whitespace-nowrap")}>{dayLabel(step.at)}</td>
                    <td className={cell}>
                      <PeriodPrice period={step.period} />
                    </td>
                  </tr>
                ))
                .reverse(),
            )}
          </tbody>
        </table>
      </div>
    </details>
  );
}

/**
 * What a book cost at each store over time: one stepped line per store, the
 * prices of any day under the pointer (or, with the arrow keys, of each day
 * one changed), and the same numbers as a table.
 *
 * @param props - The stores' histories.
 */
export function PriceHistoryChart({ history }: { history: History }) {
  const chart = priceChart(history);
  const [active, setActive] = useState<number | null>(null);
  const [{ width, scale }, setSize] = useState({ width: DEFAULT_WIDTH, scale: 1 });
  const frame = useRef<HTMLDivElement>(null);
  const id = useId();
  const drawn = chart !== null;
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
  if (!chart) return null;

  const axis = valueAxis(
    chart.lines.flatMap((line) => line.steps.map((step) => step.period.price_cents)),
  );
  const grid = axisGrid(axis, MAX_GRID_LINES);
  const money = (cents: number) => formatMoney(cents, chart.currency);
  const left = (10 + Math.max(...grid.map((v) => money(v).length)) * LETTER) * scale;
  const right = ROOM.right * scale;
  const top = ROOM.top * scale;
  const height = HEIGHT * scale;
  const plotW = Math.max(1, width - left - right);
  const plotH = height - top - ROOM.bottom * scale;
  const span = Math.max(1, chart.end - chart.start);
  const x = (at: number) => left + ((at - chart.start) / span) * plotW;
  const y = (cents: number) => top + plotH - axisFraction(axis, cents) * plotH;

  const pick = (event: PointerEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const at = ((event.clientX - box.left) / box.width) * width;
    const share = Math.min(1, Math.max(0, (at - left) / plotW));
    setActive(chart.start + share * span);
  };
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    // Alt and an arrow is the browser's Back.
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    const { moments } = chart;
    const back = event.key === "ArrowLeft";
    const next = back
      ? moments.filter((at) => active === null || at < active).at(-1)
      : moments.find((at) => active === null || at > active);
    if (next !== undefined) setActive(next);
  };
  const shown =
    active === null
      ? []
      : chart.lines.flatMap((line) => {
          const period = priceAt(line, active);
          return period ? [{ line, period }] : [];
        });

  return (
    <figure className="min-w-0 space-y-3">
      <p className="text-ink/70">{lowestLine(chart)}</p>
      <ul className="flex flex-wrap gap-x-4.5 gap-y-1 text-[0.9375rem]/5" aria-label="Stores">
        {chart.lines.map((line) => (
          <li key={line.source} className="flex items-center gap-2">
            <span
              aria-hidden="true"
              className="h-0.75 w-5 shrink-0 rounded-full"
              style={{ background: colourOf(line) }}
            />
            {line.label}
          </li>
        ))}
      </ul>
      <div
        ref={frame}
        className="relative rounded-md focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-teal"
        tabIndex={0}
        role="group"
        aria-label="Price history: use the arrow keys to read each change"
        aria-describedby={`${id}-reading`}
        onKeyDown={keys}
        onBlur={() => setActive(null)}
      >
        <svg
          viewBox={`0 0 ${width} ${height}`}
          // A finger along the chart reads it; up or down still scrolls the page.
          className="block h-auto w-full touch-pan-y"
          role="img"
          aria-label="Price history"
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
                {money(v)}
              </text>
            </g>
          ))}
          <text x={left} y={height - 6 * scale} className="fill-ink/70 text-[0.875rem]">
            {dayLabel(chart.start)}
          </text>
          <text
            x={width - right}
            y={height - 6 * scale}
            textAnchor="end"
            className="fill-ink/70 text-[0.875rem]"
          >
            {dayLabel(chart.end)}
          </text>
          {chart.lines.map((line) => (
            <path
              key={line.source}
              d={stepPath(line, x, y)}
              fill="none"
              stroke={colourOf(line)}
              strokeWidth={2.5 * scale}
              strokeLinejoin="round"
              strokeLinecap="round"
            />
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
              {shown.map(({ line, period }) => (
                <circle
                  key={line.source}
                  cx={x(active)}
                  cy={y(period.price_cents)}
                  r={4.5 * scale}
                  fill={colourOf(line)}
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
            "pointer-events-none absolute top-1 max-w-[min(18rem,80%)] rounded-lg bg-paper px-3.5 py-2.5 text-[0.9375rem]/5.5 text-ink shadow-lg ring-1 ring-ink/10",
            active === null && "sr-only",
            active !== null && x(active) > width / 2 ? "left-1" : "right-1",
          )}
        >
          {active !== null ? (
            <>
              <p className="font-semibold">{dayLabel(active)}</p>
              <ul className="mt-1 space-y-0.5">
                {shown.map(({ line, period }) => (
                  <li key={line.source} className="flex items-center gap-2">
                    <span
                      aria-hidden="true"
                      className="h-2.5 w-2.5 shrink-0 rounded-full"
                      style={{ background: colourOf(line) }}
                    />
                    <span className="min-w-0 flex-1 truncate">{line.label}</span>
                    <PeriodPrice period={period} />
                  </li>
                ))}
              </ul>
            </>
          ) : null}
        </div>
      </div>
      <PriceTable chart={chart} />
    </figure>
  );
}

/**
 * The price history of a book on its page, once the library has one to
 * tell; nothing until then.
 *
 * @param props - The book as its prices are looked up, or `null` while that
 *   lookup runs: it may add today's price.
 */
export function PriceHistory({ query }: { query: PurchaseHintsQuery | null }): ReactNode {
  const asked = query ? JSON.stringify(query) : "";
  const [answer, setAnswer] = useState<{ asked: string; history: History } | null>(null);
  useEffect(() => {
    if (!asked) return;
    let cancelled = false;
    fetchPriceHistory(JSON.parse(asked) as PurchaseHintsQuery)
      .then((history) => {
        if (!cancelled) setAnswer({ asked, history });
      })
      .catch(() => {
        // The page is whole without it.
      });
    return () => {
      cancelled = true;
    };
  }, [asked]);
  if (!answer || answer.asked !== asked || !priceChart(answer.history)) return null;
  return (
    <section className="space-y-3" aria-labelledby="book-price-history">
      <h2 id="book-price-history" className="font-display text-xl font-semibold">
        Price history
      </h2>
      <PriceHistoryChart history={answer.history} />
    </section>
  );
}
