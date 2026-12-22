import { afterEach, describe, expect, it, vi } from "vitest";
import { portalSources } from "./api";
import { loadEnabledSources } from "./enabledSources";

// Answers every request with one source list, recording what was asked.
function stubSources(status = 200) {
  const asked = vi.fn(async (_url: string) =>
    Response.json({ sources: [{ id: "lists" }] }, { status }),
  );
  vi.stubGlobal("fetch", asked);
  return asked;
}

describe("loadEnabledSources", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("asks for storefronts with no sign-in, which Accounts does not", async () => {
    const asked = stubSources();
    expect((await loadEnabledSources()).map((s) => s.id)).toEqual(["lists"]);
    expect(asked.mock.calls[0]?.[0]).toBe("/api/portal/sources?include_catalog_only=true");
    await portalSources();
    expect(asked.mock.calls[1]?.[0]).toBe("/api/portal/sources");
  });

  it("names no store when the list cannot be read", async () => {
    stubSources(500);
    expect(await loadEnabledSources()).toEqual([]);
  });
});
