// The object that builds the month's episode search and the Worker's daily
// check, run on a fake object: the Container's own machinery is not
// available in the test runtime (wikidata-import.test.ts).

import { env as bindings } from "cloudflare:workers";
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { EpisodeSearch } from "./episode-import.ts";
import { EPISODE_POLL_SECONDS } from "./episode-job.ts";
import { EPISODE_SETS_KEY, episodeSetsBytes, parseEpisodeSets } from "./episode-sets.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import worker, { ContainerProxy, EPISODE_CRON, type Env } from "./worker.ts";
import { CONTEXT } from "./test-support/context.ts";

/** The day of the live build in the seed manifest. */
const DAY = "2026-12-29";

/** A file of December's rows. */
const ROWS = "podcasts/found/2026-12/499587-05-0-0.jsonl.gz";

/**
 * A fake build object.
 *
 * @param keys - Files of rows in the bucket.
 * @returns The object and what it did in order.
 */
function fakeObject(keys: readonly string[]): { self: EpisodeSearch; calls: string[] } {
  const live = parseEpisodeSets(JSON.parse(seed("episode_sets", "month.json")));
  assert.ok(live !== undefined);
  const objects = new Map(keys.map((key): [string, Uint8Array] => [key, new Uint8Array(1)]));
  objects.set(EPISODE_SETS_KEY, episodeSetsBytes(live));
  const storage = new Map<string, unknown>();
  const calls: string[] = [];
  const self = Object.assign(Object.create(EpisodeSearch.prototype) as object, {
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
      return Response.json({ state: "running", generation: "2026-12-30" });
    },
    schedule: async (seconds: number) => void calls.push(`tick in ${seconds}`),
    stop: async () => void calls.push("stop"),
  });
  return { self: self as unknown as EpisodeSearch, calls };
}

const check = EpisodeSearch.prototype.check;

describe("episode search object", () => {
  it("suspends starts and stops the previous deployment's build when pinned", async () => {
    const o = fakeObject([ROWS]);
    assert.equal(await check.call(o.self, "2026-12-30"), "started");
    Object.assign(o.self, { env: { PODCAST_RELEASE: "a".repeat(64) } });
    assert.equal(await check.call(o.self, "2026-12-30"), "pinned");
    await o.self.tick();
    await o.self.tick();
    assert.deepEqual(o.calls.slice(3), ["stop"]);
  });

  it("starts the day's build of a month that has episodes, and polls it", async () => {
    const o = fakeObject([ROWS]);
    assert.equal(await check.call(o.self, "2026-12-30"), "started");
    assert.deepEqual(o.calls, [
      "start",
      'http://job/start {"generation":"2026-12-30","sets":["2026-12"]}',
      `tick in ${EPISODE_POLL_SECONDS}`,
    ]);
    await EpisodeSearch.prototype.tick.call(o.self);
    assert.deepEqual(o.calls.slice(3), ["http://job/status", `tick in ${EPISODE_POLL_SECONDS}`]);
  });

  it("starts nothing for a month without episodes or a build that is live", async () => {
    const o = fakeObject([ROWS]);
    assert.equal(await check.call(o.self, DAY), "nothing new");
    assert.equal(await check.call(o.self, "2027-01-04"), "nothing new");
    assert.deepEqual(o.calls, []);
    // The first of January still completes December, and the next days do if it did not.
    for (const day of ["2027-01-01", "2027-01-02"]) {
      const late = fakeObject([ROWS]);
      assert.equal(await check.call(late.self, day), "started");
      assert.equal(late.calls[1], `http://job/start {"generation":"${day}","sets":["2026-12"]}`);
    }
    // Shows that were embedded need no episode of the month.
    const shows = fakeObject(["podcasts/found/shows/499587-ff-0-0.jsonl.gz"]);
    assert.equal(await check.call(shows.self, "2027-01-02"), "started");
    assert.equal(
      shows.calls[1],
      'http://job/start {"generation":"2027-01-02","sets":["shows","alike"]}',
    );
  });

  it("answers its Container with a month's rows only", async () => {
    const proxy = {
      ctx: { props: { className: EpisodeSearch.name, containerId: "c", enableInternet: true } },
      env: { B2_BUCKET: "bookclerk-catalog", B2_KEY_ID: "k", B2_APPLICATION_KEY: "s" },
    } as unknown as ContainerProxy;
    const reply = await ContainerProxy.prototype.fetch.call(
      proxy,
      new Request("http://catalog.internal/podcasts/manifest.json"),
    );
    assert.equal(reply.status, 404);
    Object.assign(proxy, { env: { PODCAST_RELEASE: "a".repeat(64) } });
    const blocked = await ContainerProxy.prototype.fetch.call(
      proxy,
      new Request("http://catalog.internal/podcasts/search/manifest.json"),
    );
    assert.equal(blocked.status, 503);
  });
});

describe("episode search daily check", () => {
  it("runs from its cron only when the feed checks are turned on", async () => {
    const crons = JSON.parse((bindings as unknown as { CRONS: string }).CRONS) as string[];
    assert.ok(crons.includes(EPISODE_CRON));
    const days: string[] = [];
    const at = Date.UTC(2026, 11, 30, 4, 40);
    const run = { cron: EPISODE_CRON, scheduledTime: at } as ScheduledController;
    const env = {
      EPISODE_SEARCH: {
        getByName: () => ({
          check: async (day: string) => {
            days.push(day);
            return "started";
          },
        }),
      },
    };
    for (const setting of [undefined, "", "wikidata,podcast-index"])
      await worker.scheduled(
        run,
        { ...env, SCHEDULED_IMPORTS: setting } as unknown as Env,
        CONTEXT,
      );
    assert.deepEqual(days, []);
    await worker.scheduled(
      run,
      { ...env, SCHEDULED_IMPORTS: "podcast-feeds" } as unknown as Env,
      CONTEXT,
    );
    assert.deepEqual(days, ["2026-12-30"]);
    // Without the binding (local runs) the cron does nothing.
    await worker.scheduled(run, { SCHEDULED_IMPORTS: "podcast-feeds" } as unknown as Env, CONTEXT);
  });
});
