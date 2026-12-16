// Wikidata facts: what a book and a person are filed as, size caps and
// answers read back.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { indexKey } from "./identifiers.ts";
import { RECORD_BYTES, RECORD_KINDS, recordKey } from "./records.ts";
import { seed } from "./test-support/fuzz.ts";
import { parseBookLine, parseEntityLine, type WikidataEntity } from "./wikidata-dump.ts";
import {
  bookFacts,
  factAnswers,
  factEntries,
  factFilePath,
  factJson,
  parseFactManifest,
  personFacts,
} from "./wikidata-facts.ts";

/**
 * Parses one corpus line.
 *
 * @param name - The seed's file name.
 * @returns The entity.
 */
function entity(name: string): WikidataEntity {
  const parsed = parseEntityLine(seed("wikidata_line", name).trim());
  assert.ok(parsed.ok);
  return parsed.entity;
}

describe("Wikidata facts", () => {
  it("names a book's links with the labels of the second pass", () => {
    const book = parseBookLine(seed("wikidata_line", "book.txt").trim());
    assert.ok(book);
    const tolkien = entity("person.txt");
    const facts = bookFacts(book, new Map([[tolkien.qid, tolkien]]));
    assert.equal(facts.qid, "Q15228");
    assert.equal(facts.label, "The Lord of the Rings");
    assert.equal(facts.published, "1954-07-29");
    assert.deepEqual(facts.authors, [{ qid: "Q892", label: tolkien.label }]);
    // Links the second pass did not keep carry only their id.
    assert.deepEqual(facts.series, [{ qid: "Q190192", ordinal: "2" }]);
    assert.deepEqual(facts.genres, [{ qid: "Q132311" }]);
    assert.deepEqual(facts.awards, [{ qid: "Q2943" }]);
  });

  it("keeps a person's authority ids", () => {
    const tolkien = entity("person.txt");
    const facts = personFacts(tolkien);
    assert.equal(facts.qid, "Q892");
    assert.deepEqual(facts.viaf, tolkien.viaf);
    assert.deepEqual(facts.isni, tolkien.isni);
  });

  it("files a book under each identifier and a person under their author id", async () => {
    const book = parseBookLine(seed("wikidata_line", "book.txt").trim());
    assert.ok(book);
    const entries = await factEntries(book, "book", new Map());
    assert.equal(entries.length, 2);
    const work = { scheme: "olid", value: "OL27448W" } as const;
    const isbn = { scheme: "isbn", value: "9780618640157" } as const;
    assert.deepEqual(
      entries.map((e) => [e.key, e.kind]),
      [
        [recordKey(await indexKey(work)), RECORD_KINDS.work],
        [recordKey(await indexKey(isbn)), RECORD_KINDS.edition],
      ],
    );
    for (const e of entries) {
      assert.equal(JSON.parse(e.name).qid, "Q15228");
      assert.deepEqual(e.cid, new Uint8Array(16));
    }
    const tolkien = entity("person.txt");
    const people = await factEntries(tolkien, "person", new Map());
    assert.ok(people.length > 0);
    // A person is never filed as a book, nor a book as a person.
    assert.deepEqual(await factEntries(tolkien, "book", new Map()), []);
    assert.deepEqual(await factEntries(book, "person", new Map()), []);
    for (const e of people) {
      assert.equal(e.kind, RECORD_KINDS.person);
      assert.equal(JSON.parse(e.name).qid, "Q892");
    }
  });

  it("carries the plot of the book's article, dropped whole when it does not fit", async () => {
    const book = parseBookLine(seed("wikidata_line", "book.txt").trim());
    assert.ok(book);
    const plot = {
      text: "What happens. ".repeat(20).trim(),
      article: "The Lord of the Rings",
      revision: "7",
      licence: "CC-BY-SA-4.0",
    } as const;
    const entries = await factEntries(
      book,
      "book",
      new Map(),
      new Map([[book.wikipedia ?? "", plot]]),
    );
    for (const e of entries) assert.deepEqual(JSON.parse(e.name).plot, plot);
    // A plot under another title is not this book's.
    const other = await factEntries(book, "book", new Map(), new Map([["Other", plot]]));
    for (const e of other) assert.equal(JSON.parse(e.name).plot, undefined);
    // Facts too big for a record lose the plot before anything is shortened.
    const big = factJson({
      ...bookFacts(book, new Map(), { ...plot, text: "x".repeat(24_000) }),
      label: "y".repeat(9_000),
    });
    const kept = JSON.parse(big) as { plot?: unknown; label: string };
    assert.equal(kept.plot, undefined);
    assert.equal(kept.label.length, 9_000);
  });

  it("shortens facts until they fit a record", () => {
    const many = Array.from({ length: 5000 }, (_, i) => ({ qid: `Q${i}`, label: "x".repeat(20) }));
    const json = factJson({
      qid: "Q1",
      label: "y".repeat(40_000),
      authors: many,
      series: [],
      genres: many,
      awards: [],
    });
    assert.ok(new TextEncoder().encode(json).length <= RECORD_BYTES);
    const kept = JSON.parse(json) as { qid: string; label: string; authors: unknown[] };
    assert.equal(kept.qid, "Q1");
    assert.equal(kept.label.length, 64);
    assert.ok(kept.authors.length > 0 && kept.authors.length < many.length);
    // A qid alone is left when nothing else can shrink.
    const huge = factJson({ qid: "Q" + "9".repeat(40_000), viaf: [], isni: [] });
    assert.equal(JSON.parse(huge).qid.length, 40_001);
  });

  it("reads answers back and leaves out malformed entries", () => {
    const key = "ab".repeat(16);
    assert.deepEqual(
      factAnswers([
        { key, kind: RECORD_KINDS.work, name: '{"qid":"Q1"}' },
        { key, kind: RECORD_KINDS.editionOf, name: '{"qid":"Q2"}' },
        { key: "zz", kind: RECORD_KINDS.edition, name: '{"qid":"Q3"}' },
        { key, kind: RECORD_KINDS.edition, name: "{" },
        { key, kind: RECORD_KINDS.edition, name: "[]" },
        { key, kind: RECORD_KINDS.edition, name: '{"qid":4}' },
        { key, kind: RECORD_KINDS.person, name: '{"qid":"Q5","viaf":["1"]}' },
      ]),
      [
        { key, type: "work", facts: { qid: "Q1" } },
        { key, type: "person", facts: { qid: "Q5", viaf: ["1"] } },
      ],
    );
  });

  it("validates manifests", () => {
    const file = { path: factFilePath("wd-1", 1001), first: "00", size: 10 };
    assert.equal(file.path, "wikidata/wd-1/001-001.parquet");
    const ok = { version: 1, generation: "wd-1", files: [file] };
    assert.deepEqual(parseFactManifest(ok), { generation: "wd-1", files: [file] });
    assert.equal(parseFactManifest({ ...ok, version: 2 }), undefined);
    assert.equal(parseFactManifest({ ...ok, generation: "WD" }), undefined);
    assert.equal(parseFactManifest([]), undefined);
    assert.equal(
      parseFactManifest({ ...ok, files: [{ ...file, path: "wikidata/wd-2/000-000.parquet" }] }),
      undefined,
    );
    assert.equal(parseFactManifest({ ...ok, files: [file, { ...file, first: "" }] }), undefined);
    assert.equal(parseFactManifest({ ...ok, files: [{ ...file, size: 0 }] }), undefined);
    assert.equal(parseFactManifest({ ...ok, files: [null] }), undefined);
  });
});
