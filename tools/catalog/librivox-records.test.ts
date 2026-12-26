// LibriVox recordings as records: what a page yields, how a recording is
// tied to a work and to people, and how its entries read back.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { formatId, openLibraryPersonId } from "./ids.ts";
import {
  gutenbergNumber,
  librivoxPageUrl,
  pageFileName,
  parseLibrivoxPage,
  restoreArticle,
  type LibrivoxBook,
} from "./librivox-feed.ts";
import {
  chaptersOf,
  librivoxEditionId,
  librivoxEntries,
  librivoxFilePath,
  librivoxPersonId,
  matchWork,
  narratorsOf,
  parseLibrivoxManifest,
  workTitleKey,
  type LibrivoxJoins,
} from "./librivox-records.ts";
import {
  RECORD_KINDS,
  recordAnswers,
  recordKey,
  type EditionData,
  type PersonData,
} from "./records.ts";
import { seed } from "./test-support/fuzz.ts";

/**
 * The first book of a seed page.
 *
 * @param name - The seed's file name.
 * @returns The book.
 */
function book(name: string): LibrivoxBook {
  const first = parseLibrivoxPage(seed("librivox_page", name))?.books[0];
  assert.ok(first !== undefined);
  return first;
}

/**
 * A work id of one repeated byte.
 *
 * @param byte - The byte.
 * @returns The 16 bytes.
 */
function id(byte: number): Uint8Array {
  return new Uint8Array(16).fill(byte);
}

const monte = book("chapters.json");

describe("LibriVox feed", () => {
  it("reads a recording with its dropped article put back", () => {
    assert.deepEqual(monte, {
      id: "47",
      title: "The Count of Monte Cristo",
      dramatic: false,
      language: "English",
      textYear: "1844",
      gutenberg: "1184",
      authors: [{ id: "431", name: "Alexandre Dumas", born: "1802", died: "1870" }],
      translators: [],
      genres: ["Literary Fiction", "Published 1800 -1900"],
      seconds: 3600,
      sections: [
        {
          title: "Marseilles\u2013The Arrival",
          seconds: 1200,
          readers: [{ id: "14", name: "Reader One" }],
        },
        { title: "Father and Son", seconds: 1500, readers: [{ id: "15", name: "Reader Two" }] },
        { title: "The Catalans", seconds: 900, readers: [{ id: "14", name: "Reader One" }] },
      ],
      archive: "count_monte_cristo_0711_librivox",
    });
  });

  it("reads the marks after a title, a cast and years before the common era", () => {
    const drama = book("dramatic.json");
    assert.equal(drama.title, "Die Orestie");
    assert.equal(drama.version, 2);
    assert.equal(drama.dramatic, true);
    assert.equal(drama.gutenberg, "8604");
    assert.equal(drama.textYear, undefined);
    assert.deepEqual(drama.authors, [
      { id: "12", name: "Aeschylus", born: "c. 525 BCE", died: "c. 456 BCE" },
    ]);
    assert.equal(drama.translators[0]?.name, "Karl Gustav Vollmoeller");
    // A reader listed twice is kept once, and one with no number not at all.
    assert.deepEqual(
      drama.sections[0]?.readers.map((r) => r.id),
      ["14", "77"],
    );
  });

  it("reads both marks written as one", () => {
    const page = seed("librivox_page", "chapters.json");
    for (const mark of ["version 3 Dramatic Reading", "Version 3, dramatic reading"]) {
      const [read] =
        parseLibrivoxPage(page.replace("Count of Monte Cristo", `Emma (${mark})`))?.books ?? [];
      assert.deepEqual([read?.title, read?.version, read?.dramatic], ["Emma", 3, true], mark);
    }
  });

  it("leaves out stand-in authors and unfinished books", () => {
    const page = parseLibrivoxPage(seed("librivox_page", "collection-and-unfinished.json"));
    assert.equal(page?.skipped, 1);
    assert.equal(page?.books.length, 1);
    assert.deepEqual(page?.books[0]?.authors, []);
    assert.equal(page?.books[0]?.gutenberg, undefined);
    assert.equal(parseLibrivoxPage("{"), undefined);
    assert.equal(parseLibrivoxPage('{"error":"no"}'), undefined);
  });

  it("reads Gutenberg numbers from every form of its addresses, and no others", () => {
    for (const url of [
      "https://www.gutenberg.org/etext/1184",
      "http://gutenberg.org/ebooks/1184/",
      "https://www.gutenberg.org/ebooks/1184.html.images",
      "https://www.gutenberg.org/files/1184/1184-h/1184-h.htm",
      "https://www.gutenberg.org/ebook/1184",
      "https://www.gutenberg.org/cache/epub/1184/pg1184-images.html",
      "https://www.gutenberg.org/cache/epub/1184/pg1184.txt ",
    ])
      assert.equal(gutenbergNumber(url), "1184", url);
    for (const url of [
      "https://www.gutenberg.org/ebooks/author/492",
      "https://gutenberg.net.au/ebooks/1184",
      "https://example.org/gutenberg.org/etext/1184",
      "https://www.gutenberg.org/ebooks/1184x",
      "https://www.gutenberg.org/cache/1184/pg1184.txt",
      "https://example.org/cache/epub/1184/pg1184.txt",
    ])
      assert.equal(gutenbergNumber(url), undefined, url);
  });

  it("restores an article only when the address shows one was dropped", () => {
    const at = (slug: string): string => `https://librivox.org/${slug}/`;
    assert.equal(restoreArticle("Odyssey", at("the-odyssey-by-homer")), "The Odyssey");
    assert.equal(restoreArticle("Odyssey", at("odyssey-by-homer")), "Odyssey");
    assert.equal(restoreArticle("A la carte", at("a-la-carte")), "A la carte");
    assert.equal(restoreArticle("Poems", at("the-odyssey")), "Poems");
    assert.equal(restoreArticle("Odyssey", "https://example.org/the-odyssey/"), "Odyssey");
  });

  it("names pages so they sort in order", () => {
    assert.equal(pageFileName(500), "page-000500.json.gz");
    assert.ok(librivoxPageUrl(500).endsWith("limit=500&offset=500"));
  });
});

describe("LibriVox records", () => {
  it("compares titles without their subtitles", () => {
    assert.equal(workTitleKey("Emma: A Novel"), workTitleKey("Emma"));
    assert.equal(workTitleKey("Walden, or Life in the Woods"), workTitleKey("Walden"));
    assert.notEqual(workTitleKey("Essays, Volume 1"), workTitleKey("Essays, Volume 2"));
    assert.equal(workTitleKey("!!"), undefined);
  });

  it("joins a work only on an identifier whose title agrees", () => {
    const joins = (over: LibrivoxJoins): LibrivoxJoins => over;
    const title = "The Count of Monte Cristo";
    // The number leads to one work under this title and to an anthology.
    const tied = joins({
      evidence: (scheme) =>
        scheme === "gutenberg"
          ? [
              { work: id(1), title: "Count of Monte Cristo: a romance" },
              { work: id(2), title: "Works of Dumas" },
            ]
          : [{ work: id(1), title }],
      worksTitled: () => [id(9)],
    });
    assert.deepEqual(matchWork(monte, ["a"], tied), { work: id(1), maybe: [] });
    // Two works under the title: neither is chosen.
    const torn = joins({
      evidence: (scheme) =>
        scheme === "gutenberg"
          ? [
              { work: id(3), title },
              { work: id(1), title },
            ]
          : [],
    });
    assert.deepEqual(matchWork(monte, ["a"], torn), { maybe: [id(1), id(3)] });
    // Only the authors and title agree: flagged, never joined.
    const alike = joins({
      evidence: () => [{ work: id(2), title: "Works of Dumas" }],
      worksTitled: (author) => (author === "a" ? [id(5), id(4), id(5)] : []),
    });
    assert.deepEqual(matchWork(monte, ["a"], alike), { maybe: [id(4), id(5)] });
    assert.deepEqual(matchWork(monte, [], alike), { maybe: [] });
    // Too many look-alikes say nothing.
    const many = joins({ worksTitled: () => [1, 2, 3, 4, 5].map(id) });
    assert.deepEqual(matchWork(monte, ["a"], many), { maybe: [] });
    assert.deepEqual(matchWork(monte, ["a"], {}), { maybe: [] });
  });

  it("orders narrators by how long they read", () => {
    assert.deepEqual(
      narratorsOf(monte).map((n) => n.name),
      ["Reader One", "Reader Two"],
    );
  });

  it("times chapters, unless the sections do not add up to the recording", () => {
    assert.deepEqual(chaptersOf(monte), {
      chapters: [
        [0, "Marseilles\u2013The Arrival"],
        [1200, "Father and Son"],
        [2700, "The Catalans"],
      ],
      seconds: 3600,
    });
    assert.ok(chaptersOf({ ...monte, seconds: 3660 }) !== undefined);
    assert.equal(chaptersOf({ ...monte, seconds: 4000 }), undefined);
    assert.equal(chaptersOf({ ...monte, sections: [] }), undefined);
    // A section with no length leaves every later start unknown.
    assert.equal(chaptersOf(book("collection-and-unfinished.json")), undefined);
  });

  it("reads a recording back as an edition of its work", async () => {
    const work = id(1);
    const entries = await librivoxEntries(monte, {
      evidence: () => [{ work, title: "The Count of Monte Cristo" }],
      personOf: (role, number) => (role === "author" && number === "431" ? "OL27021A" : undefined),
    });
    const answers = new Map(recordAnswers(entries).map((a) => [a.id, a]));
    const edition = formatId(await librivoxEditionId("47"));
    const reader = formatId(await librivoxPersonId("reader", "14"));
    const workId = formatId({ kind: "work", bytes: work });
    // The author is Open Library's, so LibriVox adds no record of them.
    assert.equal(answers.size, 4);
    assert.deepEqual(answers.get(workId), {
      id: workId,
      type: "work",
      editions: [edition],
      audio: [{ id: edition, identifiers: [["librivox", "47"]] }],
    });
    assert.deepEqual(answers.get(reader)?.data, { name: "Reader One", alternateNames: [] });
    assert.equal(answers.get(reader)?.source, "librivox");
    const got = answers.get(edition);
    assert.equal(got?.source, "librivox");
    assert.equal(got?.chapters?.chapters.length, 3);
    const data = got?.data as EditionData;
    assert.equal(data.work, workId);
    assert.equal(data.maybeWorks, undefined);
    assert.deepEqual(data.authors, [formatId(await openLibraryPersonId("OL27021A"))]);
    assert.deepEqual(data.languages, ["eng"]);
    assert.deepEqual(data.identifiers, [["librivox", "47"]]);
    assert.deepEqual(data.readFrom, ["gutenberg", "1184"]);
    assert.equal(data.recording?.archive, "count_monte_cristo_0711_librivox");
    assert.equal(data.recording?.narrators[0]?.id, reader);
    assert.deepEqual(got?.resolved?.seconds, { value: 3600, source: "librivox" });
    assert.deepEqual(got?.resolved?.media, { value: "audio", source: "librivox" });
    assert.deepEqual(
      got?.resolved?.narrators?.map((n) => n.value),
      ["Reader One", "Reader Two"],
    );
    assert.equal(got?.resolved?.published, undefined, "the text's year is not the recording's");
    // The work's link carries the recording's own number.
    const link = entries.find((e) => e.kind === RECORD_KINDS.librivoxEditionOf);
    assert.equal(link?.name, '{"audio":[["librivox","47"]]}');
  });

  it("flags look-alikes on both sides, and keeps authors and readers apart", async () => {
    const drama = book("dramatic.json");
    const entries = await librivoxEntries(drama, { worksTitled: () => [id(4)] });
    const edition = formatId(await librivoxEditionId(drama.id));
    const answers = new Map(recordAnswers(entries).map((a) => [a.id, a]));
    const workId = formatId({ kind: "work", bytes: id(4) });
    assert.deepEqual(answers.get(workId), { id: workId, type: "work", maybeEditions: [edition] });
    const data = answers.get(edition)?.data as EditionData;
    assert.equal(data.work, undefined);
    assert.deepEqual(data.maybeWorks, [workId]);
    assert.equal(data.recording?.version, 2);
    assert.equal(data.recording?.dramatic, true);
    const author = formatId(await librivoxPersonId("author", "12"));
    assert.deepEqual(data.authors, [author]);
    const person = answers.get(author)?.data as PersonData | undefined;
    assert.equal(person?.born, "c. 525 BCE");
    assert.notEqual(author, formatId(await librivoxPersonId("reader", "12")));
    // The same recording read again gives the same entries.
    assert.deepEqual(await librivoxEntries(drama, { worksTitled: () => [id(4)] }), entries);
  });

  it("drops malformed chapters when it reads them back", async () => {
    const cid = (await librivoxEditionId("47")).bytes;
    const read = (chapters: unknown): unknown =>
      recordAnswers([
        {
          key: recordKey(cid),
          name: JSON.stringify(chapters),
          kind: RECORD_KINDS.librivoxChapters,
          cid,
        },
      ])[0]?.chapters;
    const good = {
      chapters: [
        [0, "One"],
        [5, ""],
      ],
      seconds: 9,
    };
    assert.deepEqual(read(good), good);
    for (const bad of [
      { ...good, seconds: 4 },
      { ...good, seconds: "9" },
      {
        ...good,
        chapters: [
          [5, "a"],
          [0, "b"],
        ],
      },
      { ...good, chapters: [["0", "a"]] },
      { ...good, chapters: [null] },
      { chapters: {}, seconds: 9 },
    ])
      assert.equal(read(bad), undefined, JSON.stringify(bad));
  });

  it("names its files as its manifest accepts them", () => {
    const path = librivoxFilePath("lv-1", 1002);
    assert.equal(path, "librivox/lv-1/001-002.parquet");
    const manifest = {
      version: 1,
      generation: "lv-1",
      records: [{ path, first: "00", size: 9 }],
    };
    assert.deepEqual(parseLibrivoxManifest(manifest), {
      generation: "lv-1",
      records: manifest.records,
    });
    assert.equal(parseLibrivoxManifest({ ...manifest, generation: "lv-2" }), undefined);
    assert.equal(parseLibrivoxManifest(null), undefined);
  });
});
