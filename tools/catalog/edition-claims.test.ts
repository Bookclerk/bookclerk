// Edition claims end to end: the route that takes them, the fold that
// publishes what two libraries agree on, and the lookups that answer it.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import { parseRecord } from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import { importSecret, signToken } from "./access.ts";
import { findBooks } from "./book-reads.ts";
import type { CatalogBucket } from "./bucket.ts";
import {
  CLAIMS_MANIFEST_KEY,
  claimManifestBytes,
  NO_CLAIMS,
  type ClaimManifest,
} from "./claim-files.ts";
import {
  CLAIM_DAYS,
  CLAIM_LEASE,
  CLAIM_PAGE,
  foldClaims,
  MAX_CLAIM_FILES,
  MAX_PAGE_TEXT,
  readClaimManifest,
  weighClaims,
  type ClaimFoldResult,
  type Claimed,
} from "./claim-fold.ts";
import { answerClaims, MAX_KEY_CLAIMS, MAX_KEY_SOURCES, MAX_SUBJECT_KEYS } from "./claim-intake.ts";
import type { CatalogClaims } from "./claims.ts";
import { KEY_HEADER, SIGNATURE_HEADER, signedText, TIME_HEADER } from "./contributor.ts";
import { parseClaimRequest, type EditionClaim, type EditionFacts } from "./edition-claim.ts";
import { QUEUE_DAYS } from "./fingerprint-fold.ts";
import { RETIRE_SECONDS } from "./fingerprint-merge.ts";
import { indexKey, INDEX_SHARDS, rowCode, type Identifier } from "./identifiers.ts";
import { derivedId, formatId, type CatalogId } from "./ids.ts";
import { RAMP_DAYS, registerKey } from "./intake.ts";
import { formatPrefix } from "./lookup-request.ts";
import { answerMcp } from "./mcp-server.ts";
import { librivoxEditionId } from "./librivox-records.ts";
import { nameFiles, RECORD_LAYOUT } from "./name-files.ts";
import { nameFilePath } from "./name-import.ts";
import { buildNameRun, type NameEntry } from "./name-runs.ts";
import { keyPrefix, prefixShard, writeIndexFile, type IndexRow } from "./parquet-index.ts";
import { keyBytes, LINK_NAME, RECORD_KINDS, recordKey, type RecordAnswer } from "./records.ts";
import { base64Url, sessionKeyId } from "./session.ts";
import {
  BLOCK,
  FooterCache,
  indexPath,
  MANIFEST_KEY,
  parseManifest,
  type BlockReader,
  type Manifest,
} from "./storage.ts";
import { seed } from "./test-support/fuzz.ts";
import { emptyIntake } from "./test-support/intake-db.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import {
  CLAIMS_PATH,
  handle,
  LOOKUP_PATH,
  RECORDS_PATH,
  runClaimFold,
  type Deps,
  type Env,
} from "./worker.ts";

/** Fixed clock. */
const NOW = 1_796_800_000;

/** Seconds of a day. */
const DAY = 86_400;

/** Token signing secret. */
const SECRET = "e".repeat(40);

/** A store's package. */
const AUDIBLE = "bookclerk/bookclerk-plugin-source-audible";

/** Another. */
const LIBRO = "bookclerk/bookclerk-plugin-source-libro";

/** The base's print edition of The Hobbit. */
const PRINT: CatalogId = { kind: "edition", bytes: new Uint8Array(16).fill(0x31) };

/** Its work. */
const HOBBIT: CatalogId = { kind: "work", bytes: new Uint8Array(16).fill(0x32) };

/** An ISBN the base has on PRINT. */
const PRINT_ISBN: Identifier = { scheme: "isbn", value: "9780261102217" };

/** An ISBN the base has on an edition of another title. */
const OTHER_ISBN: Identifier = { scheme: "isbn", value: "9780593135204" };

/** That edition. */
const OTHER: CatalogId = { kind: "edition", bytes: new Uint8Array(16).fill(0x41) };

/** An audio edition no base source has. */
const ASIN: Identifier = { scheme: "asin", value: "B0036I54I6" };

let db: D1Database;
let objects: Map<string, Uint8Array>;
let bucket: CatalogBucket;
let base: Manifest;

/**
 * The run each test's catalog starts at. The Worker keeps footers by file
 * name, which a run never uses twice, so two tests must not either.
 */
let sequence = 0;

/**
 * A claim.
 *
 * @param facts - What it states beyond the title.
 * @param ids - Its identifiers, the subject's first.
 * @param source - The store's package.
 * @returns The claim.
 */
function claimOf(
  facts: Partial<EditionFacts> = {},
  ids: readonly Identifier[] = [ASIN],
  source = AUDIBLE,
): EditionClaim {
  return { source, ids, facts: { title: "The Hobbit", ...facts } };
}

/** Reads the bucket's blocks. */
const readBlock: BlockReader = async (path, index, _size, count) => {
  const bytes = objects.get(path);
  if (bytes === undefined) throw new Error(`missing ${path}`);
  return bytes.subarray(index * BLOCK, (index + count) * BLOCK);
};

/**
 * Publishes a base with two editions.
 *
 * @param generation - Its name.
 * @param more - Identifiers PRINT has beside PRINT_ISBN.
 * @returns Its manifest.
 */
async function publishBase(
  generation = "ol-2026-12-01",
  more: readonly Identifier[] = [],
): Promise<Manifest> {
  const rows: IndexRow[] = [
    ...(await Promise.all(
      more.map(async (id) => ({
        key: await indexKey(id),
        scheme: rowCode(id),
        cid: PRINT.bytes,
      })),
    )),
    { key: await indexKey(PRINT_ISBN), scheme: rowCode(PRINT_ISBN), cid: PRINT.bytes },
    { key: await indexKey(OTHER_ISBN), scheme: rowCode(OTHER_ISBN), cid: OTHER.bytes },
  ];
  const indexSizes = new Array<number>(INDEX_SHARDS).fill(0);
  for (const row of rows) {
    const shard = prefixShard(keyPrefix(row.key));
    const bytes = new Uint8Array(writeIndexFile([row]));
    objects.set(indexPath(generation, shard), bytes);
    indexSizes[shard] = bytes.length;
  }
  const record = (id: CatalogId, kind: number, data: unknown): NameEntry => ({
    key: recordKey(id.bytes),
    kind: kind as NameEntry["kind"],
    name: typeof data === "string" ? data : JSON.stringify(data),
    cid: id.bytes,
  });
  const edition = {
    publishers: [],
    authors: [],
    series: [],
    inSeries: [],
    languages: [],
    covers: [],
    identifiers: [],
  };
  const entries = [
    record(PRINT, RECORD_KINDS.edition, {
      ...edition,
      title: "The hobbit",
      media: "print",
      published: "1995",
      work: formatId(HOBBIT),
    }),
    record(HOBBIT, RECORD_KINDS.work, { title: "The Hobbit", authors: [], subjects: [] }),
    { ...record(HOBBIT, RECORD_KINDS.editionOf, LINK_NAME), cid: PRINT.bytes },
    record(OTHER, RECORD_KINDS.edition, {
      ...edition,
      title: "Project Hail Mary",
      work: formatId({ kind: "work", bytes: new Uint8Array(16).fill(0x42) }),
    }),
  ];
  const records = [...nameFiles(buildNameRun(entries), 2, undefined, RECORD_LAYOUT)].map(
    ({ first, bytes }, i) => {
      const path = nameFilePath(generation, "records", 0, i);
      objects.set(path, bytes);
      return { path, first, size: bytes.length };
    },
  );
  const json = { version: 1, generation, indexSizes, names: { names: [], sounds: [] }, records };
  objects.set(MANIFEST_KEY, new TextEncoder().encode(JSON.stringify(json)));
  const manifest = parseManifest(json);
  assert.ok(manifest !== undefined);
  return manifest;
}

/**
 * States claims with one key.
 *
 * @param key - The key's name.
 * @param claims - The claims.
 * @param now - When.
 * @returns The answers.
 */
function state(key: string, claims: readonly EditionClaim[], now = NOW): Promise<string[]> {
  return answerClaims(db, key, claims, now);
}

/**
 * Runs the fold.
 *
 * @param now - When.
 * @param changes - Dependencies to change.
 * @returns What it did.
 */
function fold(
  now = NOW,
  changes: Partial<Parameters<typeof foldClaims>[0]> = {},
): Promise<ClaimFoldResult> {
  return foldClaims({
    db,
    bucket,
    now,
    base,
    readBlock,
    footers: new FooterCache(),
    lease: async () => true,
    ...changes,
  });
}

/**
 * The Worker's bindings with the test's database.
 *
 * @returns The bindings.
 */
function env(): Env {
  const limiter = { limit: async () => ({ success: true }) };
  return {
    B2_BUCKET: "unused",
    B2_KEY_ID: "unused",
    B2_APPLICATION_KEY: "unused",
    TOKEN_SECRET: SECRET,
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
    INTAKE: db,
  };
}

/** Moves on with every read, so the Worker's cached manifests are read again. */
let clock = NOW;

/**
 * The Worker's dependencies.
 *
 * @returns The dependencies.
 */
function deps(): Deps {
  clock += 3600;
  const now = clock;
  return {
    bucket,
    readBlock,
    readRange: () => assert.fail("no route here reads a range"),
    now: () => now,
  };
}

/**
 * Asks a signed-in read route.
 *
 * @param path - The route.
 * @param body - The JSON body.
 * @returns The answer.
 */
async function read(path: string, body: unknown): Promise<Record<string, unknown>> {
  const at = deps();
  const token = await signToken(await importSecret(SECRET), {
    key: "reader",
    tier: "basic",
    expires: at.now() + 60,
  });
  const response = await handle(
    new Request(`https://api.bookclerk.app${path}`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify(body),
    }),
    env(),
    at,
  );
  assert.equal(response.status, 200, await response.clone().text());
  return (await response.json()) as Record<string, unknown>;
}

/**
 * The records a catalog id's prefix answers.
 *
 * @param id - The id.
 * @returns The record itself.
 */
async function recordOf(id: CatalogId): Promise<RecordAnswer | undefined> {
  const prefix = recordKey(id.bytes).slice(0, 5);
  const answer = await read(RECORDS_PATH, { prefixes: [prefix] });
  const found = JSON.stringify(answer["records"]);
  return (Object.values(JSON.parse(found) as Record<string, RecordAnswer[]>)[0] ?? []).find(
    (record) => record.id === formatId(id),
  );
}

/**
 * The editions a lookup of an identifier leads to.
 *
 * @param id - The identifier.
 * @returns Catalog ids of the rows with its key.
 */
async function lookUp(id: Identifier): Promise<string[]> {
  const key = await indexKey(id);
  const answer = await read(LOOKUP_PATH, { prefixes: [formatPrefix(keyPrefix(key))] });
  const [found = []] = Object.values(answer["rows"] as Record<string, [string, number, string][]>);
  return found
    .filter(([k]) => k === recordKey(key))
    .map(([, , cid]) => formatId({ kind: "edition", bytes: keyBytes(cid) }));
}

/**
 * The rows of a query.
 *
 * @param sql - The query.
 * @returns The rows.
 */
async function rows(sql: string): Promise<Record<string, unknown>[]> {
  return (await db.prepare(sql).all<Record<string, unknown>>()).results;
}

beforeEach(async () => {
  db = await emptyIntake();
  objects = new Map();
  bucket = memoryBucket(objects);
  base = await publishBase();
  sequence += 1000;
  objects.set(CLAIMS_MANIFEST_KEY, claimManifestBytes({ ...NO_CLAIMS, sequence }));
  // Keys old enough to carry their full weight, and two of today.
  for (const key of ["a", "b", "c", "d"]) await registerKey(db, key, key, NOW - RAMP_DAYS * DAY);
  for (const key of ["new1", "new2"]) await registerKey(db, key, key, NOW);
});

describe("claim intake", () => {
  it("keeps one row per key, edition and store, and queues what is new", async () => {
    assert.deepEqual(await state("a", [claimOf(), claimOf({}, [ASIN], LIBRO)]), [
      "accepted",
      "accepted",
    ]);
    assert.equal((await rows("SELECT * FROM edition_claims")).length, 2);
    await db.prepare("DELETE FROM claim_queue").run();
    // Stated again a day later: only the day moves.
    assert.deepEqual(await state("a", [claimOf()], NOW + DAY), ["accepted"]);
    assert.deepEqual(await rows("SELECT * FROM claim_queue"), []);
    assert.deepEqual(
      (await rows("SELECT stated_day FROM edition_claims ORDER BY stated_day")).map(
        (row) => row["stated_day"],
      ),
      [Math.floor(NOW / DAY), Math.floor(NOW / DAY) + 1],
    );
    // A changed fact replaces the row and is weighed.
    await state("a", [claimOf({ minutes: 683 })], NOW + DAY);
    assert.equal((await rows("SELECT * FROM edition_claims")).length, 2);
    assert.equal((await rows("SELECT * FROM claim_queue")).length, 1);
    // Of two statements in one request the later one stays.
    await state("a", [claimOf({ minutes: 1 }), claimOf({ minutes: 2 })]);
    const [row] = await rows(`SELECT statement FROM edition_claims WHERE source = '${AUDIBLE}'`);
    assert.match(String(row?.["statement"]), /"minutes":2/);
  });

  it("bounds what is kept of an edition and of a key", async () => {
    for (let i = 0; i < MAX_SUBJECT_KEYS; i++)
      assert.deepEqual(await state(`key${i}`, [claimOf()]), ["accepted"]);
    assert.deepEqual(await state("late", [claimOf()]), ["known"]);
    // A key that is already heard may still correct itself.
    assert.deepEqual(await state("key0", [claimOf({ minutes: 9 })]), ["accepted"]);
    // One that registered before the youngest takes its place.
    for (let i = 0; i < MAX_SUBJECT_KEYS; i++) await registerKey(db, `key${i}`, `key${i}`, NOW);
    assert.deepEqual(await state("new1", [claimOf()]), ["known"], "as young as they are");
    assert.deepEqual(await state("a", [claimOf(), claimOf({}, [ASIN], LIBRO)]), [
      "accepted",
      "accepted",
    ]);
    const heard = await rows("SELECT DISTINCT key_id FROM edition_claims");
    assert.equal(heard.length, MAX_SUBJECT_KEYS);
    assert.ok(heard.some((row) => row["key_id"] === "a"));

    const stores = Array.from({ length: MAX_KEY_SOURCES + 1 }, (_, i) =>
      claimOf({}, [OTHER_ISBN], `npm/store${i}`),
    );
    assert.deepEqual(await state("a", stores), [
      ...new Array<string>(MAX_KEY_SOURCES).fill("accepted"),
      "later",
    ]);

    await db
      .prepare(
        `WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?)
         INSERT INTO edition_claims SELECT 'asin:' || i, 'full', 'npm/x', '{}', 1 FROM n`,
      )
      .bind(MAX_KEY_CLAIMS)
      .run();
    assert.deepEqual(await state("full", [claimOf({}, [PRINT_ISBN])]), ["later"]);
  });
});

describe("claim weighing", () => {
  /** A claim as the fold reads it. */
  const said = (
    keyId: string,
    facts: Partial<EditionFacts>,
    source = AUDIBLE,
    day = 1,
    ids: (readonly [string, string])[] = [["asin", ASIN.value]],
  ): Claimed => ({
    keyId,
    source,
    day,
    statement: { ids, facts: { title: "The Hobbit", ...facts } },
  });

  it("vests each fact by itself, across stores", () => {
    const weighed = weighClaims(
      [
        said("a", { minutes: 683, language: "en", publisher: "Recorded Books" }),
        said("b", { minutes: 683, language: "de" }, LIBRO),
        said("c", { publisher: "Recorded Books" }, "npm/third", 1, [["asin", "B000000000"]]),
      ],
      () => 1,
    );
    assert.deepEqual(weighed, {
      facts: { title: "The Hobbit", publisher: "Recorded Books", minutes: 683 },
      ids: [["asin", ASIN.value]],
      sources: [AUDIBLE, LIBRO, "npm/third"].sort(),
      waiting: false,
    });
  });

  it("counts a library once, however many stores it states a fact for", () => {
    const weighed = weighClaims([said("a", {}), said("a", {}, LIBRO)], () => 1);
    assert.deepEqual(weighed, { facts: {}, ids: [], sources: [], waiting: false });
  });

  it("waits for young keys, and takes the value most libraries state", () => {
    assert.equal(weighClaims([said("a", {}), said("b", {})], () => 0.4).waiting, true);
    const split = [
      said("a", { minutes: 10 }),
      said("b", { minutes: 10 }),
      said("c", { minutes: 20 }),
      said("d", { minutes: 20 }),
    ];
    // As many state either: the one stated last, then the first as text.
    assert.equal(weighClaims(split, () => 1).facts.minutes, 10);
    assert.equal(
      weighClaims([...split.slice(0, 3), said("d", { minutes: 20 }, AUDIBLE, 2)], () => 1).facts
        .minutes,
      20,
    );
    assert.equal(
      weighClaims([...split, said("e", { minutes: 10 })].reverse(), () => 1).facts.minutes,
      10,
    );
  });
});

describe("claim fold", () => {
  /** The id of ASIN's edition, which only claims describe. */
  const own = (): Promise<CatalogId> => derivedId("edition", `claim:asin:${ASIN.value}`);

  it("publishes an edition once two libraries agree, and links it to its work", async () => {
    const facts: Partial<EditionFacts> = {
      narrators: ["Rob Inglis"],
      authors: ["J. R. R. Tolkien"],
      minutes: 683,
      language: "en",
      media: "audio",
      abridged: false,
      published: "2012-10-02",
      series: [{ name: "Middle-earth", position: "0.5" }],
    };
    await state("a", [claimOf({ ...facts, subtitle: "Mine alone" }, [ASIN, PRINT_ISBN])]);
    assert.deepEqual(await fold(), { weighed: 1, published: 0, files: 0 });
    assert.equal((await readClaimManifest(bucket)).sequence, sequence, "one library is not enough");
    assert.deepEqual(await rows("SELECT * FROM claim_queue"), []);

    await state("b", [claimOf(facts, [ASIN, PRINT_ISBN], LIBRO)]);
    const done = await fold();
    // The record, its work's link and the ASIN's index row.
    assert.deepEqual(done, { weighed: 1, published: 1, files: 3 });

    const id = await own();
    assert.deepEqual(await lookUp(ASIN), [formatId(id)]);
    assert.deepEqual(await lookUp(PRINT_ISBN), [formatId(PRINT)], "the base keeps its ISBN");
    const record = await recordOf(id);
    assert.equal(record?.source, "contributed");
    assert.deepEqual(record?.contributed, {
      facts: {
        title: "The Hobbit",
        authors: ["J. R. R. Tolkien"],
        narrators: ["Rob Inglis"],
        published: "2012-10-02",
        minutes: 683,
        language: "en",
        abridged: false,
        media: "audio",
        series: [{ name: "Middle-earth", position: "0.5" }],
      },
      identifiers: [
        ["asin", ASIN.value],
        ["isbn", PRINT_ISBN.value],
      ],
      sources: [AUDIBLE, LIBRO],
      work: formatId(HOBBIT),
    });
    assert.deepEqual(record?.resolved, {
      series: [{ value: { name: "Middle-earth", place: "0.5" }, source: "contributed" }],
      published: { value: "2012-10-02", source: "contributed" },
      media: { value: "audio", source: "contributed" },
      seconds: { value: 683 * 60, source: "contributed" },
      narrators: [{ value: "Rob Inglis", source: "contributed" }],
      authors: [{ value: "J. R. R. Tolkien", source: "contributed" }],
      abridged: { value: false, source: "contributed" },
      title: { value: "The Hobbit", source: "contributed" },
      language: { value: "en", source: "contributed" },
    });
    // As the plugin of another library reads it.
    const {
      name,
      authorNames,
      narrators,
      minutes,
      abridged,
      media,
      work: of,
    } = parseRecord(record) ?? {};
    assert.deepEqual(
      { name, authorNames, narrators, minutes, abridged, media, of },
      {
        name: "The Hobbit",
        authorNames: ["J. R. R. Tolkien"],
        narrators: ["Rob Inglis"],
        minutes: 683,
        abridged: false,
        media: "audio",
        of: formatId(HOBBIT),
      },
    );
    const work = await recordOf(HOBBIT);
    assert.deepEqual(new Set(work?.editions), new Set([formatId(PRINT), formatId(id)]));
    assert.deepEqual(work?.audio, [
      {
        id: formatId(id),
        identifiers: [
          ["asin", ASIN.value],
          ["isbn", PRINT_ISBN.value],
        ],
      },
    ]);
    // Nothing one library alone said is anywhere in the files.
    assert.doesNotMatch(JSON.stringify(record), /Mine alone/);
    // A run with nothing to do writes nothing.
    assert.deepEqual(await fold(), { weighed: 0, published: 0, files: 0 });
  });

  it("answers a contributed edition to the MCP tools too", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    await fold();
    const manifest = await readClaimManifest(bucket);
    const context = { manifest: base, readBlock, footers: new FooterCache() };
    const ask = async (changes: object): Promise<string> =>
      JSON.stringify(
        await answerMcp(
          1,
          "tools/call",
          "lookup_identifier",
          { scheme: "asin", value: ASIN.value },
          { ...context, ...changes },
        ),
      );
    const without = await ask({});
    const answer = await ask({ contributed: manifest.index, layers: [manifest.records] });
    const id = formatId(await own());
    assert.equal(without.includes(id), false);
    assert.equal(answer.includes(id), true, answer);
  });

  it("leads our own Workers from a contributed ASIN to its book", async () => {
    for (const key of ["a", "b"])
      await state(key, [claimOf({ media: "audio" }, [ASIN, PRINT_ISBN])]);
    await fold();
    const manifest = await readClaimManifest(bucket);
    const footers = new FooterCache();
    const files = { manifest: base, layers: [manifest.records], readBlock, footers };
    assert.deepEqual(await findBooks(ASIN.value, files), { ok: true, value: [] });
    const found = await findBooks(ASIN.value, { ...files, contributed: manifest.index });
    assert.ok(found.ok);
    assert.deepEqual(
      found.value.map(({ id, audio }) => [id, audio]),
      [[formatId(HOBBIT), true]],
    );
  });

  it("keeps the base's id for an edition the base has", async () => {
    for (const key of ["a", "b"])
      await state(key, [claimOf({ minutes: 683, published: "1996" }, [PRINT_ISBN])]);
    // Only the record and the link: the base leads there already.
    assert.equal((await fold()).published, 1);
    assert.deepEqual((await readClaimManifest(bucket)).index, []);
    const record = await recordOf(PRINT);
    assert.equal(record?.source, undefined, "the record is Open Library's own");
    assert.equal(record?.contributed?.facts.minutes, 683);
    assert.deepEqual(record?.resolved?.seconds, { value: 683 * 60, source: "contributed" });
    assert.deepEqual(
      record?.resolved?.published,
      { value: "1996", source: "contributed" },
      "two libraries outrank the base's date",
    );
    assert.deepEqual((await recordOf(HOBBIT))?.editions, [formatId(PRINT)]);
  });

  it("does not link a work whose edition has another title", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf({}, [ASIN, OTHER_ISBN])]);
    await fold();
    assert.equal((await recordOf(await own()))?.contributed?.work, undefined);
  });

  it("keeps an edition's id, and its facts until two libraries say otherwise", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf({ minutes: 683 })]);
    await fold();
    const id = formatId(await own());
    await state("a", [claimOf({ minutes: 700 })]);
    assert.equal((await fold()).published, 0);
    // Everyone moves on: the title changes, and the runtime nobody agrees on stays.
    for (const key of ["a", "b"]) await state(key, [claimOf({ title: "Hobbit" })]);
    assert.equal((await fold()).published, 1);
    const record = await recordOf(await own());
    assert.equal(record?.id, id);
    assert.deepEqual(record?.contributed?.facts, { title: "Hobbit", minutes: 683 });
    // The claims lapse, the record stays.
    const later = NOW + (CLAIM_DAYS + 1) * DAY;
    await fold(later);
    assert.deepEqual(await rows("SELECT * FROM edition_claims"), []);
    assert.equal((await recordOf(await own()))?.contributed?.facts.title, "Hobbit");
  });

  it("weighs young keys again each day until they count, then gives up", async () => {
    for (const key of ["new1", "new2"]) await state(key, [claimOf()]);
    assert.equal((await fold()).published, 0);
    assert.deepEqual(await rows("SELECT due_day FROM claim_queue"), [
      { due_day: Math.floor(NOW / DAY) + 1 },
    ]);
    assert.equal((await fold()).weighed, 0, "not before tomorrow");
    assert.equal((await fold(NOW + RAMP_DAYS * DAY)).published, 1);

    // Keys that never count do not stay queued for good.
    await state("x", [claimOf({}, [OTHER_ISBN])]);
    await state("y", [claimOf({}, [OTHER_ISBN])]);
    await fold();
    assert.equal((await rows("SELECT * FROM claim_queue")).length, 1);
    await fold(NOW + (QUEUE_DAYS + 1) * DAY);
    assert.deepEqual(await rows("SELECT * FROM claim_queue"), []);
  });

  it("weighs more than a page, and writes only so many files a run", async () => {
    const claims = Array.from({ length: CLAIM_PAGE + 20 }, (_, i) =>
      claimOf({ title: `Book ${i}` }, [{ scheme: "libro", value: String(i) }]),
    );
    for (const key of ["a", "b"]) await state(key, claims);
    const first = await fold();
    assert.deepEqual([first.weighed, first.published], [claims.length, claims.length]);
    assert.equal(first.files, MAX_CLAIM_FILES);
    const left = await rows("SELECT * FROM claim_shards WHERE version > written");
    assert.equal((await fold()).files, left.length);
    const { records, index } = await readClaimManifest(bucket);
    assert.equal(records.length + index.length, MAX_CLAIM_FILES + left.length);
    assert.equal((await lookUp({ scheme: "libro", value: "77" })).length, 1);
  });

  it("does not count a key whose prints were contradicted too often", async () => {
    await db
      .prepare(
        `INSERT INTO fingerprint_key_marks (subject, key_id, edition, contradicted)
         VALUES ('isbn:1#0/1', 'b', 'isbn:1', 1)`,
      )
      .run();
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    assert.deepEqual(await fold(), { weighed: 1, published: 0, files: 0 });
    assert.deepEqual(await rows("SELECT * FROM claim_queue"), [], "waiting would not help");
    await state("c", [claimOf()]);
    assert.equal((await fold()).published, 1);
  });

  it("reads no more claims at once than fit in memory", async () => {
    const long = { narrators: Array.from({ length: 38 }, (_, i) => `${i}`.padEnd(200, "x")) };
    const subject = (i: number): Identifier => ({ scheme: "libro", value: String(i) });
    for (const key of ["a", "b", "c", "d"])
      for (const store of [AUDIBLE, LIBRO])
        await state(
          key,
          Array.from({ length: CLAIM_PAGE }, (_, i) => claimOf(long, [subject(i)], store)),
        );
    const sizes = await rows("SELECT SUM(LENGTH(statement)) AS size FROM edition_claims");
    assert.ok(Number(sizes[0]?.["size"]) > MAX_PAGE_TEXT);
    assert.equal((await fold()).published, CLAIM_PAGE);
  });

  it("lets no shard that changes every hour keep another waiting", async () => {
    // Every index shard changes in each run, more than a run can write.
    await db.batch(
      Array.from({ length: 256 }, (_, shard) =>
        db
          .prepare("INSERT INTO claim_shards VALUES ('i', ?, 1, 0, ?)")
          .bind(shard, shard < 200 ? NOW - 60 : NOW + 60),
      ),
    );
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    assert.equal((await fold()).published, 1);
    assert.equal(await recordOf(await own()), undefined, "older shards go first");
    // Those written fall behind again at once.
    await db
      .prepare(
        `UPDATE claim_shards SET version = version + 1, behind_at = ?
          WHERE part = 'i' AND version = written`,
      )
      .bind(NOW + 60)
      .run();
    await fold();
    assert.equal((await recordOf(await own()))?.contributed?.facts.title, "The Hobbit");
  });

  it("places its editions again when the base is replaced", async () => {
    const isbn: Identifier = { scheme: "isbn", value: "9781603935470" };
    for (const key of ["a", "b"])
      await state(key, [
        claimOf({ media: "audio" }, [ASIN, isbn]),
        claimOf({ title: "Dune" }, [{ scheme: "libro", value: "7" }]),
      ]);
    assert.equal((await fold()).published, 2);
    const id = formatId(await own());
    assert.deepEqual(await lookUp(isbn), [id]);
    assert.equal((await recordOf(await own()))?.contributed?.work, undefined);

    // The next import knows the ISBN, and the claims are long gone.
    base = await publishBase("ol-2027-01-01", [isbn]);
    await db.prepare("DELETE FROM edition_claims").run();
    const done = await fold();
    assert.deepEqual([done.weighed, done.published], [2, 1], "one of the two moved");
    assert.deepEqual(await lookUp(isbn), [formatId(PRINT)], "the base leads there now");
    assert.deepEqual(await lookUp(ASIN), [id]);
    assert.equal((await recordOf(await own()))?.contributed?.work, formatId(HOBBIT));
    assert.deepEqual(
      (await recordOf(HOBBIT))?.audio?.map((edition) => edition.id),
      [id],
    );
    assert.deepEqual(await fold(), { weighed: 0, published: 0, files: 0 });

    // One that knows the leading identifier too: the facts join its edition,
    // and the id libraries already hold still answers.
    base = await publishBase("ol-2027-02-01", [isbn, ASIN]);
    assert.equal((await fold()).published, 1);
    assert.deepEqual(await lookUp(ASIN), [formatId(PRINT)]);
    assert.equal((await recordOf(PRINT))?.contributed?.facts.media, "audio");
    assert.equal((await recordOf(await own()))?.contributed?.facts.media, "audio");
    assert.deepEqual((await recordOf(HOBBIT))?.editions, [formatId(PRINT)]);
    // A place in the queue is not lost by being placed again.
    await state("new1", [claimOf({ minutes: 1 }, [ASIN])]);
    await state("new2", [claimOf({ minutes: 1 }, [ASIN])]);
    await fold();
    assert.equal((await rows("SELECT * FROM claim_queue")).length, 1);
    base = await publishBase("ol-2027-03-01", [isbn, ASIN]);
    await fold();
    assert.equal((await rows("SELECT * FROM claim_queue")).length, 1);
  });

  it("places its editions again when changes come over the base", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf({}, [ASIN, PRINT_ISBN])]);
    assert.equal((await fold()).published, 1);
    assert.deepEqual(await lookUp(PRINT_ISBN), [formatId(PRINT)]);

    // The base's edition was merged away; its index row stays in the base.
    const generation = "ol-2027-01-01-changes";
    const gone: NameEntry = {
      key: recordKey(PRINT.bytes),
      kind: RECORD_KINDS.removed,
      name: "{}",
      cid: PRINT.bytes,
    };
    const records = [...nameFiles(buildNameRun([gone]), 1, undefined, RECORD_LAYOUT)].map(
      ({ first, bytes }, i) => {
        const path = nameFilePath(generation, "records", 0, i);
        objects.set(path, bytes);
        return { path, first, size: bytes.length };
      },
    );
    const changes = {
      generation,
      indexSizes: new Array<number>(INDEX_SHARDS).fill(0),
      names: { names: [], sounds: [] },
      records,
    };
    base = { ...base, changes };
    objects.set(MANIFEST_KEY, new TextEncoder().encode(JSON.stringify({ version: 1, ...base })));
    const done = await fold();
    assert.deepEqual([done.weighed, done.published], [1, 1]);
    assert.ok(
      (await lookUp(PRINT_ISBN)).includes(formatId(await own())),
      "the ISBN leads to what the libraries state",
    );
    assert.deepEqual(await fold(), { weighed: 0, published: 0, files: 0 });
  });

  it("unlinks a work once the edition no longer matches it", async () => {
    const linked = async (): Promise<unknown> => [
      (await recordOf(await own()))?.contributed?.work,
      (await recordOf(HOBBIT))?.audio?.map((edition) => edition.id) ?? [],
    ];
    const say = async (title: string): Promise<void> => {
      for (const key of ["a", "b"])
        await state(key, [claimOf({ title, media: "audio" }, [ASIN, PRINT_ISBN])]);
      assert.equal((await fold()).published, 1);
    };
    const id = formatId(await own());
    await say("The Hobbit");
    assert.deepEqual(await linked(), [formatId(HOBBIT), [id]]);
    // Two libraries correct the title.
    await say("Dune");
    assert.deepEqual(await linked(), [undefined, []]);
    await say("The Hobbit");
    assert.deepEqual(await linked(), [formatId(HOBBIT), [id]]);
  });

  it("states a LibriVox recording's facts under the id its import gives it", async () => {
    const recording: Identifier = { scheme: "librivox", value: "47" };
    for (const key of ["a", "b"]) await state(key, [claimOf({ minutes: 9 }, [recording])]);
    await fold();
    const id = await librivoxEditionId("47");
    assert.deepEqual(await lookUp(recording), [formatId(id)]);
    assert.equal((await recordOf(id))?.contributed?.facts.minutes, 9);
  });

  it("deletes a replaced file only after readers have moved on", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    await fold();
    const before = [...objects.keys()].filter((key) => key.includes("/r-"));
    for (const key of ["a", "b"]) await state(key, [claimOf({ minutes: 683 })]);
    await fold(NOW + 60);
    const [old = ""] = before;
    assert.ok(objects.has(old));
    assert.ok((await readClaimManifest(bucket)).retired.some((file) => file.path === old));
    await fold(NOW + 60 + RETIRE_SECONDS);
    assert.equal(objects.has(old), false);
    assert.deepEqual((await readClaimManifest(bucket)).retired, []);
  });

  it("does nothing without a base or the lease, and stops on a manifest it cannot read", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    assert.equal((await fold(NOW, { base: undefined })).stopped, "unloaded");
    assert.equal((await fold(NOW, { lease: async () => false })).stopped, "busy");
    assert.equal((await rows("SELECT * FROM claim_queue")).length, 1);
    // A run that loses its lease publishes no manifest, and the next one does.
    let asked = 0;
    const lost = await fold(NOW, { lease: async () => ++asked === 1 });
    assert.deepEqual(lost, { weighed: 1, published: 1, files: 0, stopped: "busy" });
    assert.equal((await readClaimManifest(bucket)).sequence, sequence);
    assert.equal((await fold()).files, 2);

    for (const bad of ["{", "{}"]) {
      objects.set(CLAIMS_MANIFEST_KEY, new TextEncoder().encode(bad));
      await assert.rejects(fold(), /malformed/);
    }
    // Readers go on with the base alone.
    assert.deepEqual(await lookUp(PRINT_ISBN), [formatId(PRINT)]);
    assert.deepEqual(await lookUp(ASIN), []);
  });

  it("drops a shard's file when its last row goes", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    await fold();
    await db.batch([
      db.prepare("DELETE FROM claim_rows WHERE part = 'i'"),
      db.prepare("UPDATE claim_shards SET version = version + 1 WHERE part = 'i'"),
    ]);
    assert.equal((await fold()).files, 0);
    assert.deepEqual((await readClaimManifest(bucket)).index, []);
  });

  it("runs under its own lease, and not without its bindings", async () => {
    for (const key of ["a", "b"]) await state(key, [claimOf()]);
    assert.equal(await runClaimFold(env(), deps(), "run"), undefined);
    const held = new Map<string, string>();
    const stub = {
      lease: async (name: string, holder: string) => {
        if (held.has(name) && held.get(name) !== holder) return false;
        held.set(name, holder);
        return true;
      },
      renew: async (name: string, holder: string, _now: number, seconds: number) => {
        if (held.get(name) !== holder) return false;
        if (seconds === 0) held.delete(name);
        return true;
      },
    } satisfies Pick<CatalogClaims, "lease" | "renew">;
    const CLAIMS = { getByName: () => stub } as unknown as NonNullable<Env["CLAIMS"]>;
    assert.equal((await runClaimFold({ ...env(), CLAIMS }, deps(), "run"))?.published, 1);
    assert.equal(held.has(CLAIM_LEASE), false);
  });
});

describe("the claims route", () => {
  /**
   * Posts a body signed by a new key pair.
   *
   * @param body - The body.
   * @param registered - Whether the key is registered.
   * @returns The response.
   */
  async function post(body: string, registered = true): Promise<Response> {
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
      "sign",
      "verify",
    ])) as CryptoKeyPair;
    const raw = new Uint8Array(
      (await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer,
    );
    const key = base64Url(raw);
    if (registered) await registerKey(db, await sessionKeyId(raw), key, NOW);
    const url = `https://api.bookclerk.app${CLAIMS_PATH}`;
    const bytes = new TextEncoder().encode(body);
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    const at = deps();
    const text = new TextEncoder().encode(signedText(url, { key, at: at.now() }, digest));
    const signature = new Uint8Array(await crypto.subtle.sign("Ed25519", pair.privateKey, text));
    return handle(
      new Request(url, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          [KEY_HEADER]: key,
          [TIME_HEADER]: String(at.now()),
          [SIGNATURE_HEADER]: base64Url(signature),
        },
        body: bytes,
      }),
      env(),
      at,
    );
  }

  it("answers each claim in its place", async () => {
    const response = await post(seed("edition_claim", "mixed.json"));
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), {
      answers: ["accepted", "refused", "accepted", "refused"],
    });
    // Both good claims are about one edition of one store: the later stays.
    assert.equal((await rows("SELECT * FROM edition_claims")).length, 1);
  });

  it("refuses what is not signed by a registered key, and a body it cannot read", async () => {
    const good = seed("edition_claim", "full.json");
    assert.ok(parseClaimRequest(good).ok);
    assert.equal((await post(good, false)).status, 403);
    const bad = await post("{}");
    assert.equal(bad.status, 400);
    assert.deepEqual(await bad.json(), { error: "shape" });
    assert.deepEqual(await rows("SELECT * FROM edition_claims"), []);
  });
});

describe("the manifest of contributed files", () => {
  it("is empty before the first run", async () => {
    objects.delete(CLAIMS_MANIFEST_KEY);
    assert.deepEqual(await readClaimManifest(bucket), NO_CLAIMS);
    const manifest: ClaimManifest = { ...NO_CLAIMS, sequence: 3 };
    objects.set(CLAIMS_MANIFEST_KEY, claimManifestBytes(manifest));
    assert.deepEqual(await readClaimManifest(bucket), manifest);
  });
});
