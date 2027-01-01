// The `catalog` plugin's own client against this Worker.
//
// The plugin ships copies of the identifier, id and sign-in rules (a guest
// links nothing from here), so this test drives its modules against the
// Worker's code: both sides must normalize, hash, sign and spell ids alike.
// It also pins the answers the plugin's unit tests replay
// (test/fixtures/*.json there) to what the Worker answers today.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { CatalogClient } from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/client.ts";
import { DIRECTORY, SLOT, TITLE_MAP_BYTES, titleRoot } from "./title-index.ts";
import * as plugin from "../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import fixtureEditions from "../../crates/bookclerk-plugins/optional/metadata-catalog/test/fixtures/editions.json" with { type: "json" };
import fixtureLookup from "../../crates/bookclerk-plugins/optional/metadata-catalog/test/fixtures/lookup.json" with { type: "json" };
import fixturePeople from "../../crates/bookclerk-plugins/optional/metadata-catalog/test/fixtures/people.json" with { type: "json" };
import fixtureTitles from "../../crates/bookclerk-plugins/optional/metadata-catalog/test/fixtures/titles.json" with { type: "json" };
import fixtureWorks from "../../crates/bookclerk-plugins/optional/metadata-catalog/test/fixtures/works.json" with { type: "json" };
import { importSecret, signToken, verifyToken } from "./access.ts";
import {
  compareBytes,
  INDEX_SHARDS,
  indexKey,
  indexShard,
  normalize,
  rowCode,
  SCHEMES,
  SOURCE_CODES,
} from "./identifiers.ts";
import { formatId, openLibraryPersonId, openLibraryWorkId, parseId } from "./ids.ts";
import { LIBRIVOX_MANIFEST_KEY } from "./librivox-records.ts";
import { MAX_LOOKUPS } from "./lookup-request.ts";
import { nameFiles, RECORD_LAYOUT, type NameFile } from "./name-files.ts";
import { nameFilePath } from "./name-import.ts";
import { NAME_KINDS, nameKeys, normalizeName } from "./names.ts";
import { buildNameRun, type EntryKind, type NameEntry } from "./name-runs.ts";
import { writeIndexFile, type IndexRow } from "./parquet-index.ts";
import { LINK_NAME, RECORD_KINDS, recordAnswers, recordKey } from "./records.ts";
import { SESSION_SECONDS, SESSION_WORK_BITS, sessionKeyId, sessionText } from "./session.ts";
import { BLOCK, indexPath, MANIFEST_KEY } from "./storage.ts";
import { mutate, rng, seeds } from "./test-support/fuzz.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { translationEntries } from "./translations.ts";
import { FACTS_MANIFEST_KEY } from "./wikidata-facts.ts";
import {
  handle,
  LOOKUP_PATH,
  RECORDS_PATH,
  SESSION_PATH,
  SEARCH_PATH,
  type Deps,
  type Env,
  type RateLimiter,
} from "./worker.ts";

/** Token signing secret used throughout. */
const SECRET = "c".repeat(40);

/** Fixed clock, whole seconds. */
const NOW = 1_796_800_000;

/** The Open Library generation the test publishes. */
const GENERATION = "ol-2026-12-01";

/** The Wikidata generation it publishes. */
const FACTS_GENERATION = "wd-2026-12-02";

/** The wanted book's ISBN. */
const ISBN = "9780593135204";

/** The wanted book's title. */
const TITLE = "Project Hail Mary";

/** Id bytes of the wanted book's audio edition. */
const AUDIO = Uint8Array.from({ length: 16 }, (_, i) => 0xa0 + i);

/** Its identifiers, one of which the plugin has no scheme for. */
const AUDIO_IDS = [
  ["olid", "OL400M"],
  ["isbn", "9781603935470"],
  ["asin", "B08G9PRS1K"],
  ["oclc", "1176322139"],
] as const;

/** How many editions share the wanted ISBN's prefix. */
const NEIGHBOURS = 9;

/** One made-up book of the catalog. */
interface MadeBook {
  /** Its edition's id bytes. */
  readonly edition: Uint8Array;
  /** Its Open Library work id. */
  readonly work: string;
  /** Its Open Library author id. */
  readonly author: string;
}

/** A catalog in memory, read through the Worker. */
interface Published {
  /** The Worker's dependencies. */
  readonly deps: Deps;
  /** The books; the wanted one is `books[WANTED]`. */
  readonly books: readonly MadeBook[];
}

/** Place of the wanted book. */
const WANTED = 5;

/**
 * An article text long enough for the catalog to keep.
 *
 * @param what - What the text is.
 * @param i - The book's place.
 * @returns At least 200 characters.
 */
function articleText(what: string, i: number): string {
  return `${what} of book ${i}. ${"It goes on for a while. ".repeat(9)}`.trim();
}

/**
 * Publishes nine books whose ISBN keys share one prefix and whose title
 * keys share another.
 *
 * @returns The catalog.
 */
async function publish(): Promise<Published> {
  const rand = rng(11);
  const titleRand = rng(12);
  const random16 = (from = rand): Uint8Array =>
    Uint8Array.from({ length: 16 }, () => Math.floor(from() * 256));
  const wantedKey = await indexKey({ scheme: "isbn", value: ISBN });
  const [titleKey] = await nameKeys("title", TITLE);
  assert.ok(titleKey !== undefined);
  /** Another key under the prefix of `like`. */
  const beside = (like: Uint8Array, from: () => number): Uint8Array => {
    const key = random16(from);
    key.set(like.subarray(0, 2));
    key[2] = ((like[2] ?? 0) & 0xf0) | ((key[2] ?? 0) & 0x0f);
    return key;
  };
  const books: MadeBook[] = [];
  const rows: IndexRow[] = [];
  const titleRows: IndexRow[] = [];
  const entries: NameEntry[] = [];
  const facts: NameEntry[] = [];
  for (let i = 0; i < NEIGHBOURS; i++) {
    const wanted = i === WANTED;
    const book = { edition: random16(), work: `OL${100 + i}W`, author: `OL${200 + i}A` };
    books.push(book);
    rows.push({
      key: wanted ? wantedKey : beside(wantedKey, rand),
      scheme: SCHEMES.isbn,
      cid: book.edition,
    });
    const work = await openLibraryWorkId(book.work);
    titleRows.push({
      key: wanted ? titleKey.key : beside(titleKey.key, titleRand),
      scheme: NAME_KINDS.title,
      cid: work.bytes,
    });
    const author = await openLibraryPersonId(book.author);
    const entry = (id: Uint8Array, kind: EntryKind, data: unknown): NameEntry => ({
      key: recordKey(id),
      name: typeof data === "string" ? data : JSON.stringify(data),
      kind,
      cid: id,
    });
    entries.push(
      entry(book.edition, RECORD_KINDS.edition, {
        title: wanted ? TITLE : `Neighbour ${i}`,
        ...(wanted ? { subtitle: "A Novel" } : {}),
        publishers: ["Ballantine Books"],
        published: "May 4, 2021",
        media: "print",
        pages: 496,
        work: formatId(work),
        authors: [formatId(author)],
        series: [],
        inSeries: [],
        languages: ["eng"],
        covers: [11200092],
        identifiers: [
          ["olid", `OL${300 + i}M`],
          ["isbn", wanted ? ISBN : "9780306406157"],
          ["oclc", "1176322138"],
        ],
      }),
      entry(work.bytes, RECORD_KINDS.work, {
        title: wanted ? TITLE : `Neighbour ${i}`,
        authors: [formatId(author)],
        subjects: ["Astronauts"],
      }),
      { ...entry(work.bytes, RECORD_KINDS.editionOf, LINK_NAME), cid: book.edition },
      ...(wanted
        ? [
            { ...entry(work.bytes, RECORD_KINDS.editionOf, LINK_NAME), cid: AUDIO },
            {
              ...entry(work.bytes, RECORD_KINDS.audioEdition, { audio: AUDIO_IDS }),
              cid: AUDIO,
            },
          ]
        : []),
      entry(work.bytes, RECORD_KINDS.workDescription, {
        text: `Description ${i}.`,
        source: "openlibrary",
      }),
      entry(author.bytes, RECORD_KINDS.person, {
        name: wanted ? "Andy Weir" : `Author ${i}`,
        alternateNames: wanted ? ["Weir, Andy"] : [],
      }),
    );
    const credit = { article: `Article ${i}`, revision: `${1000 + i}`, licence: "CC-BY-SA-4.0" };
    facts.push(
      entry(work.bytes, RECORD_KINDS.workFacts, {
        qid: `Q${10 + i}`,
        authors: [],
        series: [{ qid: "Q9", label: "Hail Mary", ordinal: "1" }],
        genres: [{ qid: "Q8", label: "science fiction" }],
        awards: [],
        published: "2021-05-04",
      }),
      entry(work.bytes, RECORD_KINDS.workPlot, { text: articleText("Plot", i), ...credit }),
      entry(author.bytes, RECORD_KINDS.personBio, { text: articleText("Biography", i), ...credit }),
    );
  }
  const objects = new Map<string, Uint8Array>();
  const indexSizes = Array.from({ length: INDEX_SHARDS }, () => 0);
  for (const [key, list] of [
    [wantedKey, rows],
    [titleKey.key, titleRows],
  ] as const) {
    const shard = indexShard(key);
    assert.equal(indexSizes[shard], 0, "the two prefixes fall in different files");
    list.sort((a, b) => compareBytes(a.key, b.key));
    const index = new Uint8Array(writeIndexFile(list, 500));
    objects.set(indexPath(GENERATION, shard), index);
    indexSizes[shard] = index.length;
  }
  const recordFiles = (list: NameEntry[], pathOf: (part: number) => string): NameFile[] =>
    [...nameFiles(buildNameRun(list), 1000, undefined, RECORD_LAYOUT)].map(
      ({ first, bytes }, i) => {
        const path = pathOf(i);
        objects.set(path, bytes);
        return { path, first, size: bytes.length };
      },
    );
  const json = (value: unknown): Uint8Array => new TextEncoder().encode(JSON.stringify(value));
  objects.set(
    MANIFEST_KEY,
    json({
      version: 1,
      generation: GENERATION,
      indexSizes,
      names: { names: [], sounds: [] },
      records: recordFiles(entries, (part) => nameFilePath(GENERATION, "records", 0, part)),
    }),
  );
  objects.set(
    FACTS_MANIFEST_KEY,
    json({
      version: 1,
      generation: FACTS_GENERATION,
      files: [],
      records: recordFiles(
        facts,
        (part) => `wikidata/${FACTS_GENERATION}/records/000-00${part}.parquet`,
      ),
    }),
  );
  return {
    books,
    deps: {
      bucket: memoryBucket(objects),
      readRange: memoryRanges(),
      readBlock: (path, index, _size, count) => {
        const bytes = objects.get(path);
        assert.ok(bytes !== undefined, `missing ${path}`);
        return Promise.resolve(bytes.subarray(index * BLOCK, (index + count) * BLOCK));
      },
      now: () => NOW,
    },
  };
}

/**
 * Bindings whose rate limits always allow and record the keys they saw.
 *
 * @param seen - Receives each key counted.
 * @returns The bindings.
 */
function bindings(seen: string[]): Env {
  const limiter: RateLimiter = {
    limit: ({ key }) => {
      seen.push(key);
      return Promise.resolve({ success: true });
    },
  };
  return {
    TOKEN_SECRET: SECRET,
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
    B2_BUCKET: "unused",
    B2_KEY_ID: "unused",
    B2_APPLICATION_KEY: "unused",
  };
}

describe("the catalog plugin's client", () => {
  it("shares the Worker's constants, spellings, keys and ids", async () => {
    assert.deepEqual(plugin.PATHS, {
      session: SESSION_PATH,
      search: SEARCH_PATH,
      lookup: LOOKUP_PATH,
      records: RECORDS_PATH,
    });
    assert.equal(plugin.MAX_PREFIXES, MAX_LOOKUPS);
    assert.equal(plugin.SESSION_WORK_BITS, SESSION_WORK_BITS);
    for (const [scheme, code] of Object.entries(plugin.SCHEMES))
      assert.equal(code, SCHEMES[scheme as keyof typeof plugin.SCHEMES]);
    const url = `${plugin.ORIGIN}${SESSION_PATH}`;
    assert.equal(
      plugin.sessionText(url, "k", 5, 7),
      sessionText(url, { key: "k", at: 5, nonce: 7 }),
    );
    const samples = [
      ["isbn", "0-593-13520-2"],
      ["isbn", "978-0-593-13520-4"],
      ["isbn", "080442957X"],
      ["isbn", "9780593135205"],
      ["isbn", "9771234567898"],
      ["asin", " b08g9prs1k "],
      ["asin", "B08G9PRS1"],
      ["olid", "OL32091245M"],
      ["olid", "OL0M"],
    ] as const;
    for (const [scheme, raw] of samples) {
      const theirs = normalize(scheme, raw);
      const ours =
        scheme === "isbn"
          ? plugin.normalizeIsbn(raw)
          : scheme === "asin"
            ? plugin.normalizeAsin(raw)
            : plugin.normalizeOlid(raw, "M");
      assert.equal(ours, theirs?.value, `${scheme} ${raw}`);
      if (theirs !== undefined && ours !== undefined)
        assert.equal(
          await plugin.indexKey({ scheme, value: ours }),
          recordKey(await indexKey(theirs)),
        );
    }
    const librivox = normalize("librivox", " 47 ");
    assert.ok(librivox !== undefined);
    const ours = plugin.normalizeSource("librivox: 47");
    assert.equal(ours, `librivox:${librivox.value}`);
    assert.deepEqual(plugin.SOURCE_SCHEMES, SOURCE_CODES);
    assert.equal(rowCode(librivox), SOURCE_CODES.edition);
    assert.equal(
      await plugin.indexKey({ scheme: "source", level: "edition", value: ours }),
      recordKey(await indexKey(librivox)),
    );
    const work = await openLibraryWorkId("OL21745884W");
    assert.equal(await plugin.openLibraryCatalogId("W", "OL21745884W"), formatId(work));
    const person = await openLibraryPersonId("OL7234434A");
    assert.equal(await plugin.openLibraryCatalogId("P", "OL7234434A"), formatId(person));
    const text = formatId(work);
    assert.equal(
      plugin.catalogIdHex(text, "W"),
      recordKey(parseId(text)?.bytes ?? new Uint8Array()),
    );
  });

  it("normalizes and hashes titles as the import does", async () => {
    assert.equal(plugin.TITLE_SCHEME, NAME_KINDS.title);
    const rand = rng(23);
    const corpus = seeds("names").map(([, text]) => text);
    const samples = [...corpus, "The A", "&", "", "x".repeat(499) + " yz", "😀".repeat(1200)];
    for (let i = 0; i < 2000; i++) {
      const raw = samples[i % samples.length] ?? "";
      const text =
        i < samples.length ? raw : mutate(rand, raw, [" ", "&", "The ", "ß", "́", "\ud83d"]);
      assert.equal(plugin.normalizeTitle(text), normalizeName(text), JSON.stringify(text));
      if (i >= 200) continue;
      const [theirs] = await nameKeys("title", text);
      assert.equal(await plugin.titleKey(text), theirs && recordKey(theirs.key));
    }
  });

  it("reads a translated work's original", async () => {
    const work = await openLibraryWorkId("OL2W");
    const original = await openLibraryWorkId("OL1W");
    const link = { work: work.bytes, original: original.bytes, item: "Q90" };
    const answers = recordAnswers(translationEntries(link));
    const prefixes = answers.map((a) => plugin.prefixOf(plugin.catalogIdHex(a.id, "W") ?? ""));
    const body: unknown = JSON.parse(
      JSON.stringify({ records: Object.fromEntries(prefixes.map((p, i) => [p, [answers[i]]])) }),
    );
    const { records } = plugin.parseRecords(body, new Set(prefixes));
    assert.equal(records.get(formatId(work))?.original, formatId(original));
    assert.equal(records.get(formatId(original))?.original, undefined);
    assert.equal(records.size, 2);
  });

  it("signs in and reads what its unit tests replay", async () => {
    const { deps, books } = await publish();
    const seen: string[] = [];
    const env = bindings(seen);
    const bodies: unknown[] = [];
    let key: string | undefined;
    const client = new CatalogClient({
      now: () => NOW * 1000,
      fetch: async (url, init) => {
        const request = new Request(url, init as unknown as RequestInit);
        const response = await handle(request, env, deps);
        const body = (await response.clone().json()) as Record<string, unknown>;
        if (url.endsWith(SESSION_PATH)) {
          assert.equal(body["expires_in"], SESSION_SECONDS);
          const header = `Bearer ${String(body["token"])}`;
          const token = await verifyToken(await importSecret(SECRET), header, NOW);
          assert.equal(token?.tier, "basic");
          key = token?.key;
          const sent = JSON.parse(init.body as string) as { key: string };
          const raw = Uint8Array.from(
            atob(sent.key.replaceAll("-", "+").replaceAll("_", "/")),
            (c) => c.charCodeAt(0),
          );
          assert.equal(key, await sessionKeyId(raw));
        } else bodies.push(body);
        return response;
      },
    });
    const wanted = books[WANTED];
    assert.ok(wanted !== undefined);
    const isbnKey = await plugin.indexKey({ scheme: "isbn", value: ISBN });
    const rows = await client.rows(isbnKey);
    assert.equal(rows.length, NEIGHBOURS);
    assert.equal(rows.find((r) => r.key === isbnKey)?.cid, recordKey(wanted.edition));

    const { records: editions } = await client.records(
      rows.map((r) => plugin.catalogId("E", r.cid)),
      "E",
      [],
    );
    const edition = editions.get(plugin.catalogId("E", recordKey(wanted.edition)));
    assert.equal(edition?.name, "Project Hail Mary");
    const { records: works } = await client.records(
      [...editions.values()].flatMap((e) => e.work ?? []),
      "W",
      [],
    );
    const work = works.get(edition?.work ?? "");
    assert.equal(work?.plot?.text, articleText("Plot", WANTED));
    assert.deepEqual(work?.audio, [
      {
        id: plugin.catalogId("E", recordKey(AUDIO)),
        identifiers: AUDIO_IDS.slice(0, 3).map(([scheme, value]) => ({ scheme, value })),
      },
    ]);
    assert.deepEqual(work?.genres, ["science fiction", "Astronauts"]);
    assert.deepEqual(work?.series, [{ name: "Hail Mary", place: "1" }]);
    const { records: people } = await client.records(
      [...editions.values()].flatMap((e) => e.authors),
      "P",
      [],
    );
    const author = people.get(edition?.authors[0] ?? "");
    assert.equal(author?.name, "Andy Weir");
    assert.equal(author?.bio?.text, articleText("Biography", WANTED));

    const titleKey = await plugin.titleKey(TITLE);
    assert.ok(titleKey !== undefined);
    const titled = await client.rows(titleKey);
    assert.equal(titled.length, NEIGHBOURS);
    assert.equal(
      titled.find((r) => r.key === titleKey && r.scheme === plugin.TITLE_SCHEME)?.cid,
      plugin.catalogIdHex(work?.id ?? "", "W"),
    );

    // One sign-in, and every read counted against its key.
    assert.deepEqual(seen, [key, key, key, key, key]);
    assert.deepEqual(bodies, [
      fixtureLookup,
      fixtureEditions,
      fixtureWorks,
      fixturePeople,
      fixtureTitles,
    ]);
  });
});

it("serves one authenticated title prefix and falls back as a whole", async () => {
  const { deps } = await publish();
  const seen: string[] = [];
  const root = await titleRoot(GENERATION, FACTS_GENERATION);
  const env = { ...bindings(seen), TITLE_INDEX: root };
  const token = await signToken(await importSecret(SECRET), {
    key: "reader",
    tier: "basic",
    expires: NOW + 3600,
  });
  const prefix = Object.keys(fixtureTitles.rows)[0];
  assert.ok(prefix);
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      ...fixtureTitles,
      generation: "v2",
      titles: [
        ...Object.values(fixtureWorks.records).flat(),
        ...Object.values(fixturePeople.records).flat(),
      ],
    }),
  );
  const directory = new Uint8Array(DIRECTORY);
  const slot = Number.parseInt(prefix.slice(3), 16) * SLOT;
  new DataView(directory.buffer).setUint32(slot, DIRECTORY);
  new DataView(directory.buffer).setUint32(slot + 4, bytes.length);
  directory.set(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), slot + 8);
  let reads = 0;
  const requests: string[] = [];
  const key = await plugin.titleKey(TITLE);
  assert.ok(key);
  let now = NOW;
  let broken = "";
  let failures = 0;
  const run = async (index: string) => {
    requests.length = 0;
    const client = new CatalogClient({
      workBits: 0,
      fetch: async (url, init) => {
        if (url.endsWith(SESSION_PATH)) return Response.json({ token, expires_in: 3600 });
        requests.push(String(init.body));
        return handle(
          new Request(url, init as unknown as RequestInit),
          { ...env, TITLE_INDEX: index },
          {
            ...deps,
            now: () => now,
            bucket: {
              ...deps.bucket,
              get: async (path, range) => {
                if (path === broken) {
                  failures++;
                  throw new Error("unavailable optional source");
                }
                return deps.bucket.get(path, range);
              },
            },
            readRange: async (path, offset, length) => {
              if (path === root + "/shards.bin") return new Uint8Array(TITLE_MAP_BYTES).fill(1);
              assert.equal(path, "titles/objects/v2/" + "01".repeat(32) + ".bin");
              reads++;
              return (offset === 0 ? directory : bytes).slice(0, length);
            },
          },
        );
      },
    });
    return client.titles(key);
  };
  const old = await run("stale");
  assert.equal(old.records, undefined);
  assert.equal(reads, 0);
  const page = await run(root);
  assert.deepEqual(page.rows, old.rows);
  assert.ok(page.records?.size);
  assert.equal(reads, 2);
  assert.deepEqual(requests, [JSON.stringify({ prefixes: [prefix] })]);
  assert.equal(seen.length, 2);
  // Use the root that would match if a failed read were confused with an absent source.
  now += 301;
  broken = FACTS_MANIFEST_KEY;
  assert.deepEqual(await run(await titleRoot(GENERATION)), old);
  now += 301;
  broken = LIBRIVOX_MANIFEST_KEY;
  assert.deepEqual(await run(root), old);
  assert.equal(failures, 2);
  assert.equal(reads, 2);
  now += 301;
  broken = "";
  bytes.fill(0);
  assert.deepEqual(await run(root), old);
  directory.fill(0);
  assert.deepEqual(await run(root), old);
});
