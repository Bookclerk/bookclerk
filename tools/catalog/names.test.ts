// Name keys: normalization, phonetic codes and index keys
// (docs/adr/global-catalog.md#name-index).

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { indexKey } from "./identifiers.ts";
import { NAME_KINDS, nameKeys, normalizeName, phoneticName } from "./names.ts";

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
