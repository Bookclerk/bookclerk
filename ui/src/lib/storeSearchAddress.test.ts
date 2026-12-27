import { describe, expect, it } from "vitest";
import {
  newStoreSearch,
  personSearch,
  readStoreSearchAddress,
  searchForText,
  storeSearchFromHandoff,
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

  it("gives back however many names were picked", () => {
    const authors = Array.from({ length: 60 }, (_, i) => `Author ${i}`);
    const many = { ...FULL, authors };
    expect(readStoreSearchAddress(writeStoreSearchAddress("", many))?.authors).toEqual(authors);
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

  it("cuts text to what the server takes, the same before and after a reload", () => {
    const long = newStoreSearch("a".repeat(300));
    expect(long.q).toHaveLength(256);
    expect(readStoreSearchAddress(writeStoreSearchAddress("", long))?.q).toBe(long.q);
    // Three bytes a character.
    expect(newStoreSearch("\u6d77".repeat(100)).q).toHaveLength(85);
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

describe("a search for one person's books", () => {
  it("looks for the name in its role and keeps to the books crediting it", () => {
    const search = writeStoreSearchAddress("", personSearch("narrators", "Theo Marsh"));
    expect(readStoreSearchAddress(search)).toMatchObject({
      q: "Theo Marsh",
      field: "narrator",
      narrators: ["Theo Marsh"],
      authors: [],
    });
    expect(personSearch("authors", "Bram Stoker")).toMatchObject({
      field: "author",
      authors: ["Bram Stoker"],
      narrators: [],
    });
  });
});
