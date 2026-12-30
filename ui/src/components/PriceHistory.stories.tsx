/**
 * Stories for {@link PriceHistoryChart}: a year at three stores with sales,
 * and one store in a currency without decimals.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { PricePeriod } from "@/lib/api";
import { PriceHistoryChart } from "./PriceHistory";

/** A period from one date to another at `cents`, on sale from `usual`. */
function period(from: string, until: string, cents: number, usual?: number): PricePeriod {
  const label = (amount: number) => `$${(amount / 100).toFixed(2)}`;
  return {
    from: `${from}T12:00:00Z`,
    until: `${until}T12:00:00Z`,
    price_cents: cents,
    price_label: label(cents),
    ...(usual ? { regular_price_cents: usual, regular_price_label: label(usual) } : {}),
  };
}

const meta = {
  title: "Book/PriceHistory",
  component: PriceHistoryChart,
  args: {
    history: {
      stores: [
        {
          source: "audible",
          product_id: "B08G9PRS1K",
          member: true,
          currency: "USD",
          periods: [
            period("2026-01-05", "2026-05-20", 2450),
            period("2026-05-21", "2026-05-28", 750, 2450),
            period("2026-05-29", "2026-12-20", 2205),
          ],
        },
        {
          source: "libro",
          product_id: "9780593395561",
          member: false,
          currency: "USD",
          periods: [period("2026-02-10", "2026-12-20", 1999)],
        },
        {
          source: "chirp",
          product_id: "project-hail-mary",
          member: false,
          currency: "USD",
          periods: [
            period("2026-03-01", "2026-09-30", 2399),
            period("2026-10-01", "2026-10-20", 499, 2399),
            period("2026-10-21", "2026-12-20", 2399),
          ],
        },
      ],
    },
  },
} satisfies Meta<typeof PriceHistoryChart>;

export default meta;

type Story = StoryObj<typeof meta>;

/** A year at three stores. */
export const ThreeStores: Story = {};

/** One store in yen. */
export const Yen: Story = {
  args: {
    history: {
      stores: [
        {
          source: "audible",
          product_id: "B0JP000001",
          member: false,
          currency: "JPY",
          periods: [
            { ...period("2026-06-01", "2026-08-01", 3500), price_label: "¥3500" },
            { ...period("2026-08-02", "2026-12-01", 1750), price_label: "¥1750" },
          ],
        },
      ],
    },
  },
};
