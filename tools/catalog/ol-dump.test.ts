// Open Library dump parsing: records from the seed lines and skip reasons.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { description, MAX_DESCRIPTION, MAX_ITEMS, mediaKind, parseDumpLine } from "./ol-dump.ts";
import { seed } from "./test-support/fuzz.ts";

/**
 * A dump line from its JSON body.
 *
 * @param type - Dump type.
 * @param key - Record key.
 * @param body - Record JSON.
 * @returns The line.
 */
function line(type: string, key: string, body: unknown): string {
  return `${type}\t${key}\t3\t2020-01-01T00:00:00\t${JSON.stringify(body)}`;
}

describe("parseDumpLine", () => {
  it("reads an edition's fields and identifiers", () => {
    const result = parseDumpLine(
      line("/type/edition", "/books/OL1M", {
        title: "  A Title ",
        subtitle: "Sub",
        publishers: ["P", "P", 3],
        physical_format: "Audio CD",
        number_of_pages: 320,
        works: [{ key: "/works/OL2W" }, { key: "/authors/OL3A" }],
        authors: [{ key: "/authors/OL3A" }],
        series: ["Discworld ;", "12", 5],
        languages: [{ key: "/languages/eng" }, { key: "/languages/english" }],
        covers: [12, -1, "x"],
        isbn_13: ["9780306406157"],
        isbn_10: ["0306406152", "bad"],
        oclc_numbers: ["ocm0042"],
        lccn: ["85-2"],
        identifiers: {
          amazon: ["b00abc1234"],
          librivox: ["47"],
          project_gutenberg: ["1184", "x"],
          goodreads: ["7126"],
          librarything: ["2414"],
          wikidata: ["Q191838"],
        },
        translated_from: [{ key: "/languages/fre" }, "fre"],
      }),
    );
    assert.ok(result.ok);
    assert.deepEqual(result.record, {
      type: "edition",
      olid: "OL1M",
      revision: 3,
      title: "A Title",
      subtitle: "Sub",
      publishers: ["P"],
      physicalFormat: "Audio CD",
      media: "audio",
      pages: 320,
      works: ["OL2W"],
      authors: ["OL3A"],
      series: ["Discworld ;", "12"],
      languages: ["eng"],
      covers: [12],
      identifiers: [
        { scheme: "olid", value: "OL1M" },
        { scheme: "isbn", value: "9780306406157" },
        { scheme: "oclc", value: "42" },
        { scheme: "lccn", value: "85000002" },
        { scheme: "asin", value: "B00ABC1234" },
        { scheme: "librivox", value: "47" },
        { scheme: "gutenberg", value: "1184" },
        { scheme: "goodreads", value: "7126" },
        { scheme: "librarything", value: "2414" },
      ],
      translatedFrom: ["fre"],
    });
  });

  it("reads works, authors, redirects and deletes from the seed lines", () => {
    const work = parseDumpLine(seed("ol_dump", "work.txt"));
    assert.ok(work.ok && work.record.type === "work" && work.record.authors.length > 0);
    const author = parseDumpLine(seed("ol_dump", "author.txt"));
    assert.ok(author.ok && author.record.type === "author" && author.record.name !== "");
    const pen = parseDumpLine(
      line("/type/author", "/authors/OL2A", {
        name: "Samuel Clemens",
        alternate_names: ["Mark Twain", "Mark Twain", 7, " "],
      }),
    );
    assert.ok(pen.ok && pen.record.type === "author");
    assert.deepEqual(pen.record.alternateNames, ["Mark Twain"]);
    assert.deepEqual(parseDumpLine(seed("ol_dump", "redirect.txt")), {
      ok: true,
      record: { type: "redirect", olid: "OL100W", target: "OL200W" },
    });
    assert.deepEqual(parseDumpLine(seed("ol_dump", "delete.txt")), {
      ok: true,
      record: { type: "delete", olid: "OL300M" },
    });
    const audio = parseDumpLine(seed("ol_dump", "edition-audio.txt"));
    assert.ok(audio.ok && audio.record.type === "edition" && audio.record.media === "audio");
  });

  it("gives a reason for every skipped line", () => {
    assert.deepEqual(parseDumpLine("x".repeat(1_000_001)), { ok: false, reason: "too_long" });
    assert.deepEqual(parseDumpLine("a\tb"), { ok: false, reason: "fields" });
    assert.deepEqual(parseDumpLine(line("/type/page", "/books/OL1M", {})), {
      ok: false,
      reason: "type",
    });
    assert.deepEqual(parseDumpLine(line("/type/edition", "/works/OL1W", {})), {
      ok: false,
      reason: "key",
    });
    assert.deepEqual(
      parseDumpLine(line("/type/edition", "/books/OL1M", {}).replace("\t3\t", "\t0\t")),
      {
        ok: false,
        reason: "revision",
      },
    );
    assert.deepEqual(parseDumpLine(line("/type/edition", "/books/OL1M", []).replace("[]", "{")), {
      ok: false,
      reason: "json",
    });
    assert.deepEqual(parseDumpLine(line("/type/edition", "/books/OL1M", [])), {
      ok: false,
      reason: "json",
    });
    assert.deepEqual(
      parseDumpLine(line("/type/redirect", "/works/OL1W", { location: "/works/OL1W" })),
      {
        ok: false,
        reason: "json",
      },
    );
    assert.deepEqual(
      parseDumpLine(line("/type/redirect", "/works/OL1W", { location: "/books/OL2M" })),
      {
        ok: false,
        reason: "json",
      },
    );
  });

  it("caps identifiers across all identifier fields", () => {
    // 63 valid ISBN-13s fill the list with the edition's own id; later
    // fields must not push it past the cap.
    const isbns = Array.from({ length: 63 }, (_, i) => {
      const body = `978${String(i).padStart(9, "0")}`;
      const sum = [...body].reduce((acc, d, j) => acc + Number(d) * (j % 2 === 0 ? 1 : 3), 0);
      return body + String((10 - (sum % 10)) % 10);
    });
    const result = parseDumpLine(
      line("/type/edition", "/books/OL1M", {
        title: "T",
        isbn_13: isbns,
        isbn_10: ["0306406152"],
        oclc_numbers: ["42"],
        lccn: ["85-2"],
        identifiers: { amazon: ["B00ABC1234"] },
      }),
    );
    assert.ok(result.ok && result.record.type === "edition");
    assert.equal(result.record.identifiers.length, MAX_ITEMS);
  });

  it("cuts long text without splitting a surrogate pair", () => {
    const title = "a".repeat(1999) + "\u{1F600}" + "b";
    const result = parseDumpLine(line("/type/author", "/authors/OL1A", { name: title }));
    assert.ok(result.ok && result.record.type === "author");
    assert.equal(result.record.name, "a".repeat(1999));
    const spaced = parseDumpLine(
      line("/type/author", "/authors/OL1A", { name: "a".repeat(1999) + " bcd" }),
    );
    assert.ok(spaced.ok && spaced.record.type === "author");
    assert.equal(spaced.record.name, "a".repeat(1999));
  });
});

describe("mediaKind", () => {
  it("reads common physical formats", () => {
    assert.equal(mediaKind("Audio CD"), "audio");
    assert.equal(mediaKind("MP3 CD"), "audio");
    assert.equal(mediaKind("ebook"), "ebook");
    assert.equal(mediaKind("Electronic resource"), "ebook");
    assert.equal(mediaKind("Paperback"), "print");
    assert.equal(mediaKind("Hardcover"), "print");
    assert.equal(mediaKind("Microfiche"), undefined);
    assert.equal(mediaKind("CD-ROM"), undefined);
    assert.equal(mediaKind(undefined), undefined);
  });
});

describe("description", () => {
  it("reads both spellings as plain lines", () => {
    assert.equal(
      description({ type: "/type/text", value: " A\r\n\r\n\r\n\u0007B  \rC " }),
      "A\n\nB\nC",
    );
    assert.equal(description("Plain"), "Plain");
  });

  it("drops what is empty, not text or too long, rather than cutting it", () => {
    for (const v of [
      undefined,
      7,
      ["a"],
      { value: 1 },
      " \u0001 ",
      "x".repeat(MAX_DESCRIPTION + 1),
    ])
      assert.equal(description(v), undefined, JSON.stringify(v)?.slice(0, 20));
    assert.equal(description("x".repeat(MAX_DESCRIPTION))?.length, MAX_DESCRIPTION);
  });

  it("is kept on works and editions from the seed lines", () => {
    const work = parseDumpLine(seed("ol_dump", "work-description.txt"));
    assert.ok(work.ok && work.record.type === "work");
    assert.equal(
      work.record.description,
      "It was not his war.\n\nThe galaxy remembers him as a hero.\nHe was not even a soldier.",
    );
    const edition = parseDumpLine(seed("ol_dump", "edition-description.txt"));
    assert.ok(edition.ok && edition.record.type === "edition");
    assert.match(edition.record.description ?? "", /^It was not his war\./);
  });
});
