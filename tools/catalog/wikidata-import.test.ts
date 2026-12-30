// The Wikidata import object and the Worker's scheduled start, run on a
// fake object: the Container's own machinery (ports, alarms) is not
// available in the test runtime, so each method runs with `this` bound to
// a fake that records what it was asked to do.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { FACTS_MANIFEST_KEY, isFactObjectKey } from "./wikidata-facts.ts";
import { CONTEXT } from "./test-support/context.ts";
import { TICK_SECONDS, type ImportState } from "./wikidata-job-protocol.ts";
import { WikidataImport } from "./wikidata-import.ts";
import worker, {
  ContainerProxy,
  WIKIDATA_DUMP_URL,
  wikidataGeneration,
  type Env,
} from "./worker.ts";

/** What the fake object recorded. */
interface Fake {
  /** The object as `this` for WikidataImport's methods. */
  self: WikidataImport;
  /** Its storage. */
  storage: Map<string, unknown>;
  /** Calls it made, in order. */
  calls: string[];
}

/**
 * A fake import object.
 *
 * @param job - Answers the Container's requests.
 * @param state - The saved run, if any.
 * @returns The fake and its records.
 */
function fakeObject(job: (path: string, init: RequestInit) => Response, state?: ImportState): Fake {
  const storage = new Map<string, unknown>();
  if (state !== undefined) storage.set("run", state);
  const calls: string[] = [];
  const fake = {
    ctx: {
      storage: {
        get: async (key: string) => storage.get(key),
        put: async (key: string, value: unknown) => {
          storage.set(key, value);
        },
        delete: async (key: string) => storage.delete(key),
      },
    },
    catalogBucket: () => ({
      put: async (key: string) => {
        calls.push(`put ${key}`);
      },
    }),
    startAndWaitForPorts: async (port: number) => {
      calls.push(`start ${port}`);
    },
    containerFetch: async (url: string, init: RequestInit) => {
      calls.push(`fetch ${url}`);
      return job(new URL(url).pathname, init);
    },
    schedule: async (seconds: number, method: string) => {
      calls.push(`schedule ${seconds} ${method}`);
    },
    stop: async () => {
      calls.push("stop");
    },
  };
  // The fake's own properties stand in for the Container's; the rest is the class's.
  const self = Object.assign(Object.create(WikidataImport.prototype) as object, fake);
  return { self: self as unknown as WikidataImport, storage, calls };
}

const url = WIKIDATA_DUMP_URL;
const begin = WikidataImport.prototype.begin;
const tick = WikidataImport.prototype.tick;
const onStop = WikidataImport.prototype.onStop;

describe("Wikidata import object", () => {
  it("starts a run and schedules its first tick", async () => {
    let body = "";
    const o = fakeObject((_path, init) => {
      body = String(init.body);
      return new Response("ok");
    });
    const state = await begin.call(o.self, url, "wd-1");
    assert.deepEqual(state, { phase: "running", generation: "wd-1" });
    assert.deepEqual(JSON.parse(body), { url, generation: "wd-1" });
    assert.deepEqual(o.calls, [
      "start 8080",
      "fetch http://job/start",
      `schedule ${TICK_SECONDS} tick`,
    ]);
  });

  it("fails a refused start and stops the Container", async () => {
    const o = fakeObject(() => new Response("busy", { status: 409 }));
    const state = await begin.call(o.self, url, "wd-1");
    assert.equal(state.phase, "failed");
    assert.equal(o.calls.at(-1), "stop");
  });

  it("leaves a going run alone, and gives a stalled one a tick", async () => {
    const going: ImportState = { phase: "running", generation: "wd-0" };
    const o = fakeObject(() => new Response("ok"), going);
    o.storage.set("ticked", Date.now());
    assert.equal(await begin.call(o.self, url, "wd-1"), going);
    assert.deepEqual(o.calls, []);
    o.storage.set("ticked", Date.now() - 3 * 3_600_000);
    assert.equal(await begin.call(o.self, url, "wd-1"), going);
    assert.deepEqual(o.calls, ["schedule 60 tick"]);
  });

  it("saves a started run only after its first tick is scheduled", async () => {
    const o = fakeObject(() => new Response("ok"));
    const self = o.self as unknown as { schedule: () => Promise<void> };
    self.schedule = async () => {
      throw new Error("alarm");
    };
    await assert.rejects(begin.call(o.self, url, "wd-1"), /alarm/);
    assert.equal(o.storage.has("run"), false);
  });

  it("ticks: polls the job, copies, publishes and stops", async () => {
    const manifest = { version: 1, generation: "wd-1", files: [] };
    const o = fakeObject(
      (path) =>
        path === "/status"
          ? Response.json({ state: "done", generation: "wd-1" })
          : path === `/out/${FACTS_MANIFEST_KEY}`
            ? Response.json(manifest)
            : new Response("no", { status: 404 }),
      { phase: "running", generation: "wd-1" },
    );
    o.storage.set("errors", 2);
    await tick.call(o.self);
    assert.equal((o.storage.get("run") as ImportState).phase, "copying");
    assert.equal(o.storage.has("errors"), false);
    await tick.call(o.self);
    assert.equal((o.storage.get("run") as ImportState).phase, "published");
    assert.ok(o.calls.includes(`put ${FACTS_MANIFEST_KEY}`));
    assert.equal(o.calls.at(-1), "stop");
  });

  it("counts a tick that throws and retries it", async () => {
    const o = fakeObject(
      () => {
        throw new Error("reset");
      },
      { phase: "running", generation: "wd-1" },
    );
    await tick.call(o.self);
    assert.equal(o.storage.get("errors"), 1);
    assert.match(o.calls.at(-1) ?? "", /^schedule 60 tick$/);
  });

  it("fails a run whose Container stops, and only a going one", async () => {
    const o = fakeObject(() => new Response("ok"), {
      phase: "copying",
      generation: "wd-1",
      manifest: { generation: "wd-1", files: [], records: [] },
      next: 0,
    });
    await onStop.call(o.self);
    assert.equal((o.storage.get("run") as ImportState).phase, "failed");
    const published: ImportState = { phase: "published", generation: "wd-1", files: 3 };
    const p = fakeObject(() => new Response("ok"), published);
    await onStop.call(p.self);
    assert.equal(p.storage.get("run"), published);
  });
});

describe("Wikidata job's catalog reads", () => {
  it("answers the Container's catalog host from the bucket, and only its files", async () => {
    // The proxy the Container's requests go through, on props the object
    // gives it; a handler that was never registered would answer 520.
    const proxy = {
      ctx: { props: { className: WikidataImport.name, containerId: "c", enableInternet: true } },
      env: { B2_BUCKET: "" },
    } as unknown as ContainerProxy;
    const ask = (path: string): Promise<Response> =>
      ContainerProxy.prototype.fetch.call(proxy, new Request(`http://catalog.internal/${path}`));
    await assert.rejects(ask("manifest.json"), /B2_BUCKET/, "reads with the Worker's settings");
    Object.assign(proxy, {
      env: { B2_BUCKET: "bookclerk-catalog", B2_KEY_ID: "k", B2_APPLICATION_KEY: "s" },
    });
    assert.equal((await ask("vectors/manifest.json")).status, 404);
  });
});

describe("Wikidata scheduled start", () => {
  it("starts nothing until the schedule is turned on", async () => {
    const env = {
      WIKIDATA_IMPORT: {
        getByName: () => {
          throw new Error("started");
        },
      },
    };
    const run = { scheduledTime: 0 } as ScheduledController;
    for (const setting of [undefined, ""])
      await worker.scheduled(
        run,
        { ...env, SCHEDULED_IMPORTS: setting } as unknown as Env,
        CONTEXT,
      );
    await assert.rejects(
      worker.scheduled(run, { ...env, SCHEDULED_IMPORTS: "wiki" } as unknown as Env, CONTEXT),
      /names no import/,
    );
  });

  it("begins the run named after the scheduled day", async () => {
    const begun: [string, string][] = [];
    const env = {
      SCHEDULED_IMPORTS: "wikidata",
      WIKIDATA_IMPORT: {
        getByName: (name: string) => {
          assert.equal(name, "wikidata");
          return {
            begin: async (u: string, g: string) => {
              begun.push([u, g]);
            },
          };
        },
      },
    } as unknown as Env;
    const time = Date.UTC(2027, 0, 2, 4);
    await worker.scheduled({ scheduledTime: time } as ScheduledController, env, CONTEXT);
    assert.deepEqual(begun, [[url, "wd-2027-01-02"]]);
    assert.equal(wikidataGeneration(time), "wd-2027-01-02");
    // Without the binding (local runs) the cron does nothing.
    await worker.scheduled({ scheduledTime: time } as ScheduledController, {} as Env, CONTEXT);
  });

  it("builds the bucket client once, from the bucket settings", () => {
    const self = {
      env: { B2_BUCKET: "bookclerk-catalog", B2_KEY_ID: "k", B2_APPLICATION_KEY: "s" },
    } as unknown as WikidataImport;
    const first = WikidataImport.prototype.catalogBucket.call(self);
    assert.equal(WikidataImport.prototype.catalogBucket.call(self), first);
    const bad = { env: { B2_BUCKET: "" } } as unknown as WikidataImport;
    assert.throws(() => WikidataImport.prototype.catalogBucket.call(bad), /B2_BUCKET/);
  });

  it("knows the job's output keys", () => {
    assert.ok(isFactObjectKey(FACTS_MANIFEST_KEY));
    assert.ok(isFactObjectKey("wikidata/wd-1/000-000.parquet"));
    assert.ok(isFactObjectKey("wikidata/wd-1/records/000-000.parquet"));
    for (const bad of [
      "wikidata/../x",
      "records/manifest.json",
      "wikidata/wd-1/0-0.parquet",
      "wikidata/wd-1/records/records/000-000.parquet",
      "wikidata/wd-1/other/000-000.parquet",
      "",
    ])
      assert.ok(!isFactObjectKey(bad), bad);
  });
});
