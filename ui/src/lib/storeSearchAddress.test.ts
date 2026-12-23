import { describe, expect, it } from "vitest";
import {
  newStoreSearch,
  openBookFrom,
  readStoreSearchAddress,
  searchForText,
  storeSearchFromHandoff,
  withOpenBook,
  writeStoreSearchAddress,
  type StoreSearchAddress,
} from "@/lib/storeSearchAddress";

/** A search with every part set. */
const FULL: StoreSearchAddress = {
  q: "sea voyage & storms",
  field: "author",
  sort: "price",
  dir: "desc",
  language: "de",
  stores: ["libro", "chirp"],
  matches: ["80"],
  ratings: [4],
  runtimes: ["under6", "over20"],
  authors: ["Verne, Jules"],
  narrators: ["Theo Marsh"],
  series: ["Voyages"],
  genres: ["Mystery, Thriller & Suspense"],
  hideOwned: true,
  hideVirtualVoice: false,
};

describe("a store search's address", () => {
  it("holds only the text of a search with nothing else chosen", () => {
    expect(writeStoreSearchAddress("", newStoreSearch(" voyage "))).toBe("?q=voyage");
    expect(readStoreSearchAddress("?q=voyage")).toEqual({
      ...newStoreSearch("voyage"),
      field: undefined,
      sort: undefined,
      dir: undefined,
      language: undefined,
    });
  });

  it("gives back every part it was given", () => {
    expect(readStoreSearchAddress(writeStoreSearchAddress("", FULL))).toEqual(FULL);
  });

  it("is no search without two characters to look for", () => {
    expect(readStoreSearchAddress("")).toBeNull();
    expect(readStoreSearchAddress("?q=+a+&sort=price")).toBeNull();
  });

  it("leaves out what it does not know", () => {
    const read = readStoreSearchAddress(
      "?q=voyage&sort=toString&dir=up&field=isbn&lang=English&rating=5&rating=3&length=any&store=+Libro+&store=&owned=1",
    );
    expect(read).toMatchObject({
      sort: undefined,
      dir: undefined,
      field: undefined,
      language: undefined,
      ratings: [3],
      runtimes: [],
      stores: ["libro"],
      hideOwned: false,
      hideVirtualVoice: true,
    });
  });

  it("keeps other parameters, and takes only its own out", () => {
    const written = writeStoreSearchAddress("?trace=abc&q=old&genre=horror", newStoreSearch("new"));
    expect(written).toBe("?trace=abc&q=new");
    expect(writeStoreSearchAddress(written, null)).toBe("?trace=abc");
  });

  it("names the book whose details are open", () => {
    const open = withOpenBook("?q=voyage", "isbn:9781");
    expect(openBookFrom(open)).toBe("isbn:9781");
    expect(withOpenBook(open, null)).toBe("?q=voyage");
    expect(openBookFrom("?q=voyage&book=")).toBeNull();
    // A changed search has other results, so it closes the book.
    expect(writeStoreSearchAddress(open, newStoreSearch("sea"))).toBe("?q=sea");
  });
});

describe("a search for other text", () => {
  it("keeps the general filters and drops the names of the last results", () => {
    expect(searchForText(FULL, " odyssey ")).toEqual({
      ...FULL,
      q: "odyssey",
      field: undefined,
      authors: [],
      narrators: [],
      series: [],
      genres: [],
    });
  });

  it("is the same search for the same text", () => {
    expect(searchForText(FULL, `${FULL.q} `)).toBe(FULL);
    expect(searchForText(null, "sea")).toEqual(newStoreSearch("sea"));
  });
});

describe("a search another page asks for", () => {
  it("searches the named field for the name", () => {
    const asked = storeSearchFromHandoff({ q: "Jules Verne", field: "author", authors: ["Verne"] });
    expect(asked).toMatchObject({ q: "Jules Verne", field: "author", authors: ["Verne"] });
    expect(asked?.hideVirtualVoice).toBe(true);
  });

  it("is none for a single letter", () => {
    expect(storeSearchFromHandoff({ q: " a " })).toBeNull();
  });
});
