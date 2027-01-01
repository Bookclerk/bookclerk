/** Offline title index build from a read-only, bucket-shaped snapshot. */
import { existsSync, linkSync, mkdirSync, readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { createHash, randomUUID } from "node:crypto";
import type { CatalogBucket } from "../bucket.ts";
import { CLAIMS_MANIFEST_KEY, parseClaimManifest } from "../claim-files.ts";
import { PODCAST_MANIFEST_KEY, parsePodcastManifest } from "../podcast-files.ts";
import { overlayRecords } from "../changes.ts";

import { INDEX_SHARDS } from "../identifiers.ts";
import { MAX_CHANGES } from "../search-routing.ts";
import { formatId } from "../ids.ts";
import { LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest } from "../librivox-records.ts";
import type { NameFile } from "../name-files.ts";
import type { NameEntry } from "../name-runs.ts";
import { NAME_KINDS } from "../names.ts";

import {
  RECORD_KINDS,
  RECORD_KIND_OF,
  keyBytes,
  isRecordKind,
  recordAnswers,
  recordKey,
  type RecordAnswer,
} from "../records.ts";
import {
  generations,
  indexPath,
  MANIFEST_KEY,
  manifestVersion,
  parseManifest,
} from "../storage.ts";
import {
  DIRECTORY,
  SLOT,
  TITLE_LIMIT,
  TITLE_MAP_BYTES,
  titleObject,
  titleRoot,
} from "../title-index.ts";
import { FACTS_MANIFEST_KEY, parseFactManifest } from "../wikidata-facts.ts";
import { remoteJoin } from "./title-scratch.ts";
import { rowsOf } from "./catalog-source.ts";

/** Local snapshot or private bucket with temporary object cleanup. */
type Source = string | CatalogBucket;

/** Load one published object by its manifest key. */
async function bytesOf(source: Source, key: string) {
  if (typeof source !== "string") return source.get(key);
  const path = resolve(source, key);
  if (!path.startsWith(resolve(source) + sep)) throw new Error("invalid snapshot path");
  return existsSync(path) ? readFileSync(path) : undefined;
}

/** Reject missing files and size mismatches instead of publishing an incomplete join. */
async function read(snapshot: Source, file: Pick<NameFile, "path" | "size">) {
  const bytes = await bytesOf(snapshot, file.path);
  if (!bytes || bytes.length !== file.size)
    throw new Error("missing or wrong size for " + file.path);
  return rowsOf(bytes);
}

/** Streams one sorted layer, keeping one Parquet file in memory.
 * @yields Each validated entry.
 */
async function* entries(
  snapshot: Source,
  files: readonly NameFile[],
  only?: RecordAnswer["type"] | "books",
): AsyncGenerator<NameEntry> {
  let last = "";
  for (const file of files) {
    for (const { key, name, kind, cid } of await read(snapshot, file)) {
      if (
        typeof key !== "string" ||
        !/^[a-f0-9]{32}$/.test(key) ||
        key < last ||
        typeof name !== "string" ||
        typeof kind !== "number" ||
        !isRecordKind(kind) ||
        !(cid instanceof Uint8Array) ||
        cid.length !== 16
      )
        throw new Error("invalid record in " + file.path);
      last = key;
      // Editions and series have their own ids. A work fact derived from an
      // edition is keyed as a work and does pass this filter, as do removals.
      const type = RECORD_KIND_OF[kind];
      if (only === "books") {
        if (type !== "work" && type !== "edition" && kind !== RECORD_KINDS.removed) continue;
      } else if (
        only ? type !== only && kind !== RECORD_KINDS.removed : type !== "work" && type !== "person"
      )
        continue;
      yield { key, name, kind, cid };
    }
  }
}

/** Merge in the same source order and with the same change overlay as lookupRecords.
 * @yields Each merged record.
 */
async function* merged(layers: AsyncGenerator<NameEntry>[]) {
  const heads = await Promise.all(layers.map((layer) => layer.next()));
  for (;;) {
    const key = heads.flatMap((h) => (h.done ? [] : [h.value.key])).sort()[0];
    if (key === undefined) return;
    const base: NameEntry[] = [],
      changes: NameEntry[] = [];
    for (const [i, layer] of layers.entries()) {
      let head = heads[i];
      while (head && !head.done && head.value.key === key) {
        (i === 0 ? changes : base).push(head.value);
        head = await layer.next();
        heads[i] = head;
      }
    }
    yield* recordAnswers(overlayRecords(base, changes));
  }
}

/** Keep the fields used for title matching, ranking and returned metadata. */
export function summary(record: RecordAnswer) {
  const { id, type, data, description, plot, resolved, wikidata } = record;
  return { id, type, data, description, plot, resolved, wikidata };
}

/** Same author cap as the metadata plugin. */
const TITLE_AUTHORS = 6;

/** A title index row in the public lookup format. */
export type TitleRow = [string, number, string];

/** Assemble a complete prefix, never a partial list when the page is too large. */
export function pageBytes(
  generation: string,
  prefix: string,
  rows: TitleRow[],
  get: (id: string) => ReturnType<typeof summary> | undefined,
): Buffer | undefined {
  const titles = new Map<string, ReturnType<typeof summary>>();
  let size = 0;
  const include = (id: string) => {
    if (titles.has(id)) return;
    const item = get(id);
    if (!item) return;
    titles.set(id, item);
    size += Buffer.byteLength(JSON.stringify(item));
  };
  if (rows.length * 64 > TITLE_LIMIT) return undefined;
  for (const [key, , cid] of rows) {
    if (!key.startsWith(prefix)) throw new Error("wrong title shard");
    const id = formatId({ kind: "work", bytes: Buffer.from(cid, "hex") });
    include(id);
    const data = titles.get(id)?.data;
    if (data && "authors" in data)
      for (const author of data.authors.slice(0, TITLE_AUTHORS)) include(author);
    if (size > TITLE_LIMIT) return undefined;
  }
  const page = Buffer.from(
    JSON.stringify({ generation, rows: { [prefix]: rows }, titles: [...titles.values()] }),
  );
  return page.length > TITLE_LIMIT ? undefined : page;
}

/** Write a shard directory and its pages, leaving oversized slots unavailable. */
export function packShard(pages: ReadonlyMap<number, Buffer>): Buffer {
  const directory = Buffer.alloc(DIRECTORY);
  let offset = DIRECTORY;
  for (const [slot, page] of pages) {
    if (page.length > TITLE_LIMIT) throw new Error("oversized title page");
    directory.writeUInt32BE(offset, slot * SLOT);
    directory.writeUInt32BE(page.length, slot * SLOT + 4);
    createHash("sha256")
      .update(page)
      .digest()
      .copy(directory, slot * SLOT + 8);
    offset += page.length;
  }
  return Buffer.concat([directory, ...pages.values()]);
}

/** Read a source manifest, distinguishing absent optional layers from invalid ones. */
async function manifest<T>(
  folder: Source,
  key: string,
  parse: (value: unknown) => T | undefined,
): Promise<T | undefined> {
  const bytes = await bytesOf(folder, key);
  if (!bytes) return undefined;
  const result = parse(JSON.parse(new TextDecoder().decode(bytes)));
  if (!result) throw new Error("invalid " + key);
  return result;
}

/** Publish only complete files, never replacing a previous build after a crash. */
function publish(path: string, bytes: Buffer): void {
  const temp = path + "." + randomUUID() + ".tmp";
  writeFileSync(temp, bytes, { flag: "wx" });
  try {
    linkSync(temp, path);
  } finally {
    unlinkSync(temp);
  }
}

/**
 * Diff only changed record shards from two sealed, public claim manifests.
 * Identical rows in a rewritten shard require no projection or embedding work.
 * A missing new manifest is an incomplete snapshot, never a mass deletion.
 */
export async function publishedChanges(old: string, next: string) {
  const before = await manifest(old, CLAIMS_MANIFEST_KEY, parseClaimManifest);
  const after = await manifest(next, CLAIMS_MANIFEST_KEY, parseClaimManifest);
  const changed = new Set<string>();
  if (!before && !after) return changed;
  if (!after || (before && after.sequence < before.sequence))
    throw new Error("incomplete contribution snapshot");
  const shards = (files: readonly NameFile[]) =>
    new Map(files.map((f) => [f.first.slice(0, 2), f]));
  const earlier = shards(before?.records ?? []),
    later = shards(after.records);
  const rows = async (root: string, file?: NameFile) => {
    const byId = new Map<string, string[]>();
    if (file) {
      for await (const row of entries(root, [file], "books")) {
        if (
          !row.key.startsWith(file.first.slice(0, 2)) ||
          (row.kind !== RECORD_KINDS.contributedEdition &&
            row.kind !== RECORD_KINDS.contributedEditionOf)
        )
          throw new Error("unexpected claim record");
        const id = formatId({ kind: RECORD_KIND_OF[row.kind], bytes: keyBytes(row.key) });
        const values = byId.get(id) ?? [];
        values.push(recordKey(row.cid) + row.name);
        byId.set(id, values);
      }
    }
    return byId;
  };
  for (const key of new Set([...earlier.keys(), ...later.keys()])) {
    const a = earlier.get(key),
      b = later.get(key);
    if (a && a.path === b?.path) {
      if (a.first !== b.first || a.size !== b.size) throw new Error("mutated claim shard");
      continue;
    }
    if (before && before.sequence === after.sequence) throw new Error("reused claim sequence");
    const left = await rows(old, a),
      right = await rows(next, b);
    for (const id of new Set([...left.keys(), ...right.keys()])) {
      if (JSON.stringify(left.get(id)?.sort()) !== JSON.stringify(right.get(id)?.sort()))
        changed.add(id);
      if (changed.size > MAX_CHANGES) throw new Error("compact changed claims");
    }
  }
  return changed;
}

/** Read only the source manifests to size a build before fetching Parquet. */
export async function titlePlan(snapshot: Source) {
  const [base, facts, audio] = await Promise.all([
    manifest(snapshot, MANIFEST_KEY, parseManifest),
    manifest(snapshot, FACTS_MANIFEST_KEY, parseFactManifest),
    manifest(snapshot, LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest),
  ]);
  if (!base) throw new Error("missing catalog manifest");
  const root = await titleRoot(manifestVersion(base), facts?.generation, audio?.generation);
  const records = [...generations(base), facts, audio].flatMap((layer) => layer?.records ?? []);
  const index = generations(base).flatMap((layer) => layer.indexSizes.filter((size) => size > 0));
  const recordBytes = records.reduce((sum, file) => sum + file.size, 0);
  const indexBytes = index.reduce((sum, size) => sum + size, 0);
  return {
    root,
    base,
    facts,
    audio,
    recordBytes,
    indexBytes,
    files: records.length + index.length,
  };
}

/** List once per build instead of downloading every old shard. */
async function existing(bucket: Exclude<Source, string>) {
  const keys = new Set<string>();
  let cursor: string | undefined;
  do {
    const page = await bucket.list("titles/objects/v2/", cursor);
    for (const key of page.keys) keys.add(key);
    cursor = page.cursor;
  } while (cursor !== undefined);
  return keys;
}

/** Reuse the catalog overlay for a read-only offline field export.
 * @yields Public records of the requested kind, with only vested contributions.
 */
export async function* snapshotRecords(
  snapshot: string,
  kind: RecordAnswer["type"] | "show" | "books" | "seriesBooks",
) {
  if (kind === "show") {
    const shows = await manifest(snapshot, PODCAST_MANIFEST_KEY, parsePodcastManifest);
    if (!shows) throw new Error("missing podcast manifest");
    for await (const answer of merged([
      entries(snapshot, []),
      entries(snapshot, shows.records, "work"),
    ]))
      if (answer.data && "podcast" in answer.data && answer.data.podcast) yield answer;
    return;
  }
  const { base, facts, audio } = await titlePlan(snapshot);
  // Only Wikidata supplies catalog series IDs. Textual series statements in the
  // other layers cannot join two records. Always honor the current change overlay.
  const series = kind === "series" || kind === "seriesBooks";
  const claims = await manifest(snapshot, CLAIMS_MANIFEST_KEY, parseClaimManifest);
  const selected = kind === "seriesBooks" ? "books" : kind;
  const layers = (series ? [base.changes, facts] : [base.changes, base, facts, audio, claims]).map(
    (layer) => entries(snapshot, layer?.records ?? [], selected),
  );
  for await (const answer of merged(layers))
    if (
      answer.type === selected ||
      (selected === "books" && (answer.type === "work" || answer.type === "edition"))
    )
      yield answer;
}

/** Project sorted records once for either join.
 * @yields Each work and person summary.
 */
async function* documents(snapshot: Source, plan: Awaited<ReturnType<typeof titlePlan>>) {
  const { base, facts, audio } = plan;
  const layers = [base.changes, base, facts, audio].map((layer) =>
    entries(snapshot, layer?.records ?? []),
  );

  for await (const item of merged(layers))
    if (item.type === "work" || item.type === "person") yield summary(item);
}

/** Read each layer in lookup order.
 * @yields The title rows in one nonempty shard.
 */
async function* titleRows(
  snapshot: Source,
  base: Awaited<ReturnType<typeof titlePlan>>["base"],
): AsyncGenerator<[number, TitleRow[]]> {
  for (let shard = 0; shard < INDEX_SHARDS; shard++) {
    const entries: TitleRow[] = [];
    for (const files of generations(base)) {
      const size = files.indexSizes[shard];
      if (!size) continue;
      for (const { key, scheme, cid } of await read(snapshot, {
        path: indexPath(files.generation, shard),
        size,
      })) {
        if (scheme !== NAME_KINDS.title) continue;
        if (
          !(key instanceof Uint8Array) ||
          key.length !== 16 ||
          !(cid instanceof Uint8Array) ||
          cid.length !== 16
        )
          throw new Error("invalid title row");
        const hash = recordKey(key),
          work = recordKey(cid);

        if (Number.parseInt(hash.slice(0, 3), 16) !== shard) throw new Error("wrong index shard");
        entries.push([hash, scheme, work]);
      }
    }
    if (entries.length) yield [shard, entries];
  }
}

/** Offline snapshots use local SQLite and never require B2 credentials.
 * @yields Each shard with its record reader.
 */
async function* localJoin(
  dir: string,
  index: AsyncIterable<[number, TitleRow[]]>,
  records: AsyncIterable<ReturnType<typeof summary>>,
) {
  mkdirSync(dir, { recursive: true });

  const path = join(dir, "scratch.sqlite");
  if (existsSync(path)) throw new Error("scratch database already exists");
  const db = new DatabaseSync(path);
  try {
    db.exec(
      "PRAGMA cache_size=-131072; CREATE TABLE docs(id TEXT PRIMARY KEY,body TEXT NOT NULL) WITHOUT ROWID; BEGIN",
    );
    const put = db.prepare("INSERT INTO docs VALUES(?,?)");

    for await (const item of records) put.run(item.id, JSON.stringify(item));
    db.exec("COMMIT; PRAGMA mmap_size=17179869184");

    const query = db.prepare("SELECT body FROM docs WHERE id=?");
    const get = (id: string) => {
      const value = query.get(id)?.["body"];
      return typeof value === "string"
        ? (JSON.parse(value) as ReturnType<typeof summary>)
        : undefined;
    };

    for await (const [shard, rows] of index) yield { shard, rows, get };
  } finally {
    db.close();
    unlinkSync(path);
  }
}

/** Build immutable objects and publish a verified completion map last. */
export async function buildTitles(snapshot: Source, out = "", expectedRoot?: string) {
  if (typeof snapshot === "string" && !out) throw new Error("missing local output folder");
  const plan = await titlePlan(snapshot);
  const { root } = plan;
  if (expectedRoot !== undefined && expectedRoot !== root)
    throw new Error("title snapshot changed since sizing");
  const cloud = typeof snapshot === "string" ? undefined : snapshot;
  const live = cloud ? await existing(cloud) : undefined;
  const present = (key: string) => (live ? live.has(key) : existsSync(join(out, key)));
  const dir = join(out, root);
  const map = Buffer.alloc(TITLE_MAP_BYTES);
  const objects = join(out, "titles/objects/v2");
  // The map is the completion marker. Repeated runs use the same object store.
  const complete = root + "/shards.bin";
  const published = await bytesOf(cloud ?? out, complete);
  if (published) {
    if (published.length !== TITLE_MAP_BYTES) throw new Error("incomplete title map");
    let reused = 0;
    for (let shard = 0; shard < INDEX_SHARDS; shard++) {
      const key = titleObject(published, shard);
      if (key) {
        if (!present(key)) throw new Error("missing title object");
        reused++;
      }
    }
    return { root, unchanged: true, rebuilt: 0, reused, bytes: 0 };
  }
  if (!cloud) mkdirSync(objects, { recursive: true });
  const index = titleRows(snapshot, plan.base);
  const records = documents(snapshot, plan);
  const packing = { map, present, restored: 0 };
  const inputs = cloud
    ? remoteJoin(cloud, index, records, TITLE_AUTHORS, root, packing)
    : localJoin(dir, index, records);
  let rebuilt = 0,
    reused = 0,
    packed = 0,
    skipped = 0,
    bytes = 0;
  for await (const { shard, rows: entries, get } of inputs) {
    if (cloud && shard % 128 === 0)
      console.log(
        JSON.stringify({ shard, rebuilt, reused: reused + packing.restored, bytes, skipped }),
      );
    const high = shard.toString(16).padStart(3, "0");
    const groups = new Map<number, Map<string, TitleRow>>();
    for (const [hash, scheme, work] of entries) {
      const slot = Number.parseInt(hash.slice(3, 5), 16);
      const rows = groups.get(slot) ?? new Map<string, TitleRow>();
      rows.set(hash + work, [hash, scheme, work]);
      groups.set(slot, rows);
    }
    if (!groups.size) continue;
    // Fingerprint the exact rows and projected records, including absent
    // dependencies. A changed alias invalidates every shard using that person.
    const dependencies = new Map<string, ReturnType<typeof summary> | undefined>();
    const load = (id: string) => {
      if (!dependencies.has(id)) dependencies.set(id, get(id));
      return dependencies.get(id);
    };
    const fingerprint = createHash("sha256");
    for (const rows of groups.values()) {
      for (const row of rows.values()) {
        fingerprint.update(JSON.stringify(row));
        const work = load(formatId({ kind: "work", bytes: Buffer.from(row[2], "hex") }));
        if (work?.data && "authors" in work.data)
          for (const author of work.data.authors.slice(0, TITLE_AUTHORS)) load(author);
      }
    }
    for (const entry of dependencies) fingerprint.update(JSON.stringify(entry));
    fingerprint.digest().copy(map, shard * 32);
    const object = titleObject(map, shard);
    if (!object) throw new Error("empty title digest");
    const target = join(out, object);
    if (present(object)) {
      reused++;
      continue;
    }
    const pages = new Map<number, Buffer>();
    for (const [slot, rows] of groups) {
      const prefix = high + slot.toString(16).padStart(2, "0");
      const page = pageBytes("v2", prefix, [...rows.values()], load);
      if (!page) {
        skipped++;
        continue;
      }
      pages.set(slot, page);
      packed++;
    }
    const file = packShard(pages);
    if (cloud) await cloud.put(object, file);
    else publish(target, file);
    rebuilt++;
    bytes += file.length;
  }
  reused += packing.restored;
  if (!packed && !reused) throw new Error("no title pages produced");
  if (cloud) {
    if ((await titlePlan(cloud)).root !== root) throw new Error("sources changed during build");
    if (await cloud.get(complete)) throw new Error("another build published this snapshot");
    await cloud.put(complete, map);
    if (!map.equals((await cloud.get(complete)) ?? new Uint8Array()))
      throw new Error("map verification failed");
  } else publish(join(out, complete), map);
  return { root, unchanged: false, rebuilt, reused, packed, skipped, bytes };
}
