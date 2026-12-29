import { afterEach, describe, expect, it, vi } from "vitest";
import { LIBRARY_PARAMS } from "./libraryAddress";
import {
  OBSERVABILITY_PARAMS,
  bookHomeView,
  invitationAddress,
  entityFromPath,
  entityHomeView,
  isAppPath,
  normalizeAppView,
  pathForEntity,
  pathForView,
  syncUrlToView,
  viewFromPath,
  keepsAddressAcrossSignIn,
} from "./routes";
import { STORE_SEARCH_PARAMS } from "./storeSearchAddress";

describe("syncUrlToView", () => {
  afterEach(() => vi.unstubAllGlobals());

  /**
   * Runs a sync from a stubbed location and answers the pushed URL.
   *
   * @param pathname - The location's path before the sync.
   * @param search - The location's query string before the sync.
   * @param view - The view to sync the URL to.
   * @returns The URL the sync pushed.
   */
  function syncFrom(
    pathname: string,
    search: string,
    view: Parameters<typeof syncUrlToView>[0],
  ): string {
    const pushState = vi.fn();
    vi.stubGlobal("window", {
      location: { pathname, search, hash: "" },
      history: { pushState, replaceState: vi.fn() },
    });
    syncUrlToView(view);
    return String(pushState.mock.calls[0]?.[2]);
  }

  it("keeps an open trace on its Observability entry only", () => {
    expect(syncFrom("/observability", "?trace=abc&q=1", "library")).toBe("/library?q=1");
    expect(syncFrom("/activity", "?upkeep=1", "library")).toBe("/library");
    expect(syncFrom("/library", "?trace=abc", "observability")).toBe("/observability?trace=abc");
  });

  it("leaves the Library's filters behind on another page", () => {
    const filtered = "?browse=authors&genre=horror&genre=fantasy&sort=added&q=moby";
    expect(syncFrom("/library", filtered, "wishlist")).toBe("/wishlist");
    expect(syncFrom("/library", `${filtered}&host=a`, "discover")).toBe("/discover?host=a");
    expect(syncFrom("/", filtered, "library")).toBe(`/library${filtered}`);
  });

  it("leaves the choices of Stats behind on another page", () => {
    expect(syncFrom("/stats", "?tab=you&period=month&rank=run", "library")).toBe("/library");
    expect(syncFrom("/", "?tab=you", "stats")).toBe("/stats?tab=you");
  });

  it("leaves a store search behind on another page", () => {
    const searched = "?q=voyage&sort=price&store=chirp&owned=hide";
    expect(syncFrom("/discover", searched, "library")).toBe("/library");
    expect(syncFrom("/discover", searched, "taste")).toBe("/taste");
    expect(syncFrom("/", searched, "discover")).toBe(`/discover${searched}`);
  });

  it("names nothing on two pages, so each keeps all of its own address", () => {
    const searched = [...LIBRARY_PARAMS, ...STORE_SEARCH_PARAMS];
    expect(OBSERVABILITY_PARAMS.filter((name) => searched.includes(name))).toEqual([]);
    expect(syncFrom("/", "?show=all", "library")).toBe("/library?show=all");
    expect(syncFrom("/", "?signal=spans", "observability")).toBe("/observability?signal=spans");
  });
});

describe("syncUrlToView on Settings", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("pushes the page's own address", () => {
    const pushState = vi.fn();
    vi.stubGlobal("window", {
      location: { pathname: "/library", search: "", hash: "" },
      history: { pushState, replaceState: vi.fn() },
    });
    syncUrlToView("settings", "push", { page: "patrons", patronId: 3 });
    expect(pushState.mock.calls[0]?.[2]).toBe("/settings/patrons/3");
  });
});

describe("settings addresses", () => {
  it("belong to the settings view", () => {
    expect(viewFromPath("/settings/signin")).toBe("settings");
    expect(viewFromPath("/settings/patrons/3")).toBe("settings");
    expect(isAppPath("/settings/patrons/3")).toBe(true);
  });
});

describe("routes", () => {
  it("maps Stats to its own page", () => {
    expect(viewFromPath("/stats")).toBe("stats");
    expect(pathForView("stats")).toBe("/stats");
    expect(isAppPath("/stats")).toBe(true);
  });

  it("maps My Taste to its own page", () => {
    expect(viewFromPath("/taste")).toBe("taste");
    expect(viewFromPath("/taste/")).toBe("taste");
    expect(pathForView("taste")).toBe("/taste");
    expect(isAppPath("/taste")).toBe(true);
  });

  it("maps the Observability page to its own path", () => {
    expect(viewFromPath("/activity")).toBe("activity");
    expect(pathForView("activity")).toBe("/activity");
    expect(viewFromPath("/observability")).toBe("observability");
    expect(pathForView("observability")).toBe("/observability");
    expect(isAppPath("/observability")).toBe(true);
    expect(normalizeAppView("observability")).toBe("discover");
  });

  it("never makes My Taste the start page", () => {
    expect(normalizeAppView("taste")).toBe("discover");
  });

  it("reads series, author and narrator pages from their paths", () => {
    expect(entityFromPath("/series/ser_1")).toEqual({ kind: "series", id: "ser_1" });
    expect(entityFromPath("/authors/ctb-2/")).toEqual({ kind: "people", id: "ctb-2" });
    expect(entityFromPath("/narrators/x")).toEqual({ kind: "people", id: "x" });
    expect(entityFromPath("/people/ctb_1")).toEqual({ kind: "people", id: "ctb_1" });
    expect(entityFromPath("/series/")).toBeNull();
    expect(entityFromPath("/series/a/b")).toBeNull();
    expect(entityFromPath("/series/a%2Fb")).toBeNull();
    expect(entityFromPath(`/series/${"a".repeat(129)}`)).toBeNull();
    expect(entityFromPath("/editors/x")).toBeNull();
    expect(isAppPath("/authors/ctb_1")).toBe(true);
    expect(viewFromPath("/authors/ctb_1")).toBeNull();
    expect(pathForEntity({ kind: "people", id: "ctb_9" })).toBe("/people/ctb_9");
  });

  it("keeps an entity page in the view it was opened from", () => {
    expect(entityHomeView("?from=library")).toBe("library");
    expect(entityHomeView("")).toBe("discover");
    expect(entityHomeView("?from=wishlist")).toBe("discover");
  });
});

describe("keepsAddressAcrossSignIn", () => {
  it("keeps consent pages and a patron link's callback", () => {
    expect(keepsAddressAcrossSignIn("approve")).toBe(true);
    expect(keepsAddressAcrossSignIn("clerk-approve")).toBe(true);
    expect(keepsAddressAcrossSignIn("player-approve")).toBe(true);
    expect(keepsAddressAcrossSignIn("connect-account")).toBe(true);
    expect(keepsAddressAcrossSignIn("link-callback")).toBe(true);
    expect(keepsAddressAcrossSignIn("callback")).toBe(false);
    expect(keepsAddressAcrossSignIn("clerk-callback")).toBe(false);
    expect(keepsAddressAcrossSignIn(null)).toBe(false);
  });
});

describe("bookHomeView", () => {
  it("is the view a book was opened from, else Discover", () => {
    expect(bookHomeView("?from=library")).toBe("library");
    expect(bookHomeView("?from=wishlist")).toBe("wishlist");
    expect(bookHomeView("?from=taste")).toBe("taste");
    expect(bookHomeView("?from=settings")).toBe("discover");
    expect(bookHomeView("")).toBe("discover");
  });
});

describe("invitationAddress", () => {
  it("takes the ticket of an invitation link, and stays on this origin", () => {
    expect(invitationAddress(" https://books.example.com/invite?ticket=7Qf3 \n")).toBe(
      "/invite?ticket=7Qf3",
    );
    expect(invitationAddress("http://10.0.0.4:8787/invite/?ticket=a%26b")).toBe(
      "/invite?ticket=a%26b",
    );
  });

  it("refuses anything else", () => {
    for (const pasted of [
      "",
      "7Qf3",
      "/invite?ticket=7Qf3",
      "https://books.example.com/invite",
      "https://books.example.com/invite?ticket=",
      "https://books.example.com/discover?ticket=7Qf3",
      "javascript:alert(1)//invite?ticket=7Qf3",
    ]) {
      expect(invitationAddress(pasted)).toBeNull();
    }
  });
});
