import { describe, expect, it } from "vitest";
import { LABEL_LINE_CHARS, labelLines } from "@/lib/tasteLabel";

describe("labelLines", () => {
  it("keeps a short name on one line", () => {
    expect(labelLines("Fantasy")).toEqual(["Fantasy"]);
    expect(labelLines("  Like SPQR ")).toEqual(["Like SPQR"]);
  });

  it("breaks a longer name between words", () => {
    expect(labelLines("Science Fiction")).toEqual(["Science", "Fiction"]);
    expect(labelLines("New York Times bestseller")).toEqual(["New York Times", "bestseller"]);
  });

  it("ends the second line in an ellipsis when the name runs on", () => {
    const lines = labelLines("Stories of the sea and of those who sail it");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toBe("Stories of the");
    expect(lines[1]?.endsWith("…")).toBe(true);
    for (const line of lines) expect(line.length).toBeLessThanOrEqual(LABEL_LINE_CHARS);
  });

  it("cuts a single word too long for a line", () => {
    expect(labelLines("Antidisestablishmentarianism")).toEqual(["Antidisestabl…"]);
  });
});
