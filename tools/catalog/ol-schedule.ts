// When Open Library is imported, and what of it
// (docs/adr/global-catalog.md#open-library-updates).
//
// Open Library publishes one set of dumps a month. A daily cron asks which
// dump is the latest; when it is newer than what is live, it starts an
// import: of what changed since the base, or of everything once the base is
// FULL_AFTER_DAYS old. A dump is announced before all of its files are up,
// so nothing starts until every file answers. The answers come from outside
// and are parsed here, sans-IO; the import checks its parameters again.

import { isDay, type ImportParams } from "./ol-import.ts";
import { manifestVersion, type Manifest } from "./storage.ts";

/** Days after its dump at which the base is built anew instead of adding to its changes. */
export const FULL_AFTER_DAYS = 85;

/**
 * Days before the base's dump from which changes are read. A dump is
 * written over some hours and named after one day of them.
 */
export const OVERLAP_DAYS = 2;

/** Times one dump is tried before the schedule leaves it to a person. */
export const ATTEMPTS = 3;

/** Milliseconds in a day. */
const DAY_MS = 86_400_000;

/** Where Open Library says which dump is the latest: it redirects to a dated file. */
const LATEST = "https://openlibrary.org/data/ol_dump_editions_latest.txt.gz";

/** The dumps an import of changes reads. */
const KINDS = ["editions", "authors", "works", "deletes", "redirects"] as const;

/** One of the dumps. */
type DumpKind = (typeof KINDS)[number];

/** Longest redirect target parsed, in code units. */
const MAX_LOCATION = 300;

/**
 * The day of the dump a redirect leads to.
 *
 * @param location - The redirect's Location header, untrusted.
 * @returns The day as `YYYY-MM-DD`, or undefined unless the location is
 *   exactly the archive.org file of one dated editions dump.
 */
export function dumpDay(location: string | null): string | undefined {
  if (location === null || location.length > MAX_LOCATION) return undefined;
  const day = /_(\d{4}-\d{2}-\d{2})\.txt\.gz$/.exec(location)?.[1];
  if (day === undefined || !isDay(day)) return undefined;
  return location === datedDump("editions", day) ? day : undefined;
}

/**
 * The URL of one dated dump.
 *
 * @param kind - Which dump.
 * @param day - Its day, as dumpDay gives it.
 * @returns The URL.
 */
export function datedDump(kind: DumpKind, day: string): string {
  return `https://archive.org/download/ol_dump_${day}/ol_dump_${kind}_${day}.txt.gz`;
}

/**
 * The day of the dump a generation was built from.
 *
 * @param generation - Its name, such as `ol-2026-11-30` or `ol-2026-11-30-b`.
 * @returns The day, or undefined when the name holds none.
 */
export function generationDay(generation: string): string | undefined {
  const day = /^ol-(\d{4}-\d{2}-\d{2})(?:-|$)/.exec(generation)?.[1];
  return day !== undefined && isDay(day) ? day : undefined;
}

/**
 * Decides what to import of a dump.
 *
 * @param manifest - The live manifest.
 * @param day - The latest dump's day.
 * @returns The import's parameters, or undefined when the dump is not newer
 *   than what is live. A base whose name holds no day is built anew.
 */
export function planImport(manifest: Manifest, day: string): ImportParams | undefined {
  const base = generationDay(manifest.generation);
  const live = generationDay(manifest.changes?.generation ?? manifest.generation);
  if (live !== undefined && day <= live) return undefined;
  const dumps = {
    url: datedDump("editions", day),
    authorsUrl: datedDump("authors", day),
    worksUrl: datedDump("works", day),
  };
  const age = base === undefined ? Infinity : (Date.parse(day) - Date.parse(base)) / DAY_MS;
  if (base === undefined || age >= FULL_AFTER_DAYS) return { generation: `ol-${day}`, ...dumps };
  const since = new Date(Date.parse(base) - OVERLAP_DAYS * DAY_MS).toISOString().slice(0, 10);
  return {
    generation: `ol-${day}-changes`,
    ...dumps,
    changes: { base: manifest.generation, since },
    deletesUrl: datedDump("deletes", day),
    redirectsUrl: datedDump("redirects", day),
  };
}

/** What a look for a new dump led to. */
export type ScheduleOutcome =
  /** The live files are as new as the latest dump. */
  | { readonly state: "current"; readonly live: string }
  /** The latest dump is not whole yet, or could not be read. */
  | { readonly state: "waiting"; readonly reason: string }
  /** An import of the dump is going on, or ended without being published. */
  | { readonly state: "running" | "complete"; readonly generation: string }
  /** An import was started. */
  | { readonly state: "started"; readonly generation: string }
  /** Every attempt failed; a person has to look. */
  | { readonly state: "failed"; readonly generation: string };

/** The part of a Workflow binding the schedule uses. */
export interface ImportStarter {
  /** Finds an instance; rejects when there is none with the id. */
  get(id: string): Promise<{ status(): Promise<{ status: string }> }>;
  /** Starts an instance; rejects when the id is taken. */
  create(options: { id: string; params: ImportParams }): Promise<unknown>;
}

/** Statuses of an instance that ended without publishing. */
const FAILED: ReadonlySet<string> = new Set(["errored", "terminated"]);

/**
 * Looks for a dump newer than what is live and starts its import. The
 * instance is named after the generation, so a second look the same day
 * finds the first one's import instead of starting another. A failed import
 * is tried again under a new name, since its files may be cached.
 *
 * @param imports - Finds and starts imports.
 * @param manifest - The live manifest.
 * @param fetcher - fetch; tests replace it.
 * @returns What came of it.
 */
export async function startOpenLibrary(
  imports: ImportStarter,
  manifest: Manifest,
  fetcher: typeof fetch = fetch,
): Promise<ScheduleOutcome> {
  const latest = await fetcher(LATEST, { method: "HEAD", redirect: "manual" });
  const day = dumpDay(latest.headers.get("location"));
  if (day === undefined)
    return { state: "waiting", reason: `the latest dump is unknown (HTTP ${latest.status})` };
  const plan = planImport(manifest, day);
  if (plan === undefined) return { state: "current", live: manifestVersion(manifest) };
  for (const url of [
    plan.url,
    plan.authorsUrl,
    plan.worksUrl,
    plan.deletesUrl,
    plan.redirectsUrl,
  ]) {
    if (url === undefined) continue;
    const { ok, status } = await fetcher(url, { method: "HEAD" });
    if (!ok) return { state: "waiting", reason: `${url} answered ${status}` };
  }
  for (let attempt = 1; attempt <= ATTEMPTS; attempt++) {
    const generation = attempt === 1 ? plan.generation : `${plan.generation}-try${attempt}`;
    const status = await instanceStatus(imports, generation);
    if (status === undefined) {
      await imports.create({ id: generation, params: { ...plan, generation } });
      return { state: "started", generation };
    }
    if (!FAILED.has(status))
      return { state: status === "complete" ? "complete" : "running", generation };
  }
  return { state: "failed", generation: plan.generation };
}

/**
 * An import's status.
 *
 * @param imports - Finds imports.
 * @param id - The instance.
 * @returns Its status, or undefined when there is no such instance.
 */
async function instanceStatus(imports: ImportStarter, id: string): Promise<string | undefined> {
  let instance: Awaited<ReturnType<ImportStarter["get"]>>;
  try {
    instance = await imports.get(id);
  } catch {
    // Workflows rejects an unknown id. Any other failure ends here too, and
    // then create rejects the id that is taken.
    return undefined;
  }
  return (await instance.status()).status;
}
