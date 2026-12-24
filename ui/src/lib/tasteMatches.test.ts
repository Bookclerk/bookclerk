import { describe, expect, it } from "vitest";
import type { CatalogSearchHit } from "@/lib/api";
import { matchQuery } from "@/lib/tasteMatches";

describe("what a store result's match is asked by", () => {
  it("is its library work and its text, with a long description cut", () => {
    const query = matchQuery({
      title: "Kidnapped",
      authors: "Robert Louis Stevenson",
      genres: "Classics",
      description: "x".repeat(5000),
      library_work_id: "w-1",
    } as CatalogSearchHit);
    expect(query).toMatchObject({ work_id: "w-1", title: "Kidnapped", series: null });
    expect(query.description).toHaveLength(2000);
  });

  it("never cuts a character in half", () => {
    const query = matchQuery({
      title: "Kidnapped",
      description: `${"x".repeat(1999)}\u{1F4DA} and more`,
    } as CatalogSearchHit);
    expect(query.description).toBe("x".repeat(1999));
  });
});
