import { describe, expect, it } from "vitest";
import type { PriceHistory, StorePriceHistory } from "./api";
import { lowestLine, priceAt, priceChart, stepPath } from "./priceHistory";

// The start of a day of 2026-06, in milliseconds.
const day = (n: number) => Date.UTC(2026, 5, n, 12);

// A store asking each price from its day until the next one's.
function store(
  source: string,
  prices: [day: number, cents: number][],
  until: number,
  more: Partial<StorePriceHistory> = {},
): StorePriceHistory {
  return {
    source,
    product_id: "p",
    member: false,
    currency: "USD",
    periods: prices.map(([from, cents], i) => ({
      from: new Date(day(from)).toISOString(),
      until: new Date(day(prices[i + 1]?.[0] ?? until)).toISOString(),
      price_cents: cents,
      price_label: `$${(cents / 100).toFixed(2)}`,
    })),
    ...more,
  };
}

// The chart of `stores`, which must have one.
function chartOf(...stores: StorePriceHistory[]) {
  const chart = priceChart({ stores } satisfies PriceHistory);
  if (!chart) throw new Error("no chart");
  return chart;
}

describe("priceChart", () => {
  it("waits for a change or two weeks", () => {
    expect(priceChart({ stores: [] })).toBeNull();
    expect(priceChart({ stores: [store("libro", [[1, 999]], 10)] })).toBeNull();
    expect(priceChart({ stores: [store("libro", [[1, 999]], 15)] })).not.toBeNull();
    const changed = [
      [1, 999],
      [2, 499],
    ] satisfies [number, number][];
    expect(priceChart({ stores: [store("libro", changed, 3)] })).not.toBeNull();
  });

  it("draws the stores of the most common currency, each in its own colour", () => {
    const chart = chartOf(
      store("graphicaudio", [[1, 999]], 20, { currency: "USD" }),
      store("audible", [[1, 700]], 20, { currency: "GBP", member: true }),
      store("newstore", [[2, 800]], 21, { currency: "GBP" }),
    );
    expect(chart.currency).toBe("GBP");
    expect(chart.lines.map((l) => [l.label, l.slot])).toEqual([
      ["Audible (member)", 5],
      [expect.any(String), 11],
    ]);
    expect(chart.moments).toEqual([day(1), day(2), day(21)]);
  });
});

describe("a line", () => {
  const chart = chartOf(
    store(
      "chirp",
      [
        [2, 2000],
        [10, 499],
        [12, 2000],
      ],
      20,
    ),
    store("libro", [[1, 1500]], 20),
  );
  const [chirp] = chart.lines;

  it("holds a price until the next is seen", () => {
    expect(priceAt(chirp!, day(1))).toBeNull();
    expect(priceAt(chirp!, day(9))?.price_cents).toBe(2000);
    expect(priceAt(chirp!, day(10))?.price_cents).toBe(499);
    expect(priceAt(chirp!, day(20))?.price_cents).toBe(2000);
  });

  it("is drawn in steps", () => {
    const x = (at: number) => (at - day(0)) / 86_400_000;
    expect(stepPath(chirp!, x, (cents) => cents / 100)).toBe("M2.0,20.0H10.0V5.0H12.0V20.0H20.0");
  });

  it("names the lowest price, and says when it is today's", () => {
    expect(lowestLine(chart)).toBe("Lowest seen: $4.99 at Chirp, Jun 10, 2026.");
    const now = chartOf(
      store(
        "libro",
        [
          [1, 1500],
          [9, 499],
        ],
        20,
      ),
    );
    expect(lowestLine(now)).toBe("$4.99 at Libro.fm is the lowest seen since Jun 1, 2026.");
  });
});
