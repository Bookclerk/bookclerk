// Wikidata facts: what a book and a person are filed as, size caps and
// answers read back.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { indexKey } from "./identifiers.ts";
import { formatId, openLibraryEditionId, openLibraryPersonId, openLibraryWorkId } from "./ids.ts";
import { RECORD_BYTES, RECORD_KINDS, recordAnswers, recordKey } from "./records.ts";
import { seed } from "./test-support/fuzz.ts";
import { parseBookLine, parseEntityLine, type WikidataEntity } from "./wikidata-dump.ts";
import {
  bookFacts,
  factAnswers,
  factEntries,
  factFilePath,
  factJson,
  factRecordPath,
  parseFactManifest,
  personFacts,
  recordEntries,
  wikidataSeriesId,
  type BookFacts,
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
    assert.equal(facts.pseudonyms, undefined);
    assert.deepEqual(personFacts({ ...tolkien, pseudonyms: ["Oxymore"] }).pseudonyms, ["Oxymore"]);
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

  it("files a book's and a person's rows under their catalog ids", async () => {
    const book = parseBookLine(seed("wikidata_line", "book.txt").trim());
    assert.ok(book);
    const tolkien = entity("person.txt");
    const saga: WikidataEntity = { ...tolkien, qid: "Q190192", label: "Middle-earth" };
    const linked = new Map([[saga.qid, saga]]);
    const plot = {
      text: "What happens. ".repeat(20).trim(),
      article: "A",
      revision: "7",
      licence: "CC-BY-SA-4.0",
    } as const;
    const entries = await recordEntries(
      book,
      "book",
      linked,
      new Map([[book.wikipedia ?? "", plot]]),
    );
    const work = (await openLibraryWorkId("OL27448W")).bytes;
    const series = await wikidataSeriesId("Q190192");
    assert.deepEqual(
      entries.map((e) => [e.key, e.kind]),
      [
        [recordKey(work), RECORD_KINDS.workFacts],
        [recordKey(work), RECORD_KINDS.workPlot],
        [recordKey(series.bytes), RECORD_KINDS.seriesWork],
        [recordKey(series.bytes), RECORD_KINDS.series],
      ],
    );
    // Read back beside nothing else, they answer as the work and its series.
    const [a, b] = recordAnswers(entries);
    const answers = a?.type === "work" ? [a, b] : [b, a];
    assert.equal(answers[0]?.id, formatId({ kind: "work", bytes: work }));
    assert.deepEqual(answers[0]?.plot, plot);
    assert.deepEqual(answers[0]?.resolved?.series, [
      { value: { id: formatId(series), name: "Middle-earth", place: "2" }, source: "wikidata" },
    ]);
    assert.deepEqual(answers[1], {
      id: formatId(series),
      type: "series",
      data: { name: "Middle-earth", qid: "Q190192" },
      works: [formatId({ kind: "work", bytes: work })],
    });
    // A person goes under their author id; a book known only by ISBN nowhere.
    const people = await recordEntries(tolkien, "person", linked);
    const person = (await openLibraryPersonId("OL26320A")).bytes;
    assert.deepEqual(
      people.map((e) => [e.key, e.kind, JSON.parse(e.name).qid]),
      [[recordKey(person), RECORD_KINDS.personFacts, "Q892"]],
    );
    const isbnOnly = { ...book, identifiers: book.identifiers.filter((i) => i.scheme === "isbn") };
    assert.deepEqual(await recordEntries(isbnOnly, "book", linked), []);
    assert.deepEqual(await recordEntries(book, "person", linked), []);
    // A person's bio is an entry of its own, read back on their record.
    const bio = {
      ...plot,
      text: "Tolkien was a writer. ".repeat(12).trim(),
      article: "J. R. R. Tolkien",
    };
    const withBio = await recordEntries(
      tolkien,
      "person",
      linked,
      new Map(),
      {},
      new Map([[tolkien.wikipedia ?? "", bio]]),
    );
    assert.deepEqual(
      withBio.map((e) => e.kind),
      [RECORD_KINDS.personFacts, RECORD_KINDS.personBio],
    );
    assert.deepEqual(recordAnswers(withBio)[0]?.bio, bio);
  });

  it("joins a book's ISBN to the catalog's editions and carries the facts to their work", async () => {
    const book = parseBookLine(seed("wikidata_line", "book.txt").trim());
    assert.ok(book);
    const isbnOnly = { ...book, identifiers: book.identifiers.filter((i) => i.scheme === "isbn") };
    const edition = new Uint8Array(16).fill(7);
    const work = new Uint8Array(16).fill(9);
    const joins = {
      editionsOf: (isbn: string) => (isbn === "9780618640157" ? [edition] : []),
      workOf: (key: string) => (key === recordKey(edition) ? work : undefined),
    };
    const entries = await recordEntries(isbnOnly, "book", new Map(), new Map(), joins);
    assert.deepEqual(
      entries.map((e) => [e.key, e.kind]),
      [
        [recordKey(edition), RECORD_KINDS.editionFacts],
        [recordKey(work), RECORD_KINDS.workEditionFacts],
      ],
    );
    // An edition's carrier is also filed under its work, with the
    // identifiers that led to it when it is a recording.
    for (const [format, data] of [
      ["audio", { audio: [["isbn", "9780618640157"]], media: "audio" }],
      ["ebook", { media: "ebook" }],
    ] as const) {
      const filed = await recordEntries(
        { ...isbnOnly, format },
        "book",
        new Map(),
        new Map(),
        joins,
      );
      const media = filed.filter((e) => e.kind === RECORD_KINDS.workEditionMedia);
      assert.deepEqual(
        media.map((e) => [e.key, e.cid, JSON.parse(e.name)]),
        [[recordKey(work), edition, data]],
      );
    }
    // An Open Library edition id names its edition without a join.
    const byOlid = await recordEntries(
      { ...book, identifiers: [{ scheme: "olid", value: "OL7603910M" }] },
      "book",
      new Map(),
    );
    assert.deepEqual(
      byOlid.map((e) => [e.key, e.kind]),
      [[recordKey((await openLibraryEditionId("OL7603910M")).bytes), RECORD_KINDS.editionFacts]],
    );
    // A plot carried to that work is marked as coming from an edition.
    const article = "The Fellowship of the Ring (edition)";
    const long = {
      text: "A long enough plot summary to be kept by the parser. ".repeat(5).trim(),
      article,
      revision: "7",
      licence: "CC-BY-SA-4.0" as const,
    };
    const withPlot = await recordEntries(
      { ...isbnOnly, wikipedia: article },
      "book",
      new Map(),
      new Map([[article, long]]),
      joins,
    );
    const plots = withPlot.filter(
      (e) => e.kind === RECORD_KINDS.workPlot || e.kind === RECORD_KINDS.editionPlot,
    );
    assert.deepEqual(
      plots.map((e) => [e.kind, (JSON.parse(e.name) as { via?: string }).via]),
      [
        [RECORD_KINDS.editionPlot, undefined],
        [RECORD_KINDS.workPlot, "edition"],
      ],
    );
    // The work's copy names the edition and leaves the edition's own date out.
    const carried = JSON.parse(entries[1]?.name ?? "{}") as BookFacts;
    assert.equal(carried.edition, formatId({ kind: "edition", bytes: edition }));
    assert.equal(carried.published, undefined);
    assert.equal((JSON.parse(entries[0]?.name ?? "{}") as BookFacts).published, "1954-07-29");
    // A work the entity names itself is not given a second, carried copy.
    const named = (await openLibraryWorkId("OL27448W")).bytes;
    const both = await recordEntries(book, "book", new Map(), new Map(), {
      ...joins,
      workOf: () => named,
    });
    assert.deepEqual(
      both.map((e) => e.kind),
      [RECORD_KINDS.workFacts, RECORD_KINDS.editionFacts],
    );
    // A reader takes carried facts only where none are stated about the work,
    // and of several the one with the smallest Wikidata id, in any order.
    const key = recordKey(work);
    const facts = (qid: string, extra: object = {}): string =>
      JSON.stringify({
        qid,
        authors: [],
        series: [],
        genres: [{ qid: "Q1", label: qid }],
        awards: [],
        ...extra,
      });
    const carriedRows = [
      { key, name: facts("Q30", { edition: "x" }), kind: RECORD_KINDS.workEditionFacts, cid: work },
      { key, name: facts("Q4", { edition: "y" }), kind: RECORD_KINDS.workEditionFacts, cid: work },
    ];
    for (const rows of [carriedRows, [...carriedRows].reverse()])
      assert.equal(recordAnswers(rows)[0]?.wikidata?.qid, "Q4");
    const direct = { key, name: facts("Q99"), kind: RECORD_KINDS.workFacts, cid: work };
    assert.equal(recordAnswers([...carriedRows, direct])[0]?.wikidata?.qid, "Q99");
    assert.equal(recordAnswers([direct, ...carriedRows])[0]?.resolved?.genres?.[0]?.value, "Q99");
  });

  it("carries only what holds for the work from a translation to it", async () => {
    const translation = parseBookLine(seed("wikidata_line", "translation.txt"));
    assert.ok(translation);
    const dumas = entity("librivox-author.txt");
    assert.deepEqual(personFacts(dumas).external, dumas.external);
    const edition = new Uint8Array(16).fill(7);
    const work = new Uint8Array(16).fill(9);
    const entries = await recordEntries(
      { ...translation, identifiers: [{ scheme: "isbn", value: "9780618640157" }] },
      "book",
      new Map([["Q900002", { ...dumas, qid: "Q900002", label: "A Translator" }]]),
      new Map(),
      { editionsOf: () => [edition], workOf: () => work },
    );
    const read = (kind: number): BookFacts =>
      JSON.parse(entries.find((e) => e.kind === kind)?.name ?? "{}") as BookFacts;
    const own = read(RECORD_KINDS.editionFacts);
    assert.deepEqual(own.languages, [{ qid: "Q1860" }]);
    assert.deepEqual(own.translators, [{ qid: "Q900002", label: "A Translator" }]);
    assert.deepEqual(own.editionOf, { qid: "Q191838" });
    assert.equal(own.external?.length, 4);
    const carried = read(RECORD_KINDS.workEditionFacts);
    assert.equal(carried.languages, undefined);
    assert.equal(carried.translators, undefined);
    assert.equal(carried.editionOf, undefined);
    // Numbers for the work go along; those for this edition stay.
    assert.deepEqual(carried.external, [
      ["goodreadsWork", "391568"],
      ["librarything", "2414"],
    ]);
  });

  it("validates manifests", () => {
    const file = { path: factFilePath("wd-1", 1001), first: "00", size: 10 };
    assert.equal(file.path, "wikidata/wd-1/001-001.parquet");
    const ok = { version: 1, generation: "wd-1", files: [file] };
    assert.deepEqual(parseFactManifest(ok), { generation: "wd-1", files: [file], records: [] });
    const record = { path: factRecordPath("wd-1", 2), first: "0a", size: 7 };
    assert.equal(record.path, "wikidata/wd-1/records/000-002.parquet");
    assert.deepEqual(parseFactManifest({ ...ok, records: [record] }), {
      generation: "wd-1",
      files: [file],
      records: [record],
    });
    // A record file outside the records folder, or a facts file inside it, is refused.
    assert.equal(parseFactManifest({ ...ok, records: [file] }), undefined);
    assert.equal(parseFactManifest({ ...ok, files: [record] }), undefined);
    assert.equal(parseFactManifest({ ...ok, records: {} }), undefined);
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
