import { describe, expect, it } from "vitest";
import {
  bookFromPath,
  bookRouteFor,
  formatFromSearch,
  pathForBook,
  sameBook,
  searchWithFormat,
  seedOfPage,
} from "@/lib/bookRoute";
import type { CatalogTitle } from "@/lib/catalogTitle";

/**
 * A title with nothing that identifies it but what `more` adds.
 *
 * @param more - Fields to add.
 * @returns The title.
 */
function title(more: Partial<CatalogTitle> = {}): CatalogTitle {
  return {
    work_key: "",
    title: "Emma",
    authors: null,
    narrators: null,
    series: null,
    series_index: null,
    asin: null,
    isbn: null,
    cover_url: null,
    cover_path: null,
    store_editions: [],
    sources: [],
    ...more,
  };
}

describe("seedOfPage", () => {
  it("keeps what the page was opened with, in the format it shows now", () => {
    const seed = { title: title(), commerce: true, format: "ebook" } as const;
    expect(seedOfPage(seed, title({ title: "Read" }), "audiobook")).toEqual({
      ...seed,
      format: "audiobook",
    });
    expect(seedOfPage(seed, null, null)).toEqual(seed);
  });

  it("falls back to the title the page read itself", () => {
    const read = title({ title: "Read" });
    expect(seedOfPage(null, read, "audiobook")).toEqual({ title: read, format: "audiobook" });
    expect(seedOfPage(null, null, "audiobook")).toBeUndefined();
  });
});

describe("bookFromPath", () => {
  it("reads both kinds of book address, whatever the ids hold", () => {
    for (const route of [
      { work: "wrk_1" },
      { store: "audible", product: "B002V0QK4C" },
      { store: "graphicaudio", product: "a/b c?d" },
    ]) {
      expect(bookFromPath(pathForBook(route))).toEqual(route);
    }
    expect(bookFromPath("/books/wrk_1/")).toEqual({ work: "wrk_1" });
  });

  it("refuses other paths and malformed ids", () => {
    for (const path of [
      "/",
      "/books",
      "/books/",
      "/library",
      "/books/a/b/c",
      "/books/%zz",
      "/books/%20",
      `/books/${"x".repeat(257)}`,
    ]) {
      expect(bookFromPath(path), path).toBeNull();
    }
  });
});

describe("bookRouteFor", () => {
  const editions = [{ source: "Libro", product_id: "978" }];

  it("prefers the held work, then the recording, then the work named", () => {
    expect(
      bookRouteFor(title({ library_work_id: "w1", store_editions: editions, wish_work_id: "w2" })),
    ).toEqual({ work: "w1" });
    expect(bookRouteFor(title({ store_editions: editions, wish_work_id: "w2" }))).toEqual({
      store: "libro",
      product: "978",
    });
    expect(bookRouteFor(title({ wish_work_id: "w2", catalog_work_id: "w3" }))).toEqual({
      work: "w2",
    });
    expect(bookRouteFor(title({ catalog_work_id: "w3" }))).toEqual({ work: "w3" });
  });

  it("keeps a recording's own page beside another edition the library holds", () => {
    const held = { library_work_id: "w1", in_library: "other_edition" } as const;
    expect(bookRouteFor(title({ ...held, store_editions: editions }))).toEqual({
      store: "libro",
      product: "978",
    });
    expect(bookRouteFor(title(held))).toEqual({ work: "w1" });
    expect(
      bookRouteFor(title({ ...held, in_library: "this_edition", store_editions: editions })),
    ).toEqual({ work: "w1" });
  });

  it("has none for a title nothing identifies", () => {
    expect(bookRouteFor(title())).toBeNull();
    expect(
      bookRouteFor(title({ store_editions: [{ source: "libro", product_id: " " }] })),
    ).toBeNull();
  });
});

it("tells books apart by their address", () => {
  expect(sameBook({ work: "a" }, { work: "a" })).toBe(true);
  expect(sameBook({ work: "a" }, { store: "a", product: "a" })).toBe(false);
});

describe("the format in a book's address", () => {
  it("is read, changed and removed beside the rest", () => {
    expect(formatFromSearch("?from=library&format=ebook")).toBe("ebook");
    expect(formatFromSearch("?format=vinyl")).toBeNull();
    expect(formatFromSearch("")).toBeNull();
    expect(searchWithFormat("?from=library", "comic")).toBe("?from=library&format=comic");
    expect(searchWithFormat("?from=library&format=comic", "ebook")).toBe(
      "?from=library&format=ebook",
    );
    expect(searchWithFormat("?format=comic", null)).toBe("");
    expect(searchWithFormat("", undefined)).toBe("");
  });
});
