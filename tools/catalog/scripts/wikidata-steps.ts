// The steps of the Wikidata import job, apart from the server that runs
// them (wikidata-job.ts), so a test can hold what each script is given.

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";

/** Runs one script under scripts/ to its end; rejects when it fails. */
export type RunScript = (script: string, args: readonly string[]) => Promise<void>;

/** A step that ended the job. */
export type FailedStep = "filter" | "pack";

/**
 * Filters the dump, reads the articles and packs the facts with everything
 * the pack can join: the plots, the bios and the live catalog generation,
 * without which facts known only by ISBN, the facts of editions' works and
 * the translation links are missing.
 *
 * @param run - Runs a script.
 * @param work - The job's folder; the packed files go to `out` in it.
 * @param url - The dump URL.
 * @param generation - The facts generation to write.
 * @returns The step that failed, or undefined when the pack was written.
 */
export async function wikidataSteps(
  run: RunScript,
  work: string,
  url: string,
  generation: string,
): Promise<FailedStep | undefined> {
  const filtered = join(work, "filtered");
  const books = join(filtered, "books.jsonl");
  const linked = join(filtered, "linked.jsonl");
  const plots = join(filtered, "plots.jsonl");
  const bios = join(filtered, "bios.jsonl");
  try {
    await run("filter-wikidata.ts", [url, filtered]);
  } catch (error) {
    console.error(error);
    return "filter";
  }
  // Articles are extra: when Wikipedia stops answering, the facts are
  // packed with those read so far.
  for (const args of [
    [books, plots],
    [linked, bios, "bios"],
  ])
    await run("fetch-plots.ts", args).catch((error: unknown) => console.error(error));
  try {
    await run("pack-wikidata.ts", [
      books,
      linked,
      join(work, "out"),
      generation,
      plots,
      CATALOG_ORIGIN,
      // The generation the manifest names when the pack starts.
      "",
      bios,
    ]);
  } catch (error) {
    console.error(error);
    return "pack";
  }
  return undefined;
}
