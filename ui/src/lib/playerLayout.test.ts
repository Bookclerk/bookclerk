import { describe, expect, it } from "vitest";
import { playerLayout } from "@/lib/playerLayout";

/**
 * Answers the module's media queries for a window.
 *
 * @param width - Its width in CSS pixels.
 * @param height - Its height.
 * @returns Whether a query matches.
 */
const screen = (width: number, height: number) => (query: string) =>
  query.split(" and ").every((part) => {
    const [, bound, side, rem] = /(min|max)-(width|height): ([\d.]+)rem/.exec(part) ?? [];
    const size = side === "width" ? width : height;
    return bound === "min" ? size >= Number(rem) * 16 : size <= Number(rem) * 16;
  });

describe("playerLayout", () => {
  it.each([
    [320, 568, "phone"],
    [390, 844, "phone"],
    [667, 375, "short"],
    [844, 390, "short"],
    [768, 1024, "medium"],
    [1024, 768, "wide"],
    [1440, 900, "wide"],
    [3440, 1440, "wide"],
  ])("a window of %i by %i is %s", (width, height, layout) => {
    expect(playerLayout(screen(width, height))).toBe(layout);
  });
});
