import { describe, expect, it } from "vitest";
import type { PurchaseHint, Recommendation, SeriesPage, WorkSummary } from "@/lib/api";
import type { HeardPlace } from "@/lib/playback";
import { bestOffer, historyRows, nextInSeries, nextLine, wishFrom } from "@/lib/playerExtras";

// A store link with a price.
const hint = (price: string | null, cents: number | null, rest: Partial<PurchaseHint> = {}) => ({
  source: "store",
  product_id: "1",
  title: null,
  url: `https://store.example/${price}`,
  price_label: price,
  price_cents: cents,
  ...rest,
});

// A series page with the given entries.
const series = (entries: object[]) =>
  ({ id: "s", name: "The Northern Roads", entries }) as unknown as SeriesPage;

const held = {
  id: "b",
  title: "Snow",
  cover_path: "/c",
  acquire_status: "acquired",
  formats: ["audiobook"],
  held_formats: ["audiobook"],
} as unknown as WorkSummary;
const card = {
  title: "Home",
  cover_path: null,
  purchase_hints: [hint("$9", 900)],
} as unknown as Recommendation;

describe("nextInSeries", () => {
  it("is the next entry that is a book", () => {
    const page = series([
      { work_id: "a", held },
      { work_id: "a", held },
      { work_id: "gap" },
      { work_id: "b", held, wished: false },
    ]);
    const next = nextInSeries(page, "a");
    expect(next).toMatchObject({ workId: "b", title: "Snow", coverPath: "/c", card: null });
    expect(next && nextLine(next)).toBe("In the library");
    const text = { ...held, held_formats: ["ebook"] } as WorkSummary;
    expect(next && nextLine({ ...next, held: text })).toBe("In the library, no audio here yet");
  });

  it("offers one the library lacks with its price", () => {
    const next = nextInSeries(
      series([
        { work_id: "a", held },
        { work_id: "c", card, wished: true },
      ]),
      "a",
    );
    expect(next).toMatchObject({ title: "Home", held: null, wished: true });
    expect(next && nextLine(next)).toBe("Not in the library, $9");
    expect(next && nextLine({ ...next, card: null })).toBe("Not in the library");
  });

  it("is nothing after the last book or outside the series", () => {
    expect(nextInSeries(series([{ work_id: "a", held }]), "a")).toBeNull();
    expect(nextInSeries(series([{ work_id: "b", held }]), "a")).toBeNull();
  });
});

describe("bestOffer", () => {
  it("is the lowest price that can be bought", () => {
    expect(
      bestOffer([
        hint("$15", 1500),
        hint("$20", 2000, { member_price_cents: 700, member_price_label: "$7" }),
        hint("$1", 100, { url: null }),
        hint(null, null),
      ]),
    ).toEqual({ label: "$7", url: "https://store.example/$20" });
    expect(bestOffer([])).toBeNull();
  });
});

describe("historyRows", () => {
  const today = new Date(2026, 10, 23, 12, 0).getTime();
  const stop = (id: string, hour: number, rest: Partial<HeardPlace>): HeardPlace => ({
    session_id: id,
    position_ms: 1000,
    at: new Date(2026, 10, 22, hour, 0).toISOString(),
    player: "app",
    player_name: "",
    ...rest,
  });

  it("puts this visit's places among the earlier ones, the latest first", () => {
    const rows = historyRows(
      [
        { positionMs: 5, at: today - 60_000, because: "chapter" },
        { positionMs: 6, at: new Date(2026, 10, 22, 11, 30).getTime(), because: "sleep" },
      ],
      [
        stop("a", 13, { player: "web", player_name: "Web (Firefox)" }),
        stop("b", 12, { player: "web", player_name: "Something" }),
        stop("c", 11, { player: "desktop", player_name: "Desktop" }),
        stop("d", 10, { player_name: "Riley's phone" }),
        stop("e", 9, {}),
      ],
      today,
      "en-US",
    );
    expect(rows.map((row) => row.words.replace(/\s/g, " "))).toEqual([
      "Today, 11:59 AM, before you changed chapter",
      "Yesterday, 1:00 PM, in Firefox",
      "Yesterday, 12:00 PM, in a browser",
      "Yesterday, 11:30 AM, when the sleep timer stopped it",
      "Yesterday, 11:00 AM, on the desktop app",
      "Yesterday, 10:00 AM, on Riley's phone",
      "Yesterday, 9:00 AM, in a player app",
    ]);
    expect(new Set(rows.map((row) => row.key)).size).toBe(rows.length);
  });
});

describe("wishFrom", () => {
  it("leaves out what is not known", () => {
    expect(wishFrom({ title: "Home", authors: null, asin: "B0" })).toMatchObject({
      title: "Home",
      authors: undefined,
      asin: "B0",
    });
  });
});
