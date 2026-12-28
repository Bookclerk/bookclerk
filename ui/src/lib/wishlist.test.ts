import { afterEach, describe, expect, it, vi } from "vitest";
import type { PurchaseHint, Wish, WishArrival } from "@/lib/api";
import type { CatalogTitle } from "@/lib/catalogTitle";
import {
  followPrices,
  isReadyToPlay,
  priceLine,
  priceLines,
  wishArrival,
  wishRowKey,
} from "@/lib/wishlist";
import { PRICE_RETRY_DELAYS_MS } from "@/lib/priceRetries";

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

describe("following prices", () => {
  afterEach(() => vi.useRealTimers());

  /**
   * Follows one title whose stores never finish answering.
   *
   * @param current - Whether the page still wants the answer.
   * @returns The lookup, and the end of the following.
   */
  function follow(current: () => boolean) {
    vi.useFakeTimers();
    const ask = vi.fn(async () => ({ best: null, incomplete: true }));
    const title = { entry_key: "e1", title: "Slow" } as CatalogTitle;
    const done = followPrices([title], ask, current, () => undefined);
    return { ask, done };
  }

  it("asks again for an unfinished title, a few times only", async () => {
    const { ask, done } = follow(() => true);
    await vi.advanceTimersByTimeAsync(PRICE_RETRY_DELAYS_MS[0]! - 1);
    expect(ask).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(300_000);
    await done;
    expect(ask).toHaveBeenCalledTimes(1 + PRICE_RETRY_DELAYS_MS.length);
  });

  it("stops once the page no longer wants the answer", async () => {
    let wanted = true;
    const { ask, done } = follow(() => wanted);
    await vi.advanceTimersByTimeAsync(1);
    wanted = false;
    await vi.advanceTimersByTimeAsync(300_000);
    await done;
    expect(ask).toHaveBeenCalledTimes(1);
  });
});

describe("the key of a row", () => {
  const mine = { wishlist_uuid: "w1", title: "Mine" } as CatalogTitle;
  const queued = { entry_key: "work|narration", title: "Queued" } as CatalogTitle;

  it("names a row of everyone's wishes by its entry, else the wish", () => {
    expect(wishRowKey(mine)).toBe("w1");
    expect(wishRowKey(queued)).toBe("work|narration");
    expect(wishRowKey({})).toBeNull();
  });
});
