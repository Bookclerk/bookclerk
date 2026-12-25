import { describe, expect, it } from "vitest";
import {
  combineRatings,
  countsLine,
  formatCount,
  PATRONS,
  ratersOf,
  reviewReaders,
} from "@/lib/bookRatings";

const audible = {
  source: "audible",
  name: "Audible",
  overall: 4,
  performance: 5,
  story: 4,
  rating_count: 300,
  review_count: 20,
};
const libro = { source: "libro", overall: 5, rating_count: 100 };

describe("ratersOf", () => {
  it("lists the patrons first, and only when one wrote", () => {
    const rating = {
      overall: 3,
      performance: null,
      story: null,
      rating_count: 1,
      performance_count: 0,
      story_count: 0,
    };
    expect(ratersOf([audible, libro], { rating, total: 2 }).map((r) => r.id)).toEqual([
      PATRONS,
      "audible",
      "libro",
    ]);
    expect(ratersOf([audible], { rating, total: 0 }).map((r) => r.id)).toEqual(["audible"]);
    expect(ratersOf([libro], null)[0]).toMatchObject({ name: "Libro.fm", reviews: null });
  });
});

describe("combineRatings", () => {
  it("weighs each rating by how many gave it", () => {
    const both = combineRatings(ratersOf([audible, libro], null));
    expect(both.overall).toBeCloseTo(4.25);
    // Only Audible splits its ratings.
    expect(both.performance).toBe(5);
    expect(both).toMatchObject({ ratings: 400, reviews: 20 });
  });

  it("weighs a split score by how many gave that score", () => {
    const rating = {
      overall: null,
      performance: 1,
      story: null,
      rating_count: 0,
      performance_count: 300,
      story_count: 0,
    };
    const both = combineRatings(ratersOf([audible], { rating, total: 300 }));
    expect(both.performance).toBe(3);
    expect(both.story).toBe(4);
    expect(both.overall).toBe(4);
  });

  it("has no score without ratings, but counts reviews without stars", () => {
    const rating = {
      overall: null,
      performance: null,
      story: null,
      rating_count: 0,
      performance_count: 0,
      story_count: 0,
    };
    const patrons = combineRatings(ratersOf([], { rating, total: 1 }));
    expect(patrons).toMatchObject({ overall: null, ratings: 0, reviews: 1 });
    expect(countsLine(patrons)).toBe(`${formatCount(1)} review`);
    expect(countsLine(combineRatings([]))).toBe("");
  });
});

it("writes the counts", () => {
  expect(countsLine({ ...combineRatings([]), ratings: 12_840, reviews: 2 })).toBe(
    // Grouped as the reader's language groups it.
    `${formatCount(12_840)} ratings · ${formatCount(2)} reviews`,
  );
  expect(countsLine({ ...combineRatings([]), ratings: 1 })).toBe(`${formatCount(1)} rating`);
});

it("says who else reads a review", () => {
  expect(reviewReaders(null)).toBeNull();
  expect(reviewReaders({ enabled: true, sharing: true })).toMatch(/^Patrons of this library can/);
  expect(reviewReaders({ enabled: true, sharing: false })).toMatch(/you chose not to share/);
  expect(reviewReaders({ enabled: false, sharing: true })).toMatch(/this library does not show/);
});
