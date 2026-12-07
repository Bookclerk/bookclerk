import { describe, expect, it } from "vitest";
import type { GlobalQueueEntry, TitleRequest } from "@/lib/api";
import {
  attachWishersFromQueue,
  attachWishlistCommerce,
  catalogTitleFromRequest,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { titleDetailFromCatalog } from "@/lib/titleDetail";

/** An open wish for "The Eye of the World" by its ASIN. */
const wish: TitleRequest = {
  id: 1,
  uuid: "wish-1",
  identity_id: null,
  title: "The Eye of the World",
  authors: "Robert Jordan",
  asin: "B0036NHZ10",
  isbn: null,
  notes: "Wishlisted from Discover",
  status: "open",
  work_key: "asin:B0036NHZ10",
  work_id: "work-eye",
  resolved_edition_id: null,
  created_at: "2026-12-03T06:30:00Z",
  updated_at: "2026-12-03T06:30:00Z",
};

describe("a wished title's work", () => {
  it("reaches the title dialog from the wishlist and from a store card", () => {
    expect(titleDetailFromCatalog(catalogTitleFromRequest(wish)).wish_work_id).toBe("work-eye");
    const card: CatalogTitle = {
      work_key: "asin:B0036NHZ10",
      title: "The Eye of the World",
      authors: "Robert Jordan",
      narrators: null,
      series: null,
      asin: "B0036NHZ10",
      isbn: null,
      cover_url: null,
      cover_path: null,
      store_editions: [],
      sources: [],
    };
    expect(attachWishlistCommerce(card, [wish]).wish_work_id).toBe("work-eye");
    // A wish no longer open names no work to measure the title as.
    expect(catalogTitleFromRequest({ ...wish, status: "fulfilled" }).wish_work_id).toBeNull();
    expect(attachWishlistCommerce(card, []).wish_work_id).toBeUndefined();
  });

  it("is not lent to a title that shares only the wish's name", () => {
    const namesake: CatalogTitle = {
      work_key: "asin:B0OTHER0001",
      title: "The Eye of the World",
      authors: "Someone Else",
      narrators: null,
      series: null,
      asin: "B0OTHER0001",
      isbn: null,
      cover_url: null,
      cover_path: null,
      store_editions: [],
      sources: [],
    };
    const merged = attachWishlistCommerce(namesake, [wish]);
    expect(merged.wishlist_uuid).toBe("wish-1");
    expect(merged.wish_work_id).toBeNull();
    // Keys made from the title alone are no identifier either.
    const bare = { ...wish, asin: null, work_key: "soft:the eye of the world" };
    const unnamed: CatalogTitle = {
      ...namesake,
      asin: null,
      work_key: "soft:the eye of the world",
    };
    expect(attachWishlistCommerce(unnamed, [bare]).wish_work_id).toBeNull();
  });
});

describe("attachWishersFromQueue", () => {
  const narrated = { kind: "narration", abridged: false, language: "en" } as const;
  const dramatised = { kind: "dramatisation", abridged: false, language: "en" } as const;
  const entry = (recording: typeof narrated | typeof dramatised, count: number) =>
    ({
      work_key: wish.asin ? `asin:${wish.asin}` : "",
      work_id: "work-eye",
      recording,
      asin: wish.asin,
      isbn: null,
      wish_count: count,
      wishers: [],
      store_editions: [],
      purchase_hints: [],
      sample_uuids: [],
    }) as unknown as GlobalQueueEntry;

  it("takes the queue entry for the wish's own recording", () => {
    const mine = { ...wish, work_id: "work-eye", recording: dramatised };
    const queue = [entry(narrated, 5), entry(dramatised, 2)];
    const title = attachWishersFromQueue(catalogTitleFromRequest(mine), queue, mine);
    expect(title.wish_count).toBe(2);
    expect(attachWishersFromQueue(catalogTitleFromRequest(mine), [queue[0]], mine).wish_count).toBe(
      undefined,
    );
  });
});
