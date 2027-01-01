// Display labels are computed from previously decoded but untrusted metadata.
import assert from "node:assert/strict";
import { it } from "vitest";
import { bookDisplay, displayRecord } from "./book-display.ts";
import { CONCEPTS } from "./genre-data.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

it("keeps the client's most common spelling and distinct positions", () => {
  const { series } = bookDisplay(
    [],
    [
      { name: "King and Maxwell (Abridged)", place: "2.5" },
      { name: "King & Maxwell Series [Unabridged Edition]" },
      { name: "King  & Maxwell — abridged version" },
      { name: "The Series" },
      { name: "North Saga", place: "4" },
      { name: "North Trilogy", place: "2" },
      { name: "North Saga", place: "5" },
      { name: "D’Arcy (UK)" },
      { name: "DÁRCY" },
    ],
  );
  assert.deepEqual(series, [
    { name: "King & Maxwell", place: "2.5" },
    { name: "The Series" },
    { name: "North Saga", place: "4" },
    { name: "North Saga", place: "5" },
    { name: "North Trilogy", place: "2" },
    { name: "D’Arcy (UK)" },
  ]);
});

it("keeps raw sources, recognizes exact codes and disambiguates local aliases", () => {
  assert.deepEqual(bookDisplay(["Epic", "Fiction", "place:Fantasy"], []).genres, []);
  assert.deepEqual(bookDisplay(["Epic", "Fantasy"], []).genres, ["Epic Fantasy"]);
  assert.deepEqual(bookDisplay(["genre:Sci-Fi, FLS", "sf", "series:Fantasy"], []).genres, [
    "Space Opera",
  ]);
  const resolved = { genres: [{ value: "series:Fantasy", source: "openlibrary" as const }] };
  const record = { id: "E", type: "edition" as const, resolved };
  assert.deepEqual(displayRecord(record), { ...record, display: { genres: [], series: [] } });
  assert.equal(displayRecord(record).resolved, resolved);
});

it("replays the inputs and checks mutations against the vocabulary and supplied positions", () => {
  const corpus = seeds("book_display");
  const parent = new Map(CONCEPTS.map(([label, broader]) => [label, broader]));
  const random = rng(1342);
  for (let i = 0; i < 5_000; i++) {
    const [file, text] = corpus[i] ?? choose(random, corpus);
    const value =
      i < corpus.length
        ? text
        : mutate(random, text, [
            "Sci-Fi",
            " > Epic",
            "Fantasy",
            ";",
            "and",
            "(Abridged)",
            "series:",
            " | ",
            "\n",
            "…",
          ]);
    const [name = "", ...tags] = value.trim().split("\n");
    const { genres, series } = bookDisplay(tags, [
      { name, place: "1" },
      { name, place: "1" },
    ]);
    if (i < corpus.length) {
      assert.deepEqual(
        genres,
        file === "red.txt"
          ? ["Fantasy", "Dystopian", "Teen", "Action and Adventure"]
          : ["Epic Fantasy", "Cozy Mystery"],
      );
      assert.equal(series[0]?.name, file === "red.txt" ? "Red Rising Saga" : "King & Maxwell");
    }
    assert.equal(genres.length, new Set(genres).size);
    for (const genre of genres) {
      assert.ok(parent.has(genre));
      for (let at = parent.get(genre); at; at = parent.get(at)) assert.ok(!genres.includes(at));
    }
    assert.ok(series.length <= 1);
    for (const part of series) {
      assert.equal(part.place, "1");
      assert.ok(part.name && name.trim().split(/\s+/u).join(" ").startsWith(part.name));
    }
  }
});
