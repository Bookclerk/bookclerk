// The steps of the daily build of the episodes' search, apart from the
// server that runs them (episode-job.ts), so a test can run them against a
// server of its own.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import type { EpisodeStart } from "../episode-job.ts";
import { foundPrefix, isFoundFile } from "../episode-embed.ts";
import {
  ALIKE_SET,
  EPISODE_SETS_KEY,
  ofEpisodes,
  parseEpisodeSets,
  setFileSize,
  SET_PIECE,
  setPiecePath,
  SHOWS_SET,
  type EpisodeSet,
} from "../episode-sets.ts";
import { retried } from "./podcast-steps.ts";
import type { RunScript } from "./wikidata-steps.ts";

/** A step that ended the job. */
export type FailedEpisodeStep = "episodes" | "build";

/** Files read at a time. */
const AT_ONCE = 16;

/**
 * The pieces of what a set says of the shows or takes from earlier sets.
 *
 * @param set - The set.
 * @param file - Which file to read.
 * @returns Their keys, in order.
 */
export function summaryPieces(set: EpisodeSet, file: "about" | "gone"): string[] {
  return Array.from({ length: Math.ceil(setFileSize(set, file) / SET_PIECE) }, (_, i) =>
    setPiecePath(set, file, i),
  );
}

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
  const readAny = (key: string): Promise<Uint8Array | undefined> =>
    retried(wait, async () => {
      const response = await fetch(`${origin}/${key}`);
      if (response.status === 404) return undefined;
      if (!response.ok) throw new Error(`${key}: HTTP ${response.status}`);
      return response.bytes();
    });
  const read = async (key: string): Promise<Uint8Array> => {
    const bytes = await readAny(key);
    if (bytes === undefined) throw new Error(`${key} is not there`);
    return bytes;
  };
  let step: FailedEpisodeStep = "episodes";
  try {
    const keys: string[] = [];
    // The shows' two sets have the same rows.
    for (const set of new Set(sets.map((own) => (own === ALIKE_SET ? SHOWS_SET : own)))) {
      const list = new TextDecoder().decode(await read(foundPrefix(set)));
      keys.push(...list.split("\n").filter(isFoundFile));
    }
    if (!sets.every(ofEpisodes)) {
      // Their build also reads what the live episodes' sets say of the shows.
      const manifest = await readAny(EPISODE_SETS_KEY);
      if (manifest !== undefined) {
        const live = parseEpisodeSets(JSON.parse(new TextDecoder().decode(manifest)));
        if (live === undefined) throw new Error("the manifest of the episodes' sets is malformed");
        const abouts = live.sets.filter(({ name }) => ofEpisodes(name) && !sets.includes(name));
        // Use the same manifest for choosing pieces and for the build.
        const path = join(rows, EPISODE_SETS_KEY);
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, manifest);
        for (const set of abouts) {
          keys.push(...summaryPieces(set, "about"));
          if (sets.includes(ALIKE_SET)) keys.push(...summaryPieces(set, "gone"));
        }
      }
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
    // The build can learn which old rows need recounting only after making
    // the new sets. Stream those pieces on demand so the disk need not fit them.
    await run("build-episodes.ts", [
      sets.join(","),
      generation,
      rows,
      join(work, "out"),
      "--origin",
      origin,
    ]);
    return undefined;
  } catch (error) {
    console.error(error);
    return step;
  }
}
