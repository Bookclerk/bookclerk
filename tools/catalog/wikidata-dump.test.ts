// Wikidata dump lines: what a book, a person and a series yield.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { seed } from "./test-support/fuzz.ts";
import {
  entityIdHint,
  linkedIds,
  mayBeBook,
  mayBeLibrivoxPerson,
  parseBookLine,
  parseEntityLine,
} from "./wikidata-dump.ts";

describe("Wikidata dump lines", () => {
  it("keeps a book's identifiers, links and facts", () => {
    const line = seed("wikidata_line", "book.txt").trim();
    assert.equal(entityIdHint(line), "Q15228");
    const book = parseBookLine(line);
    assert.deepEqual(book, {
      qid: "Q15228",
      label: "The Lord of the Rings",
      wikipedia: "The Lord of the Rings",
      instanceOf: ["Q7725634"],
      identifiers: [
        { scheme: "olid", value: "OL27448W" },
        { scheme: "isbn", value: "9780618640157" },
      ],
      // The deprecated author is dropped.
      authors: ["Q892"],
      series: [{ qid: "Q190192", ordinal: "2" }],
      genres: ["Q132311"],
      awards: ["Q2943"],
      // The earliest date wins.
      published: "1954-07-29",
      viaf: [],
      isni: [],
      pseudonyms: [],
    });
    assert.deepEqual(book === undefined ? [] : linkedIds(book), [
      "Q892",
      "Q190192",
      "Q132311",
      "Q2943",
    ]);
  });

  it("reads a person's authority ids and a series, which are not books", () => {
    const person = parseEntityLine(seed("wikidata_line", "person.txt"));
    assert.ok(person.ok);
    assert.equal(person.entity.label, "J. R. R. Tolkien");
    assert.deepEqual(person.entity.viaf, ["95218067"]);
    assert.deepEqual(person.entity.isni, ["0000000121334693"]);
    assert.deepEqual(person.entity.pseudonyms, []);
    const named = parseEntityLine(seed("wikidata_line", "person-pseudonym.txt"));
    assert.ok(named.ok);
    // A repeated pen name is kept once.
    assert.deepEqual(named.entity.pseudonyms, ["Oxymore"]);
    // An author's Open Library id does not make a book.
    assert.equal(parseBookLine(seed("wikidata_line", "person.txt")), undefined);
    const series = seed("wikidata_line", "series.txt");
    assert.equal(mayBeBook(series), false);
    assert.equal(parseBookLine(series), undefined);
    const parsed = parseEntityLine(series);
    assert.ok(parsed.ok);
    assert.deepEqual(parsed.entity.genres, []);
  });

  it("skips the array's lines, other entity types and bad ids", () => {
    const reason = (line: string): string | undefined => {
      const r = parseEntityLine(line);
      return r.ok ? undefined : r.reason;
    };
    assert.equal(reason("["), "bracket");
    assert.equal(reason("]"), "bracket");
    assert.equal(reason("{"), "json");
    assert.equal(reason('{"type":"property","id":"P31"},'), "type");
    assert.equal(reason('{"type":"item","id":"Q0"}'), "id");
    assert.equal(reason("x".repeat(2_000_001)), "too_long");
    assert.equal(entityIdHint('{"id":"Q1","type":"item"}'), undefined);
  });

  it("reads dates to the precision Wikidata gives and drops others", () => {
    const at = (time: string, precision: number, calendar?: string): string | undefined => {
      const value = {
        time,
        precision,
        ...(calendar === undefined ? {} : { calendarmodel: calendar }),
      };
      const line = JSON.stringify({
        type: "item",
        id: "Q1",
        claims: {
          P577: [{ mainsnak: { snaktype: "value", datavalue: { value } }, rank: "normal" }],
        },
      });
      const r = parseEntityLine(line);
      return r.ok ? r.entity.published : undefined;
    };
    assert.equal(at("+1954-00-00T00:00:00Z", 9), "1954");
    assert.equal(at("+1954-07-00T00:00:00Z", 10), "1954-07");
    assert.equal(at("+0800-07-29T00:00:00Z", 11), "0800-07-29");
    assert.equal(at("+1954-13-01T00:00:00Z", 11), "1954");
    assert.equal(at("+1950-00-00T00:00:00Z", 8), undefined);
    assert.equal(at("-0500-00-00T00:00:00Z", 9), undefined);
    assert.equal(
      at("+1954-07-29T00:00:00Z", 11, "http://www.wikidata.org/entity/Q1985786"),
      undefined,
    );
  });

  it("collapses repeated identifiers before the list cap", () => {
    const olid = (value: string): unknown => ({
      mainsnak: { snaktype: "value", datavalue: { value } },
      rank: "normal",
    });
    const line = JSON.stringify({
      type: "item",
      id: "Q1",
      claims: { P648: [...Array.from({ length: 70 }, () => olid("OL1A")), olid("OL2W")] },
    });
    const book = parseBookLine(line);
    assert.deepEqual(book?.identifiers, [
      { scheme: "olid", value: "OL1A" },
      { scheme: "olid", value: "OL2W" },
    ]);
  });

  it("reads a translation's languages, translators, work and other sites' ids", () => {
    const line = seed("wikidata_line", "translation.txt");
    // Only a Gutenberg number marks it as a book.
    const book = parseBookLine(line);
    assert.ok(book);
    assert.deepEqual(book.identifiers, []);
    assert.deepEqual(book.languages, ["Q1860"]);
    assert.deepEqual(book.translators, ["Q900002"]);
    assert.equal(book.editionOf, "Q191838");
    assert.deepEqual(book.external, [
      ["gutenberg", "1184"],
      ["goodreads", "7126"],
      ["goodreadsWork", "391568"],
      ["librarything", "2414"],
    ]);
    assert.deepEqual(linkedIds(book), ["Q1860", "Q900002", "Q191838"]);
  });

  it("keeps the people LibriVox numbers", () => {
    const line = seed("wikidata_line", "librivox-author.txt");
    assert.equal(mayBeLibrivoxPerson(line), true);
    assert.equal(mayBeLibrivoxPerson(seed("wikidata_line", "person.txt")), false);
    assert.equal(parseBookLine(line), undefined);
    const person = parseEntityLine(line);
    assert.ok(person.ok);
    assert.deepEqual(person.entity.external, [
      ["gutenbergAuthor", "492"],
      ["goodreadsAuthor", "4785"],
      ["librarythingAuthor", "dumasalexandre-1"],
      ["librivoxAuthor", "66"],
      ["librivoxReader", "12"],
    ]);
  });

  it("keeps an edition's format and page count when they agree", () => {
    const parsed = parseEntityLine(seed("wikidata_line", "edition.txt"));
    assert.ok(parsed.ok);
    assert.equal(parsed.entity.format, "print");
    assert.equal(parsed.entity.pages, 612);
    const mixed = seed("wikidata_line", "edition.txt").replace('"Q11396303"', '"Q128093"');
    const other = parseEntityLine(mixed);
    assert.ok(other.ok);
    assert.equal(other.entity.format, undefined, "print and ebook disagree");
  });
});
