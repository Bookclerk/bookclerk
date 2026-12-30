// The steps of the Wikidata import job, apart from the server that runs
// them (wikidata-job.ts), so a test can hold what each script is given.

import { join } from "node:path";

import { CATALOG_ORIGIN } from "../catalog-outbound.ts";

/** Runs one script under scripts/ to its end; rejects when it fails. */
export type RunScript = (script: string, args: readonly string[]) => Promise<void>;

/** A step that ended the job. */
export type FailedStep = "filter" | "entities" | "pack";

/** Moves the filter's output between the job's disk and the bucket's layout (kept-entities.ts). */
export interface KeptEntities {
  /** Leaves a folder's output under `out`, for later runs. */
  readonly keep: (folder: string, out: string, generation: string) => void;
  /** Brings what the last full pass kept to a folder. */
  readonly load: (folder: string) => Promise<void>;
}

/**
 * Filters the dump, reads the articles and packs the facts with everything
 * the pack can join: the plots, the bios and the live catalog generation,
 * without which facts known only by ISBN, the facts of editions' works and
 * the translation links are missing. Without a dump, what the last full pass
 * filtered and read is packed again, joined to the catalog as it is now.
 *
 * @param run - Runs a script.
 * @param kept - Keeps the filter's output, and brings it back.
 * @param work - The job's folder; the packed files go to `out` in it.
 * @param url - The dump URL, or undefined to join the kept entities again.
 * @param generation - The facts generation to write.
 * @returns The step that failed, or undefined when the pack was written.
 */
export async function wikidataSteps(
  run: RunScript,
  kept: KeptEntities,
  work: string,
  url: string | undefined,
  generation: string,
): Promise<FailedStep | undefined> {
  const filtered = join(work, "filtered");
  const books = join(filtered, "books.jsonl");
  const linked = join(filtered, "linked.jsonl");
  const plots = join(filtered, "plots.jsonl");
  const bios = join(filtered, "bios.jsonl");
  const out = join(work, "out");
  try {
    if (url === undefined) await kept.load(filtered);
    else await run("filter-wikidata.ts", [url, filtered]);
  } catch (error) {
    console.error(error);
    return url === undefined ? "entities" : "filter";
  }
  if (url !== undefined) {
    // Articles are extra: when Wikipedia stops answering, the facts are
    // packed with those read so far.
    for (const args of [
      [books, plots],
      [linked, bios, "bios"],
    ])
      await run("fetch-plots.ts", args).catch((error: unknown) => console.error(error));
    try {
      kept.keep(filtered, out, generation);
    } catch (error) {
      console.error(error);
      return "entities";
    }
  }
  try {
    await run("pack-wikidata.ts", [
      books,
      linked,
      out,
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
