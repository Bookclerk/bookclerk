import { describe, expect, it } from "vitest";
import type { Recommendation } from "./api";
import { catalogTitleFromRec } from "./catalogTitle";

const rec = {
  title: "Dune",
  authors: ["Frank Herbert"],
  purchase_hints: [],
  reasons: [],
  request_uuid: "old-wish",
} as unknown as Recommendation;

describe("catalogTitleFromRec", () => {
  it("lets the wishlist as last read decide the card's wish", () => {
    expect(catalogTitleFromRec(rec).wishlist_uuid).toBe("old-wish");
    expect(catalogTitleFromRec(rec, "new-wish").wishlist_uuid).toBe("new-wish");
    expect(catalogTitleFromRec(rec, null).wishlist_uuid).toBeNull();
  });
});
