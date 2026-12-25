import { afterEach, describe, expect, it, vi } from "vitest";
import type { CatalogSearchHit } from "@/lib/api";
import { followTasteMatches, matchQuery } from "@/lib/tasteMatches";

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

describe("the matches that follow the results", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  /**
   * Answers the match requests in turn, and notes the titles each asks about.
   *
   * @param answers - The answers.
   * @returns The titles, one list for each request.
   */
  const serve = (...answers: { matches: (number | null)[]; pending: boolean }[]): string[][] => {
    const asked: string[][] = [];
    vi.stubGlobal("window", globalThis);
    vi.stubGlobal("fetch", (_: string, init: RequestInit) => {
      const { books } = JSON.parse(String(init.body)) as { books: { title: string }[] };
      asked.push(books.map((book) => book.title));
      return Promise.resolve(Response.json(answers[asked.length - 1]));
    });
    return asked;
  };
  const hits = ["a", "b", "c"].map((title) => ({
    title,
    work_key: title,
    taste_match: title === "a" ? 80 : null,
  })) as CatalogSearchHit[];

  it("are asked for until all are known", async () => {
    vi.useFakeTimers();
    const asked = serve({ matches: [70, null], pending: true }, { matches: [60], pending: false });
    const found: Record<string, number>[] = [];
    const done = followTasteMatches(
      hits,
      () => true,
      (matches) => found.push(matches),
    );
    await vi.runAllTimersAsync();
    await done;
    expect(asked).toEqual([["b", "c"], ["c"]]);
    expect(found).toEqual([{ b: 70 }, { c: 60 }]);
  });

  it("are dropped once the results are gone", async () => {
    const asked = serve({ matches: [70, 60], pending: false });
    const found = vi.fn();
    await followTasteMatches(hits, () => asked.length === 0, found);
    expect(asked).toHaveLength(1);
    expect(found).not.toHaveBeenCalled();
  });
});
