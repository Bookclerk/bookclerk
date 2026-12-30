/** Offline title index build from a read-only, bucket-shaped snapshot. */
import { existsSync, linkSync, mkdirSync, readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { createHash, randomUUID } from "node:crypto";
import { overlayRecords } from "../changes.ts";

import { INDEX_SHARDS } from "../identifiers.ts";
import { formatId } from "../ids.ts";
import { LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest } from "../librivox-records.ts";
import type { NameFile } from "../name-files.ts";
import type { NameEntry } from "../name-runs.ts";
import { NAME_KINDS } from "../names.ts";

import { isRecordKind, recordAnswers, recordKey, type RecordAnswer } from "../records.ts";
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
import { rowsOf } from "./catalog-source.ts";

/** Reject missing files and size mismatches instead of publishing an incomplete join. */
async function read(snapshot: string, file: Pick<NameFile, "path" | "size">) {
  const path = resolve(snapshot, file.path);
  if (!path.startsWith(resolve(snapshot) + sep)) throw new Error("invalid snapshot path");
  const bytes = readFileSync(path);
  if (bytes.length !== file.size) throw new Error("wrong size for " + file.path);
  return rowsOf(bytes);
}

/** Streams one sorted layer, keeping one Parquet file in memory.
 * @yields Each validated entry.
 */
async function* entries(snapshot: string, files: readonly NameFile[]): AsyncGenerator<NameEntry> {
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
function manifest<T>(
  folder: string,
  key: string,
  parse: (value: unknown) => T | undefined,
): T | undefined {
  const path = join(folder, key);
  if (!existsSync(path)) return undefined;
  const result = parse(JSON.parse(readFileSync(path, "utf8")));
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

/** Build immutable objects in a persistent destination, using scratch SQLite only for the offline join. */
export async function buildTitles(snapshot: string, out: string) {
  const base = manifest(snapshot, MANIFEST_KEY, parseManifest);
  if (!base) throw new Error("missing catalog manifest");
  const facts = manifest(snapshot, FACTS_MANIFEST_KEY, parseFactManifest);
  const audio = manifest(snapshot, LIBRIVOX_MANIFEST_KEY, parseLibrivoxManifest);
  const generation = manifestVersion(base);
  const root = await titleRoot(generation, facts?.generation, audio?.generation);
  const dir = join(out, root);
  const map = Buffer.alloc(TITLE_MAP_BYTES);
  const objects = join(out, "titles/objects/v2");
  // The map is the completion marker. Repeated runs use the same object store.
  const complete = join(dir, "shards.bin");
  if (existsSync(complete)) {
    const published = readFileSync(complete);
    if (published.length !== TITLE_MAP_BYTES) throw new Error("incomplete title map");
    let reused = 0;
    for (let shard = 0; shard < INDEX_SHARDS; shard++) {
      const key = titleObject(published, shard);
      if (key) {
        if (!existsSync(join(out, key))) throw new Error("missing title object");
        reused++;
      }
    }
    return { root, unchanged: true, rebuilt: 0, reused, bytes: 0 };
  }
  mkdirSync(dir, { recursive: true });
  mkdirSync(objects, { recursive: true });
  const path = join(dir, "scratch.sqlite");
  if (existsSync(path)) throw new Error("scratch database already exists");
  const db = new DatabaseSync(path);
  let rebuilt = 0,
    reused = 0,
    packed = 0,
    skipped = 0,
    bytes = 0;
  try {
    db.exec(
      "PRAGMA cache_size=-131072; CREATE TABLE docs(id TEXT PRIMARY KEY,body TEXT NOT NULL) WITHOUT ROWID; BEGIN",
    );
    const put = db.prepare("INSERT INTO docs VALUES(?,?)");
    const layers = [base.changes, base, facts, audio].map((layer) =>
      entries(snapshot, layer?.records ?? []),
    );
    for await (const item of merged(layers)) {
      if (item.type === "work" || item.type === "person")
        put.run(item.id, JSON.stringify(summary(item)));
    }
    db.exec("COMMIT");
    const query = db.prepare("SELECT body FROM docs WHERE id=?");
    const get = (id: string) => {
      const value = query.get(id)?.["body"];
      return typeof value === "string"
        ? (JSON.parse(value) as ReturnType<typeof summary>)
        : undefined;
    };
    // Each index shard covers exactly the same 256 prefixes as a title shard.
    for (let shard = 0; shard < INDEX_SHARDS; shard++) {
      const high = shard.toString(16).padStart(3, "0");
      const groups = new Map<number, Map<string, TitleRow>>();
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
          const slot = Number.parseInt(hash.slice(3, 5), 16);
          const rows = groups.get(slot) ?? new Map<string, TitleRow>();
          rows.set(hash + work, [hash, scheme, work]);
          groups.set(slot, rows);
        }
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
      if (existsSync(target)) {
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
      publish(target, file);
      rebuilt++;
      bytes += file.length;
    }
  } finally {
    db.close();
    unlinkSync(path);
  }
  if (!packed && !reused) throw new Error("no title pages produced");
  publish(complete, map);
  return { root, unchanged: false, rebuilt, reused, packed, skipped, bytes };
}
