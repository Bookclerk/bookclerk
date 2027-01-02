// Run the offline projection and the deployed decoder on the same records.
import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { formatId, parseId } from "./ids.ts";
import type { EditionData, RecordAnswer } from "./records.ts";
import { priorities, priorityPage } from "./scripts/edition-order.ts";
import { editionPriorities } from "./work-editions.ts";

/** Distinct works in the last 14-bit prefix and their editions. */
function id(n: number, kind: "edition" | "work" = "edition") {
  const bytes = new Uint8Array(16);
  bytes.set([255, 255]);
  bytes[15] = n;
  return formatId({ kind, bytes });
}

/** A work with more editions than one live read can sample. */
const work: RecordAnswer = {
  type: "work",
  id: id(0, "work"),
  data: { title: "The Crossing", authors: [], subjects: [] },
  editions: Array.from({ length: 24 }, (_, i) => id(i + 1)),
};

/** Make independently checkable ISBNs for a run of editions. */
function isbn(n: number) {
  const body = String(978000000000 + n);
  const sum = [...body].reduce((total, digit, i) => total + Number(digit) * (i % 2 ? 3 : 1), 0);
  return body + String((10 - (sum % 10)) % 10);
}

/** The work link, format and credit all come from the edition. */
function edition(n: number, fields: Partial<EditionData> = {}): RecordAnswer {
  return {
    type: "edition",
    id: id(n),
    data: {
      work: work.id,
      title: "The Crossing",
      media: "print",
      identifiers: [["isbn", isbn(n)]],
      languages: ["eng"],
      authors: [],
      publishers: [],
      series: [],
      inSeries: [],
      covers: [],
      ...fields,
    },
  };
}

describe("edition read order", () => {
  it("shares eleven slots by format, giving a late ebook and a paperback room beside recordings", () => {
    const records = [
      ...Array.from({ length: 12 }, (_, i) => edition(i + 1, { media: "audio" })),
      edition(13, { binding: "library" }),
      edition(14, { binding: "paperback" }),
      edition(15, { media: "ebook", title: "  THE   CROSSING  " }),
      edition(16, { binding: "hardcover" }),
      edition(17, { media: "ebook", identifiers: [["isbn13", isbn(15)]] }),
      edition(18, { media: "ebook" }),
    ];
    assert.deepEqual(
      priorities(work, records),
      [15, 14, 1, 18, 16, 2, 13, 3, 4, 5, 6].map((n) => id(n)),
    );
    assert.deepEqual(priorities({ ...work, editions: work.editions!.slice(0, 12) }, records), []);
    assert.deepEqual(priorities({ ...work, type: "edition" }, records), []);
    assert.deepEqual(priorities({ type: "work", id: work.id }, records), []);
  });

  it("requires both live links and a compatible full credit, language, format and ISBN", () => {
    const english: RecordAnswer = {
      ...work,
      wikidata: {
        qid: "Q1",
        authors: [],
        genres: [],
        series: [],
        awards: [],
        languages: [{ qid: "Q1860", label: "English" }],
      },
    };
    const records = [
      edition(1, { work: id(1, "work") }),
      edition(2, { title: "The Crossing, Vol. 2" }),
      edition(3, { languages: ["ger"] }),
      edition(4, { translatedFrom: ["spa"] }),
      edition(5, { translators: ["A. Translator"] }),
      edition(6, { identifiers: [["isbn", "9780306406158"]] }),
      edition(7, { identifiers: [["asin", isbn(7)]] }),
      edition(8, { identifiers: [["isbn", "0-306-40615-2"]] }),
      edition(9, { identifiers: [["isbn13", "9780306406157"]] }),
      {
        ...edition(10),
        resolved: {
          title: { value: "The Crossing II", source: "contributed" as const },
        },
      },
      {
        ...edition(11),
        resolved: {
          media: { value: "ebook" as const, source: "wikidata" as const },
          language: { value: "en-US", source: "contributed" as const },
        },
      },
      { type: "edition" as const, id: id(12) },
      edition(25),
    ];
    assert.deepEqual(priorities(english, records), [id(11), id(8)]);
  });

  it("round-trips a full page from the last range with no truncation or work collisions", async () => {
    const rows = new Map(
      Array.from(
        { length: 21 },
        (_, n) => [id(n, "work"), Array.from({ length: 11 }, (_, i) => id(i + 11 * n))] as const,
      ),
    );
    const packed = priorityPage(16383, rows);
    assert.equal(packed.length, 4096);
    for (const [text, editions] of rows) {
      const got = await editionPriorities(async (_path, offset, length) => {
        assert.equal(offset + length, 64 * 1024 * 1024);
        return packed;
      }, parseId(text)!);
      assert.deepEqual(got, editions);
    }
    rows.set(id(21, "work"), [id(22)]);
    assert.throws(() => priorityPage(16383, rows));
  });

  it("fails the build for foreign pages, invalid record types, duplicate IDs and invalid list lengths", () => {
    const pack = (key: string, entries: string[], prefix = 16383) =>
      priorityPage(prefix, new Map([[key, entries]]));
    assert.throws(() => pack(work.id, [id(1)], 0));
    assert.throws(() => pack(id(1), [id(2)]));
    assert.throws(() => pack("invalid", [id(3)]));
    assert.throws(() => pack(work.id.toLowerCase(), [id(4)]));
    assert.throws(() => pack(work.id, [id(5), id(5).toLowerCase()]));
    for (const bad of [[], [work.id], ["invalid"], [id(1), id(1)], work.editions!.slice(0, 12)]) {
      assert.throws(() => pack(work.id, bad));
    }
    assert.equal(priorityPage(0, new Map()).length, 4096);
  });
});
