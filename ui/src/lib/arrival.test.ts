import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ARRIVAL_KEY,
  ARRIVAL_LASTS_MS,
  arrivalReturn,
  captureArrival,
  keptArrival,
  LOOKED_MS,
  readArrival,
  watchArrival,
} from "@/lib/arrival";

const OURS =
  "utm_source=bookclerk&utm_medium=email&utm_campaign=follow_new_title&utm_id=2026-w52&utm_content=book-wk_1";
const ARRIVAL = {
  campaign: "follow_new_title",
  run: "2026-w52",
  placement: "book-wk_1",
  path: "/books/wk_1",
};

/**
 * A window with just what the module uses.
 *
 * @param address - The address it shows.
 * @returns The window.
 */
function fakeWindow(address: string) {
  const listeners = new Map<string, (event: Event) => void>();
  const location = new URL(address);
  return {
    listeners,
    location,
    history: {
      state: { kept: true },
      replaceState: vi.fn((_state: unknown, _title: string, url: string) => {
        location.href = new URL(url, location.href).href;
      }),
    },
    setInterval: (run: () => void, ms: number) => setInterval(run, ms),
    clearInterval: (id: ReturnType<typeof setInterval>) => clearInterval(id),
    addEventListener: (name: string, run: (event: Event) => void) => listeners.set(name, run),
    removeEventListener: (name: string) => listeners.delete(name),
  };
}

let store: Map<string, string>;
let page: ReturnType<typeof fakeWindow>;
let posts: unknown[];
let visibilityState: string;

/**
 * Opens the app at an address.
 *
 * @param address - The address.
 */
function open(address: string) {
  page = fakeWindow(address);
  vi.stubGlobal("window", page);
  captureArrival();
}

/**
 * Somebody, or a script, presses something.
 *
 * @param isTrusted - Whether it was somebody.
 */
function press(isTrusted: boolean) {
  page.listeners.get("pointerdown")?.({ isTrusted } as Event);
}

beforeEach(() => {
  vi.useFakeTimers();
  store = new Map();
  posts = [];
  visibilityState = "visible";
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
    removeItem: (key: string) => store.delete(key),
  });
  vi.stubGlobal("document", {
    get visibilityState() {
      return visibilityState;
    },
  });
  vi.stubGlobal(
    "fetch",
    vi.fn((_url: string, init: { body: string }) => {
      posts.push(JSON.parse(init.body));
      return Promise.resolve(new Response(null, { status: 204 }));
    }),
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("readArrival", () => {
  it("reads the library's own parameters and leaves the rest as it was", () => {
    const url = new URL(`https://lib.example/books/wk_1?a=%20b&${OURS}&c#part`);
    expect(readArrival(url)).toEqual({ arrival: ARRIVAL, clean: "/books/wk_1?a=%20b&c#part" });
  });

  it("leaves another campaign's parameters alone", () => {
    const url = new URL("https://lib.example/books/wk_1?utm_source=news&utm_medium=email");
    expect(readArrival(url)).toEqual({
      arrival: null,
      clean: "/books/wk_1?utm_source=news&utm_medium=email",
    });
  });

  it.each([
    OURS.replace("2026-w52", ""),
    OURS.replace("2026-w52", "a%20b"),
    `${OURS}&utm_id=again`,
    OURS.replace("book-wk_1", "x".repeat(129)),
  ])("reads nothing from %s, and still cleans it", (query) => {
    const url = new URL(`https://lib.example/books/wk_1?${query}`);
    expect(readArrival(url)).toEqual({ arrival: null, clean: "/books/wk_1" });
  });
});

describe("an arrival", () => {
  it("leaves the address and is reported once it was looked at and used", () => {
    open(`https://lib.example/books/wk_1?${OURS}`);
    expect(page.location.search).toBe("");
    expect(page.history.replaceState).toHaveBeenCalledWith({ kept: true }, "", "/books/wk_1");
    watchArrival();
    vi.advanceTimersByTime(LOOKED_MS * 2);
    expect(posts).toEqual([]);
    press(true);
    vi.advanceTimersByTime(1_000);
    expect(posts).toEqual([ARRIVAL]);
    expect(store.has(ARRIVAL_KEY)).toBe(false);
    watchArrival();
    press(true);
    vi.advanceTimersByTime(LOOKED_MS * 2);
    expect(posts).toHaveLength(1);
  });

  it("is not reported for a page nobody sees or a script presses", () => {
    open(`https://lib.example/books/wk_1?${OURS}`);
    watchArrival();
    press(false);
    vi.advanceTimersByTime(LOOKED_MS * 2);
    visibilityState = "hidden";
    const stop = watchArrival();
    press(true);
    vi.advanceTimersByTime(LOOKED_MS * 2);
    expect(posts).toEqual([]);
    stop();
  });

  it("waits through signing in, for a while", () => {
    open(`https://lib.example/books/wk_1?${OURS}`);
    // Back from the sign-in service, the address has no parameters.
    open("https://lib.example/books/wk_1");
    expect(keptArrival(Date.now())).toEqual(ARRIVAL);
    expect(keptArrival(Date.now() + ARRIVAL_LASTS_MS)).toBeNull();
    expect(store.has(ARRIVAL_KEY)).toBe(false);
  });

  it("is where a sign-in that comes back to the front page goes", () => {
    const home = new URL("https://lib.example/");
    open("https://lib.example/");
    expect(arrivalReturn(home)).toBeNull();
    open(`https://lib.example/books/wk_1?${OURS}`);
    expect(arrivalReturn(home)).toBe("/books/wk_1");
    expect(arrivalReturn(new URL("/?sso_error=denied", home))).toBeNull();
    expect(arrivalReturn(new URL("/library", home))).toBeNull();
    // Only pages a message leads to.
    open(`https://lib.example/settings?${OURS}`);
    expect(arrivalReturn(home)).toBeNull();
  });

  it("is forgotten when the page is left first", () => {
    open(`https://lib.example/books/wk_1?${OURS}`);
    watchArrival();
    page.location.href = "https://lib.example/library";
    vi.advanceTimersByTime(1_000);
    page.location.href = "https://lib.example/books/wk_1";
    press(true);
    vi.advanceTimersByTime(LOOKED_MS * 2);
    expect(posts).toEqual([]);
    expect(store.has(ARRIVAL_KEY)).toBe(false);
  });

  it("reads nothing from a store somebody else wrote", () => {
    open("https://lib.example/books/wk_1");
    store.set(ARRIVAL_KEY, "not json");
    expect(keptArrival(Date.now())).toBeNull();
  });
});
