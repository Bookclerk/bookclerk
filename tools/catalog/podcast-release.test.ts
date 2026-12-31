/** Pairing, rollback and namespace isolation on the same Worker readers as production. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { pinPodcasts } from "./podcast-release.ts";
import { seeds } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";
import type { Deps } from "./worker.ts";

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
