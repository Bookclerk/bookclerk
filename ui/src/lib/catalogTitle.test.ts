import { describe, expect, it } from "vitest";
import type { Recommendation } from "./api";
import { catalogTitleFromRec } from "./catalogTitle";
import { titleDetailFromCatalog } from "./titleDetail";
import { wishBody } from "./wishlist";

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

  it("carries the card's catalog work so the dialog can link its names", () => {
    const card = { ...rec, work_id: "work-dune" } as Recommendation;
    const detail = titleDetailFromCatalog(catalogTitleFromRec(card));
    expect(detail.catalog_work_id).toBe("work-dune");
    // A store card is not the library's record of the work.
    expect(detail.work_id).toBeUndefined();
    expect(detail.held_work_id).toBeNull();
  });

  it("joins the request-queue entry a wish card came from, never a store card's work", () => {
    const recording = { kind: "dramatisation", abridged: false } as const;
    const card = { ...rec, work_id: "work-dune", from_request: true, recording };
    const detail = titleDetailFromCatalog(catalogTitleFromRec(card));
    expect(wishBody(detail, "n").queue_entry).toEqual({ work_id: "work-dune", recording });
    const store = titleDetailFromCatalog(catalogTitleFromRec({ ...card, from_request: false }));
    expect(wishBody(store, "n").queue_entry).toBeUndefined();
  });
});
