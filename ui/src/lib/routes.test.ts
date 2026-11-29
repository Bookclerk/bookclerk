import { describe, expect, it } from "vitest";
import { isAppPath, normalizeAppView, pathForView, viewFromPath } from "./routes";

describe("routes", () => {
  it("maps My Taste to its own page", () => {
    expect(viewFromPath("/taste")).toBe("taste");
    expect(viewFromPath("/taste/")).toBe("taste");
    expect(pathForView("taste")).toBe("/taste");
    expect(isAppPath("/taste")).toBe(true);
  });

  it("never makes My Taste the start page", () => {
    expect(normalizeAppView("taste")).toBe("discover");
  });
});
