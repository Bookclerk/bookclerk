/**
 * Layouts for the charts My Taste draws a taste as: a treemap, a sunburst
 * and packed bubbles. Each lays out the taste's broad groups and the fine
 * interests inside them, sized by a weight, in a square of a given side.
 * They are plain geometry, so the page draws them and the tests check them
 * without a browser.
 */

import type { MyTaste, TasteChart as ChartKind } from "@/lib/api";

/** One interest of a group, as a chart sizes it. */
export interface ChartLeaf {
  /** The interest's id. */
  id: string;
  /** What the interest is called. */
  name: string;
  /** How much it weighs: its share of the chart's area. Above 0. */
  value: number;
}

/** One broad group, holding its interests. */
export interface ChartGroup {
  /** The group's id. */
  id: string;
  /** What the group is called. */
  name: string;
  /** Its interests, heaviest first. */
  leaves: ChartLeaf[];
}

/** A rectangle, in chart units. */
export interface Rect {
  /** Left edge. */
  x: number;
  /** Top edge. */
  y: number;
  /** Width, 0 or more. */
  w: number;
  /** Height, 0 or more. */
  h: number;
}

/** A circle, in chart units. */
export interface Circle {
  /** Centre, across. */
  x: number;
  /** Centre, down. */
  y: number;
  /** Radius, 0 or more. */
  r: number;
}

/** A ring segment of a sunburst, angles in radians clockwise from 12 o'clock. */
export interface Arc {
  /** Inner radius. */
  inner: number;
  /** Outer radius. */
  outer: number;
  /** Where the segment starts. */
  start: number;
  /** Where it ends, after `start`. */
  end: number;
}

/** A group's shape and its interests' shapes, in the group's order. */
export interface Placed<Shape> {
  /** The group. */
  group: ChartGroup;
  /** Its own shape. */
  shape: Shape;
  /** Each interest's shape, in the order of `group.leaves`. */
  leaves: Shape[];
}

/**
 * A group's total weight.
 *
 * @param group - The group.
 * @returns The sum of its interests' weights, negatives counted as 0.
 */
export function groupValue(group: ChartGroup): number {
  return group.leaves.reduce((sum, leaf) => sum + Math.max(leaf.value, 0), 0);
}

/**
 * The worst aspect ratio of a row of areas laid along a side of length
 * `side` (the squarified treemap's measure).
 *
 * @param row - The areas in the row.
 * @param side - The length of the side they are laid along.
 * @returns The largest ratio of a long side to a short side, infinite for no room.
 */
function worst(row: number[], side: number): number {
  const sum = row.reduce((a, b) => a + b, 0);
  if (sum <= 0 || side <= 0) return Infinity;
  const most = Math.max(...row);
  const least = Math.min(...row);
  const side2 = side * side;
  return Math.max((side2 * most) / (sum * sum), (sum * sum) / (side2 * least));
}

/**
 * Tiles `rect` with rectangles whose areas are proportional to `values`,
 * as close to square as the squarified algorithm gets them, in the order
 * given (heaviest first reads best).
 *
 * @param values - The weights, each 0 or more.
 * @param rect - The rectangle to tile.
 * @returns One rectangle per value, in the same order.
 */
export function squarify(values: number[], rect: Rect): Rect[] {
  const total = values.reduce((a, b) => a + Math.max(b, 0), 0);
  const out: Rect[] = values.map(() => ({ x: rect.x, y: rect.y, w: 0, h: 0 }));
  if (total <= 0 || rect.w <= 0 || rect.h <= 0) return out;
  const scale = (rect.w * rect.h) / total;
  const areas = values.map((value) => Math.max(value, 0) * scale);
  let free: Rect = { ...rect };
  let at = 0;
  while (at < areas.length) {
    const side = Math.min(free.w, free.h);
    const row: number[] = [areas[at] ?? 0];
    let next = at + 1;
    while (next < areas.length) {
      const grown = [...row, areas[next] ?? 0];
      if (worst(grown, side) > worst(row, side)) break;
      row.push(areas[next] ?? 0);
      next += 1;
    }
    const sum = row.reduce((a, b) => a + b, 0);
    if (free.w >= free.h) {
      // A column along the left edge.
      const width = free.h > 0 ? sum / free.h : 0;
      let y = free.y;
      row.forEach((area, i) => {
        const height = width > 0 ? area / width : 0;
        out[at + i] = { x: free.x, y, w: width, h: height };
        y += height;
      });
      free = { x: free.x + width, y: free.y, w: Math.max(free.w - width, 0), h: free.h };
    } else {
      // A row along the top edge.
      const height = free.w > 0 ? sum / free.w : 0;
      let x = free.x;
      row.forEach((area, i) => {
        const width = height > 0 ? area / height : 0;
        out[at + i] = { x, y: free.y, w: width, h: height };
        x += width;
      });
      free = { x: free.x, y: free.y + height, w: free.w, h: Math.max(free.h - height, 0) };
    }
    at = next;
  }
  return out;
}

/**
 * A treemap of `groups` in a `size` square: each group a rectangle, its
 * interests tiling it below a band of `header` units for its name.
 *
 * @param groups - The groups, heaviest first.
 * @param size - The square's side.
 * @param header - The height kept for a group's name, when the group is
 *   tall enough to give it.
 * @param gap - The space kept between and inside groups.
 * @returns Each group's rectangle and its interests' rectangles.
 */
export function treemap(groups: ChartGroup[], size: number, header = 18, gap = 2): Placed<Rect>[] {
  const outer = squarify(groups.map(groupValue), { x: 0, y: 0, w: size, h: size });
  return groups.map((group, i) => {
    const box = outer[i] ?? { x: 0, y: 0, w: 0, h: 0 };
    const shape: Rect = {
      x: box.x + gap / 2,
      y: box.y + gap / 2,
      w: Math.max(box.w - gap, 0),
      h: Math.max(box.h - gap, 0),
    };
    const band = shape.h > header * 3 ? header : 0;
    const inside: Rect = {
      x: shape.x + gap,
      y: shape.y + band + gap,
      w: Math.max(shape.w - 2 * gap, 0),
      h: Math.max(shape.h - band - 2 * gap, 0),
    };
    const leaves = squarify(
      group.leaves.map((leaf) => leaf.value),
      inside,
    ).map((leaf) => ({
      x: leaf.x + gap / 4,
      y: leaf.y + gap / 4,
      w: Math.max(leaf.w - gap / 2, 0),
      h: Math.max(leaf.h - gap / 2, 0),
    }));
    return { group, shape, leaves };
  });
}

/**
 * A sunburst of `groups` around the centre of a `size` square: the groups
 * on an inner ring, each interest on the outer ring beside its group, each
 * segment's angle its share of the whole.
 *
 * @param groups - The groups, heaviest first, drawn clockwise from 12 o'clock.
 * @param size - The square's side.
 * @param hole - The share of the radius left empty in the middle.
 * @returns Each group's inner-ring segment and its interests' outer-ring segments.
 */
export function sunburst(groups: ChartGroup[], size: number, hole = 0.28): Placed<Arc>[] {
  const radius = size / 2;
  const total = groups.reduce((sum, group) => sum + groupValue(group), 0);
  const inner = radius * hole;
  const middle = radius * (hole + (1 - hole) * 0.42);
  let angle = 0;
  return groups.map((group) => {
    const span = total > 0 ? (groupValue(group) / total) * Math.PI * 2 : 0;
    const shape: Arc = { inner, outer: middle, start: angle, end: angle + span };
    let leafAngle = angle;
    const leaves = group.leaves.map((leaf) => {
      const leafSpan = total > 0 ? (Math.max(leaf.value, 0) / total) * Math.PI * 2 : 0;
      const arc: Arc = {
        inner: middle,
        outer: radius,
        start: leafAngle,
        end: leafAngle + leafSpan,
      };
      leafAngle += leafSpan;
      return arc;
    });
    angle += span;
    return { group, shape, leaves };
  });
}

/**
 * The SVG path of a ring segment centred on (`cx`, `cy`).
 *
 * @param arc - The segment.
 * @param cx - The centre, across.
 * @param cy - The centre, down.
 * @returns The path's `d` attribute.
 */
export function arcPath(arc: Arc, cx: number, cy: number): string {
  const span = arc.end - arc.start;
  // A full ring is drawn as two halves, as one arc cannot close on itself.
  if (span >= Math.PI * 2 - 1e-9) {
    const half = { ...arc, end: arc.start + Math.PI };
    const rest = { ...arc, start: arc.start + Math.PI };
    return `${arcPath(half, cx, cy)} ${arcPath(rest, cx, cy)}`;
  }
  const point = (r: number, a: number) =>
    `${(cx + r * Math.sin(a)).toFixed(2)} ${(cy - r * Math.cos(a)).toFixed(2)}`;
  const large = span > Math.PI ? 1 : 0;
  return [
    `M ${point(arc.outer, arc.start)}`,
    `A ${arc.outer.toFixed(2)} ${arc.outer.toFixed(2)} 0 ${large} 1 ${point(arc.outer, arc.end)}`,
    `L ${point(arc.inner, arc.end)}`,
    `A ${arc.inner.toFixed(2)} ${arc.inner.toFixed(2)} 0 ${large} 0 ${point(arc.inner, arc.start)}`,
    "Z",
  ].join(" ");
}

/**
 * Whether a circle overlaps any placed one, allowing for rounding.
 *
 * @param c - The circle to try.
 * @param placed - The circles already placed.
 * @returns True when they overlap.
 */
function overlaps(c: Circle, placed: Circle[]): boolean {
  return placed.some((p) => Math.hypot(c.x - p.x, c.y - p.y) < c.r + p.r - 1e-6);
}

/**
 * Packs circles of radii `radii` around the origin, the first at the
 * centre and each next one touching two already placed (or one, beside
 * the first) where it sits nearest the centre without overlapping.
 *
 * @param radii - The radii, largest first packs tightest.
 * @returns One circle per radius, in the same order, around (0, 0).
 */
export function pack(radii: number[]): Circle[] {
  const placed: Circle[] = [];
  radii.forEach((r, i) => {
    if (i === 0) {
      placed.push({ x: 0, y: 0, r });
      return;
    }
    const candidates: Circle[] = [];
    // Touching one placed circle, at eight bearings.
    placed.forEach((p) => {
      for (let k = 0; k < 8; k += 1) {
        const a = (k / 8) * Math.PI * 2;
        candidates.push({ x: p.x + (p.r + r) * Math.cos(a), y: p.y + (p.r + r) * Math.sin(a), r });
      }
    });
    // Touching two placed circles.
    for (let a = 0; a < placed.length; a += 1) {
      for (let b = a + 1; b < placed.length; b += 1) {
        const p = placed[a];
        const q = placed[b];
        if (!p || !q) continue;
        const d = Math.hypot(q.x - p.x, q.y - p.y);
        const ra = p.r + r;
        const rb = q.r + r;
        if (d <= 0 || d > ra + rb || d < Math.abs(ra - rb)) continue;
        const along = (ra * ra - rb * rb + d * d) / (2 * d);
        const across = Math.sqrt(Math.max(ra * ra - along * along, 0));
        const mx = p.x + (along * (q.x - p.x)) / d;
        const my = p.y + (along * (q.y - p.y)) / d;
        for (const sign of [1, -1]) {
          candidates.push({
            x: mx + (sign * across * (q.y - p.y)) / d,
            y: my - (sign * across * (q.x - p.x)) / d,
            r,
          });
        }
      }
    }
    const best = candidates
      .filter((c) => !overlaps(c, placed))
      .reduce<Circle | null>(
        (most, c) =>
          most === null || Math.hypot(c.x, c.y) + c.r < Math.hypot(most.x, most.y) + most.r
            ? c
            : most,
        null,
      );
    placed.push(best ?? { x: 0, y: placed.reduce((far, p) => Math.max(far, p.y + p.r), 0) + r, r });
  });
  return placed;
}

/**
 * The circles moved so that the middle of their bounds sits at the origin,
 * and the radius around the origin that then holds them all.
 *
 * @param circles - The circles.
 * @returns The moved circles and that radius, 0 for none.
 */
function centred(circles: Circle[]): { circles: Circle[]; r: number } {
  if (circles.length === 0) return { circles, r: 0 };
  const left = Math.min(...circles.map((c) => c.x - c.r));
  const right = Math.max(...circles.map((c) => c.x + c.r));
  const top = Math.min(...circles.map((c) => c.y - c.r));
  const bottom = Math.max(...circles.map((c) => c.y + c.r));
  const mx = (left + right) / 2;
  const my = (top + bottom) / 2;
  const moved = circles.map((c) => ({ x: c.x - mx, y: c.y - my, r: c.r }));
  return {
    circles: moved,
    r: moved.reduce((far, c) => Math.max(far, Math.hypot(c.x, c.y) + c.r), 0),
  };
}

/**
 * The scale and offset that fit circles, centred on the origin, into a
 * `size` square with `pad` to spare.
 *
 * @param circles - The circles.
 * @param size - The square's side.
 * @param pad - The margin.
 * @returns How much to scale, and where the origin goes.
 */
function fitted(
  circles: Circle[],
  size: number,
  pad: number,
): { scale: number; x: number; y: number } {
  if (circles.length === 0) return { scale: 0, x: size / 2, y: size / 2 };
  const left = Math.min(...circles.map((c) => c.x - c.r));
  const right = Math.max(...circles.map((c) => c.x + c.r));
  const top = Math.min(...circles.map((c) => c.y - c.r));
  const bottom = Math.max(...circles.map((c) => c.y + c.r));
  const widest = Math.max(right - left, bottom - top);
  const scale = widest > 0 ? (size - 2 * pad) / widest : 0;
  return {
    scale,
    x: size / 2 - ((left + right) / 2) * scale,
    y: size / 2 - ((top + bottom) / 2) * scale,
  };
}

/**
 * Packed bubbles of `groups` in a `size` square: each interest a circle of
 * area its weight, packed inside its group's circle, and the groups packed
 * together.
 *
 * @param groups - The groups, heaviest first.
 * @param size - The square's side.
 * @param pad - The space kept between a group's edge and its interests,
 *   and between groups, in chart units.
 * @returns Each group's circle and its interests' circles.
 */
export function bubbles(groups: ChartGroup[], size: number, pad = 4): Placed<Circle>[] {
  // Interests packed inside each group, at unit scale (radius = sqrt(value)),
  // with a rim of 8% around them.
  const inner = groups.map((group) =>
    centred(pack(group.leaves.map((leaf) => Math.sqrt(Math.max(leaf.value, 0))))),
  );
  const rims = inner.map(({ r }) => r * 1.08);
  const outer = pack(rims.map((r) => r * 1.04));
  const at = fitted(outer, size, pad);
  return groups.map((group, i) => {
    const place = outer[i] ?? { x: 0, y: 0, r: 0 };
    const shape: Circle = {
      x: at.x + place.x * at.scale,
      y: at.y + place.y * at.scale,
      r: (rims[i] ?? 0) * at.scale,
    };
    const leaves = (inner[i]?.circles ?? []).map((c) => ({
      x: shape.x + c.x * at.scale,
      y: shape.y + c.y * at.scale,
      r: Math.max(c.r * at.scale - 1, 0),
    }));
    return { group, shape, leaves };
  });
}

/** What each chart is called on the switcher. */
export const CHART_LABEL: Record<ChartKind, string> = {
  treemap: "Treemap",
  sunburst: "Sunburst",
  bubbles: "Bubbles",
};

/**
 * The taste's broad groups with their interests, sized by how many books
 * each holds: the stored groups when the taste has more interests than the
 * radar draws, else each interest as a group of its own.
 *
 * @param taste - The viewer's taste, ready.
 * @returns The groups, heaviest first, then each interest no group holds.
 */
export function chartGroups(taste: MyTaste): ChartGroup[] {
  const leaf = (id: string): ChartLeaf | null => {
    const axis = taste.axes.find((a) => a.id === id);
    return axis ? { id: axis.id, name: axis.name, value: Math.max(axis.books, 1) } : null;
  };
  const groups = taste.groups ?? [];
  const listed = new Set(groups.flatMap((group) => group.axes));
  const shown: ChartGroup[] = groups
    .map((group) => ({
      id: group.id,
      name: group.name,
      leaves: group.axes.map(leaf).filter((l): l is ChartLeaf => l !== null),
    }))
    .filter((group) => group.leaves.length > 0);
  for (const axis of taste.axes) {
    if (!listed.has(axis.id)) {
      shown.push({
        id: axis.id,
        name: axis.name,
        leaves: [{ id: axis.id, name: axis.name, value: Math.max(axis.books, 1) }],
      });
    }
  }
  return shown;
}
