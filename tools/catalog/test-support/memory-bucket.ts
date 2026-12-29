// An in-memory CatalogBucket for tests: two keys per listing page, so
// paging is exercised without many objects.

import type { CatalogBucket } from "../bucket.ts";
import type { RangeReader } from "../search.ts";

/** Keys per listing page. */
const PAGE = 2;

/**
 * A bucket over a map.
 *
 * @param objects - The objects, by key; the bucket reads and writes this map.
 * @returns The bucket.
 */
export function memoryBucket(objects: Map<string, Uint8Array> = new Map()): CatalogBucket {
  return {
    async get(key, range) {
      const bytes = objects.get(key);
      if (bytes === undefined) return undefined;
      return range === undefined
        ? bytes.slice()
        : bytes.slice(range.offset, range.offset + range.length);
    },
    async put(key, bytes) {
      objects.set(key, bytes.slice());
    },
    async list(prefix, cursor) {
      const keys = [...objects.keys()].filter((k) => k.startsWith(prefix)).sort();
      const start = cursor === undefined ? 0 : Number(cursor);
      const end = start + PAGE;
      return {
        keys: keys.slice(start, end),
        ...(end < keys.length ? { cursor: String(end) } : {}),
      };
    },
    async delete(keys) {
      for (const key of keys) objects.delete(key);
    },
  };
}

/**
 * A reader of ranges over a map of files.
 *
 * @param files - The files, by key.
 * @returns The reader; it throws for a file the map lacks.
 */
export function memoryRanges(files: ReadonlyMap<string, Uint8Array> = new Map()): RangeReader {
  return async (path, offset, length) => {
    const bytes = files.get(path);
    if (bytes === undefined) throw new Error(`missing ${path}`);
    return bytes.slice(offset, offset + length);
  };
}
