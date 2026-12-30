import { describe, expect, it } from "vitest";
import { campaignName, runWeek } from "@/lib/engagement";

describe("runWeek", () => {
  it.each([
    ["2026-w52", "Week of December 21, 2026"],
    ["2026-w01", "Week of December 29, 2025"],
    ["2020-w53", "Week of December 28, 2020"],
    ["2026-w60", "2026-w60"],
    ["digest-7", "digest-7"],
  ])("%s is %s", (run, words) => {
    expect(runWeek(run, "en-US")).toBe(words);
  });
});

describe("campaignName", () => {
  it("names the library's own campaigns and shows others by id", () => {
    expect(campaignName("follow_new_title", "email")).toBe("New from a follow, by email");
    expect(campaignName("new_books", "email")).toBe("New in the library, by email");
    expect(campaignName("discover", "discover")).toBe("Discover shelves");
    expect(campaignName("other", "email")).toBe("other, by email");
  });
});
