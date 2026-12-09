// Reading the catalog's files from the private R2 bucket
// (docs/adr/global-catalog.md#storage-parquet-bases-in-a-private-r2-bucket-a-d1-overlay).
//
// The bucket holds a manifest naming the live generation and every index
// file's size, and immutable files under a generation's path. The Worker
// reads files in 64 KiB blocks and keeps each block in Cloudflare's cache,
// so a block costs one bucket read per cache location and generation, and
// parses each file's footer once per isolate.

import type { AsyncBuffer, FileMetaData } from "hyparquet";

import { INDEX_SHARDS } from "./identifiers.ts";
import { lookupPrefix, prefixShard, readIndexFooter, type IndexRow } from "./parquet-index.ts";

/** Bytes per cached block. */
export const BLOCK = 65_536;

/** Object key of the manifest. */
export const MANIFEST_KEY = "manifest.json";

/** A generation name: a dated label such as `ol-2026-12-01`. */
const GENERATION_PATTERN = /^[a-z0-9-]{1,40}$/;

/** What the manifest says is live. */
export interface Manifest {
  /** The live generation; its files sit under `index/<generation>/`. */
  readonly generation: string;
  /** Size in bytes of each index shard's file, by shard; 0 when the shard is empty. */
  readonly indexSizes: readonly number[];
}

/**
 * Validates a manifest the import wrote.
 *
 * @param value - The parsed manifest JSON.
 * @returns The manifest, or undefined when it is malformed.
 */
export function parseManifest(value: unknown): Manifest | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { version, generation, indexSizes } = value as Record<string, unknown>;
  if (version !== 1 || typeof generation !== "string" || !GENERATION_PATTERN.test(generation))
    return undefined;
  if (!Array.isArray(indexSizes) || indexSizes.length !== INDEX_SHARDS) return undefined;
  if (!indexSizes.every((n) => typeof n === "number" && Number.isSafeInteger(n) && n >= 0))
    return undefined;
  return { generation, indexSizes: indexSizes as number[] };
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

/** Reads one block of a file: bytes [index * BLOCK, min(size, (index + 1) * BLOCK)). */
export type BlockReader = (path: string, index: number, size: number) => Promise<Uint8Array>;

/**
 * A file read by blocks, as hyparquet wants it.
 *
 * @param path - Object key.
 * @param size - File size in bytes.
 * @param readBlock - Reads one block.
 * @returns The file.
 */
export function blockFile(path: string, size: number, readBlock: BlockReader): AsyncBuffer {
  return {
    byteLength: size,
    async slice(start: number, end: number = size): Promise<ArrayBuffer> {
      const from = Math.max(0, start);
      const to = Math.min(size, end);
      const out = new Uint8Array(Math.max(0, to - from));
      for (let block = Math.floor(from / BLOCK); block * BLOCK < to; block++) {
        const bytes = await readBlock(path, block, size);
        const blockStart = block * BLOCK;
        const copyFrom = Math.max(from, blockStart);
        const copyTo = Math.min(to, blockStart + bytes.length);
        out.set(bytes.subarray(copyFrom - blockStart, copyTo - blockStart), copyFrom - from);
      }
      return out.buffer;
    },
  };
}

/**
 * A block reader backed by R2 and Cloudflare's cache. Files under a
 * generation never change, so blocks are cached for a year.
 *
 * @param bucket - The catalog bucket.
 * @param cache - The cache to keep blocks in (`caches.default`).
 * @returns The reader.
 */
export function r2Blocks(bucket: R2Bucket, cache: Cache): BlockReader {
  return async (path, index, size) => {
    const url = `https://catalog-blocks.invalid/${path}?block=${index}`;
    const hit = await cache.match(url);
    if (hit !== undefined) return new Uint8Array(await hit.arrayBuffer());
    const offset = index * BLOCK;
    const object = await bucket.get(path, {
      range: { offset, length: Math.min(BLOCK, size - offset) },
    });
    if (object === null) throw new Error(`missing catalog file ${path}`);
    const bytes = new Uint8Array(await object.arrayBuffer());
    await cache.put(
      url,
      new Response(bytes, { headers: { "cache-control": "public, max-age=31536000, immutable" } }),
    );
    return bytes;
  };
}

/** Footers parsed in this isolate, by object key, oldest first. */
export class FooterCache {
  /** Parsed footers, in insertion order. */
  readonly #entries = new Map<string, FileMetaData>();

  /** Most footers kept; the oldest goes first. */
  readonly capacity: number;

  /**
   * Creates a cache.
   *
   * @param capacity - Most footers kept.
   */
  constructor(capacity: number = 1024) {
    this.capacity = capacity;
  }

  /**
   * A file's footer, parsed on first use.
   *
   * @param path - Object key.
   * @param file - The file.
   * @returns The footer.
   */
  async get(path: string, file: AsyncBuffer): Promise<FileMetaData> {
    const cached = this.#entries.get(path);
    if (cached !== undefined) return cached;
    const metadata = await readIndexFooter(file);
    if (this.#entries.size >= this.capacity) {
      const oldest = this.#entries.keys().next().value;
      if (oldest !== undefined) this.#entries.delete(oldest);
    }
    this.#entries.set(path, metadata);
    return metadata;
  }
}

/**
 * Answers a batch of prefixes from the live generation.
 *
 * @param prefixes - Validated prefixes.
 * @param manifest - The live manifest.
 * @param readBlock - Reads file blocks.
 * @param footers - Footer cache.
 * @returns The rows under each prefix.
 */
export async function lookupPrefixes(
  prefixes: readonly number[],
  manifest: Manifest,
  readBlock: BlockReader,
  footers: FooterCache,
): Promise<Map<number, IndexRow[]>> {
  const results = new Map<number, IndexRow[]>();
  for (const prefix of prefixes) {
    const shard = prefixShard(prefix);
    const size = manifest.indexSizes[shard] ?? 0;
    if (size === 0) {
      results.set(prefix, []);
      continue;
    }
    const path = indexPath(manifest.generation, shard);
    const file = blockFile(path, size, readBlock);
    results.set(prefix, await lookupPrefix(file, await footers.get(path, file), prefix));
  }
  return results;
}
