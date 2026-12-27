import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { playerViewFrom, withPlayerView } from "@/lib/playerAddress";

describe("the player in a query string", () => {
  it("is closed without one", () => {
    expect(playerViewFrom("")).toBeNull();
    expect(playerViewFrom("?q=snow")).toBeNull();
  });

  it("names its list", () => {
    expect(playerViewFrom("?player=history")).toEqual({ list: "history", listOpen: true });
    expect(playerViewFrom("?player=open")).toEqual({ list: "chapters", listOpen: false });
    expect(playerViewFrom("?player=nonsense")).toEqual({ list: "chapters", listOpen: false });
  });

  it("leaves the page's own query alone", () => {
    const open = withPlayerView("?q=snow", { list: "patrons", listOpen: true });
    expect(open).toBe("?q=snow&player=patrons");
    expect(withPlayerView(open, null)).toBe("?q=snow");
    expect(withPlayerView("?player=open", null)).toBe("");
  });
});

// A tab's history: entries with their state, and the one shown.
function tab(url: string) {
  const entries: { url: URL; state: unknown }[] = [
    { url: new URL(url, "http://library.test"), state: null },
  ];
  let at = 0;
  const popped = new Set<() => void>();
  const go = (to: number) => {
    at = to;
    for (const listener of popped) listener();
  };
  const window = {
    get location() {
      const { pathname, search, hash } = entries[at].url;
      return { pathname, search, hash };
    },
    history: {
      get state() {
        return entries[at].state;
      },
      pushState(state: unknown, _: string, next: string) {
        entries.splice(at + 1, entries.length, { url: new URL(next, entries[at].url), state });
        at += 1;
      },
      replaceState(state: unknown, _: string, next: string) {
        entries[at] = { url: new URL(next, entries[at].url), state };
      },
      back: () => go(at - 1),
    },
    addEventListener: (_: string, listener: () => void) => popped.add(listener),
    removeEventListener: (_: string, listener: () => void) => popped.delete(listener),
  };
  return {
    window,
    shown: () => `${entries[at].url.pathname}${entries[at].url.search}`,
    length: () => entries.length,
  };
}

describe("opening and closing", () => {
  beforeEach(() => {
    // The module keeps what it shows; each test starts with a fresh page.
    vi.resetModules();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("is one history entry, which closing goes back over", async () => {
    const { window, shown, length } = tab("/library?q=snow");
    vi.stubGlobal("window", window);
    const address = await import("@/lib/playerAddress");
    address.openPlayer();
    expect(shown()).toBe("/library?q=snow&player=open");
    address.openPlayer("up-next");
    expect(shown()).toBe("/library?q=snow&player=up-next");
    expect(length()).toBe(2);
    address.closePlayer();
    expect(shown()).toBe("/library?q=snow");
    expect(address.playerView()).toBeNull();
  });

  it("keeps the list when only the controls are asked for", async () => {
    const { window } = tab("/library?player=history");
    vi.stubGlobal("window", window);
    const address = await import("@/lib/playerAddress");
    address.openPlayer();
    expect(address.playerView()).toEqual({ list: "history", listOpen: false });
  });

  it("does not leave the app when closed after a link opened it", async () => {
    const { window, shown, length } = tab("/library?player=patrons");
    vi.stubGlobal("window", window);
    const address = await import("@/lib/playerAddress");
    expect(address.playerView()).toEqual({ list: "patrons", listOpen: true });
    address.closePlayer();
    expect(shown()).toBe("/library");
    expect(length()).toBe(1);
    address.closePlayer();
    expect(shown()).toBe("/library");
  });

  it("leaves the page behind it without the player", async () => {
    const { window, shown, length } = tab("/library");
    vi.stubGlobal("window", window);
    const address = await import("@/lib/playerAddress");
    address.leavePlayer();
    address.openPlayer();
    address.leavePlayer();
    expect(shown()).toBe("/library");
    expect(length()).toBe(2);
    expect(address.playerView()).toBeNull();
  });
});
