// Finds the files of generations nothing uses any more, and deletes them
// (docs/adr/global-catalog.md#cleanup).
//
// A generation's files share a folder, `<set>/<generation>/`, and its set's
// manifest names the generation that is live. A folder no manifest names is
// what a newer generation replaced or what a failed import left. The first
// run that finds one notes the day in a file of its own; once a folder has
// been unused for UNUSED_SECONDS, runs in the mode `delete` remove it. The
// mode `report`, which is the default, only says what they would remove.
//
// Only the sets in SETS are looked at. Fingerprints, contributed facts and
// the inbox keep files no manifest names, and their own folds clean up.

import type { CatalogBucket } from "./bucket.ts";
import { ENTITY_MANIFEST_KEY, parseEntityManifest } from "./entity-files.ts";
import { LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest } from "./librivox-records.ts";
import { parseSearchManifest, SEARCH_MANIFEST_KEY } from "./search-files.ts";
import { generations, MANIFEST_KEY, parseManifest } from "./storage.ts";
import { parseVectorManifest, VECTOR_MANIFEST_KEY } from "./vector-files.ts";
import { FACTS_MANIFEST_KEY, parseFactManifest } from "./wikidata-facts.ts";

/** Seconds a folder has to be seen unused before it may be deleted. */
export const UNUSED_SECONDS = 30 * 86_400;

/** Most files one run deletes; the next run goes on. */
export const MAX_DELETED = 2000;

/** Files deleted between two looks at the manifest. */
const DELETE_BATCH = 200;

/** Where the runs keep since when each folder is unused. */
export const CLEANUP_KEY = "maintenance/cleanup.json";

/** Most folders the file may list. */
export const MAX_FOLDERS = 1000;

/** What a run may do. */
export type CleanupMode = "report" | "delete";

/** A manifest, and which generations it says are in use. */
interface Source {
  /** The manifest's key. */
  readonly manifest: string;
  /**
   * Reads the manifest.
   *
   * @param value - The parsed JSON.
   * @returns The generations in use, or undefined for a malformed manifest.
   */
  readonly used: (value: unknown) => readonly string[] | undefined;
}

/**
 * A source whose manifest names one generation.
 *
 * @param manifest - The manifest's key.
 * @param parse - The manifest's parser.
 * @returns The source.
 */
function single(
  manifest: string,
  parse: (value: unknown) => { readonly generation: string } | undefined,
): Source {
  return {
    manifest,
    used: (value) => {
      const parsed = parse(value);
      return parsed === undefined ? undefined : [parsed.generation];
    },
  };
}

/** The Open Library base; its replaced generations are its import's to delete (retireStep). */
const BASE: Source = {
  manifest: MANIFEST_KEY,
  used: (value) => {
    const live = parseManifest(value);
    if (live === undefined) return undefined;
    return [...generations(live), ...(live.retired ?? [])].map((g) => g.generation);
  },
};

/** The sets cleaned up, by the prefix of their folders. `import` is the import's scratch. */
const SETS: Readonly<Record<string, Source>> = {
  index: BASE,
  names: BASE,
  records: BASE,
  import: BASE,
  wikidata: single(FACTS_MANIFEST_KEY, parseFactManifest),
  entities: single(ENTITY_MANIFEST_KEY, parseEntityManifest),
  librivox: single(LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest),
  search: single(SEARCH_MANIFEST_KEY, parseSearchManifest),
  vectors: {
    manifest: VECTOR_MANIFEST_KEY,
    used: (value) => {
      const live = parseVectorManifest(value);
      if (live === undefined) return undefined;
      const newer = Object.values(live.models).flatMap(({ changes }) => changes ?? []);
      return [live.generation, ...newer.map(({ generation }) => generation)];
    },
  },
};

/** A generation's folder in one set. */
const FOLDER = /^([a-z]+)\/([a-z0-9-]{1,40})\//;

/** Since when each unused folder is known to be unused, in seconds since the epoch. */
export type UnusedSince = ReadonlyMap<string, number>;

/** An unused folder a run found. */
export interface UnusedFolder {
  /** `<set>/<generation>`. */
  readonly folder: string;
  /** Its files when the run began. */
  readonly files: number;
  /** When a run first found it unused, in seconds since the epoch. */
  readonly since: number;
  /** Whether it has waited long enough to be deleted. */
  readonly due: boolean;
}

/** What a run found and did. */
export interface CleanupResult {
  /** What the run was allowed to do. */
  readonly mode: CleanupMode;
  /** The unused folders, by name. */
  readonly unused: readonly UnusedFolder[];
  /** Files deleted. */
  readonly deleted: number;
  /** Manifests that could not be read; their sets were left alone. */
  readonly unreadable: readonly string[];
}

/**
 * The mode a setting asks for.
 *
 * @param setting - The Worker's variable CLEANUP.
 * @returns The mode; `report` when it is unset or empty.
 * @throws Error for any other word, so a misspelled one is noticed.
 */
export function cleanupMode(setting: string | undefined): CleanupMode {
  if (setting === undefined || setting === "" || setting === "report") return "report";
  if (setting === "delete") return "delete";
  throw new Error(`CLEANUP is neither report nor delete: ${JSON.stringify(setting)}`);
}

/**
 * Validates the file that says since when folders are unused.
 *
 * @param value - The parsed JSON.
 * @returns The days by folder, or undefined when it is malformed.
 */
export function parseUnused(value: unknown): UnusedSince | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { version, unused } = value as Record<string, unknown>;
  if (version !== 1 || !Array.isArray(unused) || unused.length > MAX_FOLDERS) return undefined;
  const out = new Map<string, number>();
  for (const item of unused as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { folder, since } = item as Record<string, unknown>;
    if (typeof folder !== "string" || typeof since !== "number") return undefined;
    const found = FOLDER.exec(`${folder}/`);
    if (found?.[0] !== `${folder}/` || !Object.hasOwn(SETS, found[1] ?? "")) return undefined;
    if (!Number.isSafeInteger(since) || since < 0 || out.has(folder)) return undefined;
    out.set(folder, since);
  }
  return out;
}

/**
 * Reads a JSON file.
 *
 * @param bucket - The bucket.
 * @param key - The file.
 * @returns Its value, `null` when it is not JSON, or undefined when there is none.
 */
async function readJson(bucket: CatalogBucket, key: string): Promise<unknown> {
  const bytes = await bucket.get(key);
  if (bytes === undefined) return undefined;
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
}

/**
 * The generations a source's manifest says are in use, read anew.
 *
 * @param bucket - The bucket.
 * @param source - The source.
 * @returns The generations; `absent` without a manifest and `unreadable` for
 *   a malformed one. Neither says that anything is unused.
 */
async function inUse(
  bucket: CatalogBucket,
  source: Source,
): Promise<ReadonlySet<string> | "absent" | "unreadable"> {
  const value = await readJson(bucket, source.manifest);
  if (value === undefined) return "absent";
  const used = source.used(value);
  return used === undefined ? "unreadable" : new Set(used);
}

/**
 * Counts the files of each generation's folder in a set.
 *
 * @param bucket - The bucket.
 * @param set - The set.
 * @returns The number of files by generation. Files outside a generation's
 *   folder, such as the set's manifest, are not counted.
 */
async function countFiles(bucket: CatalogBucket, set: string): Promise<Map<string, number>> {
  const counts = new Map<string, number>();
  let cursor: string | undefined;
  do {
    const page = await bucket.list(`${set}/`, cursor);
    for (const key of page.keys) {
      const generation = FOLDER.exec(key)?.[2];
      if (generation !== undefined) counts.set(generation, (counts.get(generation) ?? 0) + 1);
    }
    cursor = page.cursor;
  } while (cursor !== undefined);
  return counts;
}

/**
 * Deletes files of an unused folder. The manifest is read again before
 * each batch, since a person may have made the generation live meanwhile.
 *
 * @param bucket - The bucket.
 * @param folder - `<set>/<generation>`.
 * @param limit - Most files to delete.
 * @returns How many files were deleted, and whether the folder is empty.
 */
async function deleteFolder(
  bucket: CatalogBucket,
  folder: string,
  limit: number,
): Promise<{ deleted: number; empty: boolean }> {
  const [set = "", generation = ""] = folder.split("/");
  const source = SETS[set];
  let deleted = 0;
  while (source !== undefined && deleted < limit) {
    const used = await inUse(bucket, source);
    if (typeof used === "string" || used.has(generation)) break;
    const keys: string[] = [];
    const most = Math.min(DELETE_BATCH, limit - deleted);
    let cursor: string | undefined;
    do {
      const page = await bucket.list(`${folder}/`, cursor);
      keys.push(...page.keys.slice(0, most - keys.length));
      cursor = page.cursor;
    } while (cursor !== undefined && keys.length < most);
    if (keys.length === 0) return { deleted, empty: true };
    await bucket.delete(keys);
    deleted += keys.length;
  }
  return { deleted, empty: false };
}

/**
 * Looks for unused folders once, notes since when each is unused, and in
 * the mode `delete` removes files of those that have waited long enough.
 *
 * A set without a manifest, or with one that cannot be read, is left alone:
 * nothing then says which of its files are used. What was noted about it
 * is kept.
 *
 * @param bucket - The bucket.
 * @param mode - What the run may do.
 * @param now - The time, in seconds since the epoch.
 * @returns What it found and did.
 */
export async function cleanUp(
  bucket: CatalogBucket,
  mode: CleanupMode,
  now: number,
): Promise<CleanupResult> {
  // A malformed note starts every wait again rather than ending one early.
  const noted = parseUnused(await readJson(bucket, CLEANUP_KEY)) ?? new Map<string, number>();
  const next = new Map<string, number>();
  const unused: UnusedFolder[] = [];
  const unreadable = new Set<string>();
  for (const [set, source] of Object.entries(SETS)) {
    const used = await inUse(bucket, source);
    if (typeof used === "string") {
      if (used === "unreadable") unreadable.add(source.manifest);
      for (const [folder, since] of noted)
        if (folder.startsWith(`${set}/`) && next.size < MAX_FOLDERS) next.set(folder, since);
      continue;
    }
    for (const [generation, files] of await countFiles(bucket, set)) {
      const folder = `${set}/${generation}`;
      if (used.has(generation) || next.size >= MAX_FOLDERS) continue;
      const since = Math.min(noted.get(folder) ?? now, now);
      next.set(folder, since);
      unused.push({ folder, files, since, due: now - since >= UNUSED_SECONDS });
    }
  }
  let deleted = 0;
  if (mode === "delete")
    for (const { folder, due } of unused) {
      if (!due || deleted >= MAX_DELETED) continue;
      const done = await deleteFolder(bucket, folder, MAX_DELETED - deleted);
      deleted += done.deleted;
      if (done.empty) next.delete(folder);
    }
  const note = { version: 1, unused: [...next].map(([folder, since]) => ({ folder, since })) };
  await bucket.put(CLEANUP_KEY, new TextEncoder().encode(JSON.stringify(note)));
  return { mode, unused, deleted, unreadable: [...unreadable] };
}
