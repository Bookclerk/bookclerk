// Small updates of Open Library: an import of changes over a base must
// answer as a full import of the newer dump does. The oracle is that full
// import, read through the same functions the Worker reads with.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parquetReadObjects } from "hyparquet";

import { overlayRecords, settledKeys } from "./changes.ts";
import { indexKey, INDEX_SHARDS } from "./identifiers.ts";
import {
  formatId,
  openLibraryEditionId,
  openLibraryPersonId,
  openLibraryWorkId,
  type CatalogId,
} from "./ids.ts";
import type { NameEntry } from "./name-runs.ts";
import { nameForms } from "./names.ts";
import { changedSince } from "./ol-dump.ts";
import {
  generationDay,
  checkGenerationStep,
  claimPath,
  earlierAttempts,
  publishStep,
  RETIRE_SECONDS,
  retireStep,
  runImport,
  type ImportParams,
  type Store,
} from "./ol-import.ts";
import {
  ATTEMPTS,
  datedDump,
  planImport,
  startOpenLibrary,
  type ImportStarter,
} from "./ol-schedule.ts";
import { keyPrefix } from "./parquet-index.ts";
import { RECORD_KINDS, recordKey } from "./records.ts";
import { overlaidRows } from "./scripts/catalog-source.ts";
import {
  FooterCache,
  generations,
  lookupNames,
  lookupPrefixes,
  lookupRecords,
  MANIFEST_KEY,
  manifestVersion,
  parseManifest,
  readRecord,
  type BlockReader,
  type Manifest,
} from "./storage.ts";
import { memorySource, MemoryStore, runner, storedGzip } from "./test-support/import.ts";
import { OPEN_LIBRARY_CRON, scheduleOpenLibrary } from "./worker.ts";
import type { CatalogBucket } from "./bucket.ts";
import { env as bindings } from "cloudflare:test";

/** The base's dump day in these tests. */
const BASE_DAY = "2026-11-30";

/** A record of the made-up library: its type, key, day changed and body. */
interface Row {
  /** Dump type. */
  readonly type: "edition" | "work" | "author" | "delete" | "redirect";
  /** Record key. */
  readonly key: string;
  /** Day it last changed. */
  readonly day: string;
  /** Its JSON. */
  readonly body: unknown;
}

/**
 * One dump of a library's rows of some types.
 *
 * @param library - The rows.
 * @param types - The types kept.
 * @returns The gzip file.
 */
function dump(library: readonly Row[], types: readonly Row["type"][]): Uint8Array {
  const lines = library
    .filter((r) => types.includes(r.type))
    .map((r) => `/type/${r.type}\t${r.key}\t2\t${r.day}T01:02:03.4\t${JSON.stringify(r.body)}\n`);
  return storedGzip(new TextEncoder().encode(lines.join("")), 4_000);
}

/**
 * A made-up LCCN.
 *
 * @param n - Its number.
 * @returns It, normalized.
 */
function lccn(n: number): string {
  return String(85_000_000 + n);
}

/**
 * An edition.
 *
 * @param n - Its number.
 * @param work - Its work's number.
 * @param title - Its title.
 * @param day - Day it changed.
 * @param extra - More fields.
 * @returns The row.
 */
function editionRow(n: number, work: number, title: string, day: string, extra = {}): Row {
  const body = { title, works: [{ key: `/works/OL${work}W` }], lccn: [lccn(n)], ...extra };
  return { type: "edition", key: `/books/OL${n}M`, day, body };
}

/**
 * A work.
 *
 * @param n - Its number.
 * @param title - Its title.
 * @param day - Day it changed.
 * @param extra - More fields.
 * @returns The row.
 */
function workRow(n: number, title: string, day: string, extra = {}): Row {
  const body = { title, authors: [{ author: { key: `/authors/OL${n}A` } }], ...extra };
  return { type: "work", key: `/works/OL${n}W`, day, body };
}

/**
 * An author.
 *
 * @param n - Their number.
 * @param name - Their name.
 * @param day - Day the record changed.
 * @returns The row.
 */
function authorRow(n: number, name: string, day: string): Row {
  return { type: "author", key: `/authors/OL${n}A`, day, body: { name } };
}

/** Days before and after the base's dump. */
const [OLD, NEW] = ["2020-01-01", "2026-12-15"];

/** The library when the base was made. */
const BEFORE: readonly Row[] = [
  ...Array.from({ length: 30 }, (_, i) => editionRow(i + 1, i + 1, `Book ${i + 1}`, OLD)),
  ...Array.from({ length: 30 }, (_, i) =>
    workRow(i + 1, `Book ${i + 1}`, OLD, { description: `About ${i + 1}` }),
  ),
  ...Array.from({ length: 30 }, (_, i) => authorRow(i + 1, `Writer ${i + 1}`, OLD)),
  // Work 1 has a recording as well.
  editionRow(101, 1, "Book 1", OLD, { physical_format: "Audio CD", isbn_13: ["9780306406157"] }),
];

/** What happened to it by the next dump, by key. */
const EDITS: ReadonlyMap<string, Row> = new Map(
  [
    // Edition 2 gets another title and LCCN; work 3 loses its description.
    editionRow(2, 2, "Second Book", NEW, { lccn: [lccn(9002)] }),
    workRow(3, "Third Book", NEW),
    authorRow(4, "Renamed Writer", NEW),
    // The recording of work 1 turns out to be print.
    editionRow(101, 1, "Book 1", NEW, { physical_format: "Paperback", isbn_13: ["9780306406157"] }),
    // Edition 5 is deleted, and work 6 and its author are merged into others.
    { type: "delete", key: "/books/OL5M", day: NEW, body: {} },
    { type: "redirect", key: "/works/OL6W", day: NEW, body: { location: "/works/OL7W" } },
    { type: "redirect", key: "/authors/OL6A", day: NEW, body: { location: "/authors/OL7A" } },
    // A new book, and a new edition of an old one.
    editionRow(200, 200, "New Book", NEW),
    workRow(200, "New Book", NEW),
    authorRow(200, "New Writer", NEW),
    editionRow(201, 8, "Book 8", NEW),
  ].map((r): [string, Row] => [r.key, r as Row]),
);

/** The library at the next dump. */
const AFTER: readonly Row[] = [
  ...BEFORE.map((r) => EDITS.get(r.key) ?? r),
  ...[...EDITS.values()].filter((r) => !BEFORE.some((b) => b.key === r.key)),
];

/** URLs of a day's dumps, which these tests never fetch. */
const urls = (day: string): Pick<ImportParams, "url" | "authorsUrl" | "worksUrl"> => ({
  url: datedDump("editions", day),
  authorsUrl: datedDump("authors", day),
  worksUrl: datedDump("works", day),
});

/**
 * Imports a library, whole or as changes.
 *
 * @param store - The bucket.
 * @param params - The import's parameters.
 * @param library - The library at the dump.
 * @returns The import's summary.
 */
function importLibrary(
  store: Store,
  params: ImportParams,
  library: readonly Row[],
): ReturnType<typeof runImport> {
  const source = (types: readonly Row["type"][]) => memorySource(dump(library, types));
  return runImport(
    params,
    runner(),
    store,
    source(["edition"]),
    { inputFetch: 65_536, maxOutput: 8_192, maxCarry: 4_096 },
    params.generation,
    source(["author"]),
    source(["work"]),
    params.changes === undefined ? [] : [source(["delete"]), source(["redirect"])],
  );
}

/**
 * The live manifest of a bucket.
 *
 * @param store - The bucket.
 * @returns The manifest.
 */
function live(store: MemoryStore): Manifest {
  const manifest = parseManifest(
    JSON.parse(new TextDecoder().decode(store.objects.get(MANIFEST_KEY))),
  );
  assert.ok(manifest);
  return manifest;
}

/**
 * Reads blocks from a bucket in memory.
 *
 * @param store - The bucket.
 * @returns The reader.
 */
function blocks(store: MemoryStore): BlockReader {
  return async (path, index, _size, count) => {
    const bytes = store.objects.get(path);
    assert.ok(bytes, path);
    return bytes.slice(index * 65_536, (index + count) * 65_536);
  };
}

/** A base with one generation of changes over it, and the full import they must equal. */
async function updated(): Promise<{ store: MemoryStore; full: MemoryStore }> {
  const store = new MemoryStore();
  await importLibrary(store, { generation: `ol-${BASE_DAY}`, ...urls(BASE_DAY) }, BEFORE);
  const plan = planImport(live(store), "2026-12-31");
  assert.ok(plan);
  const summary = await importLibrary(store, plan, AFTER);
  // Only what changed was read.
  assert.deepEqual(
    [summary.editions, summary.works, summary.people, summary.removed],
    [4, 2, 2, 3],
  );
  const full = new MemoryStore();
  await importLibrary(full, { generation: "ol-2026-12-31", ...urls("2026-12-31") }, AFTER);
  return { store, full };
}

/** Every id either library holds. */
async function everyId(): Promise<CatalogId[]> {
  const olids = new Set([...BEFORE, ...AFTER].map((r) => r.key.split("/")[2] ?? ""));
  return Promise.all(
    [...olids].map((olid) =>
      olid.endsWith("M")
        ? openLibraryEditionId(olid)
        : olid.endsWith("W")
          ? openLibraryWorkId(olid)
          : openLibraryPersonId(olid),
    ),
  );
}

describe("an import of changes", () => {
  it("answers every record as a full import of the newer dump does", async () => {
    const { store, full } = await updated();
    const [manifest, oracle] = [live(store), live(full)];
    assert.equal(manifestVersion(manifest), `ol-${BASE_DAY}+ol-2026-12-31-changes`);
    assert.equal(manifestVersion(oracle), "ol-2026-12-31");
    assert.equal(generations(manifest).length, 2);
    const fifth = recordKey((await openLibraryWorkId("OL5W")).bytes);
    const deleted = formatId(await openLibraryEditionId("OL5M"));
    let compared = 0;
    for (const { bytes } of await everyId()) {
      const key = recordKey(bytes);
      const got = await readRecord(key, manifest, blocks(store), new FooterCache());
      const want = await readRecord(key, oracle, blocks(full), new FooterCache());
      // A work whose record is gone is still named by its edition, which
      // the full import knows from the edition alone.
      if (want?.data === undefined) assert.equal(got?.data, undefined, key);
      else {
        // Work 5 lists its deleted edition until the next full import.
        const listed = key === fifth ? { editions: [deleted] } : {};
        assert.deepEqual(got, { ...want, ...listed }, key);
        compared++;
      }
      const prefix = keyPrefix(bytes);
      const byPrefix = await lookupRecords([prefix], manifest, blocks(store), new FooterCache());
      const record = byPrefix.get(prefix)?.records.find((r) => r.id === got?.id);
      assert.deepEqual(record, got, key);
    }
    assert.ok(compared > 85, String(compared));
  });

  it("finds everything the full import finds, by identifier and by name", async () => {
    const { store, full } = await updated();
    const [manifest, oracle] = [live(store), live(full)];
    for (const n of [2, 9002, 200, 201, 30]) {
      const value = lccn(n);
      const key = await indexKey({ scheme: "lccn", value });
      const prefix = keyPrefix(key);
      const read = async (m: Manifest, s: MemoryStore): Promise<string[]> =>
        ((await lookupPrefixes([prefix], m, blocks(s), new FooterCache())).get(prefix) ?? []).map(
          (r) => `${recordKey(r.key)} ${r.scheme} ${recordKey(r.cid)}`,
        );
      const [got, want] = [await read(manifest, store), await read(oracle, full)];
      assert.ok(got.length > 0, value);
      for (const row of want) assert.ok(got.includes(row), value);
      assert.deepEqual(got, [...new Set(got)].sort(), value);
      // An LCCN taken off an edition leads to it until the next full import.
      if (n === 2) assert.ok(got.length > want.length);
    }
    for (const [title, count] of [
      ["Second Book", 1],
      ["New Book", 1],
      ["Book 9", 1],
    ] as const) {
      const key = nameForms("title", title)?.normalized ?? "";
      const request = { set: "names", keys: [key], limit: 10 } as const;
      const found = await lookupNames(
        request as unknown as Parameters<typeof lookupNames>[0],
        manifest,
        blocks(store),
        new FooterCache(),
      );
      assert.equal(found.filter((e) => e.key === key).length, count, title);
    }
  });

  it("gives a pack the same records, one file at a time", async () => {
    const { store, full } = await updated();
    const rowsOf = async function* (
      s: MemoryStore,
      m: Pick<Manifest, "records">,
    ): AsyncGenerator<Record<string, unknown>> {
      for (const { path } of m.records) {
        const buffer = s.objects.get(path)!.slice().buffer;
        const file = {
          byteLength: buffer.byteLength,
          slice: (a: number, b?: number) => buffer.slice(a, b),
        };
        yield* await parquetReadObjects({ file, utf8: false });
      }
    };
    const own = async (rows: AsyncIterable<Record<string, unknown>>): Promise<string[]> => {
      const out: string[] = [];
      for await (const r of rows)
        if ([1, 2, 3, 5, 6, 30].includes(Number(r["kind"])))
          out.push(`${String(r["key"])} ${String(r["kind"])} ${String(r["name"])}`);
      return out.sort();
    };
    const manifest = live(store);
    assert.ok(manifest.changes);
    const got = await own(overlaidRows(rowsOf(store, manifest), rowsOf(store, manifest.changes)));
    assert.deepEqual(got, await own(rowsOf(full, live(full))));
  });

  it("replaces the changes before it, and a full import replaces both", async () => {
    const { store } = await updated();
    const next = planImport(live(store), "2027-01-31");
    assert.ok(next?.changes);
    // Still everything since the base, not since the last changes.
    assert.deepEqual(next.changes, { base: `ol-${BASE_DAY}`, since: "2026-11-28" });
    await importLibrary(store, next, AFTER);
    assert.equal(live(store).changes?.generation, "ol-2027-01-31-changes");
    assert.deepEqual(
      live(store).retired?.map((r) => r.generation),
      ["ol-2026-12-31-changes"],
    );
    const whole = planImport(live(store), "2027-02-28");
    assert.ok(whole);
    assert.equal(whole.changes, undefined);
    await importLibrary(store, whole, AFTER);
    assert.equal(manifestVersion(live(store)), "ol-2027-02-28");
    assert.deepEqual(
      live(store).retired?.map((r) => r.generation),
      ["ol-2026-12-31-changes", `ol-${BASE_DAY}`, "ol-2027-01-31-changes"],
    );
  });

  it("refuses a base that is not live, at the start and at the end", async () => {
    const { store } = await updated();
    await assert.rejects(checkGenerationStep(store, "ol-x", "i", "ol-other"), /not live/);
    await assert.rejects(checkGenerationStep(store, "ol-2026-12-31-changes", "i"), /is live/);
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    await assert.rejects(
      publishStep(store, "ol-y", sizes, undefined, undefined, "ol-other"),
      /not live any more/,
    );
    assert.equal(live(store).changes?.generation, "ol-2026-12-31-changes");
  });

  it("refuses to replace what a later dump gave", async () => {
    const store = new MemoryStore();
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    const publish = (generation: string, base?: string): Promise<void> =>
      publishStep(store, generation, sizes, undefined, undefined, base);
    await publish("ol-2026-11-30");
    await publish("ol-2027-01-31-changes", "ol-2026-11-30");
    // An import that was delayed, of changes and of everything.
    await assert.rejects(publish("ol-2026-12-31-changes", "ol-2026-11-30"), /later dump/);
    await assert.rejects(publish("ol-2026-12-31"), /later dump/);
    assert.equal(manifestVersion(live(store)), "ol-2026-11-30+ol-2027-01-31-changes");
    // The same dump again, and a later one.
    await publish("ol-2027-01-31-changes-try2", "ol-2026-11-30");
    await publish("ol-2027-02-28");
    assert.equal(manifestVersion(live(store)), "ol-2027-02-28");
  });
});

describe("replaced generations", () => {
  it("are deleted two weeks later, with the attempts that failed, and nothing else", async () => {
    const store = new MemoryStore();
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    for (const g of ["ol-a", "ol-b", "ol-b-try2", "ol-b-try3", "ol-other"])
      for (const set of ["index", "names", "records", "import"])
        await store.put(`${set}/${g}/x`, Uint8Array.of(1));
    await store.put(claimPath("ol-a"), Uint8Array.of(1));
    await publishStep(store, "ol-a", sizes, undefined, undefined, undefined, 1_000);
    await publishStep(store, "ol-b-try3", sizes, undefined, undefined, undefined, 2_000);
    // A retried step lists nothing twice.
    await publishStep(store, "ol-b-try3", sizes, undefined, undefined, undefined, 2_500);
    const names = (): string[] => (live(store).retired ?? []).map((r) => r.generation);
    assert.deepEqual(names(), ["ol-a", "ol-b", "ol-b-try2"]);
    assert.ok(await retireStep(store, 2_000 + RETIRE_SECONDS - 1));
    assert.ok(store.objects.has("index/ol-a/x"));
    let steps = 0;
    while (!(await retireStep(store, 2_000 + RETIRE_SECONDS))) steps++;
    assert.ok(steps > 0);
    assert.deepEqual(names(), []);
    const left = [...store.objects.keys()].filter((k) => /^(index|names|records|import)\//.test(k));
    const kept = ["ol-b-try3", "ol-other"].flatMap((g) =>
      ["index", "names", "records", "import"].map((set) => `${set}/${g}/x`),
    );
    assert.deepEqual(left.sort(), kept.sort());
    assert.ok(store.objects.has(claimPath("ol-a")));
  });

  it("are taken off the list without undoing what another import published meanwhile", async () => {
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    const publish = (store: MemoryStore, generation: string, now: number): Promise<void> =>
      publishStep(store, generation, sizes, undefined, undefined, undefined, now);
    /** Publishes another generation while the replaced files are deleted. */
    class Interleaved extends MemoryStore {
      /** Deletes objects, then publishes. */
      override async delete(keys: string[]): Promise<void> {
        await super.delete(keys);
        await publish(this, "ol-c", 3_000);
      }
    }
    const store = new Interleaved();
    await publish(store, "ol-a", 1_000);
    await publish(store, "ol-b", 2_000);
    await store.put("index/ol-a/x", Uint8Array.of(1));
    while (!(await retireStep(store, 2_000 + RETIRE_SECONDS)));
    assert.equal(live(store).generation, "ol-c");
    assert.deepEqual(live(store).retired, [{ generation: "ol-b", at: 3_000 }]);
    assert.equal(store.leases.size, 0);
  });

  it("do not become live again when a step is retried late", async () => {
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    const store = new MemoryStore();
    await publishStep(store, "ol-a", sizes);
    await publishStep(store, "ol-b", sizes);
    await assert.rejects(publishStep(store, "ol-a", sizes), /replaced already/);
    assert.equal(live(store).generation, "ol-b");
  });

  it("leave out a base that is named like an earlier attempt", async () => {
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    const store = new MemoryStore();
    await publishStep(store, "ol-2026-12-01", sizes);
    const over = "ol-2026-12-01-try2";
    await publishStep(store, over, sizes, undefined, undefined, "ol-2026-12-01");
    assert.equal(manifestVersion(live(store)), `ol-2026-12-01+${over}`);
    assert.equal(live(store).retired, undefined);
  });

  it("wait while another import changes the manifest", async () => {
    const sizes = Array.from({ length: 256 }, () => new Array<number>(INDEX_SHARDS / 256).fill(0));
    const store = new MemoryStore();
    await publishStep(store, "ol-a", sizes, undefined, undefined, undefined, 1_000);
    await publishStep(store, "ol-b", sizes, undefined, undefined, undefined, 2_000);
    await store.lease("leases/manifest", "another", 600);
    const before = live(store);
    await assert.rejects(publishStep(store, "ol-c", sizes), /another import/);
    await assert.rejects(retireStep(store, 2_000 + RETIRE_SECONDS), /another import/);
    assert.deepEqual(live(store), before);
    await store.lease("leases/manifest", "another", 0);
    assert.ok(await retireStep(store, 2_000 + RETIRE_SECONDS));
    assert.equal(live(store).retired, undefined);
  });

  it("names the attempts before one", () => {
    assert.deepEqual(earlierAttempts("ol-2026-12-31"), []);
    assert.deepEqual(earlierAttempts("ol-2026-12-31-try2"), ["ol-2026-12-31"]);
    assert.deepEqual(earlierAttempts("g-try3"), ["g", "g-try2"]);
  });

  it("are checked in the manifest, and so are the changes", () => {
    const base = {
      generation: "ol-a",
      indexSizes: new Array<number>(INDEX_SHARDS).fill(0),
      names: { names: [], sounds: [] },
      records: [],
    };
    const changes = { ...base, generation: "ol-c" };
    const good = { version: 1, ...base, changes, retired: [{ generation: "ol-0", at: 5 }] };
    assert.deepEqual(parseManifest(good)?.changes, changes);
    assert.deepEqual(parseManifest(good)?.retired, good.retired);
    const foreign = [{ path: "records/ol-a/000-000.parquet", first: "0", size: 1 }];
    for (const bad of [
      { ...good, changes: null },
      { ...good, changes: base },
      { ...good, changes: { ...changes, records: foreign } },
      { ...good, retired: {} },
      { ...good, retired: [null] },
      { ...good, retired: [{ generation: "../x", at: 5 }] },
      { ...good, retired: [{ generation: "ol-0", at: -1 }] },
      // A live generation must never be deleted.
      { ...good, retired: [{ generation: "ol-a", at: 5 }] },
      { ...good, retired: [{ generation: "ol-c", at: 5 }] },
      { ...good, retired: new Array(65).fill({ generation: "ol-0", at: 5 }) },
    ])
      assert.equal(parseManifest(bad), undefined);
  });
});

describe("overlayRecords", () => {
  it("settles a key of the changes only once its record is read", () => {
    const entry = (key: string, kind: NameEntry["kind"], name: string): NameEntry => ({
      key,
      name,
      kind,
      cid: new Uint8Array(16),
    });
    const read = [
      entry("a1", RECORD_KINDS.work, '{"title":"x"}'),
      entry("b2", RECORD_KINDS.workDescription, '{"text":"y"}'),
    ];
    const cut = settledKeys(read);
    assert.deepEqual(["a0", "a1", "b2", "c3"].map(cut), [true, true, false, false]);
    for (const kind of [RECORD_KINDS.work, RECORD_KINDS.removed])
      assert.ok(settledKeys([...read, entry("b2", kind, '{"title":"z"}')])("b2"));
    assert.equal(settledKeys([entry("b2", RECORD_KINDS.editionOf, "~")])("b2"), false);
    assert.equal(settledKeys([])("a0"), false);
  });

  it("keeps other sources' statements unless the record is gone", () => {
    const cid = new Uint8Array(16);
    const at = (key: string, kind: NameEntry["kind"], name: string): NameEntry => ({
      key,
      kind,
      name,
      cid,
    });
    const base = [
      at("a", RECORD_KINDS.work, "old"),
      at("a", RECORD_KINDS.workFacts, "facts"),
      at("b", RECORD_KINDS.work, "gone"),
      at("b", RECORD_KINDS.workFacts, "facts"),
    ];
    assert.deepEqual(overlayRecords(base, []), base);
    assert.deepEqual(
      overlayRecords(base, [
        at("a", RECORD_KINDS.work, "new"),
        at("b", RECORD_KINDS.removed, "{}"),
      ]).map((e) => `${e.key} ${e.name}`),
      ["a facts", "a new"],
    );
  });
});

describe("changedSince", () => {
  it("reads the day alone and keeps what it cannot read", () => {
    const line = (modified: string): string => `/type/work\t/works/OL1W\t1\t${modified}\t{}`;
    assert.equal(changedSince(line("2026-11-27T23:59:59.999"), "2026-11-28"), false);
    assert.equal(changedSince(line("2026-11-28T00:00:00"), "2026-11-28"), true);
    assert.equal(changedSince(line("2026-11-28"), "2026-11-28"), true);
    assert.equal(changedSince(line("soon"), "2026-11-28"), true);
    assert.equal(changedSince("no tabs", "2026-11-28"), true);
    assert.equal(changedSince("a\tb\tc\t2020-01-01", "2026-11-28"), false);
  });
});

/**
 * A manifest of empty files.
 *
 * @param generation - The base.
 * @param changes - The changes over it.
 * @returns The manifest.
 */
function empty(generation: string, changes?: string): Manifest {
  const files = {
    indexSizes: new Array<number>(INDEX_SHARDS).fill(0),
    names: { names: [], sounds: [] },
    records: [],
  };
  return {
    generation,
    ...files,
    ...(changes === undefined ? {} : { changes: { generation: changes, ...files } }),
  };
}

/** Imports in memory, by id: their status, and what was started. */
class Imports implements ImportStarter {
  /** Parameters of the imports started, by id. */
  readonly started = new Map<string, ImportParams>();
  /** Status by id. */
  readonly statuses = new Map<string, string>();

  /** Finds an import. */
  async get(id: string): Promise<{ status(): Promise<{ status: string }> }> {
    const status = this.statuses.get(id);
    if (status === undefined) throw new Error("instance.not_found");
    return { status: async () => ({ status }) };
  }

  /** Starts an import. */
  async create({ id, params }: { id: string; params: ImportParams }): Promise<unknown> {
    assert.ok(!this.statuses.has(id));
    this.statuses.set(id, "running");
    this.started.set(id, params);
    return undefined;
  }
}

/**
 * Open Library's and archive.org's answers.
 *
 * @param day - The latest dump's day.
 * @param missing - A file that is not up yet.
 * @returns A fetch.
 */
function dumps(day: string, missing?: string): typeof fetch {
  return (async (url: string, init: RequestInit) => {
    assert.equal(init.method, "HEAD");
    if (url.startsWith("https://openlibrary.org/")) {
      assert.equal(init.redirect, "manual");
      const location = datedDump("editions", day);
      return { status: 302, ok: false, headers: new Headers({ location }) };
    }
    return url === missing ? { ok: false, status: 404 } : { ok: true, status: 200 };
  }) as unknown as typeof fetch;
}

describe("the Open Library schedule", () => {
  it("reads a dump's day from a generation's name", () => {
    assert.equal(generationDay("ol-2026-11-30"), "2026-11-30");
    assert.equal(generationDay("ol-2026-11-30-b"), "2026-11-30");
    for (const name of ["ol-2026-02-30", "ol-2026-11-301", "wd-2026-11-30", "ol-a"])
      assert.equal(generationDay(name), undefined, name);
  });

  it("starts nothing while the live files are current or the dump is not whole", async () => {
    const imports = new Imports();
    const run = (m: Manifest, f: typeof fetch) => startOpenLibrary(imports, m, f);
    const seeded = empty("ol-2026-11-30-b");
    assert.equal((await run(seeded, dumps("2026-11-30"))).state, "current");
    const covered = empty("ol-2026-11-30-b", "ol-2026-12-31-changes");
    assert.equal((await run(covered, dumps("2026-12-31"))).state, "current");
    for (const kind of ["editions", "authors", "works", "deletes", "redirects"] as const) {
      const f = dumps("2026-12-31", datedDump(kind, "2026-12-31"));
      assert.equal((await run(seeded, f)).state, "waiting", kind);
    }
    assert.equal((await run(seeded, dumps("not a day"))).state, "waiting");
    assert.equal(imports.started.size, 0);
  });

  it("starts one import a dump, and tries a failed one again under a new name", async () => {
    const imports = new Imports();
    const seeded = empty("ol-2026-11-30-b");
    const look = () => startOpenLibrary(imports, seeded, dumps("2026-12-31"));
    const name = "ol-2026-12-31-changes";
    assert.deepEqual(await look(), { state: "started", generation: name });
    assert.deepEqual(imports.started.get(name)?.changes, {
      base: "ol-2026-11-30-b",
      since: "2026-11-28",
    });
    assert.deepEqual(await look(), { state: "running", generation: name });
    imports.statuses.set(name, "complete");
    assert.deepEqual(await look(), { state: "complete", generation: name });
    imports.statuses.set(name, "errored");
    assert.deepEqual(await look(), { state: "started", generation: `${name}-try2` });
    assert.equal(imports.started.get(`${name}-try2`)?.generation, `${name}-try2`);
    imports.statuses.set(`${name}-try2`, "terminated");
    assert.deepEqual(await look(), { state: "started", generation: `${name}-try3` });
    imports.statuses.set(`${name}-try3`, "errored");
    assert.deepEqual(await look(), { state: "failed", generation: name });
    assert.equal(imports.started.size, ATTEMPTS);
  });

  it("builds a base without a day, or an old one, anew", () => {
    assert.equal(planImport(empty("hand-made"), "2026-12-31")?.changes, undefined);
    assert.ok(planImport(empty("ol-2026-11-30"), "2027-01-31")?.changes);
    assert.equal(planImport(empty("ol-2026-11-30"), "2027-02-28")?.changes, undefined);
  });

  it("runs only where it is switched on, from the live manifest", async () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(OPEN_LIBRARY_CRON));
    const imports = new Imports();
    const store = new MemoryStore();
    const env = { OL_IMPORT: imports as unknown as Workflow };
    const run = (setting: string) =>
      scheduleOpenLibrary(
        { ...env, SCHEDULED_IMPORTS: setting } as Parameters<typeof scheduleOpenLibrary>[0],
        store as unknown as CatalogBucket,
        dumps("2026-12-31"),
      );
    await run("openlibrary");
    assert.equal(imports.started.size, 0);
    const manifest = { version: 1, ...empty("ol-2026-11-30-b") };
    await store.put(MANIFEST_KEY, new TextEncoder().encode(JSON.stringify(manifest)));
    await run("");
    await run("wikidata");
    assert.equal(imports.started.size, 0);
    await run("wikidata,openlibrary");
    assert.deepEqual([...imports.started.keys()], ["ol-2026-12-31-changes"]);
  });
});
