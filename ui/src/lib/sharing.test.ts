import { afterEach, describe, expect, it, vi } from "vitest";
import { setSharing, sharingSwitches } from "@/lib/sharing";

afterEach(() => vi.unstubAllGlobals());

describe("sharingSwitches", () => {
  it("lists only what the server knows, in one order", () => {
    const sharing = {
      reviews: { library: true, me: false },
      places: { library: true, me: true },
    };
    expect(sharingSwitches(sharing, "me").map(({ kind, on }) => [kind, on])).toEqual([
      ["places", true],
      ["reviews", false],
    ]);
    expect(sharingSwitches({}, "library")).toEqual([]);
  });

  it("has no switches of their own for the operator", () => {
    const sharing = { places: { library: false, me: null } };
    expect(sharingSwitches(sharing, "me")).toEqual([]);
    expect(sharingSwitches(sharing, "library")).toHaveLength(1);
  });

  it("says when the library's switch decides", () => {
    const [own] = sharingSwitches({ places: { library: false, me: true } }, "me");
    expect(own).toMatchObject({ on: true });
    expect(own?.detail).toContain("turned off for everyone");
  });
});

describe("setSharing", () => {
  it("sends only the switch that changed", async () => {
    const fetched = vi.fn(async () => new Response("{}", { status: 200 }));
    vi.stubGlobal("fetch", fetched);
    await setSharing("library", "places", false);
    expect(fetched).toHaveBeenCalledWith(
      "/api/sharing/library",
      expect.objectContaining({ method: "PATCH", body: '{"places":false}' }),
    );
  });
});
