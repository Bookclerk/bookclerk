import { describe, expect, it } from "vitest";
import {
  entityFromPath,
  entityHomeView,
  isAppPath,
  normalizeAppView,
  pathForEntity,
  pathForView,
  viewFromPath,
} from "./routes";

describe("routes", () => {
  it("maps My Taste to its own page", () => {
    expect(viewFromPath("/taste")).toBe("taste");
    expect(viewFromPath("/taste/")).toBe("taste");
    expect(pathForView("taste")).toBe("/taste");
    expect(isAppPath("/taste")).toBe(true);
  });

  it("maps the Observability page to its own path", () => {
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
    expect(entityFromPath("/authors/ctb-2/")).toEqual({ kind: "authors", id: "ctb-2" });
    expect(entityFromPath("/narrators/x")).toEqual({ kind: "narrators", id: "x" });
    expect(entityFromPath("/series/")).toBeNull();
    expect(entityFromPath("/series/a/b")).toBeNull();
    expect(entityFromPath("/series/a%2Fb")).toBeNull();
    expect(entityFromPath(`/series/${"a".repeat(129)}`)).toBeNull();
    expect(entityFromPath("/editors/x")).toBeNull();
    expect(isAppPath("/authors/ctb_1")).toBe(true);
    expect(viewFromPath("/authors/ctb_1")).toBeNull();
    expect(pathForEntity({ kind: "narrators", id: "ctb_9" })).toBe("/narrators/ctb_9");
  });

  it("keeps an entity page in the view it was opened from", () => {
    expect(entityHomeView("?from=library")).toBe("library");
    expect(entityHomeView("")).toBe("discover");
    expect(entityHomeView("?from=wishlist")).toBe("discover");
  });
});
