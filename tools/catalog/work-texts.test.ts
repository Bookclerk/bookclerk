// Work texts and vector packing.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parquetMetadataAsync } from "hyparquet";

import { readVectorPrefix } from "./vector-files.ts";
import { parseVectorLine, VectorPacker } from "./vector-pack.ts";
import {
  CHUNK_MARK,
  descriptionChunks,
  EMBED_CHUNK_CHARS,
  EMBED_MAX_CHUNKS,
  embedText,
  KIND_MARK,
  personName,
  plainDescription,
  recordText,
  TEXT_GENRES,
} from "./work-texts.ts";

describe("work texts", () => {
  it("reads a person's name", () => {
    assert.equal(personName({ name: " Ann ", alternateNames: [] }), "Ann");
    assert.equal(personName({ name: "", alternateNames: ["x"] }), undefined);
  });
});

// These replay the cases of embed_text's own tests
// (crates/bookclerk-discover/src/embed.rs): the two must stay equal.
describe("library embedding text", () => {
  it("cuts a long description into pieces at sentence ends", () => {
    const sentence = `${"w".repeat(399)}.`;
    const description = Array<string>(7).fill(sentence).join(" ");
    const whole = embedText({ title: "Dune", genres: "Science Fiction", description });
    const [text = "", kind] = whole.split(KIND_MARK);
    assert.equal(kind, "Science Fiction");
    const pieces = text.split(CHUNK_MARK);
    const three = Array<string>(3).fill(sentence).join(" ");
    assert.deepEqual(pieces, [
      `Dune\nScience Fiction\n${three}`,
      `Dune\nScience Fiction\n${three}`,
      `Dune\nScience Fiction\n${sentence}`,
    ]);
    const words = Array<string>(500).fill("word").join(" ");
    const chunks = descriptionChunks(words);
    assert.ok(chunks.every((c) => [...c].length <= EMBED_CHUNK_CHARS));
    assert.ok(chunks.every((c) => !c.endsWith(" ") && !c.startsWith(" ")));
    assert.equal(chunks.join(" "), words);
    const solid = "é".repeat(EMBED_CHUNK_CHARS + 10);
    const cut = descriptionChunks(solid);
    assert.equal(cut.length, 2);
    assert.equal([...(cut[0] ?? "")].length, EMBED_CHUNK_CHARS);
    assert.equal(cut.join(""), solid);
    // Characters outside the basic plane count once each, as in Rust.
    const wide = descriptionChunks("😀".repeat(EMBED_CHUNK_CHARS + 10));
    assert.deepEqual(
      wide.map((c) => [...c].length),
      [EMBED_CHUNK_CHARS, 10],
    );
    const huge = descriptionChunks("x".repeat(EMBED_CHUNK_CHARS * EMBED_MAX_CHUNKS * 2));
    assert.equal(huge.length, EMBED_MAX_CHUNKS);
    assert.equal(huge.join(""), "x".repeat(EMBED_CHUNK_CHARS * EMBED_MAX_CHUNKS));
    const many = Array<string>(10_000).fill("A short one.").join(" ");
    assert.equal(descriptionChunks(many).length, EMBED_MAX_CHUNKS);
    assert.deepEqual(descriptionChunks(""), []);
    assert.deepEqual(descriptionChunks("Who? Me! Yes. e.g.x end"), ["Who? Me! Yes. e.g.x end"]);
  });

  it("keeps a source's marks and markup out of the text", () => {
    assert.equal(
      embedText({
        title: "Foo\u{1f}",
        genres: "Science\u{1e}Fiction",
        description: "One.\u{1f}Two.",
      }),
      "Foo\nScience Fiction\nOne. Two.\u{1e}Science Fiction",
    );
    assert.equal(
      plainDescription("<p><b>A  Tale</b></p>\n<p>Tom &amp; Jerry&#39;s&nbsp;feud.</p>"),
      "A Tale Tom & Jerry's feud.",
    );
    assert.equal(plainDescription("1 < 2 and 3 > 2"), "1 2");
    assert.equal(plainDescription("<br>"), "");
    assert.equal(
      embedText({ title: "T", description: `<p>${"x".repeat(1600)}</p>` }),
      `T\n${"x".repeat(1600)}`,
    );
    assert.equal(embedText({ title: "T", description: "<p> </p>" }), "T");
  });

  it("names authors and series only for a book with no genres and no description", () => {
    const fields = { title: "T", authors: "A, B", series: "S" };
    assert.equal(embedText(fields), "T\nA, B\nS");
    assert.equal(embedText({ ...fields, genres: "G" }), "T\nG\u{1e}G");
    assert.equal(embedText({ ...fields, description: "D." }), "T\nD.");
    assert.equal(embedText({ ...fields, genres: " ", description: " " }), "T\nA, B\nS");
  });

  it("builds a work's text from its resolved record", () => {
    const names = new Map([["p1", "Frank Herbert"]]);
    const work = { title: "Dune", authors: ["p1"], subjects: ["Deserts"] };
    assert.equal(
      recordText(
        {
          id: "w",
          type: "work",
          data: work,
          description: { text: "A desert planet.", source: "openlibrary" },
          resolved: {
            genres: [
              { value: "science fiction", source: "wikidata" },
              { value: "Deserts", source: "openlibrary" },
            ],
            series: [{ value: { name: "Dune" }, source: "wikidata" }],
          },
        },
        names,
      ),
      "Dune\nscience fiction, Deserts\nA desert planet.\u{1e}science fiction, Deserts",
    );
    // No genres and no description: authors and series stand in.
    assert.equal(
      recordText(
        {
          id: "w",
          type: "work",
          data: { ...work, subjects: [] },
          resolved: { series: [{ value: { name: "Dune saga", place: "1" }, source: "wikidata" }] },
        },
        names,
      ),
      "Dune\nFrank Herbert\nDune saga",
    );
    // A plot stands in for a missing description; Wikidata's label for a missing title.
    const plot = {
      text: "Paul goes to Arrakis.",
      article: "Dune",
      revision: "1",
      licence: "CC-BY-SA-4.0",
    } as const;
    assert.equal(
      recordText(
        {
          id: "w",
          type: "work",
          wikidata: { qid: "Q1", label: "Dune", authors: [], series: [], genres: [], awards: [] },
          plot,
        },
        names,
      ),
      "Dune\nPaul goes to Arrakis.",
    );
    assert.equal(recordText({ id: "w", type: "work" }, names), undefined);
    assert.equal(recordText({ id: "e", type: "edition", data: work as never }, names), undefined);
    const lots = Array.from({ length: 20 }, (_, i) => ({
      value: `g${i}`,
      source: "openlibrary" as const,
    }));
    const capped = recordText(
      { id: "w", type: "work", data: work, resolved: { genres: lots } },
      names,
    );
    assert.equal(capped?.split(KIND_MARK)[1]?.split(", ").length, TEXT_GENRES);
  });
});

describe("vector packing", () => {
  const key = (n: number): string => n.toString(16).padStart(32, "0");

  it("parses only well-formed lines of the right width", () => {
    const good = parseVectorLine(JSON.stringify({ id: key(1), vector: [0.5, -0.5] }), 2);
    assert.deepEqual(good, { ok: true, key: key(1), values: [0.5, -0.5] });
    const reason = (line: string) => {
      const r = parseVectorLine(line, 2);
      return r.ok ? undefined : r.reason;
    };
    assert.equal(reason("{"), "json");
    assert.equal(reason("[1]"), "shape");
    assert.equal(reason(JSON.stringify({ id: "W1", vector: [1, 2] })), "id");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1] })), "dims");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1, "2"] })), "value");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1e41, 0] })), "scale");
    assert.equal(reason(JSON.stringify({ id: key(1), vector: [1e-50, 0] })), "scale");
  });

  it("cuts files in key order and refuses keys that do not rise", async () => {
    const packer = new VectorPacker(16, 2);
    const vec = (n: number) => Array.from({ length: 16 }, (_, d) => d - n);
    assert.equal(packer.add(key(1), vec(1)), undefined);
    const first = packer.add(key(2), vec(2));
    assert.equal(first?.first, key(1));
    assert.throws(() => packer.add(key(2), vec(2)), RangeError);
    packer.add(key(3), vec(3));
    const last = packer.flush();
    assert.equal(last?.first, key(3));
    assert.equal(packer.flush(), undefined);
    const bytes = (last?.bytes ?? new Uint8Array()).slice().buffer;
    const file = {
      byteLength: bytes.byteLength,
      slice: (s: number, e?: number) => bytes.slice(s, e),
    };
    const rows = await readVectorPrefix(file, await parquetMetadataAsync(file), "00000", 16, {
      groups: 4,
    });
    assert.deepEqual(
      rows.map((r) => r.key),
      [key(3)],
    );
  });

  it("uses Wikidata's label when Open Library's title is empty", () => {
    const text = recordText(
      {
        id: "w",
        type: "work",
        data: { title: "  ", authors: [], subjects: [] },
        wikidata: {
          qid: "Q1",
          label: "Dune",
          authors: [],
          series: [],
          genres: [],
          awards: [],
        },
      },
      new Map(),
    );
    assert.ok(text?.startsWith("Dune"));
  });
});
