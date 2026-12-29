// Reads the listed podcasts' feeds for the first time
// (docs/adr/global-catalog.md#feed-checks).
//
// Usage: node scripts/seed-feeds.ts <catalog folder> [--parts 0-15] [--at-once 4]
//
// The folder is laid out like the bucket and holds the output of
// import-podcasts.ts. The script runs the Worker's own checks (feed-runs.ts)
// on it, with more hosts read at a time, and writes what to remember of
// each part's feeds under podcasts/feeds/ and every episode it found under
// podcasts/changes/<hour>/. A part is finished before the next begins and a
// finished feed is not due again, so a run that stops goes on where it was
// when started again. The hourly checks run only the parts whose file is in
// the bucket: seeding some of the 64 parts makes a trial.
//
// It makes requests to every show's host, one at a time a host in each part
// read at once. Embed the episodes before copying podcasts/feeds/ to the
// bucket, since the checks report only what changed after it.

import { existsSync } from "node:fs";
import { mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { parseArgs } from "node:util";

import type { CatalogBucket } from "../bucket.ts";
import type { RoundLimits } from "../feed-check.ts";
import { FEED_PARTS } from "../feed-state.ts";
import { shardName } from "../claim-files.ts";
import { checkPart, feedStateKey } from "../feed-parts.ts";

const { values: options, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    parts: { type: "string", default: `0-${FEED_PARTS - 1}` },
    "at-once": { type: "string", default: "4" },
  },
});
const [folder] = positionals;
const [, first = "", last = first] = /^(\d{1,2})(?:-(\d{1,2}))?$/.exec(options.parts) ?? [];
const atOnce = Number(options["at-once"]);
if (folder === undefined || first === "" || Number(first) > Number(last))
  throw new Error("usage: seed-feeds.ts <catalog folder> [--parts 0-15] [--at-once 4]");
if (Number(last) >= FEED_PARTS) throw new Error(`the parts are 0 to ${FEED_PARTS - 1}`);
if (!Number.isInteger(atOnce) || atOnce < 1 || atOnce > 16)
  throw new Error("--at-once takes 1 to 16");

/** How much a round does here: a workstation may have more hosts answering at once. */
const LIMITS: RoundLimits = {
  checks: 1000,
  bytes: 512 * 1024 * 1024,
  found: 256 * 1024 * 1024,
  hosts: 32,
  pauseMs: 1000,
  timeMs: 15 * 60_000,
};

/**
 * A folder as the catalog's bucket.
 *
 * @param root - The folder.
 * @returns The bucket; object keys are paths under the folder.
 */
function folderBucket(root: string): CatalogBucket {
  return {
    async get(key) {
      const path = join(root, key);
      return existsSync(path) ? new Uint8Array(await readFile(path)) : undefined;
    },
    async put(key, bytes) {
      const path = join(root, key);
      await mkdir(dirname(path), { recursive: true });
      // Whole or not at all: a stopped run leaves no short file.
      await writeFile(`${path}.part`, bytes);
      await rename(`${path}.part`, path);
    },
    async list(prefix) {
      const names = existsSync(join(root, prefix)) ? await readdir(join(root, prefix)) : [];
      return { keys: names.map((name) => `${prefix}${name}`) };
    },
    async delete(keys) {
      await Promise.all(keys.map((key) => rm(join(root, key), { force: true })));
    },
  };
}

const bucket = folderBucket(folder);
const tools = {
  fetcher: fetch,
  sleep: (ms: number): Promise<void> => sleep(ms),
  clock: (): number => Date.now(),
};
/** The hour the run began, which names the files of what it finds. */
const hour = Math.floor(Date.now() / 3_600_000);
const total = { checked: 0, failed: 0, changed: 0 };
const parts = Array.from({ length: Number(last) - Number(first) + 1 }, (_, i) => Number(first) + i);
const queue = parts.values();

/** Seeds one part after another until none is left. */
async function work(): Promise<void> {
  for (const part of queue) {
    if ((await bucket.get(feedStateKey(part))) === undefined)
      await bucket.put(feedStateKey(part), new Uint8Array());
    // A run started again within the hour must not write over what it found before.
    const kept = await bucket.list(`podcasts/changes/${hour}/`);
    let round = kept.keys.filter((key) => key.includes(`/${shardName(part)}-`)).length;
    for (let more = true; more; round++) {
      const done = await checkPart(bucket, { hour, part }, round, tools, LIMITS);
      if (!done.seeded) throw new Error("the folder holds no podcast manifest");
      total.checked += done.checked;
      total.failed += done.failed;
      total.changed += done.changed;
      console.log(JSON.stringify({ part, round, ...done }));
      more = done.more;
    }
  }
}

await Promise.all(Array.from({ length: atOnce }, work));
console.log(JSON.stringify(total));
