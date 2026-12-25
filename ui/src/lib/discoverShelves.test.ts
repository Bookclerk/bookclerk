import { describe, expect, it } from "vitest";
import type { DiscoverFeed, DiscoverShelf } from "./api";
import {
  appendShelfPage,
  applyFeedRead,
  EMPTY_SHOWN_FEED,
  FeedReadIntent,
  orderRowKeepingFirstScreen,
  readWithIntent,
  searchWithSeeAll,
  seeAllShelfFromSearch,
  seeAllSortFromSearch,
  shelfHasMore,
  shelfSorts,
  shelvesUnder,
  spotlightPick,
} from "./discoverShelves";

function shelf(id: string, items: number, total?: number): DiscoverShelf {
  return {
    id,
    title: id,
    subtitle: null,
    items: Array.from({ length: items }, (_, i) => ({ title: `${id}-${i}` })) as never,
    total,
  };
}

function feed(at: string, state: DiscoverFeed["state"], ids: string[]): DiscoverFeed {
  return { shelves: ids.map((id) => shelf(id, 3)), state, computed_at: at };
}

describe("applyFeedRead", () => {
  it("shows the first shelves a live read brings", () => {
    const preparing = applyFeedRead(EMPTY_SHOWN_FEED, feed("t0", "preparing", []), "load");
    const shown = applyFeedRead(preparing, feed("t1", "ready", ["a"]), "live");
    expect(shown.feed.shelves.map((s) => s.id)).toEqual(["a"]);
    expect(shown.newerReady).toBe(false);
  });

  it("keeps the shelves on screen when newer ones arrive unasked", () => {
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, feed("t1", "refreshing", ["a"]), "load");
    const still = applyFeedRead(shown, feed("t1", "refreshing", ["a"]), "live");
    expect(still.feed.state).toBe("refreshing");
    expect(still.newerReady).toBe(false);
    const done = applyFeedRead(still, feed("t2", "ready", ["b"]), "live");
    expect(done.feed.shelves.map((s) => s.id)).toEqual(["a"]);
    expect(done.feed.state).toBe("ready");
    expect(done.newerReady).toBe(true);
  });

  it("lets the ranking Refresh started replace the shelves until it lands", () => {
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, feed("t1", "ready", ["a"]), "load");
    const pressed = applyFeedRead(shown, feed("t1", "refreshing", ["a"]), "refresh");
    expect(pressed.awaitingRefresh).toBe(true);
    const landed = applyFeedRead(pressed, feed("t2", "ready", ["b"]), "live");
    expect(landed.feed.shelves.map((s) => s.id)).toEqual(["b"]);
    expect(landed.awaitingRefresh).toBe(false);
    const later = applyFeedRead(landed, feed("t3", "ready", ["c"]), "live");
    expect(later.feed.shelves.map((s) => s.id)).toEqual(["b"]);
    expect(later.newerReady).toBe(true);
    expect(applyFeedRead(later, feed("t3", "ready", ["c"]), "refresh").newerReady).toBe(false);
  });

  it("notes a newer ranking even when it holds no shelves", () => {
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, feed("t1", "ready", ["a"]), "load");
    const empty = applyFeedRead(shown, feed("t2", "ready", []), "live");
    expect(empty.feed.shelves.map((s) => s.id)).toEqual(["a"]);
    expect(empty.newerReady).toBe(true);
  });

  it("drops the shelves when the daemon withholds the feed", () => {
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, feed("t1", "ready", ["a"]), "load");
    const withheld = applyFeedRead(shown, { shelves: [], state: "preparing" }, "live");
    expect(withheld.feed.shelves).toEqual([]);
    expect(withheld.feed.state).toBe("preparing");
  });

  it("replaces the shelves a live read made under another visibility", () => {
    const seen = (at: string, ids: string[], visibility?: string): DiscoverFeed => ({
      ...feed(at, "ready", ids),
      visibility,
    });
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, seen("t1", ["a"], "scope-1:prices"), "load");
    // The same visibility keeps the rows, whatever was ranked since.
    const same = applyFeedRead(shown, seen("t2", ["b"], "scope-1:prices"), "live");
    expect(same.feed.shelves.map((s) => s.id)).toEqual(["a"]);
    // The scope changed and its ranking landed before this read, so no read
    // found the feed withheld.
    const scoped = applyFeedRead(same, seen("t3", ["c"], "scope-2:prices"), "live");
    expect(scoped.feed.shelves.map((s) => s.id)).toEqual(["c"]);
    expect(scoped.newerReady).toBe(false);
    const emptied = applyFeedRead(scoped, seen("t4", [], "scope-3:prices"), "live");
    expect(emptied.feed.shelves).toEqual([]);
    // An answer that names none says nothing of a change.
    const unnamed = applyFeedRead(scoped, seen("t5", ["d"]), "live");
    expect(unnamed.feed.shelves.map((s) => s.id)).toEqual(["c"]);
  });

  it("lets a poll that wins the race over Refresh replace the shelves", () => {
    // Refresh takes ticket 2; a poll started after it (ticket 3) answers
    // first, so Refresh's own answer is dropped as older.
    const intent = new FeedReadIntent();
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, feed("t1", "refreshing", ["a"]), "load");
    intent.ask("refresh", 2);
    const polled = applyFeedRead(
      shown,
      feed("t1", "refreshing", ["a"]),
      intent.accepted(3, "live"),
    );
    expect(polled.awaitingRefresh).toBe(true);
    const landed = applyFeedRead(polled, feed("t2", "ready", ["b"]), intent.accepted(4, "live"));
    expect(landed.feed.shelves.map((s) => s.id)).toEqual(["b"]);
    expect(landed.awaitingRefresh).toBe(false);
  });

  it("keeps the intent for its own read and drops it when that read fails", () => {
    const intent = new FeedReadIntent();
    intent.ask("refresh", 5);
    expect(intent.accepted(4, "live")).toBe("live");
    intent.failed(5);
    expect(intent.accepted(6, "live")).toBe("live");
  });

  it("lets a live read that wins carry the viewer's Refresh", () => {
    expect(readWithIntent("live", "refresh")).toBe("refresh");
    expect(readWithIntent("refresh", "load")).toBe("refresh");
  });

  it("keeps a pending Refresh when the viewer then hides a shelf", () => {
    const shown = applyFeedRead(EMPTY_SHOWN_FEED, feed("t1", "ready", ["a"]), "load");
    // The Refresh was applied before the load answers.
    const pressed = applyFeedRead(shown, feed("t1", "refreshing", ["a"]), "refresh");
    const hidden = applyFeedRead(pressed, feed("t1", "refreshing", ["a"]), "load");
    expect(hidden.awaitingRefresh).toBe(true);
    const landed = applyFeedRead(hidden, feed("t2", "ready", ["b"]), "live");
    expect(landed.feed.shelves.map((s) => s.id)).toEqual(["b"]);
    // The load overtakes the Refresh's own read.
    const intent = new FeedReadIntent();
    intent.ask("refresh", 2);
    intent.ask("load", 3);
    expect(intent.accepted(3, "load")).toBe("refresh");
    // With no Refresh pending, a load stays a load.
    intent.ask("load", 4);
    expect(intent.accepted(4, "load")).toBe("load");
  });

  it("keeps a failed read's Refresh for the retry", () => {
    const intent = new FeedReadIntent();
    intent.ask("refresh", 5);
    // The read failed and is retried as a live read.
    expect(intent.accepted(6, "live")).toBe("refresh");
    expect(intent.accepted(7, "live")).toBe("live");
  });
});

describe("See all", () => {
  it("round-trips the shelf through the URL and keeps other parameters", () => {
    const search = searchWithSeeAll("?q=dune", "author:ada");
    expect(seeAllShelfFromSearch(search)).toBe("author:ada");
    expect(searchWithSeeAll(search, null)).toBe("?q=dune");
    expect(searchWithSeeAll("?shelf=x", null)).toBe("");
    expect(seeAllShelfFromSearch("?shelf=")).toBeNull();
  });

  it("links a row to See all only when its shelf holds more", () => {
    expect(shelfHasMore(shelf("a", 20, 140))).toBe(true);
    expect(shelfHasMore(shelf("a", 12, 12))).toBe(false);
    expect(shelfHasMore(shelf("a", 12))).toBe(false);
  });

  it("drops titles an earlier page already showed", () => {
    const key = (n: { id: string }) => n.id;
    const next = appendShelfPage([{ id: "a" }, { id: "b" }], [{ id: "b" }, { id: "c" }], key);
    expect(next.map(key)).toEqual(["a", "b", "c"]);
  });
});

describe("orderRowKeepingFirstScreen", () => {
  it("never moves a title across the first screen", () => {
    const items = ["a1", "a2", "a3", "a4", "a5", "a6", "b7", "b8"];
    const bFirst = (xs: string[]) => [...xs].sort((x, y) => (x < y ? 1 : -1));
    const shown = orderRowKeepingFirstScreen(items, bFirst);
    expect(shown.slice(0, 6).sort()).toEqual(items.slice(0, 6));
    expect(shown.slice(6)).toEqual(["b8", "b7"]);
  });
});

/**
 * A shelf whose books all have covers.
 *
 * @param id - Its id.
 * @param items - How many books it holds.
 * @returns The shelf.
 */
function covered(id: string, items: number): DiscoverShelf {
  const plain = shelf(id, items);
  return { ...plain, items: plain.items.map((item) => ({ ...item, cover_path: "/c" })) };
}

describe("the book in front of Discover", () => {
  it("is the first new suggestion with a cover", () => {
    const shelves = [covered("requests", 2), shelf("bare", 2), covered("for-you", 3)];
    const pick = spotlightPick(shelves);
    expect(pick?.shelf.id).toBe("for-you");
    expect(pick?.rec.title).toBe("for-you-0");
  });

  it("is a wish when nothing else has a cover, and missing when no book has one", () => {
    expect(spotlightPick([shelf("for-you", 2), covered("requests", 2)])?.shelf.id).toBe("requests");
    expect(spotlightPick([shelf("for-you", 2)])).toBeNull();
    expect(spotlightPick([])).toBeNull();
  });

  it("is left out of the shelf it came from, and only there", () => {
    const shelves = [covered("a", 3), covered("b", 2)];
    const under = shelvesUnder(shelves, spotlightPick(shelves));
    expect(under.map((s) => s.items.map((item) => item.title))).toEqual([
      ["a-1", "a-2"],
      ["b-0", "b-1"],
    ]);
    expect(shelvesUnder(shelves, null)).toEqual(shelves);
  });

  it("does not move up a book another shelf opens with", () => {
    const a = covered("a", 9);
    const b = covered("b", 3);
    const shared = b.items[0]!;
    const shelves = [{ ...a, items: a.items.map((item, i) => (i === 6 ? shared : item)) }, b];
    const [first] = shelvesUnder(shelves, spotlightPick(shelves));
    expect(first!.items.map((item) => item.title)).toEqual([
      "a-1",
      "a-2",
      "a-3",
      "a-4",
      "a-5",
      "a-7",
      "b-0",
      "a-8",
    ]);
  });

  it("keeps every book of a shelf that has no other to move up", () => {
    const a = covered("a", 7);
    const b = covered("b", 3);
    const shelves = [{ ...a, items: a.items.map((item, i) => (i === 6 ? b.items[0]! : item)) }, b];
    const [first] = shelvesUnder(shelves, spotlightPick(shelves));
    expect(first!.items.map((item) => item.title)).toEqual([
      "a-1",
      "a-2",
      "a-3",
      "a-4",
      "a-5",
      "b-0",
    ]);
  });
});

describe("the order of a See all view", () => {
  it("starts with the best for the reader and is kept in the address", () => {
    expect(seeAllSortFromSearch("?shelf=for-you")).toBe("best");
    expect(seeAllSortFromSearch("?shelf=for-you&sort=nonsense")).toBe("best");
    const priced = searchWithSeeAll("?shelf=for-you", "for-you", "price");
    expect(seeAllSortFromSearch(priced)).toBe("price");
    expect(searchWithSeeAll(priced, "for-you", "best")).not.toContain("sort=");
    expect(searchWithSeeAll(priced, null)).not.toContain("sort=");
  });

  it("names the store's own order on a store's list", () => {
    expect(shelfSorts("for-you")[0]?.label).toBe("For you");
    expect(shelfSorts("feed:chirp:deals")[0]?.label).toBe("The store's order");
  });
});
