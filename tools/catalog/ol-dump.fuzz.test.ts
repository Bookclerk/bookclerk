// Open Library dump lines: seed corpus replay and seeded mutation fuzzing.
//
// The monthly dump is bytes the catalog did not produce, so parseDumpLine is
// an untrusted-input boundary (fuzzing ADR decision 6). Every line must
// yield a record or a skip reason without throwing, and every record is
// checked against an independent reading: the id matches the line's key,
// strings and lists stay inside their caps, and every identifier is valid
// and already in its one normalized spelling.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { normalize } from "./identifiers.ts";
import { MAX_ITEMS, MAX_TEXT, parseDumpLine, type DumpRecord } from "./ol-dump.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "\t",
  '"',
  "{",
  "}",
  "[",
  "]",
  ",",
  '"isbn_13": ["9780306406157"]',
  '"isbn_10": ["0306406152", "bad"]',
  '"works": [{"key": "/works/OL1W"}]',
  '"authors": [{"key": "/authors/OL2A"}, {"author": {"key": "/authors/OL3A"}}]',
  '"physical_format": "Audio CD"',
  '"series": ["Discworld ;", "12"]',
  '"alternate_names": ["Mark Twain", 7]',
  '"number_of_pages": -1',
  '"title": null',
  "/type/edition",
  "/type/redirect",
  "/books/OL0M",
  "\ud800",
  "x".repeat(3000),
];

/**
 * Checks one parse against the independent reading.
 *
 * @param line - Input line.
 * @param label - Name for failure messages.
 */
function check(line: string, label: string): void {
  const result = parseDumpLine(line);
  if (!result.ok) return;
  const record: DumpRecord = result.record;
  const key = line.split("\t")[1] ?? "";
  assert.equal(key.slice(key.lastIndexOf("/") + 1), record.olid, `${label}: id matches the key`);
  const letter = { "/books/": "M", "/works/": "W", "/authors/": "A" }[
    key.slice(0, key.lastIndexOf("/") + 1)
  ];
  assert.equal(record.olid.slice(-1), letter, `${label}: id letter matches its path`);
  const texts: string[] = [];
  const lists: (readonly unknown[])[] = [];
  switch (record.type) {
    case "edition":
      texts.push(
        record.title,
        ...record.publishers,
        ...record.series,
        record.subtitle ?? "",
        record.publishDate ?? "",
        record.physicalFormat ?? "",
      );
      lists.push(
        record.publishers,
        record.works,
        record.authors,
        record.series,
        record.languages,
        record.covers,
        record.identifiers,
      );
      for (const id of record.identifiers) {
        assert.deepEqual(
          normalize(id.scheme, id.value),
          id,
          `${label}: ${id.scheme} ${id.value} is normalized`,
        );
      }
      assert.deepEqual(
        record.identifiers[0],
        { scheme: "olid", value: record.olid },
        `${label}: own id first`,
      );
      for (const w of record.works) assert.match(w, /^OL[1-9]\d*W$/, label);
      for (const a of record.authors) assert.match(a, /^OL[1-9]\d*A$/, label);
      if (record.pages !== undefined)
        assert.ok(Number.isInteger(record.pages) && record.pages > 0, label);
      break;
    case "work":
      texts.push(record.title, ...record.subjects);
      lists.push(record.authors, record.subjects);
      break;
    case "author":
      texts.push(record.name, ...record.alternateNames);
      lists.push(record.alternateNames);
      break;
    case "redirect":
      assert.notEqual(record.target, record.olid, label);
      assert.equal(
        record.target.slice(-1),
        record.olid.slice(-1),
        `${label}: redirect keeps the kind`,
      );
      break;
    case "delete":
      break;
  }
  for (const t of texts) {
    assert.ok(t.length <= MAX_TEXT, `${label}: text within cap`);
    assert.equal(t, t.trim(), `${label}: text trimmed`);
    const lastCode = t.charCodeAt(t.length - 1);
    assert.ok(
      !(lastCode >= 0xd800 && lastCode <= 0xdbff) || t.length < MAX_TEXT,
      `${label}: no cut surrogate`,
    );
  }
  for (const l of lists) {
    assert.ok(l.length <= MAX_ITEMS, `${label}: list within cap`);
    assert.equal(
      new Set(l.map((v) => JSON.stringify(v))).size,
      l.length,
      `${label}: no duplicates`,
    );
  }
}

describe("parseDumpLine fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("ol_dump")) {
      const result = parseDumpLine(text);
      assert.ok(result.ok, `${name} parses`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("ol_dump");
    for (let s = 1; s <= 3000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
