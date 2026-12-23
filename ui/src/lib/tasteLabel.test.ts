import { describe, expect, it } from "vitest";
import { LABEL_LINE_CHARS, LABEL_MAX_LINES, labelLines } from "@/lib/tasteLabel";

describe("labelLines", () => {
  it("keeps a short name on one line", () => {
    expect(labelLines("Fantasy")).toEqual(["Fantasy"]);
    expect(labelLines("  Like SPQR ")).toEqual(["Like SPQR"]);
  });

  it("breaks a longer name between words", () => {
    expect(labelLines("Science Fiction")).toEqual(["Science", "Fiction"]);
    expect(labelLines("New York Times bestseller")).toEqual(["New York Times", "bestseller"]);
  });

  it("hyphenates a word too long for a line at a syllable near its middle", () => {
    expect(labelLines("Technothrillers")).toEqual(["Techno-", "thrillers"]);
  });

  it("breaks a hyphenated word at its own hyphen", () => {
    expect(labelLines("Post-Apocalyptic")).toEqual(["Post-", "Apocalyptic"]);
  });

  it("keeps the words after a hyphenated one on the lines that follow", () => {
    expect(labelLines("Technothrillers & Spies")).toEqual(["Techno-", "thrillers &", "Spies"]);
  });

  it("ends the last line in an ellipsis when the name runs on", () => {
    const lines = labelLines("Stories of the sea and of those who sail it far away");
    expect(lines).toHaveLength(LABEL_MAX_LINES);
    expect(lines[0]).toBe("Stories of the");
    expect(lines[LABEL_MAX_LINES - 1]?.endsWith("…")).toBe(true);
    for (const line of lines) expect(line.length).toBeLessThanOrEqual(LABEL_LINE_CHARS);
  });

  it("fills the lines with a word longer than two of them", () => {
    const lines = labelLines("Antidisestablishmentarianism");
    expect(lines[0]).toBe("Antidisesta-");
    for (const line of lines) expect(line.length).toBeLessThanOrEqual(LABEL_LINE_CHARS);
  });

  it("never leaves a line longer than a line holds", () => {
    for (const name of [
      "Like How to Disappear: Erase Your Digital Footprint",
      "Movie, TV & Video Game Tie-Ins",
      "Children's Audiobooks",
      "Growing Up & Facts of Life",
      "Supercalifragilisticexpialidocious",
    ]) {
      const lines = labelLines(name);
      expect(lines.length).toBeLessThanOrEqual(LABEL_MAX_LINES);
      for (const line of lines) expect(line.length).toBeLessThanOrEqual(LABEL_LINE_CHARS);
    }
  });
});
