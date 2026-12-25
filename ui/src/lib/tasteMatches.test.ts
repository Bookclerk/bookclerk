import { describe, expect, it } from "vitest";
import type { CatalogSearchHit } from "@/lib/api";
import { matchQuery } from "@/lib/tasteMatches";

describe("what a store result's match is asked by", () => {
  it("is its library work and its text, cut only at what the server takes", () => {
    const query = matchQuery({
      title: "Kidnapped",
      authors: "Robert Louis Stevenson",
      genres: "Classics",
      description: "x".repeat(20_000),
      library_work_id: "w-1",
    } as CatalogSearchHit);
    expect(query).toMatchObject({ work_id: "w-1", title: "Kidnapped", series: null });
    // 16 KiB for all of it, less the title, the authors and the genre.
    expect(query.description).toHaveLength(16_384 - 9 - 22 - 8);
    const whole = "x".repeat(5000);
    const usual = matchQuery({ title: "Kidnapped", description: whole } as CatalogSearchHit);
    expect(usual.description).toBe(whole);
  });

  it("never cuts a character in half", () => {
    const query = matchQuery({
      title: "Kidnapped",
      description: `${"x".repeat(16_373)}\u{1F4DA} and more`,
    } as CatalogSearchHit);
    expect(query.description).toBe("x".repeat(16_373));
  });
});
