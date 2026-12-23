import { describe, expect, it } from "vitest";
import { MAX_WORKS_FILTER_VALUES } from "@/lib/api";
import { readLibraryAddress, writeLibraryAddress, type LibraryAddress } from "@/lib/libraryAddress";

/** The Library as it opens with nothing in the address. */
const USUAL: LibraryAddress = {
  browse: "titles",
  q: "",
  searchMode: "words",
  filters: {},
  place: "all",
  sort: "title",
  everything: false,
};

describe("the Library's address", () => {
  it("is empty for the usual view", () => {
    expect(writeLibraryAddress("", USUAL)).toBe("");
    expect(readLibraryAddress("")).toEqual(USUAL);
  });

  it("gives back every part it was given", () => {
    const state: LibraryAddress = {
      browse: "authors",
      q: 'author:"Ursula & Co"',
      searchMode: "meaning",
      filters: {
        status: ["acquired", "error"],
        genre: ["fantasy", "Sci-Fi, Horror"],
        series: ["", "Earthsea"],
        progress: ["listening"],
      },
      place: "host:books.example.com:8787",
      sort: "added",
      everything: true,
    };
    expect(readLibraryAddress(writeLibraryAddress("", state))).toEqual(state);
  });

  it("replaces its own parameters and keeps the others", () => {
    const before = "?genre=horror&genre=fantasy&trace=abc&q=old";
    expect(writeLibraryAddress(before, { ...USUAL, filters: { genre: ["fantasy"] } })).toBe(
      "?trace=abc&genre=fantasy",
    );
  });

  it("leaves out what the server would refuse", () => {
    const long = "x".repeat(257);
    expect(
      readLibraryAddress(
        `?status=lost&status=queued&progress=soon&author=&author=%20A&author=%C2%85&author=${long}` +
          "&genre=horror&genre=horror&browse=genres&sort=toString&place=moon&by=smell&show=some",
      ),
    ).toEqual({ ...USUAL, filters: { status: ["queued"], genre: ["horror"] } });
  });

  it("names no more values than one page takes", () => {
    const params = new URLSearchParams();
    for (let i = 0; i < MAX_WORKS_FILTER_VALUES; i++) params.append("author", `Author ${i}`);
    params.append("publisher", "One more");
    params.append("status", "queued");
    const { filters } = readLibraryAddress(`?${params}`);
    expect(filters.status).toEqual(["queued"]);
    expect(filters.author).toHaveLength(MAX_WORKS_FILTER_VALUES - 1);
    expect(filters.publisher).toBeUndefined();
  });

  it("counts every label a genre lists, as the server does", () => {
    const params = new URLSearchParams();
    for (let i = 0; i < MAX_WORKS_FILTER_VALUES - 1; i++) params.append("author", `Author ${i}`);
    params.append("genre", "Fantasy,Horror");
    const { filters } = readLibraryAddress(`?${params}`);
    expect(filters.genre).toEqual(["Fantasy,Horror"]);
    expect(filters.author).toHaveLength(MAX_WORKS_FILTER_VALUES - 2);
  });

  it("keeps the search mode while nothing is typed", () => {
    const state = { ...USUAL, searchMode: "meaning" as const };
    expect(writeLibraryAddress("", state)).toBe("?by=meaning");
    expect(readLibraryAddress("?by=meaning")).toEqual(state);
  });
});
