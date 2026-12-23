import { describe, expect, it } from "vitest";
import type { PurchaseHint, Wish, WishArrival } from "@/lib/api";
import type { CatalogTitle } from "@/lib/catalogTitle";
import {
  isReadyToPlay,
  openBookAddress,
  openBookIn,
  openBookKey,
  priceLine,
  priceLines,
  wishArrival,
} from "@/lib/wishlist";

function wish(arrival?: Partial<WishArrival>): Wish {
  return {
    uuid: "w1",
    title: "Emma",
    arrival: arrival
      ? { acquire_status: "acquired", play_edition_id: "e1", is_started: false, ...arrival }
      : null,
  } as Wish;
}

describe("a wish the library now holds", () => {
  it("is ready to play until the reader starts it", () => {
    expect(isReadyToPlay(wish({}))).toBe(true);
    expect(isReadyToPlay(wish())).toBe(false);
    expect(isReadyToPlay(wish({ play_edition_id: undefined }))).toBe(false);
    expect(isReadyToPlay(wish({ is_started: true }))).toBe(false);
  });

  it("says how far it has come", () => {
    expect(wishArrival(undefined)).toBeNull();
    expect(wishArrival(wish())).toBeNull();
    expect(wishArrival(wish({}))).toBe("In the library");
    expect(wishArrival(wish({ acquire_status: "queued" }))).toBe("Downloading");
    expect(wishArrival(wish({ acquire_status: "not_acquired" }))).toBe("Not downloaded yet");
  });
});

describe("the best price", () => {
  it("names the store", () => {
    expect(priceLine(null)).toBeNull();
    expect(priceLine({ source: "chirp" })).toBeNull();
    expect(priceLine({ source: "audible", price_label: "$12.99" })).toBe("$12.99 at Audible");
  });

  it("is asked for each title, and one failure leaves the others", async () => {
    const title = (name: string) => ({ title: name, entry_key: name }) as CatalogTitle;
    const { lines, unfinished } = await priceLines(
      [title("Emma"), title("Gone"), title("Unpriced"), { title: "Keyless" } as CatalogTitle],
      async (query) => {
        if (query.title === "Gone") throw new Error("offline");
        const best = { source: "audible", product_id: "1", price_label: "$5" } as PurchaseHint;
        const unpriced = query.title === "Unpriced";
        return { best: unpriced ? null : best, incomplete: unpriced };
      },
    );
    expect([...lines]).toEqual([["Emma", "$5 at Audible"]]);
    expect(unfinished.map((again) => again.title)).toEqual(["Unpriced"]);
  });
});

describe("the open book's address", () => {
  const mine = { wishlist_uuid: "w1", title: "Mine" } as CatalogTitle;
  const queued = { entry_key: "work|narration", title: "Queued" } as CatalogTitle;

  it("names a row of everyone's wishes by its entry, else the wish", () => {
    expect(openBookKey(mine)).toBe("w1");
    expect(openBookKey(queued)).toBe("work|narration");
    expect(openBookKey({})).toBeNull();
  });

  it("goes there and back, and keeps what else the address says", () => {
    const at = { pathname: "/wishlist", search: "?a=1" };
    const open = openBookAddress(at, openBookKey(queued));
    expect(open).toBe("/wishlist?a=1&book=work%7Cnarration");
    const search = open.slice("/wishlist".length);
    expect(openBookIn([mine, queued], search)).toBe(queued);
    expect(openBookIn([mine], search)).toBeNull();
    expect(openBookIn([mine], "?book=w1")).toBe(mine);
    expect(openBookIn([mine], "")).toBeNull();
    expect(openBookAddress({ pathname: "/wishlist", search }, null)).toBe("/wishlist?a=1");
  });
});
