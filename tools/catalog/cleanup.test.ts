// The daily cleanup: what it calls unused, when it deletes, and what it
// never touches.

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:workers";
import { beforeEach, describe, it } from "vitest";

import type { CatalogBucket } from "./bucket.ts";
import {
  CLEANUP_KEY,
  cleanUp,
  cleanupMode,
  MAX_DELETED,
  parseUnused,
  UNUSED_SECONDS,
} from "./cleanup.ts";
import { INDEX_SHARDS } from "./identifiers.ts";
import { MANIFEST_KEY } from "./storage.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { FACTS_MANIFEST_KEY } from "./wikidata-facts.ts";
import { CLEANUP_CRON, runCleanup } from "./worker.ts";

/** The first run's time. */
const NOW = 1_798_500_000;

/** A time when what the first run found is due. */
const LATER = NOW + UNUSED_SECONDS;

/** The bucket's files. */
let objects: Map<string, Uint8Array>;

/** The bucket. */
let bucket: CatalogBucket;

/**
 * Writes a file.
 *
 * @param key - The file.
 * @param value - Its JSON.
 */
function put(key: string, value: unknown = 0): void {
  objects.set(key, new TextEncoder().encode(JSON.stringify(value)));
}

/**
 * An Open Library generation without entries.
 *
 * @param generation - Its name.
 * @returns The generation as the manifest states it.
 */
function generation(generation: string): Record<string, unknown> {
  return {
    generation,
    indexSizes: new Array<number>(INDEX_SHARDS).fill(0),
    names: { names: [], sounds: [] },
    records: [],
  };
}

/**
 * The bucket's files without the cleanup's own.
 *
 * @returns The keys, sorted.
 */
function keys(): string[] {
  return [...objects.keys()].filter((key) => key !== CLEANUP_KEY).sort();
}

beforeEach(() => {
  objects = new Map();
  bucket = memoryBucket(objects);
  put(MANIFEST_KEY, {
    version: 1,
    ...generation("ol-2"),
    changes: generation("ol-3-changes"),
    retired: [{ generation: "ol-2-changes", at: NOW }],
  });
  for (const set of ["index", "names", "records", "import"])
    for (const name of ["ol-1", "ol-2", "ol-3-changes", "ol-2-changes"])
      for (const file of ["a", "b", "c"]) put(`${set}/${name}/${file}`);
});

describe("cleanUp", () => {
  it("reports what no manifest names, and deletes nothing", async () => {
    const before = keys();
    const first = await cleanUp(bucket, "report", NOW);
    assert.deepEqual(first, {
      mode: "report",
      unused: ["index", "names", "records", "import"].map((set) => ({
        folder: `${set}/ol-1`,
        files: 3,
        since: NOW,
        due: false,
      })),
      deleted: 0,
      unreadable: [],
    });
    const later = await cleanUp(bucket, "report", LATER);
    assert.ok(later.unused.every(({ since, due }) => since === NOW && due));
    assert.equal(later.deleted, 0);
    assert.deepEqual(keys(), before);
  });

  it("deletes a folder once it has been unused for 30 days", async () => {
    const before = keys();
    await cleanUp(bucket, "delete", NOW);
    await cleanUp(bucket, "delete", LATER - 1);
    assert.deepEqual(keys(), before);
    assert.equal((await cleanUp(bucket, "delete", LATER)).deleted, 12);
    assert.deepEqual(
      keys(),
      before.filter((key) => !key.includes("/ol-1/")),
    );
    assert.deepEqual((await cleanUp(bucket, "delete", LATER + 1)).unused, []);
  });

  it("starts the wait again for a folder that was in use meanwhile", async () => {
    await cleanUp(bucket, "delete", NOW);
    const manifest = objects.get(MANIFEST_KEY);
    put(MANIFEST_KEY, { version: 1, ...generation("ol-1") });
    await cleanUp(bucket, "delete", NOW + 60);
    assert.ok(manifest);
    objects.set(MANIFEST_KEY, manifest);
    const again = await cleanUp(bucket, "delete", LATER);
    assert.deepEqual([again.unused[0]?.since, again.deleted], [LATER, 0]);
  });

  it("leaves a set alone without a manifest it can read", async () => {
    put("wikidata/wd-1/000-001.parquet");
    assert.ok(!(await cleanUp(bucket, "delete", NOW)).unused.some((u) => /^wiki/.test(u.folder)));
    put(FACTS_MANIFEST_KEY, { version: 2 });
    put(MANIFEST_KEY, "damaged");
    const before = keys();
    const result = await cleanUp(bucket, "delete", LATER);
    assert.deepEqual(result.unused, []);
    assert.deepEqual(result.unreadable, [MANIFEST_KEY, FACTS_MANIFEST_KEY]);
    assert.deepEqual(keys(), before);
    // What was noted before stays noted.
    const noted = parseUnused(JSON.parse(new TextDecoder().decode(objects.get(CLEANUP_KEY))));
    assert.equal(noted?.get("index/ol-1"), NOW);
  });

  it("never touches what libraries contributed, or files outside a folder", async () => {
    const kept = [
      "inbox/ol-1/a",
      "fingerprints/l0/a",
      "postings/l0/a",
      "contributed/x/a",
      "content-vectors/x/a",
      "claims/ol-1/a",
      "index/stray",
      "index/UPPER/a",
    ];
    for (const key of kept) put(key);
    await cleanUp(bucket, "delete", NOW);
    await cleanUp(bucket, "delete", LATER);
    for (const key of kept) assert.ok(objects.has(key), key);
  });

  it("keeps the newer vectors a model's manifest names", async () => {
    const changes = { generation: "changes-2", records: "ol-2-changes", files: [] };
    const models = { m: { dims: 16, files: [], changes } };
    put("vectors/manifest.json", { version: 1, generation: "v-1", models });
    for (const g of ["v-1", "changes-2", "changes-1"]) put(`vectors/${g}/m/000-000.parquet`);
    const { unused } = await cleanUp(bucket, "report", NOW);
    assert.deepEqual(
      unused.map(({ folder }) => folder).filter((folder) => folder.startsWith("vectors/")),
      ["vectors/changes-1"],
    );
  });

  it("waits anew when its notes are damaged", async () => {
    await cleanUp(bucket, "delete", NOW);
    objects.set(CLEANUP_KEY, new TextEncoder().encode("{"));
    assert.equal((await cleanUp(bucket, "delete", LATER)).deleted, 0);
  });

  it("stops when the folder's generation becomes the live one", async () => {
    await cleanUp(bucket, "delete", NOW);
    let reads = 0;
    const switching: CatalogBucket = {
      ...bucket,
      get(key, range) {
        // Four sets read the manifest first; the fifth read precedes a delete.
        if (key === MANIFEST_KEY && ++reads === 5)
          put(MANIFEST_KEY, { version: 1, ...generation("ol-1") });
        return bucket.get(key, range);
      },
    };
    const before = keys();
    assert.equal((await cleanUp(switching, "delete", LATER)).deleted, 0);
    assert.deepEqual(keys(), before);
  });

  it("deletes a limited number of files a run, and goes on in the next", async () => {
    for (let i = 0; i < MAX_DELETED; i++) put(`index/ol-1/more-${i}`);
    await cleanUp(bucket, "delete", NOW);
    assert.equal((await cleanUp(bucket, "delete", LATER)).deleted, MAX_DELETED);
    assert.equal((await cleanUp(bucket, "delete", LATER + 1)).deleted, 12);
  });
});

describe("the cleanup's cron", () => {
  it("is one of wrangler.toml's", () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(CLEANUP_CRON));
  });

  it("deletes only where that is switched on", async () => {
    assert.equal(cleanupMode(undefined), "report");
    assert.equal(cleanupMode(""), "report");
    assert.equal(cleanupMode("report"), "report");
    assert.equal(cleanupMode("delete"), "delete");
    const before = keys();
    await runCleanup({}, { bucket, now: () => NOW });
    await runCleanup({}, { bucket, now: () => LATER });
    assert.deepEqual(keys(), before);
    await assert.rejects(runCleanup({ CLEANUP: "yes" }, { bucket, now: () => LATER }));
    await runCleanup({ CLEANUP: "delete" }, { bucket, now: () => LATER });
    assert.ok(keys().length < before.length);
  });
});
