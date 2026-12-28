import { describe, expect, it } from "vitest";
import type { WorkFormat } from "@/lib/api";
import {
  needsMarks,
  WORK_FORMATS,
  browseChoices,
  formatMarks,
  formatName,
  formatTab,
  formatTabs,
  isAudioFormat,
  marksInWords,
  parseFormat,
  titlesNoun,
  underwayLabel,
} from "@/lib/formats";

describe("the format tabs", () => {
  it("shows the formats held, in one order, and none when there is no choice", () => {
    expect(formatTabs(["print", "audiobook", "comic"], null)).toEqual([
      "audiobook",
      "comic",
      "print",
    ]);
    expect(formatTabs(["audiobook"], null)).toEqual([]);
    expect(formatTabs([], null)).toEqual([]);
  });

  it("keeps the tab chosen in an address when nothing of it is held", () => {
    expect(formatTabs(["audiobook"], "ebook")).toEqual(["audiobook", "ebook"]);
  });

  it("keeps the tab of the only format while it is chosen, for the way back to all", () => {
    expect(formatTabs(["audiobook"], "audiobook")).toEqual(["audiobook"]);
  });

  it("reads only the formats there are", () => {
    for (const format of WORK_FORMATS) expect(parseFormat(format)).toBe(format);
    expect(parseFormat("audio")).toBeNull();
    expect(parseFormat(null)).toBeNull();
  });
});

describe("what a format is called", () => {
  it("names tabs, one title and several", () => {
    expect(WORK_FORMATS.map(formatTab)).toEqual([
      "Audiobooks",
      "Podcasts",
      "eBooks",
      "Comics",
      "Print",
    ]);
    expect(WORK_FORMATS.map(formatName)).toEqual([
      "Audiobook",
      "Podcast",
      "eBook",
      "Comic",
      "Print",
    ]);
    expect(titlesNoun(null, 1)).toBe("book");
    expect(titlesNoun(null, 2)).toBe("books");
    expect(titlesNoun("print", 1)).toBe("print book");
    expect(titlesNoun("ebook", 0)).toBe("eBooks");
  });

  it("offers narrators only for what is read aloud", () => {
    const lists = (format: Parameters<typeof browseChoices>[0]) =>
      browseChoices(format).map((choice) => choice.label);
    expect(lists(null)).toEqual(["Titles", "Series", "Authors", "Narrators"]);
    expect(lists("audiobook")).toEqual(lists(null));
    expect(lists("ebook")).toEqual(["Titles", "Series", "Authors"]);
    expect(lists("print")).toEqual(lists("ebook"));
    expect(lists("comic")).toEqual(["Titles", "Series", "Creators"]);
    expect(lists("podcast")).toEqual(["Shows", "Hosts"]);
  });

  it("listens to sound and reads the rest", () => {
    expect(WORK_FORMATS.filter(isAudioFormat)).toEqual(["audiobook", "podcast"]);
    expect(underwayLabel(null)).toBe("Listening");
    expect(underwayLabel("podcast")).toBe("Listening");
    expect(underwayLabel("comic")).toBe("Reading");
  });
});

describe("the marks under a title", () => {
  it("tells what the library has from what exists", () => {
    const marks = formatMarks({ formats: ["ebook", "audiobook"], held_formats: ["audiobook"] });
    expect(marks).toEqual([
      { format: "audiobook", held: true },
      { format: "ebook", held: false },
    ]);
    expect(marksInWords(marks)).toBe("Audiobook, in the library. eBook, not in the library");
  });
});

describe("the marks under a title", () => {
  it("shows them only where they say what the tab doesn't", () => {
    const both = { formats: ["audiobook", "ebook"] as WorkFormat[] };
    const heard = { formats: ["audiobook"] as WorkFormat[] };
    const read = { formats: ["ebook"] as WorkFormat[] };
    expect(needsMarks(both, null)).toBe(true);
    expect(needsMarks(both, "ebook")).toBe(true);
    expect(needsMarks(heard, null)).toBe(false);
    expect(needsMarks(read, null)).toBe(true);
    expect(needsMarks(read, "ebook")).toBe(false);
  });
});
