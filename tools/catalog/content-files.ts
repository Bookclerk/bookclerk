// The files content vectors are published in
// (docs/adr/global-catalog.md#content-vectors).
//
// Sets of files under `content-vectors/`: `files` says which copy a file's
// fingerprint belongs to and at which place, and one set for each vector
// space holds the vectors by copy. A library asks for its files, keeps a
// copy that has them all at their places, and then asks for that copy's
// vector. Each set is cut into 256 shards by the first byte of its keys and
// written as claim-files.ts says: a changed shard whole, under a new name,
// before the manifest names it. Sans-IO.

import { parquetWriteBuffer } from "hyparquet-writer";

import { CLAIM_SHARDS, MAX_RETIRED_FILES, shardName, type RetiredFile } from "./claim-files.ts";
import type { NameFile } from "./name-files.ts";
import { isCount } from "./session.ts";

/** Object key of the manifest of the content vectors. */
export const CONTENT_MANIFEST_KEY = "content-vectors/manifest.json";

/** Name of the set that leads from files to copies. */
export const FILES_SET = "files";

/** Most sets a manifest may name: the files and seven vector spaces. */
export const MAX_CONTENT_SETS = 8;

/** Rows per row group of a file of the `files` set. */
export const CONTENT_ROW_GROUP = 1000;

/** What the manifest says is live. */
export interface ContentManifest {
  /** Runs that have published; the next run's number. */
  readonly sequence: number;
  /**
   * Each set's files, in shard order, by the set's name: FILES_SET or a
   * space's (content-vector.ts spaceName). `first` is the shard as two hex
   * digits.
   */
  readonly sets: Readonly<Record<string, readonly NameFile[]>>;
  /** Replaced files not deleted yet. */
  readonly retired: readonly RetiredFile[];
}

/** The manifest before anything was published. */
export const NO_CONTENT: ContentManifest = { sequence: 0, sets: {}, retired: [] };

/** One file of a published recording. */
export interface ContentFileRow {
  /** The first half of the file's fingerprint digest, 32 hex digits. */
  readonly file: string;
  /** Its place in the copy, from 0. */
  readonly part: number;
  /** How many files the copy has. */
  readonly parts: number;
  /** The copy the vectors are under, 32 hex digits. */
  readonly copy: string;
}

/**
 * Object key of one shard's file.
 *
 * @param set - Which set it is in.
 * @param shard - 0 to 255.
 * @param sequence - The run that writes it.
 * @returns Such as `content-vectors/files-0a-17.parquet`.
 */
export function contentFilePath(set: string, shard: number, sequence: number): string {
  return `content-vectors/${set}-${shardName(shard)}-${sequence}.parquet`;
}

/** What a file's object key looks like: its set, shard and run. */
const PATH_PATTERN =
  /^content-vectors\/(files|[a-z0-9][a-z0-9-]{0,39}\.[1-9]\d{0,4})-([0-9a-f]{2})-(\d{1,15})\.parquet$/;

/**
 * Validates one set's file list.
 *
 * @param value - Untrusted value.
 * @param set - The set.
 * @returns The files, or undefined when malformed: each needs a path of the
 *   set, that path's shard as its first key and a positive size, and shards
 *   must rise.
 */
function parseFiles(value: unknown, set: string): NameFile[] | undefined {
  if (!Array.isArray(value) || value.length > CLAIM_SHARDS) return undefined;
  const files: NameFile[] = [];
  let last = "";
  for (const item of value as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, first, size } = item as Record<string, unknown>;
    const found = PATH_PATTERN.exec(typeof path === "string" ? path : "");
    if (found === null || !isCount(size) || size === 0) return undefined;
    const [name, of, shard = ""] = found;
    if (of !== set || first !== shard || shard <= last) return undefined;
    last = shard;
    files.push({ path: name, first: shard, size });
  }
  return files;
}

/**
 * Validates a manifest read from the bucket.
 *
 * @param value - Untrusted value.
 * @returns The manifest, or undefined when malformed.
 */
export function parseContentManifest(value: unknown): ContentManifest | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { version, sequence, sets, retired } = value as Record<string, unknown>;
  if (version !== 1 || !isCount(sequence)) return undefined;
  if (typeof sets !== "object" || sets === null || Array.isArray(sets)) return undefined;
  const listed = Object.entries(sets);
  if (listed.length > MAX_CONTENT_SETS) return undefined;
  const read: [string, NameFile[]][] = [];
  for (const [set, list] of listed) {
    const files = parseFiles(list, set);
    // A set without files is not named, so its name is always one a path has.
    if (files === undefined || files.length === 0) return undefined;
    read.push([set, files]);
  }
  if (!Array.isArray(retired) || retired.length > MAX_RETIRED_FILES) return undefined;
  const live = new Set(read.flatMap(([, files]) => files.map((file) => file.path)));
  const waiting: RetiredFile[] = [];
  for (const item of retired as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, at } = item as Record<string, unknown>;
    if (typeof path !== "string" || !PATH_PATTERN.test(path) || !isCount(at)) return undefined;
    // A file in use is never deleted, whatever the list says.
    if (live.has(path)) return undefined;
    waiting.push({ path, at });
  }
  return { sequence, sets: Object.fromEntries(read), retired: waiting };
}

/**
 * A manifest's bytes.
 *
 * @param manifest - The manifest.
 * @returns Its JSON as UTF-8.
 */
export function contentManifestBytes(manifest: ContentManifest): Uint8Array {
  return new TextEncoder().encode(JSON.stringify({ version: 1, ...manifest }));
}

/**
 * Writes one file of the `files` set.
 *
 * @param rows - The shard's rows, sorted by file.
 * @returns The Parquet file's bytes.
 */
export function writeContentFile(rows: readonly ContentFileRow[]): ArrayBuffer {
  return parquetWriteBuffer({
    codec: "SNAPPY",
    rowGroupSize: CONTENT_ROW_GROUP,
    // Keys are 32 characters.
    statisticsTruncateLength: 32,
    columnData: [
      { name: "key", data: rows.map((r) => r.file), type: "STRING", nullable: false },
      { name: "part", data: rows.map((r) => r.part), type: "INT32", nullable: false },
      { name: "parts", data: rows.map((r) => r.parts), type: "INT32", nullable: false },
      { name: "copy", data: rows.map((r) => r.copy), type: "STRING", nullable: false },
    ],
  });
}
