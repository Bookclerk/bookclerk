import { describe, expect, it } from "vitest";
import type { PurchaseHint, Recommendation } from "@/lib/api";
import { countHeld, formatMoney, missingLine, personTitle, storeNote } from "@/lib/entityText";

const hint = (source: string, price_cents: number | null): PurchaseHint => ({
  source,
  product_id: source,
  title: null,
  url: null,
  price_cents,
  price_label: price_cents === null ? null : `$${(price_cents / 100).toFixed(2)}`,
});

const card = (over: Partial<Recommendation>) =>
  ({ title: "Emma", purchase_hints: [], ...over }) as Recommendation;

describe("the words of series and person pages", () => {
  it("calls a person what they do, the most first", () => {
    expect(personTitle([])).toBe("");
    expect(personTitle([["author"]])).toBe("Author");
    expect(personTitle([["narrator"], ["narrator"]])).toBe("Narrator");
    expect(personTitle([["author", "narrator"]])).toBe("Author and narrator");
    expect(personTitle([["author"], ["narrator"], ["narrator"]])).toBe("Narrator and author");
  });

  it("counts minor units as the currency has them", () => {
    expect(formatMoney(1500, "USD")).toMatch(/15\.00/);
    expect(formatMoney(1500, "JPY")).toMatch(/1,?500/);
    expect(formatMoney(1500, "IDR")).toMatch(/15\.00/);
    expect(formatMoney(1500, "IQD")).toMatch(/1\.500/);
    expect(formatMoney(1500, "nonsense")).toBe("15.00 nonsense");
  });

  it("says what is missing costs, where, and what has no price", () => {
    const sum = { total_cents: 1299, currency: "USD", source: "libro", priced: 1, unpriced: 0 };
    expect(missingLine(sum)).toMatch(/^The other one costs .*12\.99 on Libro\.fm\.$/);
    expect(missingLine({ ...sum, source: undefined, priced: 3, unpriced: 2 })).toMatch(
      /^The other 5 cost .* at the cheapest store for each, not counting 2 with no price\.$/,
    );
  });

  it("counts books and the library's among them", () => {
    expect(countHeld(1, 0)).toBe("1 book, none in your library");
    expect(countHeld(6, 2)).toBe("6 books, 2 in your library");
  });

  it("names the best offer of a book not held", () => {
    const long = card({ length_minutes: 270 });
    expect(storeNote(long, hint("libro", 1299), false)).toBe("$12.99 on Libro.fm, 4h 30m");
    expect(storeNote(long, hint("chirp", null), false)).toBe("4h 30m");
    expect(storeNote(card({}), null, true)).toBe("On your wishlist");
    expect(storeNote(card({}), null, false)).toBe("Not in your library");
  });
});
