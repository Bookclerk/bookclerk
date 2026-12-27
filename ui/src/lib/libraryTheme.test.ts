import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { parseStoredLook } from "@/lib/libraryTheme";

const logo = { url: "/api/theme/logos/ab/light", width: 240, height: 60 };
const look = {
  name: "Reading room",
  revision: "ab",
  classic: false,
  logos: { alt: "Reading room", light: logo, dark: logo },
};

describe("parseStoredLook", () => {
  it("reads a look back", () => {
    expect(parseStoredLook(JSON.stringify(look))).toEqual(look);
    expect(parseStoredLook(JSON.stringify({ ...look, logos: null }))?.logos).toBeNull();
  });

  it("refuses anything else", () => {
    const elsewhere = { ...logo, url: "https://elsewhere.example/logo.png" };
    for (const raw of [
      null,
      "",
      "{",
      "[]",
      JSON.stringify({ ...look, revision: 3 }),
      JSON.stringify({ ...look, classic: "no" }),
      JSON.stringify({ ...look, logos: { ...look.logos, light: elsewhere } }),
      JSON.stringify({ ...look, logos: { alt: "x" } }),
    ]) {
      expect(parseStoredLook(raw), String(raw)).toBeNull();
    }
  });
});

/** A `<link>` as far as the swap uses one. */
class FakeLink {
  id = "";
  rel = "";
  href = "";
  removed = false;
  after = vi.fn();
  private readonly heard = new Map<string, () => void>();
  addEventListener(event: string, listener: () => void) {
    this.heard.set(event, listener);
  }
  fire(event: string) {
    this.heard.get(event)?.();
  }
  remove() {
    this.removed = true;
  }
}

describe("refreshLibraryTheme", () => {
  let sheet: FakeLink;
  let made: FakeLink[];
  let answer: () => Response;
  let opened: string;

  beforeEach(() => {
    vi.resetModules();
    sheet = new FakeLink();
    sheet.id = "library-theme";
    made = [];
    opened = ' "ab"';
    vi.stubGlobal("document", {
      getElementById: () => sheet,
      createElement: () => {
        const link = new FakeLink();
        made.push(link);
        return link;
      },
      querySelector: () => null,
      documentElement: { classList: { contains: () => false } },
    });
    vi.stubGlobal("getComputedStyle", () => ({
      getPropertyValue: (name: string) => (name === "--library-theme" ? opened : " #0b3553"),
    }));
    vi.stubGlobal("localStorage", { getItem: () => null, setItem: vi.fn() });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => answer()),
    );
  });

  afterEach(() => vi.unstubAllGlobals());

  it("swaps the style sheet only when the look changed, once the new one is ready", async () => {
    const { refreshLibraryTheme } = await import("@/lib/libraryTheme");
    answer = () => Response.json(look);
    await refreshLibraryTheme();
    await refreshLibraryTheme();
    expect(made).toHaveLength(0);

    answer = () => Response.json({ ...look, revision: "cd" });
    await refreshLibraryTheme();
    expect(made.map((link) => link.href)).toEqual(["/api/theme.css?revision=cd"]);
    expect(sheet.after).toHaveBeenCalledWith(made[0]);
    expect(sheet.removed).toBe(false);
    made[0]!.fire("load");
    expect(sheet.removed).toBe(true);
    expect(made[0]!.id).toBe("library-theme");
  });

  it.each([
    ["a look the library no longer uses", ' "99"'],
    ["no style sheet, because it failed to load", ""],
  ])("loads the sheet when the page opened with %s", async (_, value) => {
    const { refreshLibraryTheme } = await import("@/lib/libraryTheme");
    opened = value;
    answer = () => Response.json(look);
    await refreshLibraryTheme();
    await refreshLibraryTheme();
    expect(made.map((link) => link.href)).toEqual(["/api/theme.css?revision=ab"]);
  });

  it("shows the newest of two quick changes", async () => {
    const { refreshLibraryTheme } = await import("@/lib/libraryTheme");
    answer = () => Response.json(look);
    await refreshLibraryTheme();
    answer = () => Response.json({ ...look, revision: "cd" });
    await refreshLibraryTheme();
    answer = () => Response.json({ ...look, revision: "ef" });
    await refreshLibraryTheme();
    expect(made[0]!.removed).toBe(true);
    made[0]!.fire("load");
    expect(sheet.removed).toBe(false);
    made[1]!.fire("load");
    expect(sheet.removed).toBe(true);
    expect(made.map((link) => link.id)).toEqual(["", "library-theme"]);
  });

  it("ignores an older answer that comes late", async () => {
    const { refreshLibraryTheme } = await import("@/lib/libraryTheme");
    answer = () => Response.json(look);
    await refreshLibraryTheme();
    let late: (response: Response) => void = () => undefined;
    vi.mocked(fetch).mockImplementationOnce(() => new Promise((resolve) => (late = resolve)));
    const older = refreshLibraryTheme();
    answer = () => Response.json({ ...look, revision: "ef" });
    await refreshLibraryTheme();
    late(Response.json({ ...look, revision: "cd" }));
    await older;
    expect(made.map((link) => link.href)).toEqual(["/api/theme.css?revision=ef"]);
  });

  it("keeps the look on show when the server does not answer or the sheet fails", async () => {
    const { refreshLibraryTheme } = await import("@/lib/libraryTheme");
    answer = () => Response.json(look);
    await refreshLibraryTheme();
    answer = () => new Response("", { status: 503 });
    await refreshLibraryTheme();
    expect(made).toHaveLength(0);

    answer = () => Response.json({ ...look, revision: "cd" });
    await refreshLibraryTheme();
    made[0]!.fire("error");
    expect(made[0]!.removed).toBe(true);
    expect(sheet.removed).toBe(false);

    // The next refresh asks for it again, and stops once it is there.
    await refreshLibraryTheme();
    expect(made).toHaveLength(2);
    opened = '"cd"';
    made[1]!.fire("load");
    await refreshLibraryTheme();
    expect(made).toHaveLength(2);
    expect(sheet.removed).toBe(true);
  });

  it("notices a change on a page nobody is signed in to", async () => {
    vi.useFakeTimers();
    try {
      const { pollLibraryTheme } = await import("@/lib/libraryTheme");
      answer = () => Response.json({ ...look, revision: "cd" });
      const stop = pollLibraryTheme();
      expect(fetch).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(5 * 60_000);
      expect(made.map((link) => link.href)).toEqual(["/api/theme.css?revision=cd"]);
      stop();
      await vi.advanceTimersByTimeAsync(60 * 60_000);
      expect(fetch).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });
});
