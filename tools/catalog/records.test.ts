// Catalog records: payload caps, kind codes and how entries become answers.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { formatId } from "./ids.ts";
import { MAX_ENTRY_TEXT } from "./name-runs.ts";
import type { AuthorRecord, EditionRecord, WorkRecord } from "./ol-dump.ts";
import {
  capLinks,
  descriptionJson,
  editionData,
  isRecordKind,
  LINK_NAME,
  personData,
  RECORD_IDENTIFIERS,
  RECORD_ITEMS,
  RECORD_KINDS,
  RECORD_BYTES,
  RECORD_LINKS,
  RECORD_TEXT,
  recordAnswers,
  recordJson,
  recordKey,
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
    for (const code of [0, 8, 1.5, ...Object.values(NAME_KINDS)])
      assert.equal(isRecordKind(code), false, String(code));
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
});
