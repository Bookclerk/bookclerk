// What the Open Library import's tests run it over: an in-memory bucket,
// gzip dumps built here and a runner without retries.

import { crc32 } from "../inflate.ts";
import type { Source, StepRunner, Store } from "../ol-import.ts";

/** An in-memory bucket. */
export class MemoryStore implements Store {
  /** Objects by key. */
  readonly objects = new Map<string, Uint8Array>();

  /** Reads an object or range. */
  async get(
    key: string,
    range?: { offset: number; length: number },
  ): Promise<Uint8Array | undefined> {
    const bytes = this.objects.get(key);
    if (bytes === undefined || range === undefined) return bytes;
    return bytes.slice(range.offset, range.offset + range.length);
  }

  /** Writes an object. */
  async put(key: string, bytes: Uint8Array): Promise<void> {
    this.objects.set(key, bytes.slice());
  }

  /** Writes an object only if absent. */
  async putIfAbsent(key: string, bytes: Uint8Array): Promise<boolean> {
    if (this.objects.has(key)) return false;
    this.objects.set(key, bytes.slice());
    return true;
  }

  /** Who holds each lease. */
  readonly leases = new Map<string, string>();

  /** Takes a lease, or gives it up. */
  async lease(key: string, holder: string, seconds: number): Promise<boolean> {
    if ((this.leases.get(key) ?? holder) !== holder) return false;
    if (seconds > 0) this.leases.set(key, holder);
    else this.leases.delete(key);
    return true;
  }

  /** Lists up to two keys a page, a short page, to exercise paging. */
  async list(prefix: string, cursor?: string): Promise<{ keys: string[]; cursor?: string }> {
    const all = [...this.objects.keys()].filter((k) => k.startsWith(prefix)).sort();
    const at = cursor === undefined ? 0 : Number(cursor);
    const keys = all.slice(at, at + 2);
    return at + 2 < all.length ? { keys, cursor: String(at + 2) } : { keys };
  }

  /** Deletes objects. */
  async delete(keys: string[]): Promise<void> {
    for (const key of keys) this.objects.delete(key);
  }
}

/**
 * Gzips bytes with the runtime's compressor.
 *
 * @param bytes - Input.
 * @returns The gzip file.
 */
export async function gzip(bytes: Uint8Array): Promise<Uint8Array> {
  const stream = new Blob([bytes]).stream().pipeThrough(new CompressionStream("gzip"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/**
 * Gzips bytes as stored (uncompressed) DEFLATE blocks of a fixed size, so a
 * test decides where the blocks fall.
 *
 * @param bytes - Input.
 * @param blockSize - Bytes per block, at most 65,535.
 * @returns The gzip file.
 */
export function storedGzip(bytes: Uint8Array, blockSize: number): Uint8Array {
  const parts: Uint8Array[] = [Uint8Array.of(0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255)];
  for (let at = 0; at < bytes.length || at === 0; at += blockSize) {
    const block = bytes.subarray(at, at + blockSize);
    const final = at + blockSize >= bytes.length ? 1 : 0;
    const header = new Uint8Array(5);
    header[0] = final;
    new DataView(header.buffer).setUint16(1, block.length, true);
    new DataView(header.buffer).setUint16(3, ~block.length & 0xffff, true);
    parts.push(header, block);
  }
  const trailer = new Uint8Array(8);
  new DataView(trailer.buffer).setUint32(0, crc32(0, bytes), true);
  new DataView(trailer.buffer).setUint32(4, bytes.length, true);
  parts.push(trailer);
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

/**
 * A source over bytes in memory.
 *
 * @param file - The file.
 * @returns The source.
 */
export function memorySource(file: Uint8Array): Source {
  return async (offset, length) => file.slice(offset, offset + length);
}

/**
 * Runs steps directly, recording their names.
 *
 * @param names - Collects the names.
 * @returns The runner.
 */
export function runner(names: string[] = []): StepRunner {
  return {
    do: async <T>(name: string, callback: () => Promise<T>): Promise<T> => {
      names.push(name);
      return callback();
    },
  };
}
