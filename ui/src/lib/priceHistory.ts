/**
 * What a book cost over time, worked out for the chart on its page.
 *
 * @module
 */
import type { PriceHistory, PricePeriod, StorePriceHistory } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";

/** One day, in milliseconds. */
const DAY = 86_400_000;

/** Days of an unchanged price before its history says anything. */
const STEADY_DAYS = 14;

/**
 * The chart colour of each store, the same on every book. Only colours
 * without a meaning of their own (`index.css`).
 */
const STORE_SLOT: Readonly<Record<string, number>> = {
  audible: 5,
  libro: 6,
  chirp: 9,
  graphicaudio: 10,
};

/** The colours the other stores take in turn. */
const OTHER_SLOTS = [11, 12] as const;

/** One store's line. */
export type PriceLine = {
  /** The store's id. */
  source: string;
  /** The store's name, and that these are member prices. */
  label: string;
  /** Its colour, as `--color-series-<slot>`; `null` for muted ink. */
  slot: number | null;
  /** The price from each moment on, oldest first. */
  steps: { at: number; until: number; period: PricePeriod }[];
};

/** Everything the chart draws. */
export type PriceChart = {
  /** ISO 4217 code of every line. */
  currency: string;
  /** One line per store. */
  lines: PriceLine[];
  /** The first moment a price is known, in milliseconds. */
  start: number;
  /** The last one. */
  end: number;
  /** Every moment a price changed, and the end, in order. */
  moments: number[];
};

/**
 * The lines to draw: the stores that ask in the most common currency, as
 * prices in two currencies share no axis.
 *
 * @param history - The stores' histories.
 * @returns The chart, or `null` when there is nothing to tell yet: no price
 *   ever changed and none is two weeks old.
 */
export function priceChart(history: PriceHistory): PriceChart | null {
  const byCurrency = new Map<string, StorePriceHistory[]>();
  for (const store of history.stores) {
    if (store.periods.length === 0) continue;
    byCurrency.set(store.currency, [...(byCurrency.get(store.currency) ?? []), store]);
  }
  const [most] = [...byCurrency].sort((a, b) => b[1].length - a[1].length);
  if (!most) return null;
  const [currency, stores] = most;
  let others = 0;
  const lines = stores.map((store): PriceLine => {
    const id = store.source.toLowerCase();
    return {
      source: id,
      label: store.member ? `${storeLabel(id)} (member)` : storeLabel(id),
      slot: STORE_SLOT[id] ?? OTHER_SLOTS[others++] ?? null,
      steps: store.periods.map((period) => ({
        at: Date.parse(period.from),
        until: Date.parse(period.until),
        period,
      })),
    };
  });
  const starts = lines.flatMap((line) => line.steps.map((step) => step.at));
  const start = Math.min(...starts);
  const end = Math.max(...lines.map((line) => line.steps.at(-1)!.until));
  const changed = lines.some((line) => line.steps.length > 1);
  if (!changed && end - start < STEADY_DAYS * DAY) return null;
  const moments = [...new Set([...starts, end])].sort((a, b) => a - b);
  return { currency, lines, start, end, moments };
}

/**
 * What a store asked at a moment. A price holds until the next one is seen.
 *
 * @param line - The store's line.
 * @param at - The moment, in milliseconds.
 * @returns The period, or `null` before the store's first price.
 */
export function priceAt(line: PriceLine, at: number): PricePeriod | null {
  return line.steps.filter((step) => step.at <= at).at(-1)?.period ?? null;
}

/**
 * The SVG path of a line, in steps: level until the price changes.
 *
 * @param line - The store's line.
 * @param x - Where a moment is.
 * @param y - Where a price is.
 * @returns The path's `d`.
 */
export function stepPath(
  line: PriceLine,
  x: (at: number) => number,
  y: (cents: number) => number,
): string {
  let d = "";
  line.steps.forEach((step, i) => {
    const height = y(step.period.price_cents).toFixed(1);
    d += i === 0 ? `M${x(step.at).toFixed(1)},${height}` : `H${x(step.at).toFixed(1)}V${height}`;
  });
  return `${d}H${x(line.steps.at(-1)!.until).toFixed(1)}`;
}

/**
 * A day as the chart writes it.
 *
 * @param at - A moment, in milliseconds.
 * @returns For example `Dec 3, 2026`.
 */
export function dayLabel(at: number): string {
  return new Date(at).toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

/**
 * The lowest price seen, in a sentence.
 *
 * @param chart - The chart.
 * @returns For example `Lowest seen: $4.99 at Chirp, Dec 3, 2026.`, or that
 *   the price is at its lowest now.
 */
export function lowestLine(chart: PriceChart): string {
  const all = chart.lines.flatMap((line) =>
    line.steps.map((step) => ({ line, step, now: step === line.steps.at(-1) })),
  );
  // Of equal prices, one that stands now, else the latest.
  const [low] = all.sort(
    (a, b) =>
      a.step.period.price_cents - b.step.period.price_cents ||
      Number(b.now) - Number(a.now) ||
      b.step.at - a.step.at,
  );
  const { line, step, now } = low!;
  const where = `${step.period.price_label} at ${line.label}`;
  return now
    ? `${where} is the lowest seen since ${dayLabel(chart.start)}.`
    : `Lowest seen: ${where}, ${dayLabel(step.at)}.`;
}
