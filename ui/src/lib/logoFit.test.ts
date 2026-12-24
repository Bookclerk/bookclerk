import { describe, expect, it } from "vitest";
import { LOGO_ROOM, LOGO_SAMPLE_PX as SIZE, logoPadding } from "./logoFit";

/** A pixel's RGBA bytes. */
type Rgba = [number, number, number, number];

const CLEAR: Rgba = [0, 0, 0, 0];
const WHITE: Rgba = [255, 255, 255, 255];
const GREEN: Rgba = [47, 93, 80, 255];

/**
 * Draws a logo pixel by pixel.
 *
 * @param at - The colour at a point, both from 0 to 1.
 * @returns Its RGBA bytes.
 */
function logo(at: (x: number, y: number) => Rgba): number[] {
  return Array.from({ length: SIZE * SIZE }, (_, i) =>
    at(((i % SIZE) + 0.5) / SIZE, (Math.floor(i / SIZE) + 0.5) / SIZE),
  ).flat();
}

/**
 * Draws a disc that touches all four edges.
 *
 * @param behind - The colour of the corners.
 * @returns Its RGBA bytes.
 */
const disc = (behind: Rgba) =>
  logo((x, y) => (Math.hypot(x - 0.5, y - 0.5) <= 0.5 ? GREEN : behind));

describe("logoPadding", () => {
  it("fills the tile with a square logo", () => {
    expect(
      logoPadding(
        logo(() => GREEN),
        SIZE,
      ),
    ).toBe(0);
  });

  it("fills the tile with a rounded square, clear or white in the corners", () => {
    for (const behind of [CLEAR, WHITE]) {
      const radius = 0.22;
      const rounded = logo((x, y) => {
        const dx = Math.max(radius - x, x - (1 - radius), 0);
        const dy = Math.max(radius - y, y - (1 - radius), 0);
        return Math.hypot(dx, dy) <= radius ? GREEN : behind;
      });
      expect(logoPadding(rounded, SIZE)).toBe(0);
    }
  });

  it("leaves room around a round logo, clear or white in the corners", () => {
    expect(logoPadding(disc(CLEAR), SIZE)).toBeCloseTo(LOGO_ROOM);
    expect(logoPadding(disc(WHITE), SIZE)).toBeCloseTo(LOGO_ROOM);
    // JPEG's near white is white.
    expect(logoPadding(disc([250, 251, 248, 255]), SIZE)).toBeCloseTo(LOGO_ROOM);
  });

  it("counts the margins a logo already has", () => {
    const mark = (margin: number) =>
      logo((x, y) => (Math.min(x, y, 1 - x, 1 - y) > margin && x + y > 0.6 ? GREEN : CLEAR));
    expect(logoPadding(mark(0.05), SIZE)).toBeCloseTo(0.05);
    expect(logoPadding(mark(0.2), SIZE)).toBe(0);
  });

  it("asks for nothing around an empty image", () => {
    expect(
      logoPadding(
        logo(() => CLEAR),
        SIZE,
      ),
    ).toBe(0);
  });
});
