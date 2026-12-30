// The steps of the daily build of the episodes' search, apart from the
// server that runs them (episode-job.ts), so a test can run them against a
// server of its own.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import type { EpisodeStart } from "../episode-job.ts";
import { foundPrefix, isFoundFile } from "../episode-embed.ts";
import { retried } from "./podcast-steps.ts";
import type { RunScript } from "./wikidata-steps.ts";

/** A step that ended the job. */
export type FailedEpisodeStep = "episodes" | "build";

/** Files read at a time. */
const AT_ONCE = 16;

/**
 * Copies the rows of some sets and builds them (build-episodes.ts).
 *
 * @param run - Runs a script.
 * @param work - The job's folder; the files go to `out` in it.
 * @param start - The day, which names the build, and the sets.
 * @param origin - Where the catalog's files are read (serveFound).
 * @param wait - Milliseconds before a failed read is tried again.
 * @returns The step that failed, or undefined when the files were made.
 */
export async function episodeSteps(
  run: RunScript,
  work: string,
  { generation, sets }: EpisodeStart,
  origin: string,
  wait = 5000,
): Promise<FailedEpisodeStep | undefined> {
  const rows = join(work, "rows");
  const read = (key: string): Promise<Uint8Array> =>
    retried(wait, async () => {
      const response = await fetch(`${origin}/${key}`);
      if (!response.ok) throw new Error(`${key}: HTTP ${response.status}`);
      return response.bytes();
    });
  let step: FailedEpisodeStep = "episodes";
  try {
    const keys: string[] = [];
    for (const set of sets) {
      const list = new TextDecoder().decode(await read(foundPrefix(set)));
      keys.push(...list.split("\n").filter(isFoundFile));
    }
    const queue = keys.values();
    await Promise.all(
      Array.from({ length: AT_ONCE }, async () => {
        for (const key of queue) {
          const path = join(rows, key);
          mkdirSync(dirname(path), { recursive: true });
          writeFileSync(path, await read(key));
        }
      }),
    );
    step = "build";
    await run("build-episodes.ts", [sets.join(","), generation, rows, join(work, "out")]);
    return undefined;
  } catch (error) {
    console.error(error);
    return step;
  }
}
