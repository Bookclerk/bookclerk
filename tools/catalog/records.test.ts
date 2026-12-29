// Catalog records: payload caps, kind codes and how entries become answers.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { formatId } from "./ids.ts";
import { MAX_ENTRY_TEXT, type NameEntry } from "./name-runs.ts";
import type { AuthorRecord, EditionRecord, WorkRecord } from "./ol-dump.ts";
import {
  capLinks,
  descriptionJson,
  editionData,
  type EditionData,
  type EditionMediaData,
  isRecordKind,
  AUDIO_EDITIONS,
  audioEditionJson,
  LINK_NAME,
  personData,
  RECORD_IDENTIFIERS,
  RECORD_ITEMS,
  RECORD_KIND_OF,
  RECORD_KINDS,
  RECORD_SOURCES,
  RECORD_BYTES,
  RECORD_LINKS,
  RECORD_TEXT,
  recordAnswers,
  recordJson,
  recordKey,
  resolveRecord,
  workData,
  workSameKey,
} from "./records.ts";
import { NAME_KINDS } from "./names.ts";

/** A text as long as the dump parser allows, ending in a surrogate pair. */
const LONG = "x".repeat(RECORD_TEXT - 1) + "😀" + "y".repeat(1500);

describe("records", () => {
  it("caps every text and list, so an edition stays far under an entry's limit", () => {
    const edition: EditionRecord = {
      type: "edition",
      olid: "OL1M",
      revision: 1,
      title: LONG,
      subtitle: LONG,
      publishers: new Array<string>(64).fill(LONG),
      publishDate: LONG,
      physicalFormat: "Audio CD",
      media: "audio",
      pages: 320,
      works: ["OL1W"],
      authors: [],
      series: new Array<string>(64).fill(LONG),
      languages: new Array<string>(64).fill("eng"),
      covers: new Array<number>(64).fill(7),
      identifiers: new Array(64).fill({ scheme: "isbn", value: "9780306406157" }),
    };
    const work = { kind: "work" as const, bytes: new Uint8Array(16).fill(2) };
    const authors = Array.from({ length: 40 }, () => ({
      kind: "person" as const,
      bytes: new Uint8Array(16).fill(3),
    }));
    const data = editionData(edition, work, authors);
    assert.equal(data.title.length, RECORD_TEXT - 1, "never splits a surrogate pair");
    assert.equal(data.publishers.length, RECORD_ITEMS);
    assert.equal(data.series.length, RECORD_ITEMS);
    assert.equal(data.covers.length, RECORD_ITEMS);
    assert.equal(data.authors.length, RECORD_ITEMS);
    assert.equal(data.identifiers.length, RECORD_IDENTIFIERS);
    assert.equal(data.work, formatId(work));
    assert.equal(data.media, "audio");
    const bytes = new TextEncoder().encode(JSON.stringify(data)).length;
    assert.ok(bytes < MAX_ENTRY_TEXT / 2, `${bytes} bytes`);
    const { subtitle: _s, publishDate: _d, ...rest } = edition;
    const bare = editionData(rest, undefined, []);
    assert.equal("work" in bare || "subtitle" in bare || "published" in bare, false);
  });

  it("builds work and person records", () => {
    const work: WorkRecord = {
      type: "work",
      olid: "OL1W",
      revision: 1,
      title: "The Hobbit",
      authors: ["OL1A"],
      subjects: ["Fantasy"],
    };
    const person = { kind: "person" as const, bytes: new Uint8Array(16).fill(3) };
    assert.deepEqual(workData(work, [person]), {
      title: "The Hobbit",
      authors: [formatId(person)],
      subjects: ["Fantasy"],
    });
    const author: AuthorRecord = {
      type: "author",
      olid: "OL1A",
      revision: 1,
      name: "J. R. R. Tolkien",
      alternateNames: ["Tolkien, J. R. R."],
    };
    assert.deepEqual(personData(author), {
      name: "J. R. R. Tolkien",
      alternateNames: ["Tolkien, J. R. R."],
    });
  });

  it("keys records by id hex and tells record kinds from name kinds", () => {
    assert.equal(recordKey(Uint8Array.of(0, 15, 255)), "000fff");
    for (const code of Object.values(RECORD_KINDS)) assert.ok(isRecordKind(code));
    for (const code of [
      0,
      16,
      24,
      26,
      27,
      28,
      29,
      41,
      1.5,
      ...Object.values(NAME_KINDS).flatMap((c) => [c, c + 1]),
    ])
      assert.equal(isRecordKind(code), false, String(code));
  });

  it("names one source for every kind of entry", () => {
    for (const code of Object.values(RECORD_KINDS)) {
      assert.ok(RECORD_SOURCES[code] !== undefined, String(code));
      assert.ok(RECORD_KIND_OF[code] !== undefined, String(code));
    }
  });

  it("lists LibriVox's recordings after a work's other audio editions", () => {
    const key = "01".repeat(16);
    const entry = (kind: number, n: number, id: [string, string]) => ({
      key,
      kind,
      name: JSON.stringify({ audio: [id] }),
      cid: new Uint8Array(16).fill(n),
    });
    const shop = entry(RECORD_KINDS.audioEdition, 9, ["asin", "B00ABC1234"]);
    const volunteer = entry(RECORD_KINDS.librivoxEditionOf, 4, ["librivox", "47"]);
    const answer = (entries: Parameters<typeof recordAnswers>[0]) => recordAnswers(entries)[0];
    const id = (n: number): string =>
      formatId({ kind: "edition", bytes: new Uint8Array(16).fill(n) });
    for (const entries of [
      [shop, volunteer],
      [volunteer, shop],
    ]) {
      assert.deepEqual(answer(entries)?.audio, [
        { id: id(9), identifiers: [["asin", "B00ABC1234"]] },
        { id: id(4), identifiers: [["librivox", "47"]] },
      ]);
      assert.deepEqual(answer(entries)?.editions, [id(4)]);
    }
    // A full list keeps the shops' editions.
    const many = Array.from({ length: AUDIO_EDITIONS }, (_, n) =>
      entry(RECORD_KINDS.audioEdition, 100 + n, ["asin", `B00ABC12${n + 10}`]),
    );
    const full = answer([volunteer, ...many])?.audio ?? [];
    assert.equal(full.length, AUDIO_EDITIONS);
    assert.ok(full.every((e) => e.id !== id(4)));
  });

  it("joins every source's entries on a record and folds them, in any order", () => {
    const work = new Uint8Array(16).fill(1);
    const series = new Uint8Array(16).fill(3);
    const key = recordKey(work);
    const facts = {
      qid: "Q1",
      authors: [],
      series: [
        { qid: "Q9", label: "Saga", ordinal: "2", id: formatId({ kind: "series", bytes: series }) },
      ],
      genres: [{ qid: "Q2", label: "Fantasy" }, { qid: "Q3" }],
      awards: [],
      published: "1954-07-29",
      format: "audio",
      pages: 400,
    };
    const plot = {
      text: "What happens. ".repeat(20).trim(),
      article: "W",
      revision: "7",
      licence: "CC-BY-SA-4.0",
    };
    const entries = [
      {
        key,
        name: '{"title":"W","subjects":["fantasy","Epic"]}',
        kind: RECORD_KINDS.work,
        cid: work,
      },
      { key, name: JSON.stringify(facts), kind: RECORD_KINDS.workFacts, cid: work },
      { key, name: JSON.stringify(plot), kind: RECORD_KINDS.workPlot, cid: work },
      { key, name: '{"text":"x"}', kind: RECORD_KINDS.workPlot, cid: work },
      { key, name: '{"label":"no id"}', kind: RECORD_KINDS.workFacts, cid: work },
      {
        key: recordKey(series),
        name: '{"name":"Saga","qid":"Q9"}',
        kind: RECORD_KINDS.series,
        cid: series,
      },
      { key: recordKey(series), name: LINK_NAME, kind: RECORD_KINDS.seriesWork, cid: work },
    ];
    const want = [
      {
        id: formatId({ kind: "work", bytes: work }),
        type: "work",
        data: { title: "W", subjects: ["fantasy", "Epic"] },
        wikidata: facts,
        plot,
        resolved: {
          genres: [
            { value: "Fantasy", source: "wikidata" },
            { value: "Epic", source: "openlibrary" },
          ],
          series: [
            {
              value: { id: formatId({ kind: "series", bytes: series }), name: "Saga", place: "2" },
              source: "wikidata",
            },
          ],
          published: { value: "1954-07-29", source: "wikidata" },
        },
      },
      {
        id: formatId({ kind: "series", bytes: series }),
        type: "series",
        data: { name: "Saga", qid: "Q9" },
        works: [formatId({ kind: "work", bytes: work })],
      },
    ];
    assert.deepEqual(recordAnswers(entries), want);
    assert.deepEqual(
      recordAnswers(
        [...entries].reverse().filter((e) => e.name.length > 20 || e.name === LINK_NAME),
      ),
      want,
    );
  });

  it("prefers a work's own plot to one carried from an edition, in any order", () => {
    const work = new Uint8Array(16).fill(4);
    const key = recordKey(work);
    const text = "A long enough plot summary to be kept by the parser. ".repeat(5).trim();
    const own = { text, article: "Work", revision: "9", licence: "CC-BY-SA-4.0" };
    const other = { ...own, article: "Another work article" };
    const carried = { ...own, article: "An edition", via: "edition" };
    const entry = (plot: object) => ({
      key,
      name: JSON.stringify(plot),
      kind: RECORD_KINDS.workPlot,
      cid: work,
    });
    for (const order of [
      [carried, own],
      [own, carried],
    ])
      assert.deepEqual(recordAnswers(order.map(entry))[0]?.plot, own);
    // With no plot of its own, the carried one stands in, without its mark.
    const { via: _via, ...plain } = carried;
    assert.deepEqual(recordAnswers([entry(carried)])[0]?.plot, plain);
    // Two plots of the same standing: the first by article title, either way round.
    for (const order of [
      [own, other],
      [other, own],
    ])
      assert.deepEqual(recordAnswers(order.map(entry))[0]?.plot, other);
  });

  it("resolves an edition from Open Library where Wikidata says nothing", () => {
    const data = {
      title: "E",
      inSeries: [{ name: "Saga", position: "3" }],
      published: "1999",
      media: "print",
      pages: 320,
    } as unknown as EditionData;
    assert.deepEqual(resolveRecord({ type: "edition", data }), {
      series: [{ value: { name: "Saga", place: "3" }, source: "openlibrary" }],
      published: { value: "1999", source: "openlibrary" },
      media: { value: "print", source: "openlibrary" },
      pages: { value: 320, source: "openlibrary" },
    });
    // Wikidata's format wins for an edition; Open Library's page count stays.
    const wikidata = {
      qid: "Q1",
      authors: [],
      series: [],
      genres: [],
      awards: [],
      format: "ebook",
      pages: 1,
    } as const;
    assert.deepEqual(resolveRecord({ type: "edition", data, wikidata })?.media, {
      value: "ebook",
      source: "wikidata",
    });
    assert.deepEqual(resolveRecord({ type: "edition", data, wikidata })?.pages, {
      value: 320,
      source: "openlibrary",
    });
    assert.equal(resolveRecord({ type: "person", data: { name: "P" } as never }), undefined);
    assert.equal(resolveRecord({ type: "work" }), undefined);
  });

  it("folds links into their works and drops what it cannot read", () => {
    const work = new Uint8Array(16).fill(1);
    const edition = new Uint8Array(16).fill(2);
    const answers = recordAnswers([
      { key: recordKey(work), name: LINK_NAME, kind: RECORD_KINDS.editionOf, cid: edition },
      { key: recordKey(work), name: '{"title":"W"}', kind: RECORD_KINDS.work, cid: work },
      { key: recordKey(edition), name: "[1]", kind: RECORD_KINDS.edition, cid: edition },
      { key: recordKey(edition), name: "{", kind: RECORD_KINDS.edition, cid: edition },
      { key: recordKey(edition), name: "{}", kind: NAME_KINDS.title, cid: edition },
    ]);
    assert.deepEqual(answers, [
      {
        id: formatId({ kind: "work", bytes: work }),
        type: "work",
        data: { title: "W" },
        editions: [formatId({ kind: "edition", bytes: edition })],
      },
    ]);
  });

  it("holds a record's JSON under RECORD_BYTES however its text escapes", () => {
    // A digit then NULs: each NUL escapes to six bytes of JSON.
    const nul = "1" + "\u0000".repeat(RECORD_TEXT - 1);
    const wide = "語".repeat(RECORD_TEXT);
    const edition: EditionRecord = {
      type: "edition",
      olid: "OL1M",
      revision: 1,
      title: wide,
      publishers: new Array<string>(16).fill(nul),
      works: [],
      authors: [],
      series: new Array<string>(16).fill(nul),
      languages: new Array<string>(16).fill(wide),
      covers: [],
      identifiers: new Array(32).fill({ scheme: "isbn", value: wide }),
    };
    const data = editionData(edition, undefined, []);
    assert.ok(new TextEncoder().encode(JSON.stringify(data)).length > MAX_ENTRY_TEXT);
    const json = recordJson(data);
    assert.ok(json !== undefined);
    assert.ok(new TextEncoder().encode(json).length <= RECORD_BYTES);
    const kept = JSON.parse(json) as { title: string; publishers: string[] };
    assert.equal(kept.title, wide, "only lists shrink");
    assert.ok(kept.publishers.length < 16);
    // A recording keeps its length and the text it was read from, with fewer narrators.
    const recorded = recordJson({
      ...data,
      readFrom: ["gutenberg", "1184"],
      recording: {
        seconds: 60,
        narrators: Array.from({ length: 64 }, () => ({ id: "P", name: "n".repeat(500) })),
      },
    });
    assert.ok(recorded !== undefined && new TextEncoder().encode(recorded).length <= RECORD_BYTES);
    const read = JSON.parse(recorded) as Required<EditionData>;
    assert.deepEqual(read.readFrom, ["gutenberg", "1184"]);
    assert.equal(read.recording.seconds, 60);
    assert.ok(read.recording.narrators.length > 0 && read.recording.narrators.length < 64);
    // A record that fits passes unchanged.
    const small = personData({
      type: "author",
      olid: "OL1A",
      revision: 1,
      name: "A",
      alternateNames: [],
    });
    assert.equal(recordJson(small), JSON.stringify(small));
    // Text alone past the budget cannot be shortened.
    assert.equal(recordJson({ name: "語".repeat(RECORD_BYTES), alternateNames: [] }), undefined);
  });

  it("sorts a work's record before its links and keeps RECORD_LINKS of them", async () => {
    assert.ok(LINK_NAME > "{", "links sort after any JSON object");
    const work = recordKey(new Uint8Array(16).fill(1));
    const other = recordKey(new Uint8Array(16).fill(2));
    const link = (key: string) => ({ key, kind: RECORD_KINDS.editionOf });
    async function* stream() {
      yield { key: work, kind: RECORD_KINDS.work };
      for (let i = 0; i < RECORD_LINKS + 5; i++) yield link(work);
      for (let i = 0; i < 3; i++) yield link(other);
      yield { key: other, kind: RECORD_KINDS.edition };
    }
    const kept: { key: string; kind: number }[] = [];
    for await (const e of capLinks(stream())) kept.push(e);
    const count = (key: string) =>
      kept.filter((e) => e.key === key && e.kind === RECORD_KINDS.editionOf).length;
    assert.equal(count(work), RECORD_LINKS);
    assert.equal(count(other), 3);
    assert.equal(kept[0]?.kind, RECORD_KINDS.work);
    assert.equal(kept.at(-1)?.kind, RECORD_KINDS.edition);
  });

  it("keeps the first audio editions of a work apart from its links", async () => {
    const work = recordKey(new Uint8Array(16).fill(1));
    async function* stream() {
      for (let i = 0; i < AUDIO_EDITIONS + 3; i++)
        yield { key: work, kind: RECORD_KINDS.audioEdition };
      yield { key: work, kind: RECORD_KINDS.editionOf };
    }
    const kept: number[] = [];
    for await (const e of capLinks(stream(), 1)) kept.push(e.kind);
    assert.deepEqual(kept, [
      ...Array.from({ length: AUDIO_EDITIONS }, () => RECORD_KINDS.audioEdition),
      RECORD_KINDS.editionOf,
    ]);
  });

  it("lists a work's audio editions with their identifiers", () => {
    const [work, audio, print] = [7, 8, 9].map((n) => new Uint8Array(16).fill(n));
    assert.ok(work !== undefined && audio !== undefined && print !== undefined);
    const edition = (media: "audio" | "print") =>
      editionData(
        {
          type: "edition",
          olid: "OL1M",
          revision: 1,
          title: "Dune",
          publishers: [],
          media,
          works: [],
          authors: [],
          series: [],
          languages: [],
          covers: [],
          identifiers: [{ scheme: "isbn", value: "9781427201430" }],
        },
        undefined,
        [],
      );
    assert.equal(audioEditionJson(edition("print")), undefined);
    const name = audioEditionJson(edition("audio"));
    assert.ok(name !== undefined && name < LINK_NAME);
    const key = recordKey(work);
    const kind = RECORD_KINDS.audioEdition;
    assert.deepEqual(
      recordAnswers([
        { key, name, kind, cid: audio },
        // Not what the import writes: passed over.
        { key, name: '{"audio":1}', kind, cid: print },
        { key, name: "~", kind, cid: print },
      ]),
      [
        {
          id: formatId({ kind: "work", bytes: work }),
          type: "work",
          audio: [
            {
              id: formatId({ kind: "edition", bytes: audio }),
              identifiers: [["isbn", "9781427201430"]],
            },
          ],
        },
      ],
    );
  });

  it("joins what libraries state under two identifiers of one edition, in any order", () => {
    const key = recordKey(new Uint8Array(16).fill(7));
    const says = (data: object) => ({
      key,
      name: JSON.stringify(data),
      kind: RECORD_KINDS.contributedEdition,
      cid: new Uint8Array(16).fill(7),
    });
    const entries = [
      says({
        facts: { title: "The Hobbit", language: "nb", minutes: 683 },
        identifiers: [["asin", "B0036I54I6"]],
        sources: ["bookclerk/a"],
      }),
      says({
        facts: { title: "The hobbit", publisher: "Recorded Books" },
        identifiers: [
          ["asin", "B0036I54I6"],
          ["isbn", "9780261102217"],
        ],
        sources: ["bookclerk/b", "bookclerk/a"],
      }),
      // Not what the fold writes: passed over.
      says({ facts: {}, identifiers: [] }),
      says({ facts: { title: "x" } }),
    ];
    const [joined] = recordAnswers(entries);
    assert.deepEqual(joined?.contributed, {
      facts: {
        title: "The Hobbit",
        publisher: "Recorded Books",
        language: "nb",
        minutes: 683,
      },
      identifiers: [
        ["asin", "B0036I54I6"],
        ["isbn", "9780261102217"],
      ],
      sources: ["bookclerk/a", "bookclerk/b"],
    });
    assert.deepEqual(recordAnswers(entries.reverse()), [joined]);
    // No other source has the edition, so what they state is its record.
    assert.equal(joined?.source, "contributed");
    const data = joined?.data;
    assert.ok(data !== undefined && "languages" in data);
    assert.deepEqual(data.languages, ["nor"]);
  });

  it("lists the editions libraries call audio, whatever the imports say", () => {
    const [work, edition] = [new Uint8Array(16).fill(7), new Uint8Array(16).fill(8)];
    const says = (kind: NameEntry["kind"], data: object): NameEntry => ({
      key: recordKey(work),
      kind,
      name: JSON.stringify(data),
      cid: edition,
    });
    const identifiers = [["asin", "B0036I54I6"]];
    const sold = says(RECORD_KINDS.contributedEditionOf, { identifiers, media: "audio" });
    const printed = says(RECORD_KINDS.workEditionMedia, { identifiers, media: "print" });
    const id = formatId({ kind: "edition", bytes: edition });
    assert.deepEqual(recordAnswers([sold])[0]?.audio, [{ id, identifiers }]);
    for (const entries of [
      [sold, printed],
      [printed, sold],
    ])
      assert.deepEqual(recordAnswers(entries)[0]?.audio, [{ id, identifiers }]);
    // And one they call print is not listed, though an import calls it audio.
    const listed = says(RECORD_KINDS.audioEdition, { audio: identifiers });
    const recorded = says(RECORD_KINDS.workEditionMedia, { audio: identifiers, media: "audio" });
    const print = says(RECORD_KINDS.contributedEditionOf, { identifiers, media: "print" });
    const silent = says(RECORD_KINDS.contributedEditionOf, { identifiers });
    assert.equal(recordAnswers([listed, recorded, print])[0]?.audio, undefined);
    assert.equal(recordAnswers([listed, recorded, silent])[0]?.audio?.length, 1);
    assert.equal(recordAnswers([silent, printed])[0]?.audio, undefined);
    for (const entries of [
      [print, sold],
      [sold, print],
    ])
      assert.equal(recordAnswers(entries)[0]?.audio?.length, 1);
  });

  it("lets Wikidata's carrier correct a work's audio editions, in any order", () => {
    const work = new Uint8Array(16).fill(7);
    const key = recordKey(work);
    const cid = (n: number) => new Uint8Array(16).fill(n);
    const id = (n: number) => formatId({ kind: "edition", bytes: cid(n) });
    const says = (n: number, data: EditionMediaData | object) => ({
      key,
      name: JSON.stringify(data),
      kind: RECORD_KINDS.workEditionMedia,
      cid: cid(n),
    });
    const listed = (n: number) => ({
      key,
      name: JSON.stringify({ audio: [["isbn", String(n)]] }),
      kind: RECORD_KINDS.audioEdition,
      cid: cid(n),
    });
    const entries = [
      listed(1),
      listed(2),
      listed(3),
      // An ebook after all; still audio; a recording only Wikidata knows;
      // a print edition nobody listed; two items that disagree; no carrier.
      says(1, { media: "ebook" }),
      says(2, { audio: [["isbn", "x"]], media: "audio" }),
      says(4, { audio: [["isbn", "4"]], media: "audio" }),
      says(5, { media: "print" }),
      says(6, { media: "print" }),
      says(6, { audio: [["isbn", "6"]], media: "audio" }),
      says(3, { media: 1 }),
    ];
    for (const order of [entries, [...entries].reverse()]) {
      const audio = recordAnswers(order)[0]?.audio ?? [];
      assert.deepEqual(
        audio.map((a) => [a.id, a.identifiers[0]?.[1]]).sort(),
        [
          [id(2), "2"],
          [id(3), "3"],
          [id(4), "4"],
          [id(6), "6"],
        ].sort(),
      );
    }
    assert.equal(recordAnswers([listed(1), says(1, { media: "ebook" })])[0]?.audio, undefined);
  });

  it("caps Wikidata's carriers under a work, audio ones first", async () => {
    const key = recordKey(new Uint8Array(16).fill(1));
    const kind = RECORD_KINDS.workEditionMedia;
    async function* stream() {
      for (let i = 0; i < 4; i++) yield { key, kind };
    }
    const kept: number[] = [];
    for await (const e of capLinks(stream(), 3)) kept.push(e.kind);
    assert.equal(kept.length, 3);
    const audio: EditionMediaData = { audio: [["isbn", "1"]], media: "audio" };
    assert.ok(JSON.stringify(audio) < JSON.stringify({ media: "ebook" }));
  });

  it("splits an edition's series statements", () => {
    const edition: EditionRecord = {
      type: "edition",
      olid: "OL1M",
      revision: 1,
      title: "Empire of silence",
      publishers: [],
      works: [],
      authors: [],
      series: ["Sun eater -- Book one", "1981", "The Sun Eater"],
      languages: [],
      covers: [],
      identifiers: [],
    };
    assert.deepEqual(editionData(edition, undefined, []).inSeries, [
      { name: "Sun eater", position: "1" },
      { name: "The Sun Eater" },
    ]);
  });

  it("keeps descriptions, look-alike links and links on the answer for their key", () => {
    const work = new Uint8Array(16).fill(1);
    const copy = new Uint8Array(16).fill(3);
    const edition = new Uint8Array(16).fill(2);
    const text = descriptionJson("It was not his war.");
    assert.equal(text, '{"text":"It was not his war.","source":"openlibrary"}');
    assert.equal(descriptionJson("語".repeat(RECORD_BYTES)), undefined);
    const answers = recordAnswers([
      { key: recordKey(work), name: text!, kind: RECORD_KINDS.workDescription, cid: work },
      { key: recordKey(work), name: '{"title":"W"}', kind: RECORD_KINDS.work, cid: work },
      { key: recordKey(work), name: LINK_NAME, kind: RECORD_KINDS.maybeSame, cid: copy },
      { key: recordKey(edition), name: text!, kind: RECORD_KINDS.editionDescription, cid: edition },
      {
        key: recordKey(edition),
        name: '{"source":"elsewhere","text":"x"}',
        kind: RECORD_KINDS.editionDescription,
        cid: edition,
      },
      { key: recordKey(copy), name: LINK_NAME, kind: RECORD_KINDS.maybeSame, cid: work },
    ]);
    const description = { text: "It was not his war.", source: "openlibrary" };
    assert.deepEqual(answers, [
      {
        id: formatId({ kind: "work", bytes: work }),
        type: "work",
        data: { title: "W" },
        description,
        maybeSame: [formatId({ kind: "work", bytes: copy })],
      },
      { id: formatId({ kind: "edition", bytes: edition }), type: "edition", description },
      {
        id: formatId({ kind: "work", bytes: copy }),
        type: "work",
        maybeSame: [formatId({ kind: "work", bytes: work })],
      },
    ]);
  });

  it("keys works for duplicates by authors and normalized title", () => {
    const work = (title: string, authors: string[]): WorkRecord => ({
      type: "work",
      olid: "OL1W",
      revision: 1,
      title,
      authors,
      subjects: [],
    });
    assert.equal(
      workSameKey(work("Empire of silence", ["OL2A", "OL1A"])),
      workSameKey(work("Empire of Silence", ["OL1A", "OL2A"])),
    );
    assert.notEqual(workSameKey(work("A", ["OL1A"])), workSameKey(work("A", ["OL2A"])));
    assert.equal(workSameKey(work("A", [])), undefined);
    assert.equal(workSameKey(work("!!", ["OL1A"])), undefined);
    assert.equal(workSameKey(work("A", new Array<string>(9).fill("OL1A"))), undefined);
  });

  it("puts what libraries state before every import, field by field", () => {
    const data: EditionData = {
      title: "Hobbit",
      publishers: ["Old House"],
      published: "1995",
      media: "print",
      authors: [],
      series: ["Old series"],
      inSeries: [{ name: "Old series" }],
      languages: ["eng"],
      covers: [],
      identifiers: [],
      recording: { seconds: 40_990, narrators: [{ name: "Old Reader" }], archive: "x" },
    } as unknown as EditionData;
    const contributed = (facts: object) => ({
      facts: { title: "The Hobbit", ...facts },
      identifiers: [],
      sources: [],
    });
    const resolve = (facts: object) =>
      resolveRecord({
        type: "edition",
        data,
        contributed: contributed(facts) as never,
      });
    const said = (value: unknown) => ({ value, source: "contributed" });
    const full = resolve({
      subtitle: "There and Back Again",
      authors: ["J. R. R. Tolkien"],
      narrators: ["Rob Inglis"],
      publisher: "Recorded Books",
      published: "2012-10-02",
      minutes: 700,
      language: "en",
      media: "audio",
      series: [{ name: "Middle-earth", position: "0.5" }],
    });
    assert.deepEqual(full, {
      series: [said({ name: "Middle-earth", place: "0.5" })],
      published: said("2012-10-02"),
      media: said("audio"),
      seconds: said(42_000),
      narrators: [said("Rob Inglis")],
      authors: [said("J. R. R. Tolkien")],
      title: said("The Hobbit"),
      subtitle: said("There and Back Again"),
      publisher: said("Recorded Books"),
      language: said("en"),
    });
    // What no library states stays the import's, and a length that rounds to
    // the minutes stated keeps its seconds.
    const some = resolve({ minutes: 683, narrators: [], series: [] });
    assert.deepEqual(some?.series, [{ value: { name: "Old series" }, source: "openlibrary" }]);
    assert.deepEqual(some?.published, { value: "1995", source: "openlibrary" });
    assert.deepEqual(some?.media, { value: "print", source: "openlibrary" });
    assert.deepEqual(some?.seconds, { value: 40_990, source: "openlibrary" });
    assert.deepEqual(
      some?.narrators?.map((n) => n.value),
      ["Old Reader"],
    );
  });
});
