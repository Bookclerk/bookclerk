import { describe, expect, it } from "vitest";
import { isSavableDay } from "./days";

describe("isSavableDay", () => {
  it("saves a full date or a cleared field", () => {
    expect(isSavableDay("2026-03-04")).toBe(true);
    expect(isSavableDay("")).toBe(true);
  });

  it("waits while the year is still being typed", () => {
    expect(isSavableDay("0002-03-04")).toBe(false);
    expect(isSavableDay("0202-03-04")).toBe(false);
    expect(isSavableDay("2026-3-4")).toBe(false);
  });
});
