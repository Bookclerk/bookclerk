/** Pairing, rollback and namespace isolation on the same Worker readers as production. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { importSecret, signToken } from "./access.ts";
import { TRANSCRIPT_QUEUE } from "./embed-queue.ts";
import { changesKeys, publishChanged } from "./feed-parts.ts";
import { PodcastFeeds } from "./feed-runs.ts";
import { INDEX_SHARDS } from "./identifiers.ts";
import { pinPodcasts } from "./podcast-release.ts";
import { episodesKey, publishEpisodes } from "./show-episodes.ts";
import { CONTEXT } from "./test-support/context.ts";
import { seeds } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import worker, {
  CHANGED_PATH,
  EPISODES_PATH,
  EPISODE_CRON,
  EPISODE_SEARCH_PATH,
  FEED_CRON,
  FIELD_PATH,
  handle,
  NAMES_PATH,
  PODCAST_CRON,
  type Deps,
  type Env,
} from "./worker.ts";

const bytes = new TextEncoder();
const catalog = new Map(seeds("podcast_manifest")).get("empty.json")!;
const search = new Map(seeds("episode_sets")).get("seed.json")!;

/** Compute a reference digest without the Worker's formatter. */
async function checksum(text: string) {
  const sum = await crypto.subtle.digest("SHA-256", bytes.encode(text));
  return Array.from(new Uint8Array(sum), (x) => (x + 256).toString(16).slice(1)).join("");
}

it("never pairs the recovered episodes with an old catalog and prefixes both caches", async () => {
  const files = new Map<string, Uint8Array>();
  const paths: string[] = [];
  const read = async (path: string) => {
    paths.push(path);
    return new Uint8Array();
  };
  const deps: Deps = {
    bucket: memoryBucket(files),
    readBlock: read,
    readRange: read,
    now: () => 1,
  };
  assert.equal(pinPodcasts(deps), deps);
  const pin = await checksum((await checksum(catalog)) + ":" + (await checksum(search)));
  const root = "podcast-release/v2/" + pin + "/";
  const showPath = "podcasts/manifest.json",
    episodePath = "podcasts/search/manifest.json";
  files.set(showPath, bytes.encode(catalog));
  files.set(episodePath, bytes.encode(search));
  files.set(root + episodePath, bytes.encode(search));
  assert.equal(await pinPodcasts(deps, pin).podcastPair?.(), undefined);
  files.set(root + showPath, bytes.encode(catalog + " "));
  assert.equal(await pinPodcasts(deps, pin).podcastPair?.(), undefined);
  files.set(root + showPath, bytes.encode(catalog));
  const pinned = pinPodcasts(deps, pin);
  const pair = await pinned.podcastPair?.();
  assert.equal(pair?.catalog.state, "podcasts/state-4444444444444444.txt");
  assert.equal(pair.search.sets[0]?.name, "seed-00");
  assert.equal(await pinPodcasts(deps, pin).podcastPair?.(), pair);
  assert.equal(await pinPodcasts(deps, "../" + pin).podcastPair?.(), undefined);
  assert.equal(await pinPodcasts(deps, "0".repeat(64)).podcastPair?.(), undefined);
  await pinned.readRange("podcasts/search/part", 1, 10);
  await pinned.readBlock("podcasts/record", 0, 99, 1);
  await pinned.readRange("titles/v2/part", 0, 10);
  assert.deepEqual(paths, [
    root + "podcasts/search/part",
    root + "podcasts/record",
    "titles/v2/part",
  ]);
});

it("isolates episode pages, hourly cursors and podcast fields after sign-in", async () => {
  const files = new Map<string, Uint8Array>();
  const bucket = memoryBucket(files);
  const source = catalog + "\n";
  const pin = await checksum((await checksum(source)) + ":" + (await checksum(search)));
  const root = "podcast-release/v2/" + pin + "/";
  const secret = "p".repeat(40);
  const token = await signToken(await importSecret(secret), {
    key: "podcasts",
    tier: "basic",
    expires: 60,
  });
  const reads: string[] = [];
  const deps: Deps = {
    bucket: {
      ...bucket,
      get: async (key, range) => {
        reads.push(key);
        return bucket.get(key, range);
      },
    },
    readBlock: async () => assert.fail("unexpected block read"),
    readRange: async (path) => {
      reads.push(path);
      throw new Error("field files absent");
    },
    now: () => 1,
  };
  const ask = async (path: string, body: object, release?: string) => {
    reads.length = 0;
    const limiter = { limit: async () => ({ success: true }) };
    const env = {
      TOKEN_SECRET: secret,
      LIMIT_BASIC: limiter,
      FIELD_GENERATIONS: { show: "public-pod-1", episode: "public-pod-2", edition: "books" },
      PODCAST_RELEASE: release,
      SEARCH_WORDS: {
        vector: async () => {
          reads.push("vector");
        },
      },
    } as unknown as Env;
    const request = new Request("https://api.bookclerk.app" + path, {
      method: "POST",
      headers: { authorization: "Bearer " + token, "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    return handle(request, env, deps);
  };
  const episode = (title: string) =>
    JSON.stringify({
      show: 1,
      episodes: [
        { id: "0".repeat(16), guid: "g", title, notes: "", at: 1, kind: "full", explicit: false },
      ],
      removed: [],
    });
  await publishEpisodes(bucket, [episode("Live")], 500_000);
  await bucket.put(changesKeys(500_000, 1, 0).shows, bytes.encode("1\n"));
  await publishChanged(bucket, 500_000);
  assert.equal((await ask(CHANGED_PATH, { after: 499999 }, pin)).status, 503);
  assert.equal(reads.length, 0);
  assert.equal((await ask(CHANGED_PATH, { after: 499999 })).status, 200);
  // An invalid pair must be rejected before reading a field file or making a vector.
  for (const collection of ["show", "episode"]) {
    const reply = await ask(FIELD_PATH, { collection, fields: { title: "Space" } }, pin);
    assert.equal(reply.status, 503);
    assert.deepEqual(await reply.json(), { error: "not_loaded" });
    assert.ok(reads.every((key) => key.startsWith(root)));
  }
  assert.equal((await ask(EPISODE_SEARCH_PATH, { text: "space" }, pin)).status, 503);
  assert.ok(!reads.includes("vector"));
  await ask(FIELD_PATH, { collection: "edition", fields: { title: "Space" } }, pin);
  assert.deepEqual(reads, ["fields/v1/edition/books/sizes.bin"]);
  const base = {
    version: 1,
    generation: "ol-test",
    indexSizes: new Array<number>(INDEX_SHARDS).fill(0),
  };
  files.set("manifest.json", bytes.encode(JSON.stringify(base)));
  assert.equal((await ask(NAMES_PATH, { kind: "title", prefix: "space" }, pin)).status, 200);
  assert.deepEqual(reads, ["manifest.json"]);
  assert.equal((await ask(NAMES_PATH, { kind: "podcast", prefix: "space" }, pin)).status, 503);
  assert.equal((await ask(EPISODES_PATH, { show: 1 }, pin)).status, 503);
  files.set(root + "podcasts/manifest.json", bytes.encode(source));
  files.set(root + "podcasts/search/manifest.json", bytes.encode(search));
  assert.equal((await ask(EPISODES_PATH, { show: 1 }, pin)).status, 404);
  assert.ok(reads.every((key) => key.startsWith(root)));
  assert.equal((await ask(NAMES_PATH, { kind: "podcast", prefix: "space" }, pin)).status, 200);
  for (const [collection, generation] of [
    ["show", "public-pod-1"],
    ["episode", "public-pod-2"],
  ]) {
    const result = await ask(FIELD_PATH, { collection, fields: { title: "Space" } }, pin);
    assert.deepEqual(await result.json(), { error: "unavailable" });
    assert.deepEqual(reads, [`fields/v1/${collection}/${generation}/sizes.bin`]);
  }
  const copy = memoryBucket();
  await publishEpisodes(copy, [episode("Snapshot")], 499_000);
  const key = episodesKey(1);
  files.set(root + key, (await copy.get(key))!);
  const page = await ask(EPISODES_PATH, { show: 1 }, pin);
  assert.equal(page.status, 200);
  assert.match(await page.text(), /Snapshot/);
  assert.deepEqual(reads, [root + key]);
  files.set(root + key, bytes.encode("malformed"));
  const damaged = await ask(EPISODES_PATH, { show: 1 }, pin);
  assert.equal(damaged.status, 503);
  assert.doesNotMatch(await damaged.text(), /podcasts\/episodes\/|Live/);
  assert.deepEqual(reads, [root + key]);
  assert.match(await (await ask(EPISODES_PATH, { show: 1 })).text(), /Live/);
  assert.deepEqual(reads, [key]);
});

it("keeps stale cron, workflow and queue messages away from the live feed state while pinned", async () => {
  const forbidden = () => assert.fail("podcast work has to wait");
  const env = {
    SCHEDULED_IMPORTS: "podcast-index,podcast-feeds,podcast-transcripts",
    PODCAST_RELEASE: "1".repeat(64),
    PODCAST_IMPORT: { getByName: forbidden },
    EPISODE_SEARCH: { getByName: forbidden },
    PODCAST_FEEDS: { create: forbidden },
    TEXT_EMBEDDER: { getByName: forbidden },
    EMBED_QUEUE: {},
  } as unknown as Env;
  for (const cron of [FEED_CRON, PODCAST_CRON, EPISODE_CRON]) {
    const run = { cron, scheduledTime: 0 } as ScheduledController;
    await worker.scheduled(run, env, CONTEXT);
  }
  const workflow = { env } as unknown as PodcastFeeds;
  const args = [{ payload: { hour: 500000 } }, {}] as unknown as Parameters<PodcastFeeds["run"]>;
  assert.equal(await PodcastFeeds.prototype.run.call(workflow, ...args), "pinned");
  let acks = 0;
  for (const queue of ["bookclerk-catalog-embed", TRANSCRIPT_QUEUE]) {
    const messages = [{ body: {}, ack: () => acks++, retry: forbidden }];
    const batch = { queue, messages } as unknown as Parameters<typeof worker.queue>[0];
    await worker.queue(batch, env);
  }
  assert.equal(acks, 2);
});
