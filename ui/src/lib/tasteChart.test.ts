import { describe, expect, it } from "vitest";
import {
  arcPath,
  bubbles,
  groupValue,
  pack,
  squarify,
  sunburst,
  treemap,
  type ChartGroup,
} from "@/lib/tasteChart";

const GROUPS: ChartGroup[] = [
  {
    id: "gr_a",
    name: "Fantasy",
    leaves: [
      { id: "ax_1", name: "Dragons", value: 9 },
      { id: "ax_2", name: "Fae courts", value: 4 },
      { id: "ax_3", name: "Heists", value: 2 },
    ],
  },
  {
    id: "gr_b",
    name: "Mystery",
    leaves: [
      { id: "ax_4", name: "Cosy", value: 6 },
      { id: "ax_5", name: "Noir", value: 3 },
    ],
  },
  { id: "gr_c", name: "Memoir", leaves: [{ id: "ax_6", name: "Memoir", value: 1 }] },
];

describe("squarify", () => {
  it("gives each value its share of the area, inside the rectangle", () => {
    const rect = { x: 10, y: 20, w: 300, h: 200 };
    const values = [6, 6, 4, 3, 2, 2, 1];
    const total = values.reduce((a, b) => a + b, 0);
    const tiles = squarify(values, rect);
    tiles.forEach((tile, i) => {
      expect(tile.w * tile.h).toBeCloseTo(((values[i] ?? 0) / total) * rect.w * rect.h, 6);
      expect(tile.x).toBeGreaterThanOrEqual(rect.x - 1e-9);
      expect(tile.y).toBeGreaterThanOrEqual(rect.y - 1e-9);
      expect(tile.x + tile.w).toBeLessThanOrEqual(rect.x + rect.w + 1e-9);
      expect(tile.y + tile.h).toBeLessThanOrEqual(rect.y + rect.h + 1e-9);
    });
    // No two tiles overlap.
    for (let a = 0; a < tiles.length; a += 1) {
      for (let b = a + 1; b < tiles.length; b += 1) {
        const p = tiles[a]!;
        const q = tiles[b]!;
        const across = Math.min(p.x + p.w, q.x + q.w) - Math.max(p.x, q.x);
        const down = Math.min(p.y + p.h, q.y + q.h) - Math.max(p.y, q.y);
        expect(across <= 1e-9 || down <= 1e-9).toBe(true);
      }
    }
  });

  it("gives nothing an area when there is no weight or no room", () => {
    expect(squarify([0, 0], { x: 0, y: 0, w: 10, h: 10 }).every((t) => t.w * t.h === 0)).toBe(true);
    expect(squarify([1], { x: 0, y: 0, w: 0, h: 10 })[0]?.w).toBe(0);
  });
});

describe("treemap", () => {
  it("keeps each group's interests inside the group", () => {
    for (const placed of treemap(GROUPS, 400)) {
      for (const leaf of placed.leaves) {
        expect(leaf.x).toBeGreaterThanOrEqual(placed.shape.x - 1e-9);
        expect(leaf.y).toBeGreaterThanOrEqual(placed.shape.y - 1e-9);
        expect(leaf.x + leaf.w).toBeLessThanOrEqual(placed.shape.x + placed.shape.w + 1e-9);
        expect(leaf.y + leaf.h).toBeLessThanOrEqual(placed.shape.y + placed.shape.h + 1e-9);
      }
    }
  });
});

describe("sunburst", () => {
  it("goes once around, each group's interests within its angle", () => {
    const placed = sunburst(GROUPS, 400);
    const last = placed[placed.length - 1]!;
    expect(last.shape.end).toBeCloseTo(Math.PI * 2, 9);
    for (const { shape, leaves } of placed) {
      expect(leaves[0]?.start).toBeCloseTo(shape.start, 9);
      expect(leaves[leaves.length - 1]?.end).toBeCloseTo(shape.end, 9);
      for (const leaf of leaves) {
        expect(leaf.inner).toBeCloseTo(shape.outer, 9);
        expect(leaf.outer).toBeCloseTo(200, 9);
      }
    }
    const total = GROUPS.reduce((sum, group) => sum + groupValue(group), 0);
    expect(placed[0]!.shape.end - placed[0]!.shape.start).toBeCloseTo(
      (groupValue(GROUPS[0]!) / total) * Math.PI * 2,
      9,
    );
  });

  it("draws a closed path, and a whole ring as two halves", () => {
    expect(arcPath({ inner: 10, outer: 20, start: 0, end: 1 }, 50, 50)).toMatch(/^M .* Z$/);
    const ring = arcPath({ inner: 10, outer: 20, start: 0, end: Math.PI * 2 }, 50, 50);
    expect(ring.match(/M /g)).toHaveLength(2);
  });
});

describe("pack", () => {
  it("places circles without overlap, the first at the centre", () => {
    const circles = pack([5, 4, 3, 3, 2, 2, 1, 1, 1]);
    expect(circles[0]).toEqual({ x: 0, y: 0, r: 5 });
    for (let a = 0; a < circles.length; a += 1) {
      for (let b = a + 1; b < circles.length; b += 1) {
        const p = circles[a]!;
        const q = circles[b]!;
        expect(Math.hypot(p.x - q.x, p.y - q.y)).toBeGreaterThanOrEqual(p.r + q.r - 1e-6);
      }
    }
  });
});

describe("bubbles", () => {
  it("keeps the groups apart, inside the square, and each interest inside its group", () => {
    const placed = bubbles(GROUPS, 400);
    for (const { shape, leaves } of placed) {
      expect(shape.x - shape.r).toBeGreaterThanOrEqual(-1e-6);
      expect(shape.x + shape.r).toBeLessThanOrEqual(400 + 1e-6);
      expect(shape.y - shape.r).toBeGreaterThanOrEqual(-1e-6);
      expect(shape.y + shape.r).toBeLessThanOrEqual(400 + 1e-6);
      for (const leaf of leaves) {
        expect(Math.hypot(leaf.x - shape.x, leaf.y - shape.y) + leaf.r).toBeLessThanOrEqual(
          shape.r + 1e-6,
        );
      }
    }
    for (let a = 0; a < placed.length; a += 1) {
      for (let b = a + 1; b < placed.length; b += 1) {
        const p = placed[a]!.shape;
        const q = placed[b]!.shape;
        expect(Math.hypot(p.x - q.x, p.y - q.y)).toBeGreaterThanOrEqual(p.r + q.r - 1e-6);
      }
    }
  });
});
