// The files that keep what a full Wikidata pass found
// (docs/adr/global-catalog.md#joining-wikidata-again).
//
// A pass over the dump takes hours; joining what it kept to the catalog does
// not. So the pass leaves its filtered entities and articles in the bucket,
// and later runs join them to newer catalog files without the dump. Each of
// the filter's outputs is cut into gzip files small enough for the Worker to
// copy; unpacked one after another they give the output back byte for byte.

import { FACTS_GENERATION_PATTERN } from "./wikidata-facts.ts";

/** Object key of the manifest of the kept entities. */
export const ENTITY_MANIFEST_KEY = "entities/manifest.json";

/** The filter's outputs that are kept, each `<name>.jsonl` on a job's disk. */
export const ENTITY_SETS = ["books", "linked", "plots", "bios"] as const;

/** One of the kept outputs. */
export type EntitySet = (typeof ENTITY_SETS)[number];

/** Most files one output is cut into. */
export const MAX_ENTITY_PARTS = 1000;

/** Largest file, in bytes: what the Worker copies in one piece. */
export const MAX_ENTITY_FILE = 32 * 1024 * 1024;

/** One kept file. */
export interface EntityFile {
  /** Its object key (entityFilePath). */
  readonly path: string;
  /** Its size in bytes. */
  readonly size: number;
}

/** What the manifest of the kept entities says is live. */
export interface EntityManifest {
  /** The facts generation of the full pass that kept them. */
  readonly generation: string;
  /** The files: the outputs in the order of ENTITY_SETS, each one's in order. */
  readonly files: readonly EntityFile[];
}

/**
 * Object key of one kept file.
 *
 * @param generation - The pass's facts generation.
 * @param set - Which output it is of.
 * @param part - Its place in that output, 0 to MAX_ENTITY_PARTS - 1.
 * @returns `entities/<generation>/<set>-ppp.jsonl.gz`.
 */
export function entityFilePath(generation: string, set: EntitySet, part: number): string {
  return `entities/${generation}/${set}-${String(part).padStart(3, "0")}.jsonl.gz`;
}

/** Keys of kept files. */
const ENTITY_FILE_KEY = /^entities\/[a-z0-9-]{1,40}\/(?:books|linked|plots|bios)-\d{3}\.jsonl\.gz$/;

/**
 * Whether a key is the manifest's or could be a kept file's.
 *
 * @param key - The key, untrusted.
 * @returns True when it is.
 */
export function isEntityObjectKey(key: string): boolean {
  return key === ENTITY_MANIFEST_KEY || ENTITY_FILE_KEY.test(key);
}

/**
 * Validates a manifest of kept entities.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed: version 1, a
 *   generation FACTS_GENERATION_PATTERN accepts, and files that are the
 *   outputs in the order of ENTITY_SETS, each cut into one or more parts
 *   counted from 0, with whole sizes from 1 to MAX_ENTITY_FILE.
 */
export function parseEntityManifest(value: unknown): EntityManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, generation, files } = value as Record<string, unknown>;
  if (version !== 1 || typeof generation !== "string" || !FACTS_GENERATION_PATTERN.test(generation))
    return undefined;
  if (!Array.isArray(files) || files.length > ENTITY_SETS.length * MAX_ENTITY_PARTS)
    return undefined;
  const list: EntityFile[] = [];
  let set = 0;
  let part = 0;
  for (const item of files as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, size } = item as Record<string, unknown>;
    if (typeof path !== "string" || typeof size !== "number") return undefined;
    if (!Number.isSafeInteger(size) || size < 1 || size > MAX_ENTITY_FILE) return undefined;
    const at = (s: number, p: number): string | undefined => {
      const name = ENTITY_SETS[s];
      return name === undefined ? undefined : entityFilePath(generation, name, p);
    };
    // The next part of the same output, or the first of the next one.
    if (part > 0 && path === at(set + 1, 0)) {
      set++;
      part = 0;
    }
    if (part >= MAX_ENTITY_PARTS || path !== at(set, part)) return undefined;
    part++;
    list.push({ path, size });
  }
  // Ending early would lose an output without a sign of it.
  if (set !== ENTITY_SETS.length - 1 || part === 0) return undefined;
  return { generation, files: list };
}
