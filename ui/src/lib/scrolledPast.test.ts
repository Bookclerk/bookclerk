import { describe, expect, it } from "vitest";
import { scrolledPast } from "@/lib/scrolledPast";

/**
 * Scrolls a page with a bar of 57 px.
 *
 * @param tops - The scroll positions, one after the other.
 * @returns Whether the bar is away after each.
 */
function follow(...tops: number[]): boolean[] {
  let state = { at: 0, away: false };
  return tops.map((top) => (state = scrolledPast(state, top, 57)).away);
}

describe("a bar over a scrolled page", () => {
  it("goes away once the page is past it, and comes back on the way back", () => {
    expect(follow(20, 57, 58, 70, 400)).toEqual([false, false, false, true, true]);
    expect(follow(400, 900, 880)).toEqual([true, true, false]);
  });

  it("takes no notice of a shaking finger, but adds small steps up", () => {
    expect(follow(400, 397, 400, 396)).toEqual([true, true, true, true]);
    expect(follow(400, 397, 394, 391)).toEqual([true, true, true, false]);
  });

  it("shows at the top, and past the top on a phone that bounces", () => {
    expect(follow(400, 40, -30, 10)).toEqual([true, false, false, false]);
  });
});
