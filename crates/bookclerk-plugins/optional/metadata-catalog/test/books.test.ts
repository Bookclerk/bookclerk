/**
 * Unit tests for the answers built from catalog records.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Identifier, MediaKind, MetadataEditionsParams } from "@bookclerk/plugin-sdk/workerd";

import {
  MAX_SEARCH_WORKS,
  worksEach,
  recordBatches,
  asksOf,
  editions,
  foldName,
  lookup,
  passages,
  person,
  search,
} from "../src/books.ts";
import {
  PATHS,
  TITLE_SCHEME,
  catalogId,
  catalogIdHex,
  coverOf,
  indexKey,
  normalizeIsbn,
  normalizeTitle,
  parseRecord,
  parseRows,
  titleKey,
  type IndexedId,
} from "../src/protocol.ts";
import { fixture, lookupParams, service } from "./support/service.ts";

/** The ISBN of the book the fixtures are about. */
const ISBN = "9780593135204";

/** The book's Open Library work id. */
const WORK = "OL105W";

/** Its work's catalog id. */
const WORK_ID = "W14JV21GZ8C7CH9FMVD3RCS3HB9";

/** Its edition's catalog id. */
const EDITION_ID = "E3P8NNBJTAPJSFZJJVJ7TQN33X4";

/** Its author's Open Library id. */
const AUTHOR = "OL205A";

test("lookup by ISBN reads the edition, its work and its authors", async () => {
  const { client, seen } = service();
  const found = await lookup(client, lookupParams([{ scheme: "isbn", value: "0-593-13520-2" }]));
  assert.equal(found.length, 1);
  const [record] = found;
  assert.equal(record?.title, "Project Hail Mary");
  assert.equal(record?.subtitle, "A Novel");
  assert.equal(record?.publisher, "Ballantine Books");
  assert.equal(record?.publishedAt, "May 4, 2021");
  assert.equal(record?.language, "eng");
  assert.equal(record?.mediaKind, "print");
  assert.equal(record?.expressionKind, "text");
  assert.equal(record?.description, "Description 5.");
  assert.equal(record?.coverUrl, "https://covers.openlibrary.org/b/id/11200092-L.jpg");
  assert.deepEqual(record?.identifiers, [
    { scheme: "openLibraryEdition", value: "OL305M" },
    { scheme: "isbn", value: ISBN },
    { scheme: "catalogEdition", value: EDITION_ID },
    { scheme: "catalogWork", value: WORK_ID },
  ]);
  assert.deepEqual(record?.seriesEntries, [{ name: "Hail Mary", position: "1" }]);
  assert.deepEqual(record?.genres, [
    { path: [{ name: "science fiction" }] },
    { path: [{ name: "Astronauts" }] },
  ]);
  assert.equal(record?.credits.length, 1);
  assert.equal(record?.credits[0]?.name, "Andy Weir");
  assert.match(record?.credits[0]?.storeContributorId ?? "", /^P[0-9A-Z]{26}$/);
  assert.deepEqual(
    seen.map((s) => s.path),
    [PATHS.session, PATHS.lookup, PATHS.records, PATHS.records, PATHS.records],
  );
});

test("an edition only stores describe is read with its people, length and abridgement", async () => {
  const [seed] = Object.entries(fixture("editions").records as Record<string, { id: string }[]>)
    .filter(([, records]) => records.some(({ id }) => id === EDITION_ID))
    .map(([prefix]) => prefix);
  assert.ok(seed !== undefined);
  const said = <T>(value: T) => ({ value, source: "contributed" });
  const read = async (resolved: object) => {
    const record = {
      id: EDITION_ID,
      type: "edition",
      source: "contributed",
      data: {
        title: "The Hobbit",
        publishers: ["Recorded Books"],
        media: "audio",
        authors: [],
        series: [],
        languages: ["eng"],
        covers: [],
        identifiers: [["isbn", ISBN]],
      },
      resolved,
    };
    const { client } = service((request) => {
      if (request.path !== PATHS.records || !request.prefixes.includes(seed)) return undefined;
      const { records } = fixture("editions");
      return Response.json({ records: { ...(records as object), [seed]: [record] } });
    });
    return (await lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }])))[0];
  };
  const full = await read({
    authors: [said("J. R. R. Tolkien")],
    narrators: [said("Rob Inglis"), said("Andy Serkis")],
    seconds: said(666 * 60),
    abridged: said(false),
    media: said("audio"),
  });
  assert.deepEqual(
    full?.credits.map(({ name, role }) => [name, role]),
    [
      ["J. R. R. Tolkien", "author"],
      ["Rob Inglis", "narrator"],
      ["Andy Serkis", "narrator"],
    ],
  );
  assert.equal(full?.lengthMinutes, 666);
  assert.equal(full?.abridgement, "unabridged");
  assert.equal(full?.expressionKind, "narration");
  const other = await read({ abridged: said(true), seconds: said(29) });
  assert.equal(other?.abridgement, "abridged");
  assert.ok(other !== undefined && !("lengthMinutes" in other));
  const bare = await read({ abridged: said("yes"), seconds: said(1e12) });
  assert.equal(bare?.abridgement, "unknown");
  assert.ok(bare !== undefined && !("lengthMinutes" in bare));
});

test("what libraries state leads, and an author the catalog knows keeps their id", async () => {
  const said = <T>(value: T) => ({ value, source: "contributed" });
  const answer = fixture("editions");
  const [digits, records] =
    Object.entries(answer.records as Record<string, Record<string, unknown>[]>).find(([, all]) =>
      all.some((r) => r["id"] === EDITION_ID),
    ) ?? [];
  assert.ok(digits !== undefined && records !== undefined);
  const { client } = service((request) =>
    request.path !== PATHS.records || !request.prefixes.includes(digits)
      ? undefined
      : Response.json({
          records: {
            ...(answer.records as object),
            [digits]: records.map((r) =>
              r["id"] === EDITION_ID
                ? {
                    ...r,
                    resolved: {
                      title: said("Hail Mary"),
                      subtitle: said("Unabridged"),
                      publisher: said("Audible Studios"),
                      language: said("en-us"),
                      authors: [said("ANDY WEIR"), said("Someone Else")],
                      series: [said({ name: "Stated", place: "2" })],
                    },
                  }
                : r,
            ),
          },
        }),
  );
  const [record] = await lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }]));
  assert.equal(record?.title, "Hail Mary");
  assert.equal(record?.subtitle, "Unabridged");
  assert.equal(record?.publisher, "Audible Studios");
  assert.equal(record?.language, "en-us");
  assert.deepEqual(record?.seriesEntries, [{ name: "Stated", position: "2" }]);
  assert.deepEqual(
    record?.credits.map(({ name }) => name),
    ["ANDY WEIR", "Someone Else"],
  );
  assert.match(record?.credits[0]?.storeContributorId ?? "", /^P[0-9A-Z]{26}$/);
  assert.ok(record?.credits[1] !== undefined && !("storeContributorId" in record.credits[1]));
});

test("a translation names its original's work beside its own", async () => {
  const original = "W4248YMH56E3TK7BBM5ZTXG2YCD";
  const works = fixture("works");
  const own = Object.values(works.records as Record<string, Record<string, unknown>[]>)
    .flat()
    .find((r) => r["id"] === WORK_ID);
  assert.ok(own !== undefined);
  const lookupWith = async (translationOf: unknown): Promise<string[]> => {
    const digits = catalogIdHex(WORK_ID, "W")?.slice(0, 5) ?? "";
    const { client, seen } = service((request) =>
      request.path === PATHS.records && request.prefixes.includes(digits)
        ? Response.json({
            records: { [digits]: [{ ...own, translationOf }] },
            truncated: [],
          })
        : undefined,
    );
    const [record] = await lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }]));
    assert.ok(seen.length <= 5, "the link costs no request");
    return (record?.identifiers ?? [])
      .filter((i) => i.scheme === "catalogWork")
      .map((i) => i.value);
  };
  assert.deepEqual(await lookupWith({ id: original, item: "Q1", property: "P629" }), [
    WORK_ID,
    original,
  ]);
  // A link to itself, to another kind of record or of no form is none.
  for (const bad of [{ id: WORK_ID }, { id: EDITION_ID }, { id: 7 }, "W", null, undefined])
    assert.deepEqual(await lookupWith(bad), [WORK_ID]);
});

test("every book of a run sends the same requests", async () => {
  const prefix = Object.keys(fixture("lookup").rows as object)[0] ?? "";
  const rows = parseRows(fixture("lookup"), prefix);
  assert.equal(rows.length, 9);
  // Nine rows make two runs: four books, then the five left.
  for (const [at, size] of [
    [0, 4],
    [3, 4],
    [4, 5],
    [8, 5],
  ] as const)
    assert.equal(coverOf(rows, at).length, size);
  assert.deepEqual(coverOf(rows, 5), coverOf(rows, 8));

  const { client, seen } = service();
  await lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }]));
  const lookupRequest = seen[1];
  assert.deepEqual(lookupRequest?.prefixes, [prefix]);
  const at = rows.findIndex((r) => r.cid.startsWith("76456"));
  const run = coverOf(rows, at);
  assert.deepEqual(seen[2]?.prefixes, run.map((r) => r.cid.slice(0, 5)).sort());
  // The works and authors of the whole run are read, not just the wanted ones.
  assert.equal(seen[3]?.prefixes.length, run.length);
  assert.equal(seen[4]?.prefixes.length, run.length);
  // Only prefixes leave: never the ISBN, its key or an id.
  for (const request of seen)
    for (const sent of request.prefixes) assert.match(sent, /^[0-9a-f]{5}$/);
});

test("an identifier of a merged record leads to the one that is left", async () => {
  const isbn: Identifier = { scheme: "isbn", value: ISBN };
  const key = await indexKey({ scheme: "isbn", value: ISBN });
  const answer = fixture("lookup");
  const [prefix, all] =
    Object.entries(answer.rows as Record<string, [string, number, string][]>)[0] ?? [];
  assert.ok(prefix !== undefined && all !== undefined);
  const at = all.findIndex(([k]) => k === key);
  const own = all[at];
  assert.ok(own !== undefined);
  // The record that is gone comes first: its id is the lower one.
  const gone = "0".repeat(32);
  const rows = [...all.slice(0, at), [key, own[1], gone], ...all.slice(at)];
  const answering = (rowsGiven: unknown): ReturnType<typeof service> =>
    service((request) =>
      request.path === PATHS.lookup
        ? Response.json({ ...answer, rows: { [prefix]: rowsGiven } })
        : undefined,
    );
  const { client, seen } = answering(rows);
  const [record] = await lookup(client, lookupParams([isbn]));
  assert.equal(record?.title, "Project Hail Mary");
  assert.ok(seen[2]?.prefixes.includes(gone.slice(0, 5)));
  const { groups } = await editions(client, editionsParams([isbn]));
  assert.deepEqual(groups[0]?.workIdentifiers, [{ scheme: "catalogWork", value: WORK_ID }]);
  // A record after the one that answers may be cut short, one before it not:
  // it may be the one to answer with.
  const cutShort = (rowsGiven: unknown, digits: string): ReturnType<typeof service>["client"] => {
    const cut = service((request) => {
      if (request.path === PATHS.lookup)
        return Response.json({ ...answer, rows: { [prefix]: rowsGiven } });
      if (request.path !== PATHS.records || !request.prefixes.includes(digits)) return undefined;
      const { records } = fixture("editions") as { records: Record<string, unknown[]> };
      const asked = request.prefixes.map((p): [string, unknown[]] => [p, records[p] ?? []]);
      return Response.json({ records: Object.fromEntries(asked), truncated: [digits] });
    });
    return cut.client;
  };
  await assert.rejects(lookup(cutShort(rows, "00000"), lookupParams([isbn])), {
    code: "unavailable",
  });
  const last = "f".repeat(32);
  const after = [...all.slice(0, at + 1), [key, own[1], last], ...all.slice(at + 1)];
  const [first] = await lookup(cutShort(after, "fffff"), lookupParams([isbn]));
  assert.equal(first?.title, "Project Hail Mary");
  // Nothing is left when every record is gone.
  const none = answering(rows.filter((row) => row !== own));
  assert.deepEqual(await lookup(none.client, lookupParams([isbn])), []);
});

test("lookup by an Open Library work id skips the index", async () => {
  const { client, seen } = service();
  const [record] = await lookup(
    client,
    lookupParams([{ scheme: "openLibraryWork", value: WORK.toLowerCase() }]),
  );
  assert.equal(record?.title, "Project Hail Mary");
  assert.equal(record?.publishedAt, "2021-05-04");
  assert.equal(record?.credits[0]?.name, "Andy Weir");
  assert.deepEqual(record?.identifiers, [
    { scheme: "openLibraryWork", value: WORK },
    { scheme: "catalogWork", value: WORK_ID },
  ]);
  assert.deepEqual(
    seen.map((s) => s.path),
    [PATHS.session, PATHS.records, PATHS.records],
  );
});

test("lookup asks one identifier at a time and gives up after two editions", async () => {
  const { client, seen } = service();
  const unknown = { scheme: "isbn", value: "9780000000002" } as const;
  const found = await lookup(client, lookupParams([unknown, { scheme: "isbn", value: ISBN }]));
  assert.equal(found[0]?.title, "Project Hail Mary");
  assert.deepEqual(
    seen.slice(1, 3).map((s) => s.prefixes.length),
    [1, 1],
  );
  const missed = await lookup(
    client,
    lookupParams([
      unknown,
      { scheme: "asin", value: "B000000000" },
      { scheme: "asin", value: "B000000001" },
    ]),
  );
  assert.deepEqual(missed, []);
  const before = seen.length;
  assert.deepEqual(
    await lookup(client, lookupParams([{ scheme: "hardcoverBook", value: " " }])),
    [],
  );
  assert.equal(seen.length, before, "nothing it can ask by costs no request");
});

test("asks are distinct, editions first, and capped", async () => {
  assert.deepEqual(
    await asksOf([
      { scheme: "openLibraryWork", value: WORK },
      { scheme: "isbn", value: "0593135202" },
      { scheme: "isbn", value: ISBN },
      { scheme: "isbn", value: "not one" },
    ]),
    [
      { kind: "index", id: { scheme: "isbn", value: ISBN } },
      { kind: "work", id: WORK_ID, olid: WORK },
    ],
  );
  const many = ["OL1M", "OL2M", "OL3M"].map((value) => ({
    scheme: "openLibraryEdition" as const,
    value,
  }));
  assert.equal((await asksOf(many)).length, 2);
  assert.deepEqual(
    (
      await asksOf([
        { scheme: "hardcoverEdition", value: "1" },
        { scheme: "asin", value: "B08G9PRS1K" },
        { scheme: "isbn", value: ISBN },
        ...many.slice(0, 1),
        { scheme: "openLibraryWork", value: WORK },
        { scheme: "openLibraryWork", value: "OL9W" },
      ])
    ).map((a) => (a.kind === "index" ? a.id.scheme : a.id)),
    ["olid", "isbn", WORK_ID],
    "the ISBN goes before the ASIN, and one work is always left to try",
  );
  // A catalog id is tried before anything the index has to be asked for.
  assert.deepEqual(
    await asksOf([
      { scheme: "isbn", value: ISBN },
      { scheme: "catalogEdition", value: ` ${EDITION_ID.toLowerCase()}` },
      { scheme: "catalogEdition", value: WORK_ID },
      { scheme: "catalogWork", value: WORK_ID },
    ]),
    [
      { kind: "edition", id: EDITION_ID },
      { kind: "index", id: { scheme: "isbn", value: ISBN } },
      { kind: "work", id: WORK_ID },
    ],
  );
  assert.equal(normalizeIsbn("0593135202"), ISBN);
});

/**
 * A stand-in service whose index also holds one source id.
 *
 * @param id - The id.
 * @param code - The scheme code its row carries.
 * @param cid - The catalog id the row leads to.
 * @returns The client and the requests it sent.
 */
async function withSource(
  id: IndexedId,
  code: number,
  cid: string,
): Promise<ReturnType<typeof service>> {
  const key = await indexKey(id);
  const letter = cid.startsWith("W") ? "W" : "E";
  // A row of the other level under the same key must not be taken for it.
  const other = [key, code === 9 ? 6 : 9, "0".repeat(32)];
  return service((request) =>
    request.path === PATHS.lookup
      ? Response.json({
          generation: "ol-2026-12-01",
          rows: {
            [key.slice(0, 5)]: [
              other,
              [key, code, catalogIdHex(cid, letter)],
              [`${key.slice(0, 5)}${"f".repeat(27)}`, TITLE_SCHEME, "1".repeat(32)],
            ],
          },
        })
      : undefined,
  );
}

test("lookup by another source's id finds the edition or the work it names", async () => {
  const librivox = "librivox:47";
  const byEdition = await withSource(
    { scheme: "source", level: "edition", value: librivox },
    6,
    EDITION_ID,
  );
  const [edition] = await lookup(
    byEdition.client,
    lookupParams([{ scheme: "sourceEdition", value: " librivox: 47" }]),
  );
  assert.equal(edition?.title, "Project Hail Mary");
  assert.deepEqual(edition?.identifiers[0], { scheme: "sourceEdition", value: librivox });

  const byWork = await withSource(
    { scheme: "source", level: "work", value: "hardcover:427" },
    9,
    WORK_ID,
  );
  const asked: Identifier = { scheme: "hardcoverBook", value: "427" };
  const [work] = await lookup(byWork.client, lookupParams([asked]));
  assert.deepEqual(work?.identifiers, [asked, { scheme: "catalogWork", value: WORK_ID }]);
  // The work is read with the title's work beside it in the index.
  assert.equal(byWork.seen[2]?.path, PATHS.records);
  assert.equal(byWork.seen[2]?.prefixes.length, 2);
  const { groups } = await editions(byWork.client, editionsParams([asked]));
  assert.deepEqual(groups[0]?.workIdentifiers, [{ scheme: "catalogWork", value: WORK_ID }]);
  assert.equal(groups[0]?.editions.length, 1);
  // The same number as an edition's is another book.
  assert.deepEqual(
    await lookup(byWork.client, lookupParams([{ scheme: "hardcoverEdition", value: "427" }])),
    [],
  );
  assert.deepEqual(
    await lookup(byWork.client, lookupParams([{ scheme: "hardcoverBook", value: "428" }])),
    [],
  );
});

test("a source the plugin does not declare is asked by but never reported", async () => {
  const { client } = await withSource(
    { scheme: "source", level: "work", value: "goodreads:1" },
    9,
    WORK_ID,
  );
  const [work] = await lookup(
    client,
    lookupParams([{ scheme: "sourceWork", value: "goodreads:1" }]),
  );
  assert.deepEqual(work?.identifiers, [{ scheme: "catalogWork", value: WORK_ID }]);
});

test("a work whose record the catalog lacks is not found by its source id", async () => {
  const { client } = await withSource(
    { scheme: "source", level: "work", value: "shop:1" },
    9,
    catalogId("W", "2".repeat(32)),
  );
  assert.deepEqual(
    await lookup(client, lookupParams([{ scheme: "sourceWork", value: "shop:1" }])),
    [],
  );
});

test("a recording's LibriVox number is one of its identifiers", () => {
  const [record] =
    (fixture("works").records as Record<string, Record<string, unknown>[]>)["2496c"] ?? [];
  const numbered = (value: string): IndexedId[] => {
    const audio = [{ id: "E50M6HA7955MTKTHADANEPAVBNF", identifiers: [["librivox", value]] }];
    return [...(parseRecord({ ...record, audio })?.audio[0]?.identifiers ?? [])];
  };
  assert.deepEqual(numbered("47"), [{ scheme: "source", level: "edition", value: "librivox:47" }]);
  assert.deepEqual(numbered("x47"), []);
});

test("lookup by a catalog id reads the same book without the index", async () => {
  const { client, seen } = service();
  const [byEdition] = await lookup(
    client,
    lookupParams([{ scheme: "catalogEdition", value: EDITION_ID }]),
  );
  assert.equal(byEdition?.title, "Project Hail Mary");
  assert.equal(byEdition?.credits[0]?.name, "Andy Weir");
  assert.ok(byEdition?.identifiers.some((i) => i.scheme === "isbn" && i.value === ISBN));
  const [byWork] = await lookup(client, lookupParams([{ scheme: "catalogWork", value: WORK_ID }]));
  assert.deepEqual(byWork?.identifiers, [{ scheme: "catalogWork", value: WORK_ID }]);
  assert.ok(seen.every((s) => s.path !== PATHS.lookup));
  const unknown = catalogId("E", "0".repeat(32));
  assert.deepEqual(
    await lookup(client, lookupParams([{ scheme: "catalogEdition", value: unknown }])),
    [],
  );
});

/**
 * Editions params as the host sends them to a provider without an account.
 *
 * @param identifiers - The identifiers to place.
 * @param mediaKinds - The wanted carriers.
 * @returns The params.
 */
function editionsParams(
  identifiers: Identifier[],
  mediaKinds: MediaKind[] = ["audio"],
): MetadataEditionsParams {
  return { ...lookupParams(identifiers), mediaKinds };
}

test("editions names each identifier's work and its audio editions", async () => {
  const { client, seen } = service();
  const asked: Identifier = { scheme: "isbn", value: "978-0-593-13520-4" };
  const byWork: Identifier = { scheme: "openLibraryWork", value: WORK };
  const byEdition: Identifier = { scheme: "catalogEdition", value: EDITION_ID };
  const { groups } = await editions(
    client,
    editionsParams([
      asked,
      asked,
      byWork,
      byEdition,
      { scheme: "isbn", value: "9780000000002" },
      { scheme: "openLibraryWork", value: "OL9W" },
      { scheme: "hardcoverBook", value: "1" },
    ]),
  );
  assert.deepEqual(new Set(groups.map((g) => g.identifier)), new Set([asked, byWork, byEdition]));
  for (const group of groups) {
    assert.deepEqual(group.workIdentifiers, [{ scheme: "catalogWork", value: WORK_ID }]);
    assert.deepEqual(group.otherIdentifiers, []);
    assert.equal(group.editions.length, 1);
    const [audio] = group.editions;
    assert.equal(audio?.title, "Project Hail Mary");
    assert.equal(audio?.mediaKind, "audio");
    assert.deepEqual(audio?.identifiers, [
      { scheme: "openLibraryEdition", value: "OL400M" },
      { scheme: "isbn", value: "9781603935470" },
      { scheme: "asin", value: "B08G9PRS1K" },
      { scheme: "catalogEdition", value: "E50M6HA7955MTKTHADANEPAVBNF" },
      { scheme: "catalogWork", value: WORK_ID },
    ]);
  }
  // However many are asked, each step is one request here, and the known
  // book brings its run of neighbours.
  assert.deepEqual(
    seen.map((s) => s.path),
    [PATHS.session, PATHS.lookup, PATHS.records, PATHS.records],
  );
  assert.ok((seen[2]?.prefixes.length ?? 0) >= 5);
});

test("editions lists audio only when it is wanted, and asks only when it can", async () => {
  const { client, seen } = service();
  const { groups } = await editions(
    client,
    editionsParams([{ scheme: "isbn", value: ISBN }], ["print"]),
  );
  assert.equal(groups.length, 1);
  assert.deepEqual(groups[0]?.editions, []);
  const any = await editions(client, editionsParams([{ scheme: "isbn", value: ISBN }], []));
  assert.equal(any.groups[0]?.editions.length, 1);
  const before = seen.length;
  const none = await editions(client, editionsParams([{ scheme: "sourceWork", value: "47" }]));
  assert.deepEqual(none, { groups: [] });
  assert.equal(seen.length, before);
});

test("editions leaves out a book whose answer was cut short", async () => {
  const { client } = service((request, count) =>
    request.path === PATHS.records && count === 2
      ? Response.json({ records: {}, truncated: request.prefixes })
      : undefined,
  );
  assert.deepEqual(await editions(client, editionsParams([{ scheme: "isbn", value: ISBN }])), {
    groups: [],
  });
});

test("editions places a full batch within one call's requests", async () => {
  const identifiers = Array.from({ length: 50 }, (_, i): Identifier => {
    const body = `978${String(100_000_000 + i)}`;
    const sum = [...body].reduce((n, c, at) => n + Number(c) * (at % 2 === 0 ? 1 : 3), 0);
    return { scheme: "isbn", value: `${body}${(10 - (sum % 10)) % 10}` };
  });
  const { client, seen } = service((request) => {
    if (request.path !== PATHS.lookup) return undefined;
    // Four rows of other editions under each prefix, none of them asked for.
    const rows = Object.fromEntries(
      request.prefixes.map((p) => [
        p,
        [0, 1, 2, 3].map((n) => [p.padEnd(31, "0") + String(n), 1, p.padEnd(32, "0")]),
      ]),
    );
    return Response.json({ rows });
  });
  assert.deepEqual(await editions(client, editionsParams(identifiers)), { groups: [] });
  assert.equal(seen.length, 2, "unknown books cost the lookup alone");
  assert.equal(seen[1]?.prefixes.length, 50);
});

/**
 * Search params as the host sends them to a provider without an account.
 *
 * @param title - The title.
 * @param author - The author's name, if known.
 * @returns The params.
 */
function searchParams(title: string, author?: string): Parameters<typeof search>[1] {
  const { credential } = lookupParams([]);
  return { title, ...(author === undefined ? {} : { author }), credential };
}

test("search finds a work by title and author without sending either", async () => {
  const { client, seen } = service();
  const found = await search(client, searchParams("Project Hail Mary!", "Weir, Andy"));
  assert.equal(found.length, 1);
  assert.equal(found[0]?.title, "Project Hail Mary!", "the title the index has for it");
  assert.equal(found[0]?.description, "Description 5.");
  assert.deepEqual(found[0]?.identifiers, [], "a likeness is not an identity");
  assert.deepEqual(found[0]?.credits, [
    { name: "Andy Weir", role: "author", level: "roleDefault" },
  ]);
  assert.deepEqual(
    seen.map((s) => s.path),
    [PATHS.session, PATHS.lookup, PATHS.records, PATHS.records],
  );
  const prefix = Object.keys(fixture("titles").rows as object)[0];
  assert.deepEqual(seen[1]?.prefixes, [prefix]);
  // The wanted title's work and author go out among those of its run.
  assert.ok((seen[2]?.prefixes.length ?? 0) >= 4);
  assert.equal(seen[3]?.prefixes.length, seen[2]?.prefixes.length);
  for (const request of seen)
    for (const sent of request.prefixes) assert.match(sent, /^[0-9a-f]{5}$/);
});

test("search answers nothing without the right author", async () => {
  const { client, seen } = service();
  assert.deepEqual(await search(client, searchParams("Project Hail Mary")), []);
  assert.deepEqual(await search(client, searchParams("--", "Andy Weir")), []);
  assert.equal(seen.length, 0, "a title alone names no book");
  assert.deepEqual(await search(client, searchParams("Project Hail Mary", "Ann Leckie")), []);
  const before = seen.length;
  assert.deepEqual(await search(client, searchParams("No Such Title", "Andy Weir")), []);
  assert.equal(seen.length, before + 1);
});

test("search reads a common title's works in parts and puts the fullest first", async () => {
  const cid = (i: number): string => i.toString(16).padStart(5, "0").padEnd(32, "0");
  const key = (await titleKey("Poems")) ?? "";
  const prefix = key.slice(0, 5);
  const { client, seen } = service((s) => {
    if (s.path === PATHS.lookup)
      return Response.json({
        rows: { [prefix]: Array.from({ length: 200 }, (_, i) => [key, TITLE_SCHEME, cid(i + 1)]) },
      });
    if (s.path !== PATHS.records) return undefined;
    const author = catalogId("P", cid(0xfffff));
    return Response.json({
      records: Object.fromEntries(
        s.prefixes.map((p) => [
          p,
          p === "fffff"
            ? [{ id: author, type: "person", data: { name: "A. Poet" }, resolved: {} }]
            : [
                {
                  id: catalogId("W", p.padEnd(32, "0")),
                  type: "work",
                  data: {
                    title: "Poems",
                    authors: [author],
                    ...(p === "00055" ? { subjects: ["Verse"] } : {}),
                  },
                },
              ],
        ]),
      ),
    });
  });
  const found = await search(client, { ...searchParams("Poems", "A Poet"), limit: 2 });
  assert.equal(found.length, 2);
  assert.deepEqual(found[0]?.genres, [{ path: [{ name: "Verse" }] }]);
  assert.deepEqual(
    seen.slice(2).map((s) => s.prefixes.length),
    [50, 50, 1],
  );
  assert.equal(worksEach([200, 1, 1, 1]), 97);
  assert.equal(worksEach([200, 300, 1, 1]), 49);
  assert.equal(worksEach([1, 1, 1, 1]), MAX_SEARCH_WORKS);
});

test("passages answers the work's plot with its credit", async () => {
  const { client, seen } = service();
  const answer = await passages(client, {
    identifiers: [
      { scheme: "isbn", value: ISBN },
      { scheme: "openLibraryWork", value: WORK },
    ],
    languages: ["de", "en-US"],
  });
  assert.equal(answer.passages.length, 1);
  const [plot] = answer.passages;
  assert.match(plot?.text ?? "", /^Plot of book 5\./);
  assert.equal(plot?.kind, "plot");
  assert.equal(plot?.language, "en");
  assert.equal(plot?.title, "Article 5");
  assert.equal(plot?.revision, "1005");
  assert.equal(plot?.licence, "CC-BY-SA-4.0");
  assert.equal(plot?.sourceUrl, "https://en.wikipedia.org/w/index.php?title=Article_5&oldid=1005");
  assert.equal(seen.length, 4, "the edition is asked first, as a lookup does");
  const byWork = await passages(client, {
    identifiers: [
      { scheme: "isbn", value: "9780000000002" },
      { scheme: "openLibraryWork", value: WORK },
    ],
    languages: [],
  });
  assert.deepEqual(byWork, answer, "an unknown edition falls back to the work");
});

test("passages asks nothing when English is not wanted", async () => {
  const { client, seen } = service();
  const identifiers = [{ scheme: "isbn", value: ISBN } as const];
  assert.deepEqual(await passages(client, { identifiers, languages: ["de"] }), { passages: [] });
  assert.equal(seen.length, 0);
});

test("a person without a book is found by either id with one read", async () => {
  const { client, seen } = service();
  const base = { name: "Andy Weir", roles: [], workIdentifiers: [], languages: ["en"] };
  const byOpenLibrary = await person(client, {
    ...base,
    ids: [
      { source: "audible", value: "B00G0WYW92" },
      { source: "openlibrary", value: AUTHOR },
    ],
  });
  const [bio] = byOpenLibrary.biographies;
  assert.match(bio?.text ?? "", /^Biography of book 5\./);
  assert.equal(bio?.sourceName, "Wikipedia");
  assert.equal(bio?.revision, "1005");
  assert.equal(bio?.licence, "CC-BY-SA-4.0");
  assert.deepEqual(byOpenLibrary.pictures, []);
  assert.equal(seen.length, 2);
  const [record] = await lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }]));
  const value = record?.credits[0]?.storeContributorId ?? "";
  assert.deepEqual(
    await person(client, { ...base, ids: [{ source: "catalog", value }] }),
    byOpenLibrary,
  );
});

test("an author is found through a book, a narrator is not", async () => {
  const nobody = { biographies: [], pictures: [] };
  const { client, seen } = service();
  const params = {
    name: "Weir, Andy",
    roles: ["author" as const],
    ids: [{ source: "openlibrary", value: "OL999A" }],
    workIdentifiers: [{ scheme: "isbn" as const, value: ISBN }],
    languages: ["en"],
  };
  assert.equal((await person(client, params)).biographies.length, 1);
  assert.deepEqual(await person(client, { ...params, name: "Ray Porter" }), nobody);
  const before = seen.length;
  assert.deepEqual(
    await person(client, { ...params, ids: [], roles: ["narrator"] }),
    nobody,
    "a narrator of the book is not its author",
  );
  assert.deepEqual(await person(client, { ...params, languages: ["fr"] }), nobody);
  assert.equal(seen.length, before);
});

test("rows of names and works under the prefix are no cover for an edition", async () => {
  const answer = fixture("lookup");
  const [prefix, rows] = Object.entries(answer.rows as Record<string, unknown[]>)[0] ?? ["", []];
  const names = Array.from({ length: 9 }, (_, i) => [
    prefix.padEnd(31, "7") + String(i),
    // Among them LibraryThing's code, whose rows hold work ids.
    i % 3 === 0 ? 9 : TITLE_SCHEME + (i % 6),
    String(i).repeat(32),
  ]);
  const plain = service();
  const mixed = service((s) =>
    s.path === PATHS.lookup
      ? Response.json({ rows: { [prefix]: [...names, ...rows] } })
      : undefined,
  );
  const params = lookupParams([{ scheme: "isbn", value: ISBN }]);
  assert.deepEqual(await lookup(mixed.client, params), await lookup(plain.client, params));
  assert.deepEqual(mixed.seen, plain.seen);
});

test("later calls about a book send what its lookup sent", async () => {
  const { client, seen } = service();
  const identifiers = [
    { scheme: "isbn", value: ISBN } as const,
    { scheme: "openLibraryWork", value: WORK } as const,
  ];
  const [record] = await lookup(client, lookupParams(identifiers));
  const sent = (from: number): string[] =>
    seen.slice(from).map((s) => `${s.path} ${s.prefixes.join()}`);
  const first = new Set(sent(1));
  const before = seen.length;
  await passages(client, { identifiers, languages: [] });
  const byId = {
    name: "",
    roles: ["author" as const],
    ids: [{ source: "catalog", value: record?.credits[0]?.storeContributorId ?? "" }],
    workIdentifiers: identifiers,
    languages: [],
  };
  assert.equal((await person(client, byId)).biographies.length, 1);
  // A name that does not match ends there: no second identifier is asked.
  await person(client, { ...byId, name: "Somebody Else", ids: [] });
  assert.ok(seen.length > before);
  for (const request of sent(before)) assert.ok(first.has(request), request);
});

test("a wanted record in a part cut short is a failure to try again", async () => {
  // The editions, the works and the people of a lookup.
  for (const step of [2, 3, 4]) {
    const { client } = service((s, count) =>
      count === step ? Response.json({ records: {}, truncated: s.prefixes }) : undefined,
    );
    await assert.rejects(
      lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }])),
      { code: "unavailable" },
      `request ${step}`,
    );
  }
});

test("an answer cut short sends the same requests whichever book was wanted", async () => {
  const key = await indexKey({ scheme: "isbn", value: ISBN });
  const prefix = key.slice(0, 5);
  /** A made-up record's 32 digits: `n` in a prefix of its own. */
  const digits = (n: number): string => n.toString(16).padStart(5, "0").padEnd(32, "0");
  // Four keys of three editions each, every one with a work and six authors
  // of its own: more authors than one request takes.
  const editionAt = (n: number): object => ({
    id: catalogId("E", digits(0x100 + n)),
    type: "edition",
    data: {
      title: `Book ${n}`,
      publishers: [],
      work: catalogId("W", digits(0x200 + n)),
      authors: [0, 1, 2, 3, 4, 5].map((i) => catalogId("P", digits(0x300 + 6 * n + i))),
      series: [],
      languages: [],
      covers: [],
      identifiers: [],
    },
  });
  const recordAt = (n: number): object => {
    if (n < 0x200) return editionAt(n - 0x100);
    if (n < 0x300)
      return {
        id: catalogId("W", digits(n)),
        type: "work",
        data: { title: `Book ${n - 0x200}`, authors: [], subjects: [] },
      };
    return { id: catalogId("P", digits(n)), type: "person", data: { name: `Person ${n}` } };
  };
  const keys = [key, ...["1", "2", "3"].map((n) => prefix.padEnd(31, "0") + n)].sort();
  /** What a lookup sends when the asked key has the editions of `group`. */
  const sent = async (group: number, missing: number) => {
    const others = [0, 1, 2, 3].filter((g) => g !== group);
    const rows = keys.flatMap((k) => {
      const g = k === key ? group : (others.shift() ?? 0);
      return [0, 1, 2].map((i) => [k, 1, digits(0x100 + 3 * g + i)]);
    });
    const { client, seen } = service((request) => {
      if (request.path === PATHS.lookup) return Response.json({ rows: { [prefix]: rows } });
      if (request.path !== PATHS.records) return undefined;
      const records = request.prefixes.map((p): [string, object[]] => {
        const n = Number.parseInt(p, 16);
        return [p, n === missing ? [] : [recordAt(n)]];
      });
      const truncated = request.prefixes.filter((p) => Number.parseInt(p, 16) === missing);
      return Response.json({ records: Object.fromEntries(records), truncated });
    });
    const code = await lookup(client, lookupParams([{ scheme: "isbn", value: ISBN }])).then(
      () => "found",
      (err: unknown) => (err as { code?: string }).code,
    );
    return { code, requests: seen.slice(1).map((s) => `${s.path} ${s.prefixes.join()}`) };
  };
  // An edition, a work and an author of the first key's editions.
  for (const missing of [0x100, 0x200, 0x300]) {
    const wanted = await sent(0, missing);
    const cover = await sent(1, missing);
    assert.equal(wanted.code, "unavailable");
    assert.equal(cover.code, "found");
    assert.equal(wanted.requests.length, 5, "the authors take two requests");
    assert.deepEqual(wanted.requests, cover.requests);
  }
});

test("titles fold to the index's spelling", () => {
  assert.equal(normalizeTitle("The Café & Æther"), "cafe and aether");
  assert.equal(normalizeTitle("The"), "the");
  assert.equal(normalizeTitle("!?"), undefined);
  // A long title is cut at a word, and never inside a character.
  assert.equal(normalizeTitle(`${"x".repeat(498)} yz`), "x".repeat(498));
  assert.equal(normalizeTitle(`x${"𝕏".repeat(1500)}`)?.length, 500);
  assert.equal(normalizeTitle(`x${"𠀀".repeat(1500)}`)?.length, 499);
});

test("names compare by their letters", () => {
  assert.equal(foldName("Tolkien, J. R. R."), foldName("J.R.R. Tolkien"));
  assert.equal(foldName("Émile Zola"), foldName("Emile Zola"));
  assert.notEqual(foldName("Andy Weir"), foldName("Andrew Weir"));
  assert.equal(foldName("Jo Nesbø"), foldName("Jo Nesbo"));
  assert.equal(foldName(" - "), "");
});

test("a book whose record is gone is not found", async () => {
  const { client } = service((s) =>
    s.path === PATHS.records ? Response.json({ records: {} }) : undefined,
  );
  const identifiers = [{ scheme: "isbn", value: ISBN } as const];
  assert.deepEqual(await lookup(client, lookupParams(identifiers)), []);
  assert.deepEqual(await passages(client, { identifiers, languages: [] }), { passages: [] });
  assert.match(catalogId("E", "0".repeat(32)), /^E0{26}$/);
});

test("a work without a title of its own takes Wikidata's label", () => {
  const entry = (type: string, id: string) =>
    parseRecord({ type, id, data: { title: " " }, wikidata: { label: "Dune" } });
  assert.equal(entry("work", WORK_ID)?.name, "Dune");
  assert.equal(entry("edition", EDITION_ID)?.name, undefined);
});

test("title pages return identical metadata and never send the author or follow individual hits", async () => {
  const records = ["works", "people"].flatMap((name) =>
    Object.values(fixture(name).records as Record<string, unknown[]>).flat(),
  );
  const page = { ...fixture("titles"), titles: records };
  const { client, seen } = service((request) =>
    request.path === PATHS.lookup ? Response.json(page) : undefined,
  );
  const args = searchParams("Project Hail Mary!", "Weir, Andy");
  const old = await search(service().client, args);
  assert.equal(old.length, 1);
  assert.deepEqual(await search(client, args), old);
  assert.deepEqual(await search(client, searchParams("Project Hail Mary!", "Someone Else")), []);
  assert.deepEqual(
    seen.map((r) => r.path),
    [PATHS.session, PATHS.lookup, PATHS.lookup],
  );
  assert.deepEqual(seen[1]?.prefixes, seen[2]?.prefixes);
  assert.deepEqual(seen[1]?.prefixes, Object.keys(fixture("titles").rows as object));
});

test("a large covered batch fetches each distinct prefix exactly once", () => {
  const ids = Array.from({ length: 51 }, (_, i) =>
    catalogId("W", i.toString(16).padStart(5, "0").padEnd(32, "0")),
  );
  const related = Array.from({ length: 55 }, (_, i) =>
    catalogId("W", (i + 1).toString(16).padStart(32, "0")),
  );
  const input = [...ids, ...related, ...ids].reverse();
  const groups = recordBatches(input, "W");
  assert.deepEqual(
    groups.map((g) => g.length),
    [105, 1],
  );
  assert.deepEqual(groups.flat(), [...new Set(input)].sort());
  assert.equal(recordBatches(input, "E").length, 0);
  assert.equal(recordBatches([], "W").length, 0);
});
