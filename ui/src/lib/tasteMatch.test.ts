import { describe, expect, it } from "vitest";
import { TASTE_MATCH_FILTERS, shownMatch } from "@/lib/tasteMatch";
import { NAMED_VALUES } from "@/lib/libraryWorks";

describe("shownMatch", () => {
  it("shows a known match as a whole percentage, low ones too", () => {
    expect(shownMatch(83)).toBe(83);
    expect(shownMatch(0)).toBe(0);
    expect(shownMatch(82.6)).toBe(83);
    expect(shownMatch(140)).toBe(100);
  });

  it("shows nothing when no match is known", () => {
    expect(shownMatch(undefined)).toBeNull();
    expect(shownMatch(null)).toBeNull();
    expect(shownMatch(Number.NaN)).toBeNull();
  });

  it("shows nothing once the book is started or finished", () => {
    expect(shownMatch(83, { is_started: true, is_finished: false })).toBeNull();
    expect(shownMatch(83, { is_started: false, is_finished: true })).toBeNull();
    expect(shownMatch(83, { is_started: false, is_finished: false })).toBe(83);
  });
});

it("offers the same choices in the Library's filter list", () => {
  expect(NAMED_VALUES.match).toBe(TASTE_MATCH_FILTERS);
});
