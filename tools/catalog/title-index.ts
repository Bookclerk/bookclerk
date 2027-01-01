/** Immutable title buckets. A shard holds 256 consecutive 20-bit prefixes. */
import { NAME_KINDS } from "./names.ts";
import { recordKey } from "./records.ts";
import type { RangeReader } from "./search.ts";
import type { ReadTimes } from "./storage.ts";

/** Maximum JSON bytes served for a single title prefix, before encoding for transport. */
export const TITLE_LIMIT = 1024 * 1024;
/** Each entry holds two big-endian uint32s and the SHA-256 of the JSON. */
export const SLOT = 40;
/** The fixed-size directory at the beginning of each immutable object. */
export const DIRECTORY = SLOT * 256;

/** A SHA-256 input digest for each of the 4,096 title shards. */
export const TITLE_MAP_BYTES = 4096 * 32;

/** Only these layers supply title rows, work summaries and person names.
 * Vested claims publish editions and links, neither used for title matching.
 */
export async function titleRoot(
  generation: string,
  wikidata?: string,
  librivox?: string,
): Promise<string> {
  const identity = JSON.stringify([generation, wikidata, librivox]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(identity));
  return "titles/v2/" + recordKey(new Uint8Array(digest));
}

/** Reuse a verified combination of public input generations between cold isolates.
 * The fixed time window never extends the lifetime of the oldest source check.
 * No title, prefix, session or lookup response is part of the entry.
 */
export function titleChecks(
  cache: Cache,
  bucket: string,
  defer: (work: Promise<void>) => void,
  ttl: number,
  times: ReadTimes,
) {
  const window = (now: number) => Math.floor(now / ttl) * ttl;
  const key = (root: string, now: number) =>
    "https://catalog-sources.invalid/" +
    encodeURIComponent(bucket) +
    "/" +
    root +
    "/" +
    window(now);
  return {
    /** Only the configured root may attest to all three input versions. */
    async match(root: string, now: number) {
      const start = Date.now();
      const hit = await cache.match(key(root, now)).catch(() => undefined);
      times.cache.ms += Date.now() - start;
      if (!hit) return undefined;
      const generation = hit.headers.get("x-generation");
      const facts = hit.headers.get("x-facts") ?? undefined;
      const audio = hit.headers.get("x-audio") ?? undefined;
      if (!generation || (await titleRoot(generation, facts, audio)) !== root) return undefined;
      times.cache.count++;
      return generation;
    },
    /** Never round a previous check forward over an expiration boundary. */
    remember(
      root: string,
      now: number,
      oldest: number,
      generation: string,
      facts?: string,
      audio?: string,
    ) {
      if (oldest < window(now) || oldest > now) return;
      const headers = new Headers({
        "cache-control": "public, max-age=" + (window(now) + ttl - now),
        "x-generation": generation,
      });
      if (facts) headers.set("x-facts", facts);
      if (audio) headers.set("x-audio", audio);
      defer(cache.put(key(root, now), new Response(null, { headers })).catch(() => undefined));
    },
  };
}

/** Object keys are derived only from fixed-width bytes, never from bucket text. */
export function titleObject(map: Uint8Array, shard: number): string | undefined {
  if (map.length !== TITLE_MAP_BYTES || !Number.isInteger(shard) || shard < 0 || shard >= 4096)
    return undefined;
  const id = map.subarray(shard * 32, shard * 32 + 32);
  return id.some((byte) => byte !== 0) ? "titles/objects/v2/" + recordKey(id) + ".bin" : undefined;
}

/** Validates the bounds of one directory slot before issuing any data read. */
export function titleRange(directory: Uint8Array, slot: number) {
  if (directory.length !== DIRECTORY || !Number.isInteger(slot) || slot < 0 || slot >= 256)
    return undefined;
  const at = slot * SLOT;
  const view = new DataView(directory.buffer, directory.byteOffset, directory.byteLength);
  const offset = view.getUint32(at),
    length = view.getUint32(at + 4);
  if (
    offset < DIRECTORY ||
    length === 0 ||
    length > TITLE_LIMIT ||
    offset + length > DIRECTORY + 256 * TITLE_LIMIT
  )
    return undefined;
  return { offset, length, digest: directory.slice(at + 8, at + SLOT) };
}

/** Checks the embedded prefix and public response shape before serving a bucket. */
export function parseTitlePage(bytes: Uint8Array, prefix: string, generation: string): unknown {
  if (bytes.length > TITLE_LIMIT) return undefined;
  try {
    const page: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    if (
      !page ||
      typeof page !== "object" ||
      !("generation" in page) ||
      page.generation !== generation ||
      !("rows" in page) ||
      !page.rows ||
      typeof page.rows !== "object" ||
      Object.keys(page.rows).length !== 1 ||
      !("titles" in page) ||
      !Array.isArray(page.titles)
    )
      return undefined;
    const rows: unknown = (page.rows as Record<string, unknown>)[prefix];
    if (
      !Array.isArray(rows) ||
      !rows.every(
        (row: unknown) =>
          Array.isArray(row) &&
          row.length === 3 &&
          typeof row[0] === "string" &&
          row[0].startsWith(prefix) &&
          /^[0-9a-f]{32}$/.test(row[0]) &&
          row[1] === NAME_KINDS.title &&
          typeof row[2] === "string" &&
          /^[0-9a-f]{32}$/.test(row[2]),
      )
    )
      return undefined;
    if (
      !page.titles.every(
        (item: unknown) =>
          item !== null &&
          typeof item === "object" &&
          "id" in item &&
          typeof item.id === "string" &&
          /^[WP][0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(item.id) &&
          "type" in item &&
          item.type === (item.id[0] === "W" ? "work" : "person"),
      )
    )
      return undefined;
    return page;
  } catch {
    return undefined;
  }
}

/** Reuse only completed immutable maps in an isolate, never another request's pending read. */
export class TitleMapCache {
  /** At most one 128 KiB directory, replaced on the first read of a new snapshot. */
  private current?: { root: string; map: Uint8Array };
  /** Fetch a complete directory before installing it. */
  async get(root: string, read: RangeReader): Promise<Uint8Array> {
    if (this.current?.root === root) return this.current.map;
    const map = await read(root + "/shards.bin", 0, TITLE_MAP_BYTES);
    if (map.length !== TITLE_MAP_BYTES) throw new Error("short title directory");
    this.current = { root, map };
    return map;
  }
}

/** Reads only the requested page. Missing or damaged shards use the normal lookup. */
export async function readTitles(
  root: string,
  prefix: string,
  generation: string,
  read: RangeReader,
  maps = new TitleMapCache(),
): Promise<unknown> {
  if (!/^[0-9a-f]{5}$/.test(prefix)) return undefined;
  try {
    const map = await maps.get(root, read);
    const path = titleObject(map, Number.parseInt(prefix.slice(0, 3), 16));
    if (!path) return undefined;
    const range = titleRange(await read(path, 0, DIRECTORY), Number.parseInt(prefix.slice(3), 16));
    if (!range) return undefined;
    const bytes = await read(path, range.offset, range.length);
    if (bytes.length !== range.length) return undefined;
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(bytes)));
    if (!hash.every((byte, i) => byte === range.digest[i])) return undefined;
    const page = parseTitlePage(bytes, prefix, "v2");
    if (!page || typeof page !== "object") return undefined;
    // Stored pages can be shared across generations without serving an old version.
    return { ...page, generation };
  } catch {
    return undefined;
  }
}
