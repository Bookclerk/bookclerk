import { describe, expect, it } from "vitest";
import { parseConstraints, parseReplicas } from "@/lib/placement";

describe("parseReplicas", () => {
  it("takes a whole number or all", () => {
    expect(parseReplicas(" 2 ")).toBe(2);
    expect(parseReplicas("0")).toBe(0);
    expect(parseReplicas("All")).toBe("all");
  });

  it("refuses anything else", () => {
    for (const text of ["", "-1", "1.5", "two", "2 all", "10000000"]) {
      expect(parseReplicas(text), text).toBeNull();
    }
  });
});

describe("parseConstraints", () => {
  it("splits at commas and spaces and drops empty parts", () => {
    expect(parseConstraints(" nas, zone=eu  !slow,")).toEqual(["nas", "zone=eu", "!slow"]);
    expect(parseConstraints("  ")).toEqual([]);
  });
});
