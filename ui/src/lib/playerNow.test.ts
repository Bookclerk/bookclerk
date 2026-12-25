import { describe, expect, it } from "vitest";
import { playerNow, whenText, type NowState } from "@/lib/playerNow";

// Two chapters of ten minutes, heard for a quarter of the second.
const state: NowState = {
  chapters: [0, 1].map((n) => ({
    title: n ? "Snow" : "The Harbour",
    start_ms: n * 600_000,
    end_ms: (n + 1) * 600_000,
    depth: 0,
  })),
  positionMs: 750_000,
  durationMs: 1_200_000,
  speed: 1,
};

describe("playerNow", () => {
  it("counts within the chapter", () => {
    expect(playerNow(state, "chapter")).toMatchObject({
      chapter: 1,
      chapterTitle: "Snow",
      into: "2:30",
      left: "−7:30",
      middle: "7 min left",
      spoken: "2:30 of 10:00 in Snow",
    });
  });

  it("counts within the whole book", () => {
    expect(playerNow(state, "book")).toMatchObject({
      into: "12:30",
      left: "−7:30",
      middle: "Chapter 2 of 2",
      spoken: "12:30 of 20:00",
    });
  });

  it("has nothing left at the end", () => {
    expect(playerNow({ ...state, positionMs: 1_200_000 }, "book").left).toBe("0:00");
  });

  it("does not guess an unknown length", () => {
    const unknown = { ...state, chapters: [], positionMs: 5000, durationMs: null };
    expect(playerNow(unknown, "chapter")).toMatchObject({
      chapter: null,
      chapterTitle: null,
      left: "--:--",
      middle: "",
      bookLeft: "",
      spoken: "0:05",
    });
  });
});

describe("whenText", () => {
  const now = new Date(2026, 10, 23, 12, 0).getTime();
  it.each([
    [new Date(2026, 10, 23, 5, 31), "Today, 5:31 AM"],
    [new Date(2026, 10, 23, 0, 0), "Today, 12:00 AM"],
    [new Date(2026, 10, 22, 22, 48), "Yesterday, 10:48 PM"],
    [new Date(2026, 10, 20, 9, 5), "Friday, 9:05 AM"],
    [new Date(2026, 10, 3, 9, 5), "Nov 3, 9:05 AM"],
  ])("%s", (at, words) => {
    // Some engines put a narrow space before AM and PM.
    expect(whenText(at.getTime(), now, "en-US").replace(/\s/g, " ")).toBe(words);
  });
});
