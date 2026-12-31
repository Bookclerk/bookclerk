// A catalog generation the packing scripts join their source to: a folder
// laid out like the bucket, or the live generation over HTTP.

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

import { parquetReadObjects } from "hyparquet";

import { overlayRecords } from "../changes.ts";
import type { NameEntry } from "../name-runs.ts";
import {
  generations,
  indexPath,
  MANIFEST_KEY,
  manifestVersion,
  parseManifest,
  type GenerationFiles,
  type Manifest,
} from "../storage.ts";

/** The file sets a pack reads. */
export type CatalogSet = "index" | "records";

/** One generation of the catalog's files. */
export interface CatalogSource {
  /** The generation's name. */
  readonly generation: string;
  /** Which files answer (manifestVersion). */
  readonly version: string;
  /**
   * The rows of every file of a set, files in name order, with the changes
   * since the base applied (changes.ts). One file of the base and one of
   * the changes are held at a time.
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
export async function rowsOf(bytes: Uint8Array): Promise<Record<string, unknown>[]> {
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
    version: generation,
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
export async function download(url: string, firstWait = FIRST_WAIT): Promise<Uint8Array> {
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
  const read = async function* (paths: readonly string[]): AsyncGenerator<Row> {
    for (const path of paths) yield* await rowsOf(await download(`${origin}/${path}`, firstWait));
  };
  const recordRows = (files: GenerationFiles): AsyncGenerator<Row> =>
    read(files.records.map((file) => file.path));
  const { changes } = manifest;
  const live = generations(manifest);
  return {
    generation: manifest.generation,
    version: manifestVersion(manifest),
    async *rows(set) {
      if (set === "index")
        for (const { generation, indexSizes } of live)
          yield* read(
            indexSizes.flatMap((size, shard) => (size > 0 ? [indexPath(generation, shard)] : [])),
          );
      else if (changes === undefined) yield* recordRows(manifest);
      else yield* overlaidRows(recordRows(manifest), recordRows(changes));
    },
  };
}

/**
 * Opens the catalog a script was named on its command line.
 *
 * @param catalog - A folder laid out like the bucket, an http URL that serves
 *   the bucket's keys as paths, or nothing.
 * @param generation - A folder's generation.
 * @returns The catalog, or undefined when none was named.
 * @throws Error when a folder comes without its generation, or a URL's
 *   catalog cannot be read.
 */
export async function openCatalog(
  catalog: string | undefined,
  generation: string | undefined,
): Promise<CatalogSource | undefined> {
  if (catalog === undefined || catalog === "") return undefined;
  if (/^https?:\/\//.test(catalog)) return liveSource(catalog);
  if (generation === undefined || generation === "")
    throw new Error("a catalog folder needs its generation");
  return folderSource(catalog, generation);
}

/** One row of a file, by column. */
type Row = Record<string, unknown>;

/**
 * Applies the changes to the base's record rows, key by key: both come in
 * key order, so only one key's rows are held.
 *
 * @param base - The base's rows.
 * @param changes - The changes' rows.
 * @yields The rows a reader of the live catalog sees, in key order.
 */
export async function* overlaidRows(
  base: AsyncIterable<Row>,
  changes: AsyncIterable<Row>,
): AsyncGenerator<Row> {
  const olds = byKey(base);
  const news = byKey(changes);
  let old = await olds.next();
  let changed = await news.next();
  while (old.done !== true || changed.done !== true) {
    // A key is hex digits, so text order is the files' order.
    const oldKey = old.done === true ? undefined : old.value.key;
    const newKey = changed.done === true ? undefined : changed.value.key;
    if (old.done !== true && (newKey === undefined || old.value.key < newKey)) {
      yield* old.value.rows;
      old = await olds.next();
      continue;
    }
    if (changed.done === true) break;
    const both = old.done !== true && oldKey === newKey;
    const rows = both ? old.value.rows : [];
    yield* overlayRecords(
      rows as unknown as NameEntry[],
      changed.value.rows as unknown as NameEntry[],
    ) as unknown as Row[];
    if (both) old = await olds.next();
    changed = await news.next();
  }
}

/**
 * Groups rows that share a key.
 *
 * @param rows - Rows in key order.
 * @yields Each key and its rows.
 */
async function* byKey(rows: AsyncIterable<Row>): AsyncGenerator<{ key: string; rows: Row[] }> {
  let group: { key: string; rows: Row[] } | undefined;
  for await (const row of rows) {
    const key = String(row["key"]);
    if (group?.key !== key) {
      if (group !== undefined) yield group;
      group = { key, rows: [] };
    }
    group.rows.push(row);
  }
  if (group !== undefined) yield group;
}
