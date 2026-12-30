// The LibriVox import object, its steps over a job, and the daily cron that
// starts it and joins Wikidata again, on fake objects (wikidata-import.test.ts
// says why).

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:workers";
import { describe, it } from "vitest";

import { ENTITY_MANIFEST_KEY } from "./entity-files.ts";
import { RESTART_MS } from "./import-object.ts";
import { LibrivoxImport } from "./librivox-import.ts";
import {
  isLibrivoxObjectKey,
  LIBRIVOX_POLL_SECONDS,
  librivoxTick,
  type LibrivoxState,
} from "./librivox-job.ts";
import { LIBRIVOX_MANIFEST_KEY, librivoxFilePath } from "./librivox-records.ts";
import { INDEX_SHARDS } from "./identifiers.ts";
import { MANIFEST_KEY } from "./storage.ts";
import { CONTEXT } from "./test-support/context.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import { FACTS_MANIFEST_KEY } from "./wikidata-facts.ts";
import { rejoinGeneration, WikidataImport } from "./wikidata-import.ts";
import { COPY_BATCH } from "./wikidata-job-protocol.ts";
import worker, { JOIN_CRON, scheduleJoins, type Env } from "./worker.ts";

const NOW = Date.UTC(2026, 11, 31, 7, 11);

/** A fake object and what it did. */
interface Fake<T> {
  /** The object as `this` for its class's methods. */
  readonly self: T;
  /** What it did, in order. */
  readonly calls: string[];
  /** Its storage. */
  readonly storage: Map<string, unknown>;
}

/**
 * A fake import object.
 *
 * @param type - The object's class.
 * @param objects - The bucket's objects.
 * @returns The object and its records.
 */
function fakeObject<T>(type: { readonly prototype: T }, objects: Record<string, string>): Fake<T> {
  const encoder = new TextEncoder();
  const bucket = memoryBucket(
    new Map(Object.entries(objects).map(([key, text]) => [key, encoder.encode(text)])),
  );
  const storage = new Map<string, unknown>();
  const calls: string[] = [];
  const self = Object.assign(Object.create(type.prototype as object) as object, {
    ctx: {
      storage: {
        get: async (key: string) => storage.get(key),
        put: async (key: string, value: unknown) => void storage.set(key, value),
        delete: async (key: string) => storage.delete(key),
      },
    },
    catalogBucket: () => bucket,
    startAndWaitForPorts: async () => void calls.push("start"),
    containerFetch: async (url: string, init: RequestInit) => {
      calls.push(`${url} ${typeof init.body === "string" ? init.body : ""}`.trim());
      return Response.json({ state: "running", generation: "lv-2026-12-31" });
    },
    schedule: async (seconds: number) => void calls.push(`tick in ${seconds}`),
    stop: async () => void calls.push("stop"),
  });
  return { self: self as T, calls, storage };
}

const entities = seed("entity_manifest", "four-files.json");
const librivox = seed("librivox_manifest", "two-files.json");

/**
 * An Open Library manifest.
 *
 * @param generation - The base's generation.
 * @param changes - The changes'.
 * @returns Its JSON.
 */
function catalog(generation: string, changes?: string): string {
  const files = (name: string): object => ({
    generation: name,
    indexSizes: Array<number>(INDEX_SHARDS).fill(0),
    records: [],
  });
  return JSON.stringify({
    version: 1,
    ...files(generation),
    ...(changes === undefined ? {} : { changes: files(changes) }),
  });
}

describe("LibriVox import object", () => {
  const check = LibrivoxImport.prototype.check;

  it("starts a run a week after the last one", async () => {
    const o = fakeObject(LibrivoxImport, {
      [LIBRIVOX_MANIFEST_KEY]: librivox,
      [ENTITY_MANIFEST_KEY]: entities,
    });
    assert.equal(await check.call(o.self, NOW), "started");
    assert.deepEqual(o.calls, [
      "start",
      'http://job/start {"generation":"lv-2026-12-31"}',
      `tick in ${LIBRIVOX_POLL_SECONDS}`,
    ]);
    await LibrivoxImport.prototype.tick.call(o.self);
    assert.deepEqual(o.calls.slice(3), ["http://job/status", `tick in ${LIBRIVOX_POLL_SECONDS}`]);
    // Even one that failed waits its week.
    o.storage.set("run", { phase: "failed", generation: "lv-2026-12-31", error: "e" });
    o.storage.set("started", NOW);
    assert.equal(await check.call(o.self, NOW + 6 * 86_400_000), "waiting");
    assert.equal(o.calls.length, 5);
    assert.equal(await check.call(o.self, NOW + RESTART_MS - 1000), "started");
    assert.ok(o.calls.includes('http://job/start {"generation":"lv-2027-01-07"}'));
  });

  it("starts nothing before the seed or without Wikidata's entities", async () => {
    const bare = fakeObject(LibrivoxImport, { [ENTITY_MANIFEST_KEY]: entities });
    assert.equal(await check.call(bare.self, NOW), "not seeded");
    const alone = fakeObject(LibrivoxImport, { [LIBRIVOX_MANIFEST_KEY]: librivox });
    assert.equal(await check.call(alone.self, NOW), "no entities");
    const bad = fakeObject(LibrivoxImport, { [LIBRIVOX_MANIFEST_KEY]: "{}" });
    await assert.rejects(check.call(bad.self, NOW), /malformed/);
    assert.deepEqual([...bare.calls, ...alone.calls, ...bad.calls], []);
  });
});

describe("LibriVox import steps", () => {
  const generation = "lv-1";
  const records = Array.from({ length: COPY_BATCH + 1 }, (_, i) => ({
    path: librivoxFilePath(generation, i),
    first: "",
    size: 10,
  }));
  const manifest = { version: 1, generation, records };

  /**
   * Runs a job's output to its end.
   *
   * @param replies - What the job answers, by path; a missing one is a 404.
   * @param live - Bytes of the live set.
   * @returns The end, and the keys written, in order.
   */
  async function drive(
    replies: Record<string, unknown>,
    live = 0,
  ): Promise<{ state: LibrivoxState; put: string[] }> {
    const put: string[] = [];
    const old = {
      version: 1,
      generation: "lv-0",
      records: [{ path: librivoxFilePath("lv-0", 0), first: "", size: live }],
    };
    let state: LibrivoxState = { phase: "running", generation };
    for (let i = 0; i < 10 && (state.phase === "running" || state.phase === "copying"); i++)
      state = await librivoxTick(state, {
        get: async (path) => {
          if (path === "/status") return Response.json({ state: "done", generation });
          const reply = replies[path.slice("/out/".length)];
          if (reply === undefined) return new Response("no", { status: 404 });
          return reply instanceof Uint8Array ? new Response(reply) : Response.json(reply);
        },
        bucket: {
          get: async () => (live === 0 ? undefined : new TextEncoder().encode(JSON.stringify(old))),
          put: async (key) => void put.push(key),
        },
      });
    assert.equal(await librivoxTick(state, {} as never), state, "an end stays");
    return { state, put };
  }

  const files = Object.fromEntries(records.map(({ path }) => [path, new Uint8Array(10)]));
  const whole = { ...files, [LIBRIVOX_MANIFEST_KEY]: manifest };

  it("copies the files, then publishes", async () => {
    const { state, put } = await drive(whole, 180);
    assert.deepEqual(state, { phase: "published", generation, files: records.length });
    assert.deepEqual(put, [...records.map(({ path }) => path), LIBRIVOX_MANIFEST_KEY]);
  });

  it("publishes nothing it cannot trust", async () => {
    const [first] = records;
    assert.ok(first !== undefined);
    const bad: [Record<string, unknown>, number, RegExp][] = [
      [{}, 0, /malformed manifest/],
      [{ [LIBRIVOX_MANIFEST_KEY]: { ...manifest, generation: "lv-2" } }, 0, /malformed manifest/],
      [{ [LIBRIVOX_MANIFEST_KEY]: { ...manifest, records: [] } }, 0, /packed 0 bytes/],
      // A feed that ended early.
      [whole, 200, /packed 170 bytes, fewer than 180/],
      [{ ...whole, [first.path]: undefined }, 0, /did not serve/],
      [{ ...whole, [first.path]: new Uint8Array(11) }, 0, /not its listed size/],
    ];
    for (const [replies, live, error] of bad) {
      const { state, put } = await drive(replies, live);
      assert.ok(state.phase === "failed");
      assert.match(state.error, error);
      assert.ok(!put.includes(LIBRIVOX_MANIFEST_KEY));
    }
    const failed = await librivoxTick(
      { phase: "running", generation },
      {
        get: async () => Response.json({ state: "failed", generation, error: "the feed step" }),
        bucket: memoryBucket(),
      },
    );
    assert.deepEqual(failed, { phase: "failed", generation, error: "the feed step" });
  });

  it("knows the job's output keys", () => {
    assert.ok(isLibrivoxObjectKey(LIBRIVOX_MANIFEST_KEY));
    assert.ok(isLibrivoxObjectKey(librivoxFilePath("lv-1", 1234)));
    for (const bad of ["librivox/../x", "wikidata/manifest.json", "librivox/lv-1/0.parquet", ""])
      assert.ok(!isLibrivoxObjectKey(bad), bad);
  });
});

describe("Wikidata joined again", () => {
  const rejoin = WikidataImport.prototype.rejoin;
  const facts = seed("wikidata_manifest", "joined.json");

  it("starts once Open Library's files are other than those joined", async () => {
    const objects = {
      [MANIFEST_KEY]: catalog("ol-2026-11-30", "ol-2027-01-31"),
      [FACTS_MANIFEST_KEY]: facts,
      [ENTITY_MANIFEST_KEY]: entities,
    };
    const o = fakeObject(WikidataImport, objects);
    assert.equal(await rejoin.call(o.self, NOW), "started");
    assert.equal(o.calls[1], 'http://job/start {"generation":"wd-2026-09-02-j2026-12-31"}');
    o.storage.set("started", NOW);
    assert.equal(await rejoin.call(o.self, NOW + 86_400_000), "waiting");
    // Facts packed before the manifest said what they were joined to.
    const old = fakeObject(WikidataImport, {
      ...objects,
      [FACTS_MANIFEST_KEY]: seed("wikidata_manifest", "with-records.json"),
    });
    assert.equal(await rejoin.call(old.self, NOW), "started");
    const same = fakeObject(WikidataImport, {
      ...objects,
      [MANIFEST_KEY]: catalog("ol-2026-11-30", "ol-2026-12-31"),
    });
    assert.equal(await rejoin.call(same.self, NOW), "current");
    assert.deepEqual(same.calls, []);
  });

  it("starts nothing it has no files for", async () => {
    const objects = { [MANIFEST_KEY]: catalog("ol-2027-01-31"), [FACTS_MANIFEST_KEY]: facts };
    const { self } = fakeObject(WikidataImport, objects);
    assert.equal(await rejoin.call(self, NOW), "no entities");
    const bare = fakeObject(WikidataImport, { [MANIFEST_KEY]: catalog("ol-1") });
    assert.equal(await rejoin.call(bare.self, NOW), "not seeded");
    const bad = fakeObject(WikidataImport, { ...objects, [ENTITY_MANIFEST_KEY]: "{}" });
    await assert.rejects(rejoin.call(bad.self, NOW), /entities\/manifest.json is malformed/);
  });

  it("names a run within what a generation may be", () => {
    assert.equal(rejoinGeneration("a".repeat(40), NOW), `${"a".repeat(28)}-j2026-12-31`);
  });
});

describe("the daily joins", () => {
  /**
   * Bindings whose objects count what they are asked.
   *
   * @param setting - The scheduled imports.
   * @param asked - Where the asking is noted.
   * @param broken - Whether Wikidata's object fails.
   * @returns The bindings.
   */
  function env(setting: string | undefined, asked: string[], broken = false): Env {
    return {
      SCHEDULED_IMPORTS: setting,
      WIKIDATA_IMPORT: {
        getByName: () => ({
          rejoin: async (now: number) => {
            asked.push(`wikidata ${now}`);
            if (broken) throw new Error("no bucket");
            return "current";
          },
        }),
      },
      LIBRIVOX_IMPORT: {
        getByName: () => ({
          check: async (now: number) => {
            asked.push(`librivox ${now}`);
            return "waiting";
          },
        }),
      },
    } as unknown as Env;
  }

  it("run from their cron, each when it is turned on", async () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(JOIN_CRON));
    const run = { cron: JOIN_CRON, scheduledTime: 5 } as ScheduledController;
    const asked: string[] = [];
    for (const setting of [undefined, "openlibrary", "wikidata", "librivox"])
      await worker.scheduled(run, env(setting, asked), CONTEXT);
    assert.deepEqual(asked, ["wikidata 5", "librivox 5"]);
    // Without the bindings (local runs) the cron does nothing.
    await worker.scheduled(run, { SCHEDULED_IMPORTS: "wikidata,librivox" } as Env, CONTEXT);
  });

  it("look at LibriVox even when Wikidata cannot be looked at", async () => {
    const asked: string[] = [];
    await assert.rejects(scheduleJoins(env("wikidata,librivox", asked, true), 5), /no bucket/);
    assert.deepEqual(asked, ["wikidata 5", "librivox 5"]);
  });
});
