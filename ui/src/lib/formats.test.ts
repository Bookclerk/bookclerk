import { describe, expect, it } from "vitest";
import {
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
  traitsOf,
  underwayLabel,
} from "@/lib/formats";
import type { WorkFormat } from "@/lib/api";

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
    expect(titlesNoun("print", ["audiobook", "print"], 1)).toBe("print book");
    expect(titlesNoun("ebook", [], 0)).toBe("eBooks");
  });

  it("calls the titles of a whole library what they all are", () => {
    const noun = (...held: WorkFormat[]) => titlesNoun(null, held, 2);
    expect(noun()).toBe("books");
    expect(noun("audiobook")).toBe("books");
    expect(noun("ebook")).toBe("books");
    expect(noun("audiobook", "ebook", "comic", "print")).toBe("books");
    expect(noun("podcast")).toBe("podcasts");
    expect(noun("comic")).toBe("comics");
    expect(noun("audiobook", "podcast")).toBe("titles");
    expect(titlesNoun(null, ["ebook"], 1)).toBe("book");
  });

  it("offers the lists any of the formats has", () => {
    const lists = (...shown: WorkFormat[]) => browseChoices(shown).map((choice) => choice.label);
    expect(lists()).toEqual(["Titles", "Series", "Authors", "Narrators"]);
    expect(lists("audiobook")).toEqual(lists());
    expect(lists("ebook")).toEqual(["Titles", "Series", "Authors"]);
    expect(lists("print")).toEqual(lists("ebook"));
    expect(lists("ebook", "print")).toEqual(lists("ebook"));
    expect(lists("comic")).toEqual(["Titles", "Series", "Creators"]);
    expect(lists("podcast")).toEqual(["Shows", "Hosts"]);
    expect(lists("podcast", "ebook")).toEqual(["Titles", "Series", "Authors"]);
    expect(lists("podcast", "audiobook")).toEqual(lists());
  });

  it("tells narrators, lengths and series only of titles that have them", () => {
    expect(traitsOf([])).toEqual(traitsOf(["audiobook"]));
    expect(traitsOf(["podcast"])).toMatchObject({
      listened: true,
      narrated: false,
      inSeries: false,
    });
    expect(traitsOf(["ebook", "comic"])).toMatchObject({
      listened: false,
      narrated: false,
      inSeries: true,
      maker: "Author",
    });
  });

  it("listens to sound and reads the rest", () => {
    expect(WORK_FORMATS.filter(isAudioFormat)).toEqual(["audiobook", "podcast"]);
    expect(underwayLabel([])).toBe("Listening");
    expect(underwayLabel(["podcast"])).toBe("Listening");
    expect(underwayLabel(["ebook", "audiobook"])).toBe("Listening");
    expect(underwayLabel(["comic", "ebook"])).toBe("Reading");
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
