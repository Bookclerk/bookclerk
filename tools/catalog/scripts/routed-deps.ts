/** Private, immutable dependency edges. Only affected id partitions are opened on updates. */
import { hash } from "node:crypto";
import type { CatalogBucket } from "../bucket.ts";
import { formatId, parseId } from "../ids.ts";
import { recordText } from "../work-texts.ts";
import { MAX_CHANGES, OBJECT_ID, parseRouting, selection, type Layer } from "../search-routing.ts";
import { dependencies, fingerprint } from "./routed-source.ts";
import { sealRouting, verified } from "./routed-pack.ts";
import type { JoinedBook } from "./search-source.ts";

/** A pair of canonical catalog ids or one work id with a seed embedding text digest. */
const WIDTH = 54;
/** A MiB of edges at most, times 256 prefixes. */
const CAPACITY = WIDTH * 19000;
/** Dependencies are kept in the builder's bucket, outside the serving namespace. */
const ROOT = "search/scratch/dependencies/v1/";

/** Reject a malformed digest or body before taking paths out of a cached build. */
async function read(bucket: CatalogBucket, id: string) {
  if (!OBJECT_ID.test(id)) throw new Error("bad dependency id");
  const bytes = await bucket.get(ROOT + id);
  if (!bytes || hash("sha256", bytes) !== id)
    throw new Error("missing or corrupt dependency directory");
  return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.length);
}

/** Publish each distinct, content-addressed chunk once and verify it before reuse. */
async function save(bucket: CatalogBucket, bytes: Buffer) {
  const id = hash("sha256", bytes);
  const key = ROOT + id;
  if (!(await bucket.list(key)).keys.includes(key)) await bucket.put(key, bytes);
  await read(bucket, id);
  return id;
}

/** Retain the immutable seed's text digest when compacting future contributions. */
export type Original = (id: string) => Promise<string | undefined>;

/** Per-prefix fixed-width reverse edges, plus work to edition links to reproject one work. */
export class Dependencies {
  /** Staging bucket shared with the shard builder. */
  private readonly bucket: CatalogBucket;
  /** Ordered prefix chunks and an active, bounded write buffer. */
  private readonly chunks = new Map<string, { bytes: Buffer; used: number; ids: string[] }>();
  /** Create one directory per immutable base or update. */
  constructor(bucket: CatalogBucket) {
    this.bucket = bucket;
  }

  /** Append one pair of fixed-width ASCII catalog ids. */
  private async add(id: string, other: string) {
    const prefix = id.slice(1, 3);
    const part = this.chunks.get(prefix) ?? {
      bytes: Buffer.allocUnsafe(CAPACITY),
      used: 0,
      ids: new Array<string>(),
    };
    if (id.length !== 27 || other.length !== 27 || !/^[0-7][0-9A-HJKMNP-TV-Z]$/.test(prefix))
      throw new Error("invalid dependency");
    part.bytes.write(id, part.used, 27, "ascii");
    part.bytes.write(other, part.used + 27, 27, "ascii");
    part.used += WIDTH;
    if (part.used === CAPACITY) {
      part.ids.push(await save(this.bucket, part.bytes));
      part.bytes = Buffer.allocUnsafe(CAPACITY);
      part.used = 0;
    }
    this.chunks.set(prefix, part);
  }

  /** Retain a private candidate link, plus seed provenance if a compaction drops the owner. */
  async orphan(work: string, edition: string, original?: Original) {
    await this.add(work, edition);
    const signature = await original?.(work);
    if (signature) await this.add(work, "#" + signature.padEnd(26, "-"));
  }

  /** Bind each publication to the owners it could change.
   * @yields The same input stream for simultaneous shard construction.
   */
  async *track(books: AsyncIterable<JoinedBook>, base: boolean, original?: Original) {
    for await (const book of books) {
      const key = book.work.id;
      for (const id of dependencies(book)) {
        if (id === key) continue;
        await this.add(id, key);
        if (id.startsWith("E")) await this.add(key, id);
      }
      if (base) {
        const text = original ? undefined : recordText(book.work, book.names);
        const signature = original ? await original(key) : text && fingerprint(text);
        if (signature) await this.add(key, "#" + signature.padEnd(26, "-"));
      }
      yield book;
    }
  }

  /** Store source and vector fingerprints with the ordered, digest-checked partition table. */
  async finish(source: string, seed: string) {
    if (!OBJECT_ID.test(source) || !OBJECT_ID.test(seed))
      throw new Error("invalid dependency sources");
    let entries = source + seed;
    for (const [prefix, part] of this.chunks) {
      if (part.used) part.ids.push(await save(this.bucket, part.bytes.subarray(0, part.used)));
      for (const id of part.ids) entries += prefix + id;
    }
    this.chunks.clear();
    return save(this.bucket, Buffer.from(entries));
  }
}

/** Decode a private checkpoint, accepting only bounded digest references. */
export function decodeDependencies(bytes: Uint8Array) {
  if (bytes.length < 128 || bytes.length > 4 * 1024 * 1024 || (bytes.length - 128) % 66) return;
  const text = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.length).toString("latin1");
  const source = text.slice(0, 64),
    seed = text.slice(64, 128);
  if (!OBJECT_ID.test(source) || !OBJECT_ID.test(seed)) return;
  const prefixes = new Map<string, string[]>();
  for (let i = 128; i < text.length; i += 66) {
    const prefix = text.slice(i, i + 2),
      key = text.slice(i + 2, i + 66);
    if (!/^[0-7][0-9A-HJKMNP-TV-Z]$/.test(prefix) || !OBJECT_ID.test(key)) return;
    const keys = prefixes.get(prefix) ?? [];
    keys.push(key);
    prefixes.set(prefix, keys);
  }
  return { source, seed, prefixes };
}

/** Read only chunks for the requested contributor or work id partitions. */
async function directory(bucket: CatalogBucket, layer: Layer, hidden: ReadonlySet<string>) {
  const index = layer.dependencies
    ? decodeDependencies(await read(bucket, layer.dependencies))
    : undefined;
  if (!index) throw new Error("missing dependency checkpoint");
  /** Iterate valid links, ignoring replaced works of an older layer.
   * @yields One directed edge.
   */
  async function* links(prefixes: Set<string>, ids?: ReadonlySet<string>) {
    for (const prefix of prefixes)
      for (const key of index!.prefixes.get(prefix) ?? []) {
        const data = await read(bucket, key);
        if (data.length > CAPACITY || data.length % WIDTH)
          throw new Error("short dependency chunk");
        for (let i = 0; i < data.length; i += WIDTH) {
          const from = data.toString("latin1", i, i + 27);
          if (ids && !ids.has(from)) continue;
          const to = data.toString("latin1", i + 27, i + WIDTH);
          // Older releases dropped the edges of deleted works. Keep historical
          // edition candidates available for revalidation on restoration, but
          // never let an old contributor target an inactive work.
          if (
            (from.startsWith("W") && to.startsWith("E")) ||
            !hidden.has(from.startsWith("W") ? from : to)
          )
            yield { from, to };
        }
      }
  }
  return { source: index.source, seed: index.seed, links };
}

/** Recover contributors, prior edition links and original unhashed vector provenance. */
export async function dependencyIndex(bucket: CatalogBucket, pin: string, seed: string) {
  const manifest = parseRouting(await verified(bucket, selection(pin)));
  if (!manifest) throw new Error("invalid dependency generation");
  const parts = await Promise.all(
    manifest.layers.map((layer, index) => {
      const hidden = new Set(
        manifest.layers
          .slice(index + 1)
          .flatMap((next) =>
            next.replaces.map((id) => formatId({ kind: "work", bytes: Buffer.from(id, "hex") })),
          ),
      );
      return directory(bucket, layer, hidden);
    }),
  );
  if (parts.some((part) => part.seed !== seed)) throw new Error("changed embedding seed");
  // Immutable base text hashes must survive any number of successive updates,
  // even when a newer layer masks the work's old links.
  const base = await directory(bucket, manifest.layers[0]!, new Set());
  let active = "";
  const signatures = new Map<string, string>();
  const original: Original = async (id) => {
    const prefix = id.slice(1, 3);
    if (active !== prefix) {
      signatures.clear();
      for await (const { from, to } of base.links(new Set([prefix])))
        if (to.startsWith("#")) signatures.set(from, to.slice(1, 17));
      active = prefix;
    }
    return signatures.get(id);
  };
  const lookup = async (ids: ReadonlySet<string>, emit: (from: string, to: string) => void) => {
    const prefixes = new Set([...ids].map((id) => id.slice(1, 3)));
    for (const part of parts)
      for await (const { from, to } of part.links(prefixes, ids))
        if (!to.startsWith("#")) emit(from, to);
  };
  /** An unlinked edition changes only metadata. Carry the new snapshot forward
   * so the next claim diff can see its withdrawal, without spending a work overlay.
   */
  const advance = async (source: string) => {
    const latest = manifest.layers.at(-1)!;
    if (!latest.dependencies || !OBJECT_ID.test(source)) throw new Error("bad dependency source");
    // The layer's directory was validated on open. Keep its seed and every edge.
    const prior = await read(bucket, latest.dependencies);
    const dependencies = await save(
      bucket,
      Buffer.concat([Buffer.from(source), prior.subarray(64)]),
    );
    return sealRouting(bucket, {
      ...manifest,
      layers: [...manifest.layers.slice(0, -1), { ...latest, dependencies }],
    });
  };
  return { source: parts.at(-1)!.source, original, lookup, advance };
}

/** Changed published records determine a complete work set and all editions needed to project it. */
export async function affected(
  records: ReadonlySet<string>,
  index: Pick<Awaited<ReturnType<typeof dependencyIndex>>, "lookup">,
  owner: (id: string) => Promise<string | undefined>,
) {
  const ids = new Set<string>(),
    contributors = new Set<string>();
  const editions = new Map<string, Set<string>>();
  const link = (work: string, edition: string) => {
    const current = editions.get(work) ?? new Set();
    current.add(edition);
    editions.set(work, current);
  };
  const include = (work: string) => {
    ids.add(work);
    if (ids.size > MAX_CHANGES) throw new Error("compact dependent works");
  };
  for (const raw of records) {
    const parsed = parseId(raw);
    if (!parsed) throw new Error("bad published id");
    const id = formatId(parsed);
    if (parsed.kind === "work") include(id);
    else contributors.add(id);
    if (parsed.kind === "edition") {
      const next = await owner(id);
      if (next) {
        include(next);
        link(next, id);
      }
    }
  }
  await index.lookup(contributors, (_, work) => include(work));
  await index.lookup(ids, link);
  return { ids: [...ids].sort(), editions };
}
