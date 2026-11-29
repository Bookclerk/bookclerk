import { describe, expect, it } from "vitest";
import { splitGenres } from "@/lib/catalogTitle";

describe("splitGenres", () => {
  it("keeps a store category with a comma whole when labels are listed with semicolons", () => {
    expect(
      splitGenres("Mystery, Thriller & Suspense; Thriller & Suspense; Science Fiction & Fantasy"),
    ).toEqual(["Mystery, Thriller & Suspense", "Thriller & Suspense", "Science Fiction & Fantasy"]);
  });

  it("splits on bars and path separators too", () => {
    expect(splitGenres("Fiction | Fantasy > Epic")).toEqual(["Fiction", "Fantasy", "Epic"]);
  });

  it("splits a plain comma list on commas", () => {
    expect(splitGenres("Classics, Fiction")).toEqual(["Classics", "Fiction"]);
  });

  it("never splits on ampersands or slashes and drops empty pieces", () => {
    expect(splitGenres(" Science Fiction & Fantasy ;; Biographies/Memoirs ")).toEqual([
      "Science Fiction & Fantasy",
      "Biographies/Memoirs",
    ]);
  });

  it("returns nothing for empty input", () => {
    expect(splitGenres(null)).toEqual([]);
    expect(splitGenres("   ")).toEqual([]);
  });
});
