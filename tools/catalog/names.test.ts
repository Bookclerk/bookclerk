// Name keys: normalization, phonetic codes and index keys
// (docs/adr/global-catalog.md#name-index).

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { indexKey } from "./identifiers.ts";
import {
  kindName,
  NAME_KINDS,
  nameKeys,
  normalizeName,
  phoneticName,
  soundPrefixes,
  seriesPart,
} from "./names.ts";
import { rng } from "./test-support/fuzz.ts";

describe("normalizeName", () => {
  it("folds case, accents, punctuation and leading articles", () => {
    assert.equal(normalizeName("The Hobbit"), "hobbit");
    assert.equal(normalizeName("Les Misérables"), "miserables");
    assert.equal(normalizeName("Pride & Prejudice"), "pride and prejudice");
    assert.equal(normalizeName("  Catch-22!  "), "catch 22");
    assert.equal(normalizeName("Straße"), "strasse");
    assert.equal(normalizeName("ΟΔΟΣ"), normalizeName("οδοσ"));
    assert.equal(normalizeName("The The A Team"), "team");
  });

  it("keeps a lone article and letters of every script", () => {
    assert.equal(normalizeName("The"), "the");
    assert.equal(normalizeName("Шерлок Холмс"), "шерлок холмс");
    assert.equal(normalizeName("三体"), "三体");
  });

  it("returns undefined when nothing is left", () => {
    assert.equal(normalizeName(""), undefined);
    assert.equal(normalizeName(" -- !! "), undefined);
  });
});

describe("phoneticName", () => {
  it("gives common misspellings one code", () => {
    const pairs: [string, string][] = [
      ["Harry Potter and the Sorcerer's Stone", "Harry Poter & the Sorceror's Stone"],
      ["Tolkien", "Tolkein"],
      ["Stephen King", "Steven King"],
      ["Philosopher", "Filosofer"],
      ["Knight", "Nite"],
    ];
    for (const [a, b] of pairs)
      assert.equal(
        phoneticName(normalizeName(a) ?? ""),
        phoneticName(normalizeName(b) ?? ""),
        `${a} / ${b}`,
      );
  });

  it("keeps distinct names apart", () => {
    assert.notEqual(phoneticName("hobbit"), phoneticName("habit rabbit"));
    assert.notEqual(phoneticName("dune"), phoneticName("dark"));
  });

  it("keeps words with digits or other scripts", () => {
    assert.equal(phoneticName("catch 22"), "ktX 22");
    assert.equal(phoneticName("шерлок"), "шерлок");
  });
});

describe("kindName", () => {
  it("keys a person's usual spellings alike", () => {
    for (const name of [
      "Tolkien, J. R. R., 1892-1973",
      "J.R.R. Tolkien",
      "JRR Tolkien",
      "j r r tolkien",
    ])
      assert.equal(kindName("person", name), "jrr tolkien", name);
    assert.equal(kindName("person", "Twain, Mark, 1835-1910."), "mark twain");
    assert.equal(kindName("person", "Smith, John, b. 1950"), "john smith");
    assert.equal(kindName("person", "Le Guin, Ursula K."), "ursula k le guin");
    // A leading initial that is also an article stays.
    assert.equal(kindName("person", "A. A. Milne"), "aa milne");
    assert.equal(kindName("person", "AA Milne"), "aa milne");
    assert.equal(kindName("person", "L. M. Montgomery"), "lm montgomery");
    // A single letter inside another script's word is not an initial.
    assert.equal(kindName("person", "жa b"), "жa b");
    assert.equal(kindName("person", "1900-1980"), "1900 1980");
    assert.equal(kindName("person", ", "), undefined);
  });

  it("drops a series' numbering and a last word series", () => {
    assert.equal(kindName("series", "Discworld ; 12"), "discworld");
    assert.equal(kindName("series", "Discworld series"), "discworld");
    assert.equal(kindName("series", "Harry Potter #3"), "harry potter");
    assert.equal(kindName("series", "Fear Street 3"), "fear street");
    assert.equal(kindName("series", "Warcraft 3"), "warcraft");
    assert.equal(
      kindName("series", "East European monographs ; no. 468"),
      "east european monographs",
    );
    assert.equal(kindName("series", "Series"), "series");
    for (const numbering of ["v. 3", "1981", "no. 468", "(Book 2)"])
      assert.equal(kindName("series", numbering), undefined, numbering);
  });

  it("leaves titles as normalizeName spells them", () => {
    assert.equal(kindName("title", "The Hobbit, 2"), normalizeName("The Hobbit, 2"));
  });
});

describe("nameKeys", () => {
  it("gives an exact and a phonetic key per kind", async () => {
    const [exact, phonetic] = await nameKeys("title", "The Hobbit");
    assert.ok(exact && phonetic);
    assert.equal(exact.scheme, NAME_KINDS.title);
    assert.equal(phonetic.scheme, NAME_KINDS.title + 1);
    assert.deepEqual((await nameKeys("title", "hobbit"))[0]?.key, exact.key);
    assert.notDeepEqual((await nameKeys("person", "The Hobbit"))[0]?.key, exact.key);
    assert.notDeepEqual(phonetic.key, exact.key);
  });

  it("never equals an identifier's key", async () => {
    const [exact] = await nameKeys("title", "9780306406157");
    assert.notDeepEqual(exact?.key, await indexKey({ scheme: "isbn", value: "9780306406157" }));
  });

  it("is empty for a name that normalizes to nothing", async () => {
    assert.deepEqual(await nameKeys("series", "!!"), []);
  });
});

describe("soundPrefixes", () => {
  it("is a prefix of the phonetic form of every name the typing can grow into", () => {
    const rand = rng(41);
    const letters = "aeiouckhstnpgxqzwrdyv13";
    const word = (): string =>
      Array.from({ length: 1 + Math.floor(rand() * 9) }, () =>
        letters.charAt(Math.floor(rand() * letters.length)),
      ).join("");
    for (let i = 0; i < 20_000; i++) {
      const full = normalizeName(
        Array.from({ length: 1 + Math.floor(rand() * 3) }, word).join(" "),
      );
      if (full === undefined) continue;
      const cut = normalizeName(full.slice(0, 1 + Math.floor(rand() * full.length)));
      if (cut === undefined || !full.startsWith(cut)) continue;
      const keys = soundPrefixes(cut);
      if (keys.length === 0) continue;
      assert.ok(
        keys.some((key) => phoneticName(full).startsWith(key)),
        `${JSON.stringify(cut)} -> ${JSON.stringify(keys)} vs ${JSON.stringify(full)} -> ${phoneticName(full)}`,
      );
    }
  });

  it("drops a short unfinished word and keeps other scripts", () => {
    assert.deepEqual(soundPrefixes("th"), []);
    assert.deepEqual(soundPrefixes("tho"), ["0", "tho"]);
    assert.deepEqual(soundPrefixes("tolkien j"), ["tlkn "]);
    assert.deepEqual(soundPrefixes("tolkien"), ["tlkn", "tolkien"]);
    assert.deepEqual(soundPrefixes("apol"), ["apl", "apol"]);
    assert.deepEqual(soundPrefixes("война"), ["война"]);
  });
});

describe("seriesPart", () => {
  it("splits the ways library records write a place", () => {
    const cases: [string, string, string | undefined][] = [
      ["Sun eater -- Book one", "Sun eater", "1"],
      ["(The Sun Eater #2)", "The Sun Eater", "2"],
      ["Discworld ; 12", "Discworld", "12"],
      ["Sun Eater, Book 1", "Sun Eater", "1"],
      ["Foo series, bk. 2.5", "Foo series", "2.5"],
      ["Saga, v. 12a", "Saga", "12a"],
      ["Harry Potter -- 7", "Harry Potter", "7"],
      ["The Sun Eater", "The Sun Eater", undefined],
      ["Catch-22", "Catch-22", undefined],
      ["Catch Twenty", "Catch Twenty", undefined],
    ];
    for (const [text, name, position] of cases)
      assert.deepEqual(
        seriesPart(text),
        position === undefined ? { name } : { name, position },
        text,
      );
  });

  it("finds no series in a statement that is only numbering", () => {
    for (const text of ["v. 3", "1981", "Book one", "--"])
      assert.equal(seriesPart(text), undefined, text);
  });

  it("keys a series the same with its place written as a word", () => {
    assert.equal(
      kindName("series", "Sun eater -- Book one"),
      kindName("series", "The Sun Eater #1"),
    );
  });
});
