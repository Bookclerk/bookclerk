// The Open Library import end to end over an in-memory bucket and a
// gzip dump built here, with small step sizes so it takes many steps. The
// oracle is the rows computed from the whole dump at once.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { indexKey, INDEX_SHARDS } from "./identifiers.ts";
import {
  openLibraryEditionId,
  openLibraryPersonId,
  openLibraryWorkId,
  type CatalogId,
} from "./ids.ts";
import { crc32, InflateError } from "./inflate.ts";
import { capNameRows, packRows, sortPacked } from "./index-runs.ts";
import {
  buildNameRun,
  decodeNameRun,
  type EntryKind,
  type NameEntry,
  type NameSet,
} from "./name-runs.ts";
import { NAME_KINDS, nameForms, nameKeys, type NameKind } from "./names.ts";
import { editionData, personData, recordKey, workData } from "./records.ts";
import { parseDumpLine } from "./ol-dump.ts";
import {
  checkGenerationStep,
  claimPath,
  CLEANUP_BATCH,
  cleanupStep,
  decodeState,
  decodeStep,
  encodeState,
  MAX_ALTERNATE_NAMES,
  MAX_SERIES,
  MERGE_GROUP,
  mergeGroups,
  mergeStep,
  parseImportParams,
  partitionStep,
  publishStep,
  runImport,
  scratchPath,
  type DecodeLimits,
  type Source,
  type StepRunner,
  type Store,
} from "./ol-import.ts";
import { readIndexFooter, type IndexRow } from "./parquet-index.ts";
import { parquetReadObjects } from "hyparquet";
import { indexPath, MANIFEST_KEY, parseManifest } from "./storage.ts";
import { rng } from "./test-support/fuzz.ts";
import { lookalikeStep, nameMergeStep, namePlanStep, nameScratchPath } from "./name-import.ts";

/** Row codes by scheme, written out separately from the import's table. */
const CODES: Readonly<Record<string, number>> = {
  isbn: 1,
  oclc: 2,
  lccn: 3,
  olid: 4,
  asin: 5,
  goodreads: 6,
  librarything: 9,
};

/** Step sizes small enough to spread the test dump over many steps. */
const SMALL: DecodeLimits = { inputFetch: 65_536, maxOutput: 8_192, maxCarry: 4_096 };

/** An in-memory bucket. */
class MemoryStore implements Store {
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
async function gzip(bytes: Uint8Array): Promise<Uint8Array> {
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
function storedGzip(bytes: Uint8Array, blockSize: number): Uint8Array {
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
function memorySource(file: Uint8Array): Source {
  return async (offset, length) => file.slice(offset, offset + length);
}

/** Runs steps directly, recording their names. */
function runner(names: string[] = []): StepRunner {
  return {
    do: async <T>(name: string, callback: () => Promise<T>): Promise<T> => {
      names.push(name);
      return callback();
    },
  };
}

/**
 * A dump of editions, works and junk lines with random titles, so it
 * compresses into many DEFLATE blocks.
 *
 * @param count - Lines.
 * @param seed - PRNG seed.
 * @returns The dump text.
 */
function dumpText(count: number, seed: number): string {
  const rand = rng(seed);
  const word = (): string =>
    Array.from({ length: 3 + Math.floor(rand() * 8) }, () =>
      String.fromCharCode(97 + Math.floor(rand() * 26)),
    ).join("");
  const lines: string[] = [];
  for (let n = 1; n <= count; n++) {
    const r = rand();
    if (r < 0.05) {
      lines.push(`not\ta\tdump\tline`);
    } else if (r < 0.1) {
      lines.push(`/type/work\t/works/OL${n}W\t1\t2020-01-01\t{"title":"${word()}"}`);
    } else {
      const isbn = rand() < 0.5 ? `,"isbn_13":["978030640615${7}"]` : "";
      // A shared title folds into one row per work.
      const title = rand() < 0.2 ? "The Common Title" : `${word()} ${word()} é`;
      const subtitle = rand() < 0.2 ? `,"subtitle":"${word()}"` : "";
      // Series statements as Open Library writes them, numbering and all.
      const series =
        rand() < 0.2
          ? `,"series":["${rand() < 0.5 ? "Common Series ;" : word()}","v. ${n % 9}"]`
          : "";
      const format = n % 11 === 0 ? `,"physical_format":"Audio CD"` : "";
      const works =
        rand() < 0.1 ? "" : `"works":[{"key":"/works/OL${1 + Math.floor(rand() * 50)}W"}],`;
      const authors =
        rand() < 0.3 ? `"authors":[{"key":"/authors/OL${1 + Math.floor(rand() * 40)}A"}],` : "";
      const sites =
        n % 4 === 0 ? `,"identifiers":{"librarything":["${n}"],"goodreads":["${n}"]}` : "";
      const body = `{"title":"${title}"${subtitle}${series},${works}${authors}"lccn":["${n}"]${isbn}${format}${sites}}`;
      lines.push(`/type/edition\t/books/OL${n}M\t2\t2020-01-01\t${body}`);
    }
  }
  return lines.join("\n") + "\n";
}

/**
 * An authors dump: authors with random names, some with alternate names
 * (more than are keyed), plus a few redirects and junk lines.
 *
 * @param count - Lines.
 * @param seed - PRNG seed.
 * @returns The dump text.
 */
function authorsText(count: number, seed: number): string {
  const rand = rng(seed);
  const word = (): string =>
    Array.from({ length: 3 + Math.floor(rand() * 8) }, () =>
      String.fromCharCode(97 + Math.floor(rand() * 26)),
    ).join("");
  const lines: string[] = [];
  for (let n = 1; n <= count; n++) {
    const r = rand();
    if (r < 0.05) lines.push("junk");
    else if (r < 0.1)
      lines.push(`/type/redirect\t/authors/OL${n}A\t1\t2020-01-01\t{"location":"/authors/OL1A"}`);
    else {
      const alternates =
        rand() < 0.2
          ? `,"alternate_names":[${Array.from({ length: 12 }, () => `"${word()}, ${word()}"`).join(",")}]`
          : "";
      lines.push(
        `/type/author\t/authors/OL${n}A\t3\t2020-01-01\t{"name":"${word()} ${word()}"${alternates}}`,
      );
    }
  }
  return lines.join("\n") + "\n";
}

/**
 * A works dump: works with titles, authors and subjects, plus junk lines.
 * Every fifth work has a description; works 10, 20 and 30 look alike
 * (same author and title), and works 50 to 55 share an author and a
 * title too, too many to be linked.
 *
 * @param count - Lines.
 * @param seed - PRNG seed.
 * @returns The dump text.
 */
function worksText(count: number, seed: number): string {
  const rand = rng(seed);
  const lines: string[] = [];
  for (let n = 1; n <= count; n++) {
    if (rand() < 0.05) {
      lines.push("junk");
      continue;
    }
    let title = `Work ${n}`;
    let author = `OL${n}A`;
    if (n === 10 || n === 20 || n === 30)
      [title, author] = [n === 20 ? "the pair book" : "Pair Book", "OL7777A"];
    if (n >= 50 && n <= 55) [title, author] = ["Poems", "OL8888A"];
    const description =
      n % 5 === 0 ? `,"description":{"type":"/type/text","value":"About\\r\\nwork ${n}"}` : "";
    lines.push(
      `/type/work\t/works/OL${n}W\t4\t2020-01-01\t{"title":"${title}","authors":[{"author":{"key":"/authors/${author}"}}],"subjects":["Subject ${n % 7}"]${description}}`,
    );
  }
  return lines.join("\n") + "\n";
}

/**
 * The oracle for the record files: every record entry of the dumps, sorted
 * and without duplicates.
 *
 * @param text - The dumps.
 * @returns The entries.
 */
async function expectedRecords(text: string): Promise<NameEntry[]> {
  const out: NameEntry[] = [];
  const sameWorks = new Map<string, Uint8Array[]>();
  const persons = (olids: readonly string[]): Promise<CatalogId[]> =>
    Promise.all(olids.map(openLibraryPersonId));
  for (const line of text.split("\n")) {
    const parsed = parseDumpLine(line);
    if (!parsed.ok) continue;
    const r = parsed.record;
    if (r.type === "author") {
      const cid = (await openLibraryPersonId(r.olid)).bytes;
      out.push({ key: recordKey(cid), name: JSON.stringify(personData(r)), kind: 3, cid });
    } else if (r.type === "work") {
      const cid = (await openLibraryWorkId(r.olid)).bytes;
      const data = workData(r, await persons(r.authors));
      out.push({ key: recordKey(cid), name: JSON.stringify(data), kind: 2, cid });
      if (r.description !== undefined)
        out.push({
          key: recordKey(cid),
          name: JSON.stringify({ text: r.description, source: "openlibrary" }),
          kind: 5,
          cid,
        });
      // Look-alikes meet by author and title, ignoring case and a leading "the".
      const same = `${r.authors.join()}|${r.title.toLowerCase().replace(/^the /, "")}`;
      sameWorks.set(same, [...(sameWorks.get(same) ?? []), cid]);
    } else if (r.type === "edition") {
      const cid = (await openLibraryEditionId(r.olid)).bytes;
      const work = r.works[0] === undefined ? undefined : await openLibraryWorkId(r.works[0]);
      const data = editionData(r, work, await persons(r.authors));
      out.push({ key: recordKey(cid), name: JSON.stringify(data), kind: 1, cid });
      if (work !== undefined) out.push({ key: recordKey(work.bytes), name: "~", kind: 4, cid });
      // A recording also hands its identifiers to its work.
      if (work !== undefined && r.media === "audio")
        out.push({
          key: recordKey(work.bytes),
          name: JSON.stringify({ audio: data.identifiers }),
          kind: 30,
          cid,
        });
    }
  }
  // Two to four look-alikes each link to the others.
  for (const works of sameWorks.values()) {
    if (works.length < 2 || works.length > 4) continue;
    for (const a of works)
      for (const b of works)
        if (a !== b) out.push({ key: recordKey(a), name: "~", kind: 7, cid: b });
  }
  // At most 64 links per work, the first in sort order.
  const links = new Map<string, number>();
  return decodeNameRun(buildNameRun(out)).filter((e) => {
    if (e.kind !== 4) return true;
    const seen = (links.get(e.key) ?? 0) + 1;
    links.set(e.key, seen);
    return seen <= 64;
  });
}

/**
 * The oracle: every index row of the dump, parsed in one go.
 *
 * @param text - The dump.
 * @returns Packed, sorted rows.
 */
async function expectedRows(text: string): Promise<Uint8Array> {
  const rows: IndexRow[] = [];
  for (const line of text.split("\n")) {
    const parsed = parseDumpLine(line);
    if (parsed.ok && parsed.record.type === "author") {
      const person = (await openLibraryPersonId(parsed.record.olid)).bytes;
      for (const name of [
        parsed.record.name,
        ...parsed.record.alternateNames.slice(0, MAX_ALTERNATE_NAMES),
      ])
        for (const { key, scheme } of await nameKeys("person", name))
          rows.push({ key, scheme, cid: person });
      continue;
    }
    if (!parsed.ok || parsed.record.type !== "edition") continue;
    const record = parsed.record;
    const cid = (await openLibraryEditionId(record.olid)).bytes;
    const work = record.works[0];
    const workCid = work === undefined ? undefined : (await openLibraryWorkId(work)).bytes;
    for (const id of record.identifiers) {
      // LibraryThing numbers works, so its rows name the work, if there is one.
      const names = id.scheme === "librarything" ? workCid : cid;
      if (names !== undefined)
        rows.push({ key: await indexKey(id), scheme: CODES[id.scheme] ?? 0, cid: names });
    }
    if (workCid === undefined) continue;
    for (const title of new Set([
      record.title,
      ...(record.subtitle === undefined ? [] : [`${record.title} ${record.subtitle}`]),
    ]))
      for (const { key, scheme } of await nameKeys("title", title))
        rows.push({ key, scheme, cid: workCid });
    for (const series of record.series.slice(0, MAX_SERIES))
      for (const { key, scheme } of await nameKeys("series", series))
        rows.push({ key, scheme, cid: workCid });
  }
  return capNameRows(sortPacked(packRows(rows)));
}

/**
 * The oracle for the autocomplete files: every name of the dump as an
 * entry of each set, sorted and without duplicates.
 *
 * @param text - The dump.
 * @returns Each set's entries.
 */
async function expectedNames(text: string): Promise<Record<NameSet, NameEntry[]>> {
  const out: Record<NameSet, NameEntry[]> = { names: [], sounds: [] };
  const add = (kind: NameKind, names: string[], cid: Uint8Array): void => {
    for (const name of names) {
      const forms = nameForms(kind, name);
      if (forms === undefined) continue;
      out.names.push({ key: forms.normalized, name: "", kind: NAME_KINDS[kind], cid });
      out.sounds.push({ key: forms.phonetic, name: forms.normalized, kind: NAME_KINDS[kind], cid });
    }
  };
  for (const line of text.split("\n")) {
    const parsed = parseDumpLine(line);
    if (!parsed.ok) continue;
    const r = parsed.record;
    if (r.type === "author") {
      add(
        "person",
        [r.name, ...r.alternateNames.slice(0, MAX_ALTERNATE_NAMES)],
        (await openLibraryPersonId(r.olid)).bytes,
      );
    } else if (r.type === "edition" && r.works[0] !== undefined) {
      const work = (await openLibraryWorkId(r.works[0])).bytes;
      add(
        "title",
        [r.title, ...(r.subtitle === undefined ? [] : [`${r.title} ${r.subtitle}`])],
        work,
      );
      add("series", r.series.slice(0, MAX_SERIES), work);
    }
  }
  return {
    names: decodeNameRun(buildNameRun(out.names)),
    sounds: decodeNameRun(buildNameRun(out.sounds)),
  };
}

/**
 * Every entry of a published set, read back from its name files.
 *
 * @param store - The bucket.
 * @param set - The set.
 * @returns The entries, in file order.
 */
async function publishedNames(store: MemoryStore, set: NameSet | "records"): Promise<NameEntry[]> {
  const manifest = parseManifest(
    JSON.parse(new TextDecoder().decode(store.objects.get(MANIFEST_KEY))),
  );
  assert.ok(manifest);
  const out: NameEntry[] = [];
  for (const listed of set === "records" ? manifest.records : manifest.names[set]) {
    const bytes = store.objects.get(listed.path);
    assert.equal(bytes?.length, listed.size);
    const buffer = bytes!.slice().buffer;
    const file = {
      byteLength: listed.size,
      slice: async (s: number, e?: number): Promise<ArrayBuffer> => buffer.slice(s, e),
    };
    const rows = await parquetReadObjects({ file, utf8: false });
    assert.equal(rows[0]?.["key"], listed.first);
    for (const row of rows)
      out.push({
        key: row["key"] as string,
        name: row["name"] as string,
        kind: row["kind"] as EntryKind,
        cid: row["cid"] as Uint8Array,
      });
  }
  return out;
}

/**
 * Every row of a published generation, read back from its index files.
 *
 * @param store - The bucket.
 * @returns Packed rows in shard order.
 */
async function publishedRows(store: MemoryStore): Promise<Uint8Array> {
  const manifestBytes = store.objects.get(MANIFEST_KEY);
  assert.ok(manifestBytes);
  const manifest = parseManifest(JSON.parse(new TextDecoder().decode(manifestBytes)));
  assert.ok(manifest);
  const rows: IndexRow[] = [];
  for (let shard = 0; shard < INDEX_SHARDS; shard++) {
    const size: number = manifest.indexSizes[shard] ?? 0;
    const bytes = store.objects.get(indexPath(manifest.generation, shard));
    if (size === 0) {
      assert.equal(bytes, undefined);
      continue;
    }
    assert.equal(bytes?.length, size);
    const buffer = bytes!.slice().buffer;
    const file = {
      byteLength: size,
      slice: async (s: number, e?: number): Promise<ArrayBuffer> => buffer.slice(s, e),
    };
    const metadata = await readIndexFooter(file);
    for (const row of await parquetReadObjects({ file, metadata, utf8: false }))
      rows.push({
        key: row["key"] as Uint8Array,
        scheme: row["scheme"] as number,
        cid: row["cid"] as Uint8Array,
      });
  }
  return packRows(rows);
}

describe("Open Library import", () => {
  it("builds the same index as parsing the whole dump, over many steps", async () => {
    const text = dumpText(1500, 11);
    const authors = authorsText(400, 12);
    const works = worksText(120, 13);
    const file = storedGzip(new TextEncoder().encode(text), 5_000);
    const store = new MemoryStore();
    const names: string[] = [];
    const summary = await runImport(
      { generation: "ol-test", url: "https://archive.org/download/x/x.txt.gz" },
      runner(names),
      store,
      memorySource(file),
      SMALL,
      "import",
      memorySource(storedGzip(new TextEncoder().encode(authors), 3_000)),
      memorySource(storedGzip(new TextEncoder().encode(works), 3_000)),
    );
    assert.ok(summary.steps > 10, `only ${summary.steps} steps`);
    assert.ok(summary.works > 100);
    assert.ok(names.some((n) => n.startsWith("decode works ")));
    assert.ok((summary.skipped.fields ?? 0) > 0);
    assert.ok(summary.editions > 1000);
    assert.ok(summary.people > 300);
    assert.ok(names.some((n) => n.startsWith("decode authors ")));
    const expected = await expectedRows(text + authors);
    assert.equal(summary.rows >= expected.length / 33, true);
    assert.deepEqual(await publishedRows(store), expected);
    const expectedSets = await expectedNames(text + authors);
    assert.ok(expectedSets.names.some((e) => e.kind === NAME_KINDS.person));
    assert.ok(expectedSets.names.some((e) => e.kind === NAME_KINDS.series));
    for (const set of ["names", "sounds"] as const)
      assert.deepEqual(await publishedNames(store, set), expectedSets[set], set);
    const records = await expectedRecords(text + authors + works);
    assert.ok([3, 4, 30].every((kind) => records.some((e) => e.kind === kind)));
    assert.equal(records.filter((e) => e.kind === 7).length, 6, "three look-alikes link");
    assert.ok(records.some((e) => e.kind === 5 && e.name.includes("About\\nwork")));
    assert.ok(names.includes("look-alike works 0") && names.includes("plan works"));
    assert.deepEqual(await publishedNames(store, "records"), records, "records");
    assert.ok(names.includes("partition records 0"));
    assert.ok(names.includes("plan sounds") && names.includes("partition names 1"));
    assert.ok(names.includes("publish") && names.includes("partition 255"));
    // More runs than one merge group, so partitions read several merged runs.
    assert.ok(names.includes("merge 1"), `${summary.steps} steps`);
    assert.deepEqual(
      [...store.objects.keys()].filter((k) => k.startsWith("import/")),
      [],
      "scratch objects are deleted",
    );
  });

  it("reads compressed blocks the runtime's compressor wrote", async () => {
    const text = dumpText(800, 14);
    const store = new MemoryStore();
    await runImport(
      { generation: "ol-test", url: "https://archive.org/x.gz" },
      runner(),
      store,
      memorySource(await gzip(new TextEncoder().encode(text))),
      SMALL,
    );
    assert.deepEqual(await publishedRows(store), await expectedRows(text));
  });

  it("gives a retried step the same result", async () => {
    const text = dumpText(300, 12);
    const file = storedGzip(new TextEncoder().encode(text), 4_000);
    const store = new MemoryStore();
    const source = memorySource(file);
    await decodeStep(store, source, "g", 0, SMALL);
    const first = await decodeStep(store, source, "g", 1, SMALL);
    const run = store.objects.get(scratchPath("g", "run", 1));
    const again = await decodeStep(store, source, "g", 1, SMALL);
    assert.deepEqual(again, first);
    assert.deepEqual(store.objects.get(scratchPath("g", "run", 1)), run);
  });

  it("skips a line longer than the carry limit and reads the next", async () => {
    const long = `/type/edition\t/books/OL9M\t1\t2020\t{"title":"${"x".repeat(20_000)}","lccn":["9"]}`;
    const short = `/type/edition\t/books/OL8M\t1\t2020\t{"lccn":["8"]}`;
    const text = `${short}\n${long}\n${short.replace("OL8M", "OL7M").replace('"8"', '"7"')}\n`;
    const file = storedGzip(new TextEncoder().encode(text), 1_000);
    const store = new MemoryStore();
    const summary = await runImport(
      { generation: "g", url: "https://openlibrary.org/data/x.txt.gz" },
      runner(),
      store,
      memorySource(file),
      { inputFetch: 65_536, maxOutput: 1_024, maxCarry: 2_048 },
    );
    assert.equal(summary.editions, 2);
    assert.equal(summary.skipped.carry, 1);
  });

  it("reads a last line without a newline", async () => {
    const text = `/type/edition\t/books/OL8M\t1\t2020\t{"isbn_13":["9780306406157"]}`;
    const store = new MemoryStore();
    const result = await decodeStep(
      store,
      memorySource(await gzip(new TextEncoder().encode(text))),
      "g",
      0,
    );
    assert.equal(result.done, true);
    assert.equal(result.editions, 1);
    assert.equal(result.rows, 2);
  });

  it("refuses files that are not whole gzip streams", async () => {
    const store = new MemoryStore();
    await assert.rejects(
      decodeStep(store, memorySource(new Uint8Array(100)), "g", 0),
      InflateError,
    );
    const file = await gzip(new TextEncoder().encode(dumpText(400, 13)));
    await assert.rejects(
      runImport(
        { generation: "g", url: "https://archive.org/x" },
        runner(),
        new MemoryStore(),
        memorySource(file.slice(0, file.length - 300)),
        SMALL,
      ),
      InflateError,
    );
    const badCrc = file.slice();
    badCrc[badCrc.length - 5] = (badCrc[badCrc.length - 5] ?? 0) ^ 1;
    await assert.rejects(
      runImport(
        { generation: "g", url: "https://archive.org/x" },
        runner(),
        new MemoryStore(),
        memorySource(badCrc),
      ),
      InflateError,
    );
    await assert.rejects(
      decodeStep(store, memorySource(file), "g", 5),
      /state of step 4 is missing/,
    );
    await assert.rejects(
      decodeStep(store, memorySource(file), "g", 0, {
        inputFetch: 64,
        maxOutput: 10,
        maxCarry: 10,
      }),
      /larger than one fetch/,
    );
  });

  it("round-trips its state and refuses malformed state", () => {
    const state = {
      checkpoint: { bit: 81, window: Uint8Array.of(1, 2), crc: 7, size: 9, done: false },
      carry: Uint8Array.of(3),
      skipping: true,
    };
    assert.deepEqual(decodeState(encodeState(state)), state);
    const bytes = encodeState(state);
    for (const bad of [
      bytes.subarray(0, 3),
      bytes.subarray(0, bytes.length - 1),
      Uint8Array.of(0, 0, 0, 200, 1),
      Uint8Array.of(0, 0, 0, 1, 0xff),
      Uint8Array.of(0, 0, 0, 2, 0x31, 0x32),
    ])
      assert.throws(() => decodeState(bad), /malformed import state/);
  });

  it("checks its parameters", () => {
    const ok = {
      generation: "ol-2026-11-30",
      url: "https://archive.org/download/ol_dump_2026-11-30/ol_dump_editions_2026-11-30.txt.gz",
    };
    assert.deepEqual(parseImportParams(ok), ok);
    assert.ok(parseImportParams({ ...ok, url: "https://ia800.us.archive.org/x.gz" }));
    const withAuthors = { ...ok, authorsUrl: "https://archive.org/authors.txt.gz" };
    assert.deepEqual(parseImportParams(withAuthors), withAuthors);
    for (const bad of [
      null,
      "x",
      { ...ok, generation: "Bad Name" },
      { ...ok, url: 3 },
      { ...ok, url: "not a url" },
      { ...ok, url: "http://archive.org/x.gz" },
      { ...ok, url: "https://example.com/x.gz" },
      { ...ok, url: "https://archive.org:8443/x.gz" },
      { ...ok, url: "https://openlibrary.org/data/ol_dump_editions_latest.txt.gz" },
      { ...ok, url: "https://archive.org/x.gz?a=1" },
      { ...ok, url: "https://u@archive.org/x.gz" },
      { ...ok, authorsUrl: 3 },
      { ...ok, authorsUrl: "https://example.com/authors.txt.gz" },
      { ...ok, authorsUrl: ok.url },
    ])
      assert.equal(parseImportParams(bad), undefined);
  });

  it("refuses a generation that is claimed, live or has index files", async () => {
    const text = dumpText(200, 15);
    const file = storedGzip(new TextEncoder().encode(text), 4_000);
    const store = new MemoryStore();
    const params = { generation: "ol-a", url: "https://archive.org/x.gz" };
    await runImport(params, runner(), store, memorySource(file), SMALL);
    await assert.rejects(
      runImport(params, runner(), store, memorySource(file), SMALL, "instance-2"),
      /ol-a is live/,
    );
    // Without a claim the live check still refuses it.
    await store.delete([claimPath("ol-a")]);
    await assert.rejects(checkGenerationStep(store, "ol-a", "instance-2"), /ol-a is live/);
    // Another import cannot take a claimed name, even before any file exists.
    await checkGenerationStep(store, "ol-new", "instance-1");
    await checkGenerationStep(store, "ol-new", "instance-1");
    await assert.rejects(checkGenerationStep(store, "ol-new", "instance-2"), /claimed by another/);
    await store.put(claimPath("ol-bad"), new TextEncoder().encode("{"));
    await assert.rejects(checkGenerationStep(store, "ol-bad", "instance-1"), /claimed by another/);
    await store.put(indexPath("ol-b", 0), Uint8Array.of(1));
    // The owner's retry is refused as well: owning the claim is not a pass.
    await assert.rejects(checkGenerationStep(store, "ol-b", "import"), /already has index files/);
    await assert.rejects(
      runImport({ ...params, generation: "ol-b" }, runner(), store, memorySource(file), SMALL),
      /already has index files/,
    );
    await store.put(MANIFEST_KEY, new TextEncoder().encode("not json"));
    await checkGenerationStep(store, "ol-c", "instance-1");
  });

  it("refuses data after the gzip trailer", async () => {
    const one = storedGzip(new TextEncoder().encode(dumpText(50, 16)), 4_000);
    const two = new Uint8Array(one.length * 2);
    two.set(one);
    two.set(one, one.length);
    await assert.rejects(
      decodeStep(new MemoryStore(), memorySource(two), "g", 0),
      /after the gzip trailer/,
    );
    // The same when the trailer ends the fetched range exactly.
    const limits = { inputFetch: one.length - 10, maxOutput: 1 << 20, maxCarry: 1 << 20 };
    await assert.rejects(
      decodeStep(new MemoryStore(), memorySource(two), "g", 0, limits),
      /after the gzip trailer/,
    );
  });

  it("groups merges by run count and by bytes", () => {
    const run = (rows: number): number[] => {
      const offsets = new Array<number>(257).fill(rows);
      offsets[0] = 0;
      return offsets;
    };
    const shape = (groups: ReturnType<typeof mergeGroups>): number[][] =>
      groups.map((g) => [g.first, g.runs.length]);
    // Small runs: closed by the count.
    const small = Array.from({ length: MERGE_GROUP + 3 }, () => run(1));
    assert.deepEqual(shape(mergeGroups(small)), [
      [0, MERGE_GROUP],
      [MERGE_GROUP, 3],
    ]);
    // A budget of three rows: closed by the bytes, and an oversized run
    // gets a group of its own.
    const budget = 3 * 33;
    assert.deepEqual(shape(mergeGroups([run(1), run(2), run(1), run(5), run(1)], budget)), [
      [0, 2],
      [2, 1],
      [3, 1],
      [4, 1],
    ]);
    assert.deepEqual(mergeGroups([]), []);
    assert.throws(() => mergeGroups([[1]]), /malformed/);
  });

  it("refuses merges of missing or wrong-length runs", async () => {
    const store = new MemoryStore();
    const offsets = new Array<number>(257).fill(1);
    offsets[0] = 0;
    await assert.rejects(mergeStep(store, "g", 0, 0, [offsets]), /missing or the wrong length/);
    await store.put(scratchPath("g", "run", 0), new Uint8Array(66));
    await assert.rejects(mergeStep(store, "g", 0, 0, [offsets]), /missing or the wrong length/);
    await assert.rejects(mergeStep(store, "g", 0, 0, [[1]]), /malformed/);
    await assert.rejects(partitionStep(store, "g", 0, [[1]]), /malformed/);
    await assert.rejects(partitionStep(store, "g", 0, [offsets]), /missing or short/);
  });

  it("publishes only a full set of shard sizes, and cleans up in pages", async () => {
    const store = new MemoryStore();
    await assert.rejects(publishStep(store, "g", [[1, 2]]), RangeError);
    for (let i = 0; i < 5; i++) await store.put(`import/g/run/${i}`, Uint8Array.of(i));
    await store.put("import/h/run/0", Uint8Array.of(1));
    let calls = 0;
    while (!(await cleanupStep(store, "g"))) calls++;
    assert.equal(calls, 1, "short pages are listed on into one batch");
    assert.deepEqual([...store.objects.keys()], ["import/h/run/0"]);
    // A full batch per step, however short the pages, as stepsNeeded counts.
    for (let i = 0; i < 2 * CLEANUP_BATCH + 1; i++)
      await store.put(`import/g/run/${i.toString().padStart(5, "0")}`, Uint8Array.of(1));
    calls = 0;
    while (!(await cleanupStep(store, "g"))) calls++;
    assert.equal(calls, 3);
  });

  it("writes look-alike links in bounded runs and leaves large groups alone", async () => {
    const store = new MemoryStore();
    const id = (n: number): Uint8Array => new Uint8Array(16).fill(n);
    const entries: NameEntry[] = [];
    // Three pairs of look-alikes, then one key shared by six works.
    for (const [key, ids] of [
      ["a", [1, 2]],
      ["b", [3, 4]],
      ["c", [5, 6]],
      ["d", [7, 8, 9, 10, 11, 12]],
    ] as const)
      for (const n of ids) entries.push({ key, name: "", kind: 2, cid: id(n) });
    const run = buildNameRun(entries);
    await store.put(nameScratchPath("g", "works", "run", 0), run);
    const merged = await nameMergeStep(store, "g", "works", 0, 0, [run.length]);
    assert.equal(await namePlanStep(store, "g", "works", [merged], 1), 1);
    const sizes = await lookalikeStep(store, "g", 0, 40, undefined, 4);
    assert.equal(sizes.length, 2, "six links in runs of at most four");
    const links = sizes.flatMap((_, i) =>
      decodeNameRun(store.objects.get(nameScratchPath("g", "records", "run", 40 + i))!),
    );
    assert.equal(links.length, 6);
    assert.ok(links.every((e) => e.kind === 7 && e.cid[0]! <= 6));
    assert.deepEqual(await lookalikeStep(store, "g", 0, 50, undefined, 4), sizes, "retry");
  });
});
