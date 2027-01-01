// The Podcast Index import object and the Worker's daily check, run on a
// fake object: the Container's own machinery is not available in the test
// runtime (wikidata-import.test.ts).

import { env as bindings } from "cloudflare:workers";
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { PodcastImport } from "./podcast-import.ts";
import { EXPORT_URL, PODCAST_POLL_SECONDS } from "./podcast-job.ts";
import {
  parsePodcastManifest,
  PODCAST_MANIFEST_KEY,
  podcastManifestBytes,
} from "./podcast-files.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import worker, { ContainerProxy, PODCAST_CRON, type Env } from "./worker.ts";
import { CONTEXT } from "./test-support/context.ts";

/**
 * A fake import object.
 *
 * @param live - The day of the live list; none is published without one.
 * @returns The object, what it did in order, and its storage.
 */
function fakeObject(live?: string): {
  self: PodcastImport;
  calls: string[];
  storage: Map<string, unknown>;
} {
  const objects = new Map<string, Uint8Array>();
  if (live !== undefined) {
    const manifest = parsePodcastManifest(JSON.parse(seed("podcast_manifest", "full.json")));
    assert.ok(manifest !== undefined);
    objects.set(PODCAST_MANIFEST_KEY, podcastManifestBytes({ ...manifest, export: live }));
  }
  const storage = new Map<string, unknown>();
  const calls: string[] = [];
  const self = Object.assign(Object.create(PodcastImport.prototype) as object, {
    env: {},
    ctx: {
      storage: {
        get: async (key: string) => storage.get(key),
        put: async (key: string, value: unknown) => void storage.set(key, value),
        delete: async (key: string) => storage.delete(key),
      },
    },
    catalogBucket: () => memoryBucket(objects),
    startAndWaitForPorts: async () => void calls.push("start"),
    containerFetch: async (url: string, init: RequestInit) => {
      calls.push(`${url} ${typeof init.body === "string" ? init.body : ""}`.trim());
      return Response.json({ state: "running", generation: "2026-12-26" });
    },
    schedule: async (seconds: number) => void calls.push(`tick in ${seconds}`),
    stop: async () => void calls.push("stop"),
  });
  return { self: self as unknown as PodcastImport, calls, storage };
}

/**
 * Answers the check's request.
 *
 * @param headers - The reply's headers.
 * @param status - Its status.
 * @returns A fetcher that accepts only a HEAD of the export.
 */
function dated(headers: Record<string, string>, status = 200): typeof fetch {
  return async (url, init) => {
    assert.deepEqual([url, init?.method], [EXPORT_URL, "HEAD"]);
    return new Response(null, { status, headers });
  };
}

const EXPORT = { "last-modified": "Sat, 26 Dec 2026 23:27:01 GMT" };
const check = PodcastImport.prototype.check;

describe("Podcast Index import object", () => {
  it("stops the old job at its next tick and declines starts while pinned", async () => {
    const o = fakeObject("2026-12-19");
    assert.equal(await check.call(o.self, dated(EXPORT)), "started");
    Object.assign(o.self, { env: { PODCAST_RELEASE: "a".repeat(64) } });
    assert.equal(await check.call(o.self, dated(EXPORT)), "pinned");
    await o.self.tick();
    await o.self.tick();
    assert.deepEqual(o.calls.slice(3), ["stop"]);
    assert.deepEqual(o.storage.get("run"), {
      phase: "failed",
      generation: "2026-12-26",
      error: "podcast release pinned",
      ended: true,
    });
  });

  it("starts a run for a new export, named after its day, and polls it", async () => {
    const o = fakeObject("2026-12-19");
    assert.equal(await check.call(o.self, dated(EXPORT)), "started");
    const started = [
      "start",
      'http://job/start {"generation":"2026-12-26"}',
      `tick in ${PODCAST_POLL_SECONDS}`,
    ];
    assert.deepEqual(o.calls, started);
    await PodcastImport.prototype.tick.call(o.self);
    assert.deepEqual(o.calls.slice(3), ["http://job/status", `tick in ${PODCAST_POLL_SECONDS}`]);
    // A check while the run goes leaves it alone.
    await check.call(o.self, dated(EXPORT));
    assert.equal(o.calls.length, 5);
  });

  it("starts nothing without a seeded list, a dated export or a newer one", async () => {
    const none = fakeObject();
    assert.equal(await check.call(none.self, dated(EXPORT)), "not seeded");
    const current = fakeObject("2026-12-26");
    assert.equal(await check.call(current.self, dated(EXPORT)), "current");
    assert.equal(await check.call(current.self, dated({})), "no export");
    assert.equal(await check.call(current.self, dated(EXPORT, 503)), "no export");
    assert.deepEqual([...none.calls, ...current.calls], []);
  });

  it("answers its Container with the podcast manifest and state only", async () => {
    const proxy = {
      ctx: { props: { className: PodcastImport.name, containerId: "c", enableInternet: true } },
      env: { B2_BUCKET: "bookclerk-catalog", B2_KEY_ID: "k", B2_APPLICATION_KEY: "s" },
    } as unknown as ContainerProxy;
    const reply = await ContainerProxy.prototype.fetch.call(
      proxy,
      new Request("http://catalog.internal/manifest.json"),
    );
    assert.equal(reply.status, 404);
    Object.assign(proxy, { env: { PODCAST_RELEASE: "a".repeat(64) } });
    const blocked = await ContainerProxy.prototype.fetch.call(
      proxy,
      new Request("http://catalog.internal/podcasts/manifest.json"),
    );
    assert.equal(blocked.status, 503);
  });
});

describe("Podcast Index daily check", () => {
  it("runs from its cron only when it is turned on", async () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(PODCAST_CRON));
    let checks = 0;
    const run = { cron: PODCAST_CRON, scheduledTime: 0 } as ScheduledController;
    const env = {
      PODCAST_IMPORT: {
        getByName: () => ({
          check: async () => {
            checks++;
            return "current";
          },
        }),
      },
    };
    for (const setting of [undefined, "", "wikidata,podcast-feeds"])
      await worker.scheduled(
        run,
        { ...env, SCHEDULED_IMPORTS: setting } as unknown as Env,
        CONTEXT,
      );
    assert.equal(checks, 0);
    await worker.scheduled(
      run,
      { ...env, SCHEDULED_IMPORTS: "podcast-index" } as unknown as Env,
      CONTEXT,
    );
    assert.equal(checks, 1);
    // Without the binding (local runs) the cron does nothing.
    await worker.scheduled(run, { SCHEDULED_IMPORTS: "podcast-index" } as unknown as Env, CONTEXT);
  });
});
