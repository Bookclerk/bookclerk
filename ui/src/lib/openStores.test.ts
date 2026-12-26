import { afterEach, describe, expect, it, vi } from "vitest";
import { takeFreeTitle, type PortalSource, type WorkDetail } from "./api";
import { openEdition, unfinishedOpenEdition } from "./openStores";

const brand = { bg: "", fg: "", accent: "", logo: "" };
const stores: PortalSource[] = [
  { id: "paid", name: "Paid", auth: "password", open_titles: false, brand },
  { id: "older", name: "Older", auth: "none", brand },
  { id: "free", name: "Free", auth: "none", open_titles: true, brand },
];

// A held book listed by `store`, with one edition per acquire state.
function held(store: string, ...states: string[]): WorkDetail {
  return {
    editions: states.map((acquire_status) => ({
      acquire_status,
      listings: [{ store, plugin_key: `path:${store}`, product_id: "47" }],
    })),
  } as unknown as WorkDetail;
}

describe("openEdition", () => {
  it("finds the edition of a store with free titles", () => {
    expect(
      openEdition(
        [
          { source: "paid", product_id: "1" },
          { source: "older", product_id: "2" },
          { source: " Free ", product_id: " 47 " },
        ],
        stores,
      ),
    ).toEqual({ source: "free", product_id: "47" });
  });

  it("finds none without a product id or an open store", () => {
    expect(openEdition([{ source: "free", product_id: " " }], stores)).toBeNull();
    expect(openEdition([{ source: "free", product_id: "47" }], [])).toBeNull();
  });
});

describe("unfinishedOpenEdition", () => {
  it("offers a download that never finished", () => {
    for (const state of ["not_acquired", "error"]) {
      expect(unfinishedOpenEdition(held("free", state), stores)?.product_id).toBe("47");
    }
  });

  it("offers nothing for a copy, one on its way, or another store's book", () => {
    for (const state of ["acquired", "queued", "downloading"]) {
      expect(unfinishedOpenEdition(held("free", "error", state), stores)).toBeNull();
    }
    expect(unfinishedOpenEdition(held("paid", "error"), stores)).toBeNull();
  });
});

describe("takeFreeTitle", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("names the store and its product, and answers the book", async () => {
    const asked = vi.fn(async (_url: string, _init: RequestInit) =>
      Response.json({ work_id: "w1", job_id: "j1" }),
    );
    vi.stubGlobal("fetch", asked);
    expect(await takeFreeTitle({ source: "free", product_id: "47" })).toEqual({
      work_id: "w1",
      job_id: "j1",
    });
    expect(asked.mock.calls[0]?.[0]).toBe("/api/store-books/take");
    expect(asked.mock.calls[0]?.[1].body).toBe('{"store":"free","product_id":"47"}');
  });
});
