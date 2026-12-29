// A catalog generation the packing scripts join their source to: a folder
// laid out like the bucket, or the live generation over HTTP.

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

import { parquetReadObjects } from "hyparquet";

import { indexPath, MANIFEST_KEY, parseManifest, type Manifest } from "../storage.ts";

/** The file sets a pack reads. */
export type CatalogSet = "index" | "records";

/** One generation of the catalog's files. */
export interface CatalogSource {
  /** The generation's name. */
  readonly generation: string;
  /**
   * The rows of every file of a set, files in name order. One file is held
   * at a time.
   *
   * @param set - The set.
   * @yields Each row.
   */
  rows(set: CatalogSet): AsyncGenerator<Record<string, unknown>>;
}

/** Times a file is asked for before the pack gives up. */
const ATTEMPTS = 6;

/** Wait before the second attempt, in milliseconds; it doubles each time. */
const FIRST_WAIT = 1_000;

/** Longest one file may take, in milliseconds. */
const TIMEOUT = 120_000;

/** Largest file read, in bytes: the most the Worker reads whole. */
const MAX_FILE = 64 * 1024 * 1024;

/**
 * The rows of one Parquet file.
 *
 * @param bytes - The whole file.
 * @returns Its rows.
 */
async function rowsOf(bytes: Uint8Array): Promise<Record<string, unknown>[]> {
  const buffer = new Uint8Array(bytes).buffer;
  const file = {
    byteLength: buffer.byteLength,
    slice: (start: number, end?: number) => buffer.slice(start, end),
  };
  return parquetReadObjects({ file, utf8: false });
}

/**
 * A generation in a folder laid out like the bucket.
 *
 * @param folder - The folder.
 * @param generation - The generation.
 * @returns The source.
 */
export function folderSource(folder: string, generation: string): CatalogSource {
  return {
    generation,
    async *rows(set) {
      const files = join(folder, set, generation);
      const names = readdirSync(files).filter((name) => name.endsWith(".parquet"));
      for (const name of names.sort()) yield* await rowsOf(readFileSync(join(files, name)));
    },
  };
}

/**
 * Reads one file over HTTP, asking again after a failure: a pack reads
 * thousands, and one lost connection must not cost it the run.
 *
 * @param url - The file's URL.
 * @param firstWait - Wait before the second attempt, in milliseconds.
 * @returns Its bytes.
 * @throws Error when the file does not exist, is larger than MAX_FILE or
 *   every attempt failed.
 */
async function download(url: string, firstWait: number): Promise<Uint8Array> {
  for (let attempt = 1; ; attempt++) {
    let failure: string;
    try {
      const response = await fetch(url, {
        redirect: "error",
        signal: AbortSignal.timeout(TIMEOUT),
      });
      if (response.ok) {
        const length = Number(response.headers.get("content-length") ?? "0");
        if (length <= MAX_FILE) {
          const bytes = new Uint8Array(await response.arrayBuffer());
          if (bytes.length <= MAX_FILE) return bytes;
        }
        throw new RangeError(`${url} is larger than any catalog file`);
      }
      await response.body?.cancel().catch(() => undefined);
      if (response.status === 404) throw new RangeError(`${url} does not exist`);
      failure = `HTTP ${response.status}`;
    } catch (error) {
      if (error instanceof RangeError) throw error;
      failure = String(error);
    }
    if (attempt === ATTEMPTS)
      throw new Error(`${url} failed ${ATTEMPTS} times, last with ${failure}`);
    await sleep(firstWait * 2 ** (attempt - 1));
  }
}

/**
 * The live generation, read over HTTP file by file so none of it is stored.
 *
 * @param origin - The origin that serves the bucket's keys as paths
 *   (catalog-outbound.ts).
 * @param firstWait - Wait before a failed file's second attempt, in
 *   milliseconds; tests shorten it.
 * @returns The source, whose files are the ones the manifest lists now.
 * @throws Error when there is no manifest or it is malformed.
 */
export async function liveSource(origin: string, firstWait = FIRST_WAIT): Promise<CatalogSource> {
  let manifest: Manifest | undefined;
  const text = new TextDecoder().decode(await download(`${origin}/${MANIFEST_KEY}`, firstWait));
  try {
    manifest = parseManifest(JSON.parse(text));
  } catch {
    // Not JSON: malformed like any other.
  }
  if (manifest === undefined) throw new Error("the catalog's manifest is malformed");
  const { generation, indexSizes, records } = manifest;
  const files: Record<CatalogSet, readonly string[]> = {
    index: indexSizes.flatMap((size, shard) => (size > 0 ? [indexPath(generation, shard)] : [])),
    records: records.map((file) => file.path),
  };
  return {
    generation,
    async *rows(set) {
      for (const path of files[set])
        yield* await rowsOf(await download(`${origin}/${path}`, firstWait));
    },
  };
}
