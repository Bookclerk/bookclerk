import { describe, expect, it } from "vitest";
import { halfStars, nextRating, starFill } from "./halfStars";

describe("halfStars", () => {
  it("rounds to the nearest half star", () => {
    expect(halfStars(null)).toBe(0);
    expect(halfStars(0.2)).toBe(0);
    expect(halfStars(3.4)).toBe(3.5);
    expect(halfStars(4.8)).toBe(5);
    expect(halfStars(9)).toBe(5);
    expect(halfStars(Number.NaN)).toBe(0);
  });
});

describe("nextRating", () => {
  it("steps whole, half, then clear on the same star", () => {
    expect(nextRating(0, 4)).toBe(4);
    expect(nextRating(4, 4)).toBe(3.5);
    expect(nextRating(3.5, 4)).toBeNull();
    expect(nextRating(3.5, 2)).toBe(2);
  });
});

describe("starFill", () => {
  it("draws full, half and empty stars", () => {
    expect([1, 2, 3, 4, 5].map((n) => starFill(3.5, n))).toEqual([
      "full",
      "full",
      "full",
      "half",
      "empty",
    ]);
  });
});
