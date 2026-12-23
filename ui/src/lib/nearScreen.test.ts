import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { watchNearScreen } from "./nearScreen";

/** Observers made so far, newest last. */
let observers: FakeObserver[] = [];
/** Callbacks of live resize observers. */
let resizes: Set<() => void> = new Set();

/** An `IntersectionObserver` whose reports the test sends. */
class FakeObserver {
  readonly seen = new Set<Element>();
  readonly options: { root: Element | null; rootMargin: string };
  private readonly callback: (entries: { target: Element; isIntersecting: boolean }[]) => void;
  constructor(callback: FakeObserver["callback"], options: FakeObserver["options"]) {
    this.callback = callback;
    this.options = options;
    observers.push(this);
  }
  observe(el: Element) {
    this.seen.add(el);
  }
  unobserve(el: Element) {
    this.seen.delete(el);
  }
  disconnect() {
    this.seen.clear();
  }
  report(target: Element, isIntersecting: boolean) {
    this.callback([{ target, isIntersecting }]);
  }
}

/** A `ResizeObserver` the test fires through `resizes`. */
class FakeResize {
  private readonly callback: () => void;
  constructor(callback: () => void) {
    this.callback = callback;
  }
  observe() {
    resizes.add(this.callback);
  }
  disconnect() {
    resizes.delete(this.callback);
  }
}

/**
 * A stand-in element.
 *
 * @param root - The scroll area it is in, or null for none.
 * @returns The element.
 */
function child(root: { clientHeight: number } | null): Element {
  return { closest: () => root } as unknown as Element;
}

describe("watchNearScreen", () => {
  beforeEach(() => {
    observers = [];
    resizes = new Set();
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    vi.stubGlobal("ResizeObserver", FakeResize);
    vi.stubGlobal("window", {
      innerHeight: 500,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("measures from the page's scroll area and shares one observer", () => {
    const root = { clientHeight: 800 };
    const [a, b] = [child(root), child(root)];
    const seen: string[] = [];
    const stopA = watchNearScreen(a, 1, (near) => seen.push(`a ${near}`));
    const stopB = watchNearScreen(b, 1, (near) => seen.push(`b ${near}`));
    expect(observers).toHaveLength(1);
    expect(observers[0]!.options).toEqual({ root, rootMargin: "800px 0px" });
    observers[0]!.report(a, true);
    observers[0]!.report(a, true);
    observers[0]!.report(b, false);
    observers[0]!.report(a, false);
    expect(seen).toEqual(["a true", "b false", "a false"]);
    stopA();
    observers[0]!.report(a, true);
    expect(seen).toHaveLength(3);
    stopB();
    stopB();
    expect(resizes.size).toBe(0);
    // The area is free again: the next watch starts its own observer.
    watchNearScreen(a, 1, () => {})();
    expect(observers).toHaveLength(2);
  });

  it("measures again when the scroll area changes height", () => {
    const root = { clientHeight: 800 };
    const el = child(root);
    const seen: boolean[] = [];
    const stop = watchNearScreen(el, 0.5, (near) => seen.push(near));
    observers[0]!.report(el, true);
    for (const resize of resizes) resize();
    expect(observers).toHaveLength(1);
    root.clientHeight = 600;
    for (const resize of resizes) resize();
    expect(observers).toHaveLength(2);
    expect(observers[1]!.options.rootMargin).toBe("300px 0px");
    expect(observers[1]!.seen.has(el)).toBe(true);
    // The same answer from the new observer is not news.
    observers[1]!.report(el, true);
    expect(seen).toEqual([true]);
    stop();
  });

  it("reports again when an element is watched anew", () => {
    const el = child({ clientHeight: 800 });
    const seen: boolean[] = [];
    watchNearScreen(el, 1, (near) => seen.push(near))();
    const stop = watchNearScreen(el, 1, (near) => seen.push(near));
    observers.at(-1)!.report(el, true);
    expect(seen).toEqual([true]);
    stop();
  });

  it("uses the viewport outside a scroll area", () => {
    const stop = watchNearScreen(child(null), 1, () => {});
    expect(observers[0]!.options).toEqual({ root: null, rootMargin: "500px 0px" });
    expect(window.addEventListener).toHaveBeenCalledOnce();
    stop();
    expect(window.removeEventListener).toHaveBeenCalledOnce();
  });

  it("counts everything as near without an observer", () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const seen: boolean[] = [];
    watchNearScreen(child(null), 1, (near) => seen.push(near))();
    expect(seen).toEqual([true]);
  });
});
