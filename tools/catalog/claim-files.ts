// The files edition claims are published in
// (docs/adr/global-catalog.md#edition-claims).
//
// Two sets of files under `contributed/`: record entries keyed by catalog
// id, read beside every other source's, and identifier index rows, read
// beside the base index. Each set is cut into 256 shards by the first byte
// of its keys, one file a shard. The fold writes a changed shard's file
// whole under a new name and then names it in the manifest, so a file never
// changes and a reader never sees half of a run. Sans-IO but for the reads.

import type { NameFile } from "./name-files.ts";
import { formatPrefix } from "./lookup-request.ts";
import { lookupPrefix, type IndexRow } from "./parquet-index.ts";
import {
  blockFile,
  eachPrefix,
  lookupPrefixes,
  type BlockReader,
  type FooterCache,
  type Manifest,
} from "./storage.ts";

/** Object key of the manifest of the contributed files. */
export const CLAIMS_MANIFEST_KEY = "contributed/manifest.json";

/** Shards each set is cut into: the first byte of a key. */
export const CLAIM_SHARDS = 256;

/** Most replaced files the manifest lists while they wait to be deleted. */
export const MAX_RETIRED_FILES = 4096;

/** A set of files: `r` for record entries, `i` for identifier index rows. */
export type ClaimPart = "r" | "i";

/** A replaced file and when it was replaced. */
export interface RetiredFile {
  /** Its object key. */
  readonly path: string;
  /** When no manifest named it any more, seconds since the Unix epoch. */
  readonly at: number;
}

/** What the manifest says is live. */
export interface ClaimManifest {
  /** Runs that have published; the next run's number. */
  readonly sequence: number;
  /** The record files, in key order; `first` is the first key. */
  readonly records: readonly NameFile[];
  /** The index files, in shard order; `first` is the shard as two hex digits. */
  readonly index: readonly NameFile[];
  /** Replaced files not deleted yet. */
  readonly retired: readonly RetiredFile[];
}

/** The manifest before anything was published. */
export const NO_CLAIMS: ClaimManifest = { sequence: 0, records: [], index: [], retired: [] };

/**
 * A shard as file names and index files' `first` spell it.
 *
 * @param shard - 0 to 255.
 * @returns Two lowercase hex digits.
 */
export function shardName(shard: number): string {
  return shard.toString(16).padStart(2, "0");
}

/**
 * Object key of one shard's file.
 *
 * @param part - Which set it is in.
 * @param shard - 0 to 255.
 * @param sequence - The run that writes it.
 * @returns Such as `contributed/r-0a-17.parquet`.
 */
export function claimFilePath(part: ClaimPart, shard: number, sequence: number): string {
  return `contributed/${part}-${shardName(shard)}-${sequence}.parquet`;
}

/**
 * Whether a value is a whole number from 0.
 *
 * @param value - Untrusted value.
 * @returns True when it is.
 */
function isWhole(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** What a file's object key looks like. */
const PATH_PATTERN = /^contributed\/([ri])-([0-9a-f]{2})-(\d{1,15})\.parquet$/;

/**
 * Validates one set's file list.
 *
 * @param value - Untrusted value.
 * @param part - The set.
 * @param first - What a file's first key looks like.
 * @returns The files, or undefined when malformed: each needs a path of the
 *   set, a first key in the path's shard and a positive size, and shards
 *   must rise.
 */
function parseFiles(value: unknown, part: ClaimPart, first: RegExp): NameFile[] | undefined {
  if (!Array.isArray(value) || value.length > CLAIM_SHARDS) return undefined;
  const files: NameFile[] = [];
  let last = "";
  for (const item of value as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const file = item as Record<string, unknown>;
    const found = PATH_PATTERN.exec(typeof file["path"] === "string" ? file["path"] : "");
    const key = file["first"];
    const size = file["size"];
    if (found === null || typeof key !== "string" || !isWhole(size) || size === 0) return undefined;
    const [path, set, shard = ""] = found;
    if (set !== part || !first.test(key) || !key.startsWith(shard) || shard <= last)
      return undefined;
    last = shard;
    files.push({ path, first: key, size });
  }
  return files;
}

/**
 * Validates a manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed.
 */
export function parseClaimManifest(value: unknown): ClaimManifest | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const { version, sequence, records, index, retired } = value as Record<string, unknown>;
  if (version !== 1 || !isWhole(sequence)) return undefined;
  const byId = parseFiles(records, "r", /^[0-9a-f]{32}$/);
  const byIdentifier = parseFiles(index, "i", /^[0-9a-f]{2}$/);
  if (byId === undefined || byIdentifier === undefined) return undefined;
  if (!Array.isArray(retired) || retired.length > MAX_RETIRED_FILES) return undefined;
  const live = new Set([...byId, ...byIdentifier].map((file) => file.path));
  const waiting: RetiredFile[] = [];
  for (const item of retired as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, at } = item as Record<string, unknown>;
    if (typeof path !== "string" || !PATH_PATTERN.test(path) || !isWhole(at)) return undefined;
    // A file in use is never deleted, whatever the list says.
    if (live.has(path)) return undefined;
    waiting.push({ path, at });
  }
  return { sequence, records: byId, index: byIdentifier, retired: waiting };
}

/**
 * A manifest's bytes.
 *
 * @param manifest - The manifest.
 * @returns Its JSON as UTF-8.
 */
export function claimManifestBytes(manifest: ClaimManifest): Uint8Array {
  return new TextEncoder().encode(JSON.stringify({ version: 1, ...manifest }));
}

/**
 * Answers a prefix from one source's own index files.
 *
 * @param prefix - A validated prefix, the first 20 bits of index keys.
 * @param files - The files, one a shard with the shard's name as `first`.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The rows under it.
 */
export async function lookupLayer(
  prefix: number,
  files: readonly NameFile[],
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<IndexRow[]> {
  const shard = formatPrefix(prefix).slice(0, 2);
  const listed = files.find(({ first }) => first === shard);
  if (listed === undefined) return [];
  const file = blockFile(listed.path, listed.size, readBlock);
  return lookupPrefix(file, await footers.get(listed.path, file), prefix);
}

/**
 * Answers a batch of prefixes from the base index and other sources' own.
 *
 * @param prefixes - Validated prefixes, the first 20 bits of index keys.
 * @param manifest - The live base manifest.
 * @param layers - Other sources' index files (libraries' contributions, the
 *   podcasts), each set one file a shard with the shard's name as `first`.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The rows under each prefix, the base index's first.
 */
export async function lookupIdentifiers(
  prefixes: readonly number[],
  manifest: Manifest,
  layers: readonly (readonly NameFile[])[],
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, IndexRow[]>> {
  const [results, ...others] = await Promise.all([
    lookupPrefixes(prefixes, manifest, readBlock, footers),
    ...layers.map((files) =>
      eachPrefix(prefixes, (prefix) => lookupLayer(prefix, files, readBlock, footers)),
    ),
  ]);
  for (const [prefix, rows] of results)
    results.set(prefix, [...rows, ...others.flatMap((found) => found.get(prefix) ?? [])]);
  return results;
}
