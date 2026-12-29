import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { coverSizeFor, drawnEdge, largerSize } from "./coverSize";

it("picks the smallest size that covers the frame's pixels", () => {
  expect(coverSizeFor(48, 1)).toBe(128);
  expect(coverSizeFor(48, 3)).toBe(240);
  expect(coverSizeFor(120, 2)).toBe(240);
  expect(coverSizeFor(200, 1)).toBe(240);
  expect(coverSizeFor(200, 2)).toBe(540);
  expect(coverSizeFor(360, 2)).toBe(720);
  expect(coverSizeFor(1080, 1)).toBe(1080);
  expect(coverSizeFor(1081, 1)).toBe("full");
});

it("does not take the next size for a fraction of a pixel", () => {
  expect(coverSizeFor(240.4, 1)).toBe(240);
  expect(coverSizeFor(240.6, 1)).toBe(360);
});

it("keeps the larger of two sizes", () => {
  expect(largerSize(null, 128)).toBe(128);
  expect(largerSize(240, 128)).toBe(240);
  expect(largerSize(240, 720)).toBe(720);
  expect(largerSize("full", 720)).toBe("full");
  expect(largerSize(720, "full")).toBe("full");
});

it("counts the part of a picture its frame crops", () => {
  const square = { width: 120, height: 120 };
  expect(drawnEdge(square, null)).toBe(120);
  expect(drawnEdge(square, { width: 128, height: 128 })).toBe(120);
  expect(drawnEdge(square, { width: 80, height: 120 })).toBe(180);
  expect(drawnEdge(square, { width: 120, height: 80 })).toBe(180);
  expect(drawnEdge({ width: 80, height: 120 }, { width: 400, height: 600 })).toBe(120);
  expect(drawnEdge(square, { width: 0, height: 0 })).toBe(120);
});

/** What the fake observer was given: its callback and its elements. */
let report: (entries: { target: Element; contentRect: object }[]) => void;
const observed = new Set<Element>();

beforeEach(() => {
  vi.resetModules();
  observed.clear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: typeof report) {
        report = callback;
      }
      observe(el: Element) {
        observed.add(el);
      }
      unobserve(el: Element) {
        observed.delete(el);
      }
    },
  );
});

afterEach(() => vi.unstubAllGlobals());

it("reports each element's size once it is laid out, until it stops", async () => {
  const { watchFrame } = await import("./coverSize");
  const [a, b] = [{} as Element, {} as Element];
  const [onA, onB] = [vi.fn(), vi.fn()];
  const stop = watchFrame(a, onA);
  watchFrame(b, onB);
  report([
    { target: a, contentRect: { width: 100, height: 150 } },
    { target: b, contentRect: { width: 0, height: 0 } },
  ]);
  expect(onA.mock.calls).toEqual([[{ width: 100, height: 150 }]]);
  expect(onB).not.toHaveBeenCalled();
  stop();
  report([{ target: a, contentRect: { width: 300, height: 300 } }]);
  expect(onA).toHaveBeenCalledTimes(1);
  expect(observed).toEqual(new Set([b]));
});
