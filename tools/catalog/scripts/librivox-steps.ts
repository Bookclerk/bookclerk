// The steps of the LibriVox import job, apart from the server that runs them
// (librivox-job.ts), so a test can hold what each script is given.

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";
import type { RunScript } from "./wikidata-steps.ts";

/** A step that ended the job. */
export type FailedLibrivoxStep = "feed" | "entities" | "pack";

/**
 * Reads LibriVox's feed and packs it, joined to the live catalog and to what
 * the last full Wikidata pass found.
 *
 * @param run - Runs a script.
 * @param load - Brings the kept Wikidata entities to a folder.
 * @param work - The job's folder; the packed files go to `out` in it.
 * @param generation - The generation to write.
 * @returns The step that failed, or undefined when the pack was written.
 */
export async function librivoxSteps(
  run: RunScript,
  load: (folder: string) => Promise<void>,
  work: string,
  generation: string,
): Promise<FailedLibrivoxStep | undefined> {
  const pages = join(work, "pages");
  const filtered = join(work, "filtered");
  const steps: [FailedLibrivoxStep, () => Promise<void>][] = [
    // First, since it needs nothing but LibriVox and says soonest if that is down.
    ["feed", () => run("fetch-librivox.ts", [pages])],
    ["entities", () => load(filtered)],
    [
      "pack",
      () =>
        run("pack-librivox.ts", [
          pages,
          join(work, "out"),
          generation,
          CATALOG_ORIGIN,
          "",
          filtered,
        ]),
    ],
  ];
  for (const [name, step] of steps)
    try {
      await step();
    } catch (error) {
      console.error(error);
      return name;
    }
  return undefined;
}
