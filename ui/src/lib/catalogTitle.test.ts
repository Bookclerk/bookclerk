import { describe, expect, it } from "vitest";
import type { Recommendation } from "./api";
import { catalogTitleFromRec, offerTerms } from "./catalogTitle";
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

describe("offerTerms", () => {
  const now = new Date("2026-12-27T12:00:00Z");

  it("strikes the usual price of a sale and says when it ends", () => {
    const sale = {
      regular_price_label: "$19.99",
      sale_ends_at: "2027-01-03T12:00:00Z",
      credit_price: 1,
    };
    expect(offerTerms(sale, now)).toEqual({
      usual: "$19.99",
      notes: ["or 1 credit", "Sale ends Jan 3"],
    });
    expect(offerTerms({ ...sale, sale_ends_at: "2026-12-27T11:00:00Z" }, now)).toEqual({
      usual: null,
      notes: ["or 1 credit"],
    });
    expect(offerTerms({ regular_price_label: "$19.99" }, now)).toEqual({
      usual: "$19.99",
      notes: [],
    });
  });

  it("says what a store says about credits, and nothing else", () => {
    expect(offerTerms({ credit_price: 2 }, now).notes).toEqual(["or 2 credits"]);
    expect(offerTerms({ credits_accepted: true }, now).notes).toEqual(["or a credit"]);
    expect(offerTerms({ credits_accepted: false }, now).notes).toEqual(["Not sold for credits"]);
    expect(offerTerms({}, now)).toEqual({ usual: null, notes: [] });
  });
});
