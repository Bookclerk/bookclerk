// Reading the catalog's files from the private B2 bucket
// (docs/adr/global-catalog.md#storage-published-files-in-b2-fast-changing-data-in-d1).
//
// The bucket holds a manifest naming the live generation and every index
// file's size, and immutable files under a generation's path. The Worker
// reads files in 64 KiB blocks and keeps each block in Cloudflare's cache,
// so a block costs one bucket read per cache location and generation, and
// parses each file's footer once per isolate.

import type { AsyncBuffer, FileMetaData } from "hyparquet";

import type { CatalogBucket } from "./bucket.ts";
import { overlayRecords, settledKeys } from "./changes.ts";
import { compareBytes, INDEX_SHARDS } from "./identifiers.ts";
import {
  MAX_NAME_GROUPS,
  prefixFiles,
  readNamePrefix,
  type NameFile,
  type ReadBudget,
} from "./name-files.ts";
import type { NameRequest } from "./name-request.ts";
import type { NameEntry, NameSet, RunSet } from "./name-runs.ts";
import { formatPrefix } from "./lookup-request.ts";
import { NAME_KINDS } from "./names.ts";
import { recordAnswers, type RecordAnswer } from "./records.ts";
import { factAnswers, type FactAnswer, type FactManifest } from "./wikidata-facts.ts";
import type { RangeReader } from "./search.ts";
import { readVectorPrefix, type VectorModel, type VectorRow } from "./vector-files.ts";
import {
  FOOTER_FETCH,
  lookupPrefix,
  prefixShard,
  readIndexFooter,
  type IndexRow,
} from "./parquet-index.ts";

/** Bytes per cached block. */
export const BLOCK = 65_536;

/** Object key of the manifest. */
export const MANIFEST_KEY = "manifest.json";

/** A generation name: a dated label such as `ol-2026-12-01`. */
const GENERATION_PATTERN = /^[a-z0-9-]{1,40}$/;

/** One generation's files. */
export interface GenerationFiles {
  /** The generation; its files sit under `index/<generation>/`. */
  readonly generation: string;
  /** Size in bytes of each index shard's file, by shard; 0 when the shard is empty. */
  readonly indexSizes: readonly number[];
  /** Each autocomplete set's files, in key order (name-import.ts). */
  readonly names: Readonly<Record<NameSet, readonly NameFile[]>>;
  /** The record files, in id order (records.ts). */
  readonly records: readonly NameFile[];
}

/** A generation no reader uses since another replaced it. */
export interface RetiredGeneration {
  /** The generation. */
  readonly generation: string;
  /** When it was replaced, in seconds since the epoch. */
  readonly at: number;
}

/** What the manifest says is live. */
export interface Manifest extends GenerationFiles {
  /** Everything that changed since the base (changes.ts); absent when the base is current. */
  readonly changes?: GenerationFiles;
  /** Replaced generations whose files are not deleted yet; absent when there are none. */
  readonly retired?: readonly RetiredGeneration[];
}

/**
 * Names exactly which files answer: the base's generation, and the
 * changes' after a plus sign when there are any.
 *
 * @param manifest - The live manifest.
 * @returns The name.
 */
export function manifestVersion(manifest: Manifest): string {
  const { generation, changes } = manifest;
  return changes === undefined ? generation : `${generation}+${changes.generation}`;
}

/** Most replaced generations a manifest may list. */
export const MAX_RETIRED = 64;

/** UTF-8 encoder: name files sort by UTF-8 bytes. */
const utf8 = new TextEncoder();

/**
 * Validates one set's file list.
 *
 * @param value - Untrusted value.
 * @param generation - The manifest's generation; every path must be under it.
 * @param set - The set; every path must be in its folder: `names/<generation>/<set>/`
 *   for an autocomplete set, `records/<generation>/` for the records.
 * @returns The files, or undefined when malformed: each needs a path under
 *   the generation's folder for the set, a string first key and a positive
 *   size, and first keys must not fall.
 */
function parseNameFiles(value: unknown, generation: string, set: RunSet): NameFile[] | undefined {
  const folder = set === "records" ? `records/${generation}/` : `names/${generation}/${set}/`;
  if (value === undefined) return [];
  if (!Array.isArray(value)) return undefined;
  const out: NameFile[] = [];
  for (const item of value) {
    if (typeof item !== "object" || item === null) return undefined;
    const { path, first, size } = item as Record<string, unknown>;
    if (
      typeof path !== "string" ||
      !path.startsWith(folder) ||
      !/^\d{3}-\d{3}\.parquet$/.test(path.slice(folder.length))
    )
      return undefined;
    if (typeof first !== "string" || first.length > 4096) return undefined;
    if (typeof size !== "number" || !Number.isSafeInteger(size) || size <= 0) return undefined;
    const previous = out[out.length - 1];
    if (previous !== undefined && compareBytes(utf8.encode(previous.first), utf8.encode(first)) > 0)
      return undefined;
    out.push({ path, first, size });
  }
  return out;
}

/**
 * Validates the files of one generation in a manifest.
 *
 * @param value - Untrusted value.
 * @returns The files, or undefined when they are malformed.
 */
function parseGeneration(value: unknown): GenerationFiles | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { generation, indexSizes, names, records } = value as Record<string, unknown>;
  if (typeof generation !== "string" || !GENERATION_PATTERN.test(generation)) return undefined;
  if (!Array.isArray(indexSizes) || indexSizes.length !== INDEX_SHARDS) return undefined;
  if (!indexSizes.every((n) => typeof n === "number" && Number.isSafeInteger(n) && n >= 0))
    return undefined;
  if (names !== undefined && (typeof names !== "object" || names === null || Array.isArray(names)))
    return undefined;
  const sets = (names ?? {}) as Record<string, unknown>;
  const byName = parseNameFiles(sets["names"], generation, "names");
  const bySound = parseNameFiles(sets["sounds"], generation, "sounds");
  const byId = parseNameFiles(records, generation, "records");
  if (byName === undefined || bySound === undefined || byId === undefined) return undefined;
  return {
    generation,
    indexSizes: indexSizes as number[],
    names: { names: byName, sounds: bySound },
    records: byId,
  };
}

/**
 * Validates a manifest's list of replaced generations.
 *
 * @param value - Untrusted value.
 * @param live - The live generations, which may not be listed.
 * @returns The list, or undefined when it is malformed.
 */
function parseRetired(value: unknown, live: readonly string[]): RetiredGeneration[] | undefined {
  if (!Array.isArray(value) || value.length > MAX_RETIRED) return undefined;
  const out: RetiredGeneration[] = [];
  for (const item of value) {
    if (typeof item !== "object" || item === null) return undefined;
    const { generation, at } = item as Record<string, unknown>;
    if (typeof generation !== "string" || !GENERATION_PATTERN.test(generation)) return undefined;
    if (live.includes(generation)) return undefined;
    if (typeof at !== "number" || !Number.isSafeInteger(at) || at < 0) return undefined;
    out.push({ generation, at });
  }
  return out;
}

/**
 * Validates a manifest the import wrote.
 *
 * @param value - The parsed manifest JSON.
 * @returns The manifest, or undefined when it is malformed.
 */
export function parseManifest(value: unknown): Manifest | undefined {
  const base = parseGeneration(value);
  if (base === undefined) return undefined;
  const { version, changes, retired } = value as Record<string, unknown>;
  if (version !== 1) return undefined;
  const over = changes === undefined ? undefined : parseGeneration(changes);
  if (changes !== undefined && (over === undefined || over.generation === base.generation))
    return undefined;
  const live = [base, ...(over === undefined ? [] : [over])].map((g) => g.generation);
  const old = retired === undefined ? undefined : parseRetired(retired, live);
  if (retired !== undefined && old === undefined) return undefined;
  return {
    ...base,
    ...(over === undefined ? {} : { changes: over }),
    ...(old === undefined ? {} : { retired: old }),
  };
}

/**
 * Object key of an index shard's file.
 *
 * @param generation - The generation.
 * @param shard - 0 to 4,095.
 * @returns The key.
 */
export function indexPath(generation: string, shard: number): string {
  return `index/${generation}/${shard.toString(16).padStart(3, "0")}.parquet`;
}

/**
 * Reads some blocks of a file that follow each other, in one read: bytes
 * [index * BLOCK, min(size, (index + count) * BLOCK)).
 */
export type BlockReader = (
  path: string,
  index: number,
  size: number,
  count: number,
) => Promise<Uint8Array>;

/** The files blockFile made, by the reader they are read with, then by key and size. */
const blockFiles = new WeakMap<BlockReader, Map<string, AsyncBuffer>>();

/**
 * A file read by blocks, as hyparquet wants it. One reader has one such
 * object a file, by which FooterCache knows that two reads belong to the
 * same request.
 *
 * @param path - Object key.
 * @param size - File size in bytes.
 * @param readBlock - Reads one block.
 * @returns The file.
 */
export function blockFile(path: string, size: number, readBlock: BlockReader): AsyncBuffer {
  const files = blockFiles.get(readBlock) ?? new Map<string, AsyncBuffer>();
  blockFiles.set(readBlock, files);
  const name = `${size} ${path}`;
  const known = files.get(name);
  if (known !== undefined) return known;
  const file: AsyncBuffer = {
    byteLength: size,
    async slice(start: number, end: number = size): Promise<ArrayBuffer> {
      const from = Math.max(0, start);
      const to = Math.min(size, end);
      const out = new Uint8Array(Math.max(0, to - from));
      if (out.length === 0) return out.buffer;
      // One read however many blocks: a footer and a row group are always
      // asked for whole, so the cache holds each as one answer.
      const first = Math.floor(from / BLOCK);
      const bytes = await readBlock(path, first, size, Math.ceil(to / BLOCK) - first);
      const skip = first * BLOCK;
      out.set(bytes.subarray(from - skip, to - skip));
      return out.buffer;
    },
  };
  files.set(name, file);
  return file;
}

/** Keeps work going after the answer is sent, as `ExecutionContext.waitUntil` does. */
export type Defer = (work: Promise<unknown>) => void;

/**
 * How long a request's file reads took. Sums are of reads that ran side by
 * side, so they may pass the request's own time.
 */
export class ReadTimes {
  /** Reads the cache answered, and the milliseconds its answers took, misses included. */
  readonly cache = { count: 0, ms: 0 };
  /** Reads of the bucket, and their milliseconds. */
  readonly bucket = { count: 0, ms: 0 };
  /** Bytes returned by B2, excluding HTTP headers. */
  bytes = 0;
  /** Wall time awaiting the model in milliseconds. Overlaps lexical reads. */
  embedding?: number;
  /** Wall time for hybrid retrieval including model and ranking, in milliseconds. */
  retrieval?: number;
  /** The slowest bucket read, in milliseconds. */
  slowest = 0;

  /**
   * Counts one bucket read.
   *
   * @param ms - How long it took.
   * @param bytes - Size of the returned payload, excluding headers.
   */
  addBucketRead(ms: number, bytes = 0): void {
    this.bytes += bytes;
    this.bucket.count++;
    this.bucket.ms += ms;
    this.slowest = Math.max(this.slowest, ms);
  }

  /**
   * The times as a Server-Timing header.
   *
   * @param total - The whole request's milliseconds.
   * @returns The header's value.
   */
  header(total: number): string {
    const { cache, bucket, slowest } = this;
    return [
      `total;dur=${total}`,
      `cache;dur=${cache.ms};desc="${cache.count}"`,
      `bucket;dur=${bucket.ms};desc="${bucket.count}"`,
      `slowest;dur=${slowest}`,
      `b2bytes;desc="${this.bytes}"`,
      ...(this.retrieval === undefined
        ? []
        : [`embedding;dur=${this.embedding ?? 0}`, `retrieval;dur=${this.retrieval}`]),
    ].join(", ");
  }
}

/**
 * A block reader backed by the catalog bucket and Cloudflare's cache.
 * Files under a generation never change, so blocks are cached for a year,
 * those of one read as one answer. Equal reads share one bucket read until
 * the cache holds it, which is why a reader serves one request only: a
 * Worker may not wait for another request's read.
 *
 * @param bucket - The catalog bucket.
 * @param cache - The cache to keep blocks in (`caches.default`).
 * @param defer - Finishes writing to the cache after the answer; left out,
 *   a read waits for the write.
 * @param times - Counts the reads and how long they took.
 * @returns The reader.
 */
export function bucketBlocks(
  bucket: CatalogBucket,
  cache: Cache,
  defer?: Defer,
  times: ReadTimes = new ReadTimes(),
): BlockReader {
  const running = new Map<string, Promise<Uint8Array>>();
  const read = async (
    url: string,
    path: string,
    index: number,
    size: number,
    count: number,
  ): Promise<Uint8Array> => {
    let keeping = false;
    try {
      const asked = Date.now();
      const hit = await cache.match(url);
      const held = hit === undefined ? undefined : new Uint8Array(await hit.arrayBuffer());
      const missed = Date.now();
      times.cache.ms += missed - asked;
      const offset = index * BLOCK;
      const length = Math.min(count * BLOCK, size - offset);
      if (held?.byteLength === length) {
        times.cache.count++;
        return held;
      }
      // Small Parquet files can fit in a single block. B2 can return 200
      // for a range spanning the complete object. Ask for that file whole,
      // preserving strict 206 validation for every actual slice.
      const bytes = await bucket.get(
        path,
        offset === 0 && length === size ? undefined : { offset, length },
      );
      times.addBucketRead(Date.now() - missed, bytes?.byteLength);
      if (bytes?.byteLength !== length) throw new Error(`missing catalog file ${path}`);
      const kept = cache.put(
        url,
        new Response(bytes, {
          headers: { "cache-control": "public, max-age=31536000, immutable" },
        }),
      );
      if (defer === undefined) await kept;
      else {
        keeping = true;
        // An answer does not fail because its block could not be kept.
        defer(kept.catch(() => undefined).finally(() => running.delete(url)));
      }
      return bytes;
    } finally {
      if (!keeping) running.delete(url);
    }
  };
  return (path, index, size, count) => {
    const run = count === 1 ? "" : `&count=${count}`;
    const url = `https://catalog-blocks.invalid/${path}?block=${index}${run}`;
    const shared = running.get(url);
    if (shared !== undefined) return shared;
    const started = read(url, path, index, size, count);
    running.set(url, started);
    return started;
  };
}

/**
 * A range reader backed by the catalog bucket and Cloudflare's cache, for
 * files whose readers ask for the same ranges again and again (search.ts).
 * A range is one read and one cached answer, however long it is.
 *
 * @param bucket - The catalog bucket.
 * @param cache - The cache to keep ranges in (`caches.default`).
 * @param defer - Keep cache writes off the response path when available.
 * @param times - Per-request counters shared with block reads.
 * @returns The reader.
 */
export function bucketRanges(
  bucket: CatalogBucket,
  cache: Cache,
  defer?: Defer,
  times = new ReadTimes(),
): RangeReader {
  return async (path, offset, length, objectSize) => {
    const url = `https://catalog-ranges.invalid/${path}?offset=${offset}&length=${length}`;
    const start = Date.now();
    const hit = await cache.match(url);
    const held = hit === undefined ? undefined : new Uint8Array(await hit.arrayBuffer());
    const missed = Date.now();
    times.cache.ms += missed - start;
    if (held !== undefined) {
      times.cache.count++;
      return held;
    }
    // B2 can answer a range covering an entire object with HTTP 200.
    // The title map is always read whole. Keep strict 206 checks for slices.
    const whole =
      offset === 0 &&
      (objectSize === length || (path.startsWith("titles/v2/") && path.endsWith("/shards.bin")));
    const bytes = await bucket.get(path, whole ? undefined : { offset, length });
    times.addBucketRead(Date.now() - missed, bytes?.byteLength);
    if (bytes?.length !== length) throw new Error(`missing catalog file ${path}`);
    const kept = cache.put(
      url,
      new Response(bytes, { headers: { "cache-control": "public, max-age=31536000, immutable" } }),
    );
    if (defer) defer(kept.catch(() => undefined));
    else await kept;
    return bytes;
  };
}

/**
 * Column chunks the kept footers may describe together. One takes about
 * 1 KB parsed, so this is about 32 MB of an isolate's 128: 34 full record
 * files, whose footers list 240 row groups of 4 columns, or several
 * hundred index files.
 */
export const MAX_FOOTER_CHUNKS = 32_768;

/**
 * Footers parsed in this isolate, by object key. The one used longest ago
 * goes first once they describe more than the capacity.
 */
export class FooterCache {
  /** Parsed footers and their column chunks, the one used longest ago first. */
  readonly #entries = new Map<string, { metadata: FileMetaData; chunks: number }>();
  /** Column chunks the kept footers describe. */
  #chunks = 0;
  /**
   * Footers being parsed, by the file they are read from. A file belongs to
   * one request (blockFile), and no request may wait for another's read.
   */
  readonly #parsing = new WeakMap<AsyncBuffer, Promise<FileMetaData>>();

  /** Most column chunks the kept footers describe. */
  readonly capacity: number;

  /**
   * Creates a cache.
   *
   * @param capacity - Most column chunks the kept footers describe.
   */
  constructor(capacity: number = MAX_FOOTER_CHUNKS) {
    this.capacity = capacity;
  }

  /**
   * A file's footer, parsed on first use.
   *
   * @param path - Object key.
   * @param file - The file.
   * @param fetch - Bytes read from the file's end at first; a longer footer
   *   takes a second read.
   * @returns The footer.
   */
  async get(path: string, file: AsyncBuffer, fetch: number = FOOTER_FETCH): Promise<FileMetaData> {
    const cached = this.#entries.get(path);
    if (cached !== undefined) {
      this.#entries.delete(path);
      this.#entries.set(path, cached);
      return cached.metadata;
    }
    const shared = this.#parsing.get(file);
    if (shared !== undefined) return shared;
    const parsed = this.#parse(path, file, fetch).finally(() => this.#parsing.delete(file));
    this.#parsing.set(file, parsed);
    return parsed;
  }

  /**
   * Parses a footer and keeps it.
   *
   * @param path - Object key.
   * @param file - The file.
   * @param fetch - Bytes read from the file's end at first.
   * @returns The footer.
   */
  async #parse(path: string, file: AsyncBuffer, fetch: number): Promise<FileMetaData> {
    const metadata = await readIndexFooter(file, fetch);
    // Another request's read of the same footer may have ended meanwhile.
    if (this.#entries.has(path)) return metadata;
    const chunks = metadata.row_groups.reduce((sum, group) => sum + group.columns.length, 0);
    this.#entries.set(path, { metadata, chunks });
    this.#chunks += chunks;
    for (const [oldest, entry] of this.#entries) {
      if (this.#chunks <= this.capacity) break;
      this.#entries.delete(oldest);
      this.#chunks -= entry.chunks;
    }
    return metadata;
  }
}

/**
 * Prefixes one request reads side by side. An invocation waits for six
 * connections at most, so more would only hold more memory.
 */
const PREFIXES_AT_ONCE = 8;

/**
 * Reads something for each prefix, PREFIXES_AT_ONCE at a time.
 *
 * @param prefixes - The prefixes.
 * @param read - Reads one prefix's answer.
 * @returns The answers by prefix, in the prefixes' order.
 */
export async function eachPrefix<T>(
  prefixes: readonly number[],
  read: (prefix: number) => Promise<T>,
): Promise<Map<number, T>> {
  const found = new Map<number, T>();
  const waiting = [...new Set(prefixes)];
  const order = [...waiting];
  const work = async (): Promise<void> => {
    for (let prefix = waiting.shift(); prefix !== undefined; prefix = waiting.shift())
      found.set(prefix, await read(prefix));
  };
  await Promise.all(Array.from({ length: PREFIXES_AT_ONCE }, work));
  return new Map(order.map((prefix) => [prefix, found.get(prefix) as T]));
}

/**
 * Answers a batch of prefixes from the live generation and its changes.
 *
 * A row the base has and the changes no longer would stays until the next
 * full import: an identifier taken off an edition still leads to it, and
 * the edition's own record tells.
 *
 * @param prefixes - Validated prefixes.
 * @param manifest - The live manifest.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The rows under each prefix, in key order and without duplicates.
 */
export async function lookupPrefixes(
  prefixes: readonly number[],
  manifest: Manifest,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, IndexRow[]>> {
  const [base, changes] = await Promise.all([
    generationRows(prefixes, manifest, readBlock, footers),
    manifest.changes === undefined
      ? new Map<number, IndexRow[]>()
      : generationRows(prefixes, manifest.changes, readBlock, footers),
  ]);
  for (const [prefix, rows] of changes) {
    if (rows.length === 0) continue;
    const merged = new Map<string, IndexRow>();
    for (const row of [...(base.get(prefix) ?? []), ...rows])
      merged.set(`${row.key.join()} ${row.scheme} ${row.cid.join()}`, row);
    base.set(
      prefix,
      [...merged.values()].sort(
        (a, b) => compareBytes(a.key, b.key) || a.scheme - b.scheme || compareBytes(a.cid, b.cid),
      ),
    );
  }
  return base;
}

/**
 * Answers a batch of prefixes from one generation.
 *
 * @param prefixes - Validated prefixes.
 * @param manifest - The generation's files.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The rows under each prefix.
 */
async function generationRows(
  prefixes: readonly number[],
  manifest: GenerationFiles,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, IndexRow[]>> {
  return eachPrefix(prefixes, async (prefix) => {
    const shard = prefixShard(prefix);
    const size = manifest.indexSizes[shard] ?? 0;
    if (size === 0) return [];
    const path = indexPath(manifest.generation, shard);
    const file = blockFile(path, size, readBlock);
    return lookupPrefix(file, await footers.get(path, file), prefix);
  });
}

/** The name files of a manifest, and of its changes when it has any. */
export type NameSource = Pick<Manifest, "names"> & {
  /** The changes' name files. */
  readonly changes?: Pick<Manifest, "names">;
};

/**
 * The manifest whose titles answer an autocomplete request.
 *
 * @param request - The validated request.
 * @param manifest - The live manifest.
 * @param podcasts - The live podcast manifest, if any.
 * @returns The podcasts' for a request for podcasts, no files when none are
 *   published; else the live manifest.
 */
export function namesManifest(
  request: NameRequest,
  manifest: NameSource,
  podcasts: Pick<Manifest, "names"> | undefined,
): NameSource {
  if (request.kind !== NAME_KINDS.podcast) return manifest;
  return podcasts ?? { names: { names: [], sounds: [] } };
}

/**
 * Answers an autocomplete request from the live generation and its
 * changes: for each key the request reads as, reads the files the key can
 * be in, in order, within one budget of MAX_NAME_GROUPS row groups for the
 * whole request in each of the two, so a broad prefix with a rare kind
 * cannot make one request read a large part of a set.
 *
 * @param request - The validated request.
 * @param manifest - The live manifest, or the podcasts' when the request is
 *   for them (namesManifest).
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns Matching entries in key order without duplicates, at most
 *   request.limit; fewer when the budget ran out first.
 */
export async function lookupNames(
  request: NameRequest,
  manifest: NameSource,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<NameEntry[]> {
  const keep = (e: NameEntry): boolean => request.kind === undefined || e.kind === request.kind;
  const found = new Map<string, NameEntry>();
  const { names: base, changes } = manifest;
  for (const names of changes === undefined ? [base] : [base, changes.names]) {
    const files = names[request.set];
    const budget: ReadBudget = { groups: MAX_NAME_GROUPS };
    for (const key of request.keys) {
      let count = 0;
      for (const i of prefixFiles(files, key)) {
        if (count >= request.limit || budget.groups <= 0) break;
        const listed = files[i];
        if (listed === undefined) continue;
        const file = blockFile(listed.path, listed.size, readBlock);
        const metadata = await footers.get(listed.path, file);
        for (const e of await readNamePrefix(
          file,
          metadata,
          key,
          request.limit - count,
          budget,
          keep,
        )) {
          count++;
          found.set(`${e.key}\u0000${e.name}\u0000${e.kind}\u0000${e.cid.join(",")}`, e);
        }
      }
    }
  }
  return [...found.values()]
    .sort((a, b) => compareBytes(utf8.encode(a.key), utf8.encode(b.key)))
    .slice(0, request.limit);
}

/**
 * The generations that answer together.
 *
 * @param manifest - The live manifest.
 * @returns The base, then its changes when there are any.
 */
export function generations(manifest: Manifest): GenerationFiles[] {
  return manifest.changes === undefined ? [manifest] : [manifest, manifest.changes];
}

/** What the records route found under one prefix. */
export interface PrefixRecords {
  /** The records, in id order. */
  readonly records: RecordAnswer[];
  /**
   * True when the read stopped at its budget with records possibly left
   * unread; the import's caps make this rare.
   */
  readonly truncated: boolean;
}

/**
 * Bytes fetched from the end of a record file for its footer: a full file
 * has 240 row groups at about 400 bytes of footer each.
 */
export const RECORD_FOOTER_FETCH = 112 * 1024;

/** Row groups the records route may read for each prefix it is sent. */
export const RECORD_GROUPS_PER_PREFIX = 2;

/** Most record entries read for one prefix. */
export const MAX_RECORD_ROWS = 4000;

/**
 * Answers a batch of 20-bit id prefixes from the live generation's record
 * files: every record whose id starts with each prefix, so the Worker
 * learns which hundred or so records a node may want, not which one.
 * Each prefix reads at most RECORD_GROUPS_PER_PREFIX row groups; the
 * import caps a work's links (records.ts, capLinks) so a prefix's records
 * fit in that.
 *
 * @param prefixes - Validated prefixes, the first 20 bits of catalog ids.
 * @param manifest - The live manifest.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @param layers - Other sources' record files, each a set in key order
 *   (Wikidata's own rows); each is read under the same prefix with a
 *   budget of its own, and its entries join the base's records.
 * @returns The records under each prefix, in id order, and whether each
 *   read was cut short; a record whose changes were not read is left out.
 */
export async function lookupRecords(
  prefixes: readonly number[],
  manifest: Manifest,
  readBlock: BlockReader,
  footers: FooterCache,
  layers: readonly (readonly NameFile[])[] = [],
): Promise<Map<number, PrefixRecords>> {
  return eachPrefix(prefixes, async (prefix) => {
    const over = manifest.changes?.records;
    // Side by side: each source's files have a budget of their own.
    const read = (files: readonly NameFile[]): ReturnType<typeof readPrefixEntries> =>
      readPrefixEntries(
        files,
        formatPrefix(prefix),
        RECORD_GROUPS_PER_PREFIX,
        MAX_RECORD_ROWS,
        readBlock,
        footers,
      );
    const [changes, ...others] = await Promise.all(
      [over ?? [], manifest.records, ...layers].map(read),
    );
    const changed = changes?.entries ?? [];
    const entries = others.flatMap((found) => found.entries);
    const cut = changes?.truncated === true;
    // What the changes say of a record they were not read as far as is
    // unknown, so the base's may be out of date: it is left out as unread.
    const settled = cut ? settledKeys(changed) : undefined;
    const known = (list: NameEntry[]): NameEntry[] =>
      settled === undefined ? list : list.filter((e) => settled(e.key));
    return {
      records: recordAnswers(overlayRecords(known(entries), known(changed))),
      truncated: cut || others.some((found) => found.truncated),
    };
  });
}

/** Row groups one record's own read may decode in each source's files. */
const RECORD_GROUPS_PER_ID = 4;

/**
 * Reads one record by its whole id, for a caller of our own that has
 * nothing to hide from the Worker. Only the row groups that can hold the id
 * are read, so records that share its prefix do not use up the budget.
 *
 * @param key - The record's key, its id as 32 hex digits.
 * @param manifest - The live manifest, or another source's.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @param layers - Other sources' record files, as in lookupRecords.
 * @returns The record, or undefined when the catalog has none.
 * @throws Error when the read stopped at its budget before it met the
 *   record's own data, or what the changes say of it: unread is not absent.
 */
export async function readRecord(
  key: string,
  manifest: Pick<Manifest, "records" | "changes">,
  readBlock: BlockReader,
  footers: FooterCache,
  layers: readonly (readonly NameFile[])[] = [],
): Promise<RecordAnswer | undefined> {
  const read = await Promise.all(
    [manifest.changes?.records ?? [], manifest.records, ...layers].map((files) =>
      readPrefixEntries(files, key, RECORD_GROUPS_PER_ID, MAX_RECORD_ROWS, readBlock, footers),
    ),
  );
  const [changed, ...others] = read.map((found) => found.entries);
  const [record] = recordAnswers(overlayRecords(others.flat(), changed ?? []));
  // Links alone also make a record, so what tells is its own data.
  const stale = read[0]?.truncated === true && !settledKeys(changed ?? [])(key);
  if (stale || (record?.data === undefined && read.some((found) => found.truncated)))
    throw new Error("a record's read was cut short");
  return record;
}

/**
 * Reads every entry whose key starts with some digits from a set of record-layout
 * files. Each prefix has a budget of its own, so its answer never depends
 * on the other prefixes in a batch or their order.
 *
 * @param files - The files, in key order.
 * @param key - The key's first hex digits, or all of them.
 * @param groups - Row groups the read may decode.
 * @param maxRows - Most entries kept.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The entries, in key order, and whether the read stopped at
 *   its budget with entries possibly left unread.
 */
export async function readPrefixEntries(
  files: readonly NameFile[],
  key: string,
  groups: number,
  maxRows: number,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<{ entries: NameEntry[]; truncated: boolean }> {
  const budget: ReadBudget = { groups };
  const entries: NameEntry[] = [];
  for (const i of prefixFiles(files, key)) {
    if (entries.length >= maxRows || budget.groups <= 0) {
      budget.stopped = true;
      break;
    }
    const listed = files[i];
    if (listed === undefined) continue;
    const file = blockFile(listed.path, listed.size, readBlock);
    const metadata = await footers.get(listed.path, file, RECORD_FOOTER_FETCH);
    for (const e of await readNamePrefix(
      file,
      metadata,
      key,
      maxRows - entries.length,
      budget,
      undefined,
      true,
    ))
      entries.push(e);
  }
  return { entries, truncated: budget.stopped === true };
}

/** Row groups the facts route may read for each prefix it is sent. */
export const FACT_GROUPS_PER_PREFIX = 2;

/** Most facts entries read for one prefix. */
export const MAX_FACT_ROWS = 500;

/** What the facts route found under one prefix. */
export interface PrefixFacts {
  /** The facts, in key order. */
  readonly facts: FactAnswer[];
  /** True when the read stopped at its budget with facts possibly left unread. */
  readonly truncated: boolean;
}

/**
 * Answers a batch of 20-bit index key prefixes from the Wikidata facts
 * files: the facts of every identifier whose index key starts with each
 * prefix, the same prefixes the lookup route takes.
 *
 * @param prefixes - Validated prefixes, the first 20 bits of index keys.
 * @param manifest - The live facts manifest.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The facts under each prefix, and whether each read was cut short.
 */
export async function lookupFacts(
  prefixes: readonly number[],
  manifest: FactManifest,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, PrefixFacts>> {
  return eachPrefix(prefixes, async (prefix) => {
    const found = await readPrefixEntries(
      manifest.files,
      formatPrefix(prefix),
      FACT_GROUPS_PER_PREFIX,
      MAX_FACT_ROWS,
      readBlock,
      footers,
    );
    return { facts: factAnswers(found.entries), truncated: found.truncated };
  });
}

/** Row groups the vectors route may read for each prefix it is sent. */
export const VECTOR_GROUPS_PER_PREFIX = 2;

/** What the vectors route found under one prefix. */
export interface PrefixVectors {
  /** The vectors, in key order. */
  readonly vectors: VectorRow[];
  /** True when the read stopped at its budget with vectors possibly left unread. */
  readonly truncated: boolean;
}

/**
 * Answers a batch of 20-bit work id prefixes from one model's vector
 * files: every vector whose work id starts with each prefix, a newer one
 * from the model's changes in place of the base's. Each prefix reads at most
 * VECTOR_GROUPS_PER_PREFIX row groups of its own in each of the two.
 *
 * @param prefixes - Validated prefixes, the first 20 bits of work ids.
 * @param model - The model's files.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The vectors under each prefix, and whether each read was cut short.
 */
export async function lookupVectors(
  prefixes: readonly number[],
  model: VectorModel,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, PrefixVectors>> {
  return eachPrefix(prefixes, async (prefix) => {
    const key = formatPrefix(prefix);
    const read = (files: readonly NameFile[]) =>
      readPrefixVectors(files, key, VECTOR_GROUPS_PER_PREFIX, model.dims, readBlock, footers);
    const [base, changed] = await Promise.all([
      read(model.files),
      read(model.changes?.files ?? []),
    ]);
    const rows = new Map([...base.vectors, ...changed.vectors].map((row) => [row.key, row]));
    return {
      vectors: [...rows.values()].sort((a, b) => (a.key < b.key ? -1 : 1)),
      truncated: base.truncated || changed.truncated,
    };
  });
}

/**
 * Reads every vector whose work id starts with some digits from a set of
 * vector files.
 *
 * @param files - The files, in key order.
 * @param key - The id's first hex digits.
 * @param groups - Row groups the read may decode.
 * @param dims - The model's dimensions.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The vectors, in key order, and whether the read was cut short.
 */
export async function readPrefixVectors(
  files: readonly NameFile[],
  key: string,
  groups: number,
  dims: number,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<PrefixVectors> {
  const budget: ReadBudget = { groups };
  const vectors: VectorRow[] = [];
  for (const i of prefixFiles(files, key)) {
    if (budget.groups <= 0) {
      budget.stopped = true;
      break;
    }
    const listed = files[i];
    if (listed === undefined) continue;
    const file = blockFile(listed.path, listed.size, readBlock);
    const metadata = await footers.get(listed.path, file);
    for (const row of await readVectorPrefix(file, metadata, key, dims, budget)) vectors.push(row);
  }
  return { vectors, truncated: budget.stopped === true };
}
