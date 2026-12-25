// Packs filter-wikidata.ts's output into Wikidata facts files and writes
// their manifest (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/pack-wikidata.ts <books.jsonl> <linked.jsonl> <out folder> <generation> [plots.jsonl] [catalog folder] [catalog generation] [bios.jsonl]
//
// Each book is filed under its ISBNs and Open Library edition and work
// ids, with the labels of its authors, series, genres and awards from
// linked.jsonl and, when fetch-plots.ts found one, its article's plot; each linked person with an Open Library author id is
// filed under it. A second set holds Wikidata's rows of the catalog's
// records, keyed by catalog id (wikidata-facts.ts recordEntries), under
// <out folder>/wikidata/<generation>/records/. Given a catalog folder laid
// out like the bucket (index/<catalog generation>/, records/<catalog
// generation>/), a book's ISBNs are joined to the catalog's editions
// through the identifier index, and each edition's facts are carried to
// its work, read from the edition's record. bios.jsonl is fetch-plots.ts's
// output in its `bios` mode: a person's bio is filed with their record. Entries are sorted in runs of RUN_ENTITIES entities,
// spilled to <out folder>/runs/, then merged into files under
// <out folder>/wikidata/<generation>/; the manifest goes to
// <out folder>/wikidata/manifest.json. Copy wikidata/ to the bucket,
// generation files first and the manifest last.

import {
  createReadStream,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { open } from "node:fs/promises";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

import { parquetReadObjects, type AsyncBuffer } from "hyparquet";

import { indexKey, SCHEMES } from "../identifiers.ts";
import { openLibraryEditionId, parseId } from "../ids.ts";
import { RECORD_LAYOUT, streamNameFiles, type NameFile } from "../name-files.ts";
import { buildNameRun, mergeNameStreams, type NameEntry, type RunPieces } from "../name-runs.ts";
import { capLinks, RECORD_KINDS, recordKey } from "../records.ts";
import type { WikidataEntity } from "../wikidata-dump.ts";
import {
  FACTS_GENERATION_PATTERN,
  FACTS_MANIFEST_KEY,
  factEntries,
  factFilePath,
  factRecordPath,
  recordEntries,
  type CatalogJoins,
} from "../wikidata-facts.ts";
import { parseBioFact, parsePlotFact, type PlotFact } from "../wikipedia-plot.ts";

/** Entities sorted together before a run is spilled to disk. */
const RUN_ENTITIES = 200_000;

/** Most catalog editions one ISBN is joined to. */
const MAX_ISBN_EDITIONS = 8;

/** Bytes read from a spilled run at a time while merging. */
const PIECE = 1024 * 1024;

const [books, linkedPath, outFolder, generation, plotsPath, catalog, catalogGeneration, biosPath] =
  process.argv.slice(2);
if (
  books === undefined ||
  linkedPath === undefined ||
  outFolder === undefined ||
  generation === undefined
)
  throw new Error(
    "usage: pack-wikidata.ts <books.jsonl> <linked.jsonl> <out> <generation> [plots.jsonl]",
  );
if (!FACTS_GENERATION_PATTERN.test(generation))
  throw new Error("generation must be 1 to 40 lowercase letters, digits and dashes");

/**
 * The entities of a JSON Lines file written by filter-wikidata.ts.
 *
 * @param path - The file.
 * @yields Each entity.
 */
async function* entities(path: string): AsyncGenerator<WikidataEntity> {
  for await (const line of createInterface({ input: createReadStream(path), crlfDelay: Infinity }))
    if (line.trim() !== "") yield JSON.parse(line) as WikidataEntity;
}

const linked = new Map<string, WikidataEntity>();
for await (const entity of entities(linkedPath)) linked.set(entity.qid, entity);

/**
 * The facts of a fetch-plots.ts output file, by sitelink title; a line
 * that does not hold a valid fact is skipped.
 *
 * @param path - The file, when given and present.
 * @param parse - Validates one fact.
 * @returns The facts.
 */
async function factsOf(
  path: string | undefined,
  parse: (value: unknown) => PlotFact | undefined,
): Promise<Map<string, PlotFact>> {
  const found = new Map<string, PlotFact>();
  if (path === undefined || path === "" || !existsSync(path)) return found;
  for await (const line of createInterface({
    input: createReadStream(path),
    crlfDelay: Infinity,
  })) {
    if (line.trim() === "") continue;
    const { title, plot } = JSON.parse(line) as { title?: unknown; plot?: unknown };
    const fact = parse(plot);
    if (typeof title === "string" && fact !== undefined) found.set(title, fact);
  }
  return found;
}

const plots = await factsOf(plotsPath, parsePlotFact);
const bios = await factsOf(biosPath, parseBioFact);

/**
 * A local file read whole, as hyparquet reads it.
 *
 * @param path - The file.
 * @returns The file.
 */
function wholeFile(path: string): AsyncBuffer {
  const bytes = readFileSync(path);
  const buffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  return { byteLength: buffer.byteLength, slice: (start, end) => buffer.slice(start, end) };
}

/**
 * The Parquet files of a folder, in name order.
 *
 * @param folder - The folder.
 * @returns Their paths.
 */
function parquetFiles(folder: string): string[] {
  return readdirSync(folder)
    .filter((name) => name.endsWith(".parquet"))
    .sort()
    .map((name) => join(folder, name));
}

/**
 * Reads what the pack joins from a catalog generation on disk: the
 * editions each of the books' ISBNs belongs to, from the identifier
 * index, and the work of each edition the books reach, from its record.
 *
 * @param folder - A folder laid out like the bucket.
 * @param of - The catalog generation.
 * @returns The lookups recordEntries takes.
 */
async function catalogJoins(folder: string, of: string): Promise<CatalogJoins> {
  // Index keys of the books' ISBNs, in hex, to the ISBN.
  const wanted = new Map<string, string>();
  const reach = new Set<string>();
  for await (const book of entities(books as string))
    for (const id of book.identifiers) {
      if (id.scheme === "isbn") wanted.set(recordKey(await indexKey(id)), id.value);
      else if (id.scheme === "olid" && id.value.endsWith("M"))
        reach.add(recordKey((await openLibraryEditionId(id.value)).bytes));
    }
  const editions = new Map<string, Uint8Array[]>();
  for (const path of parquetFiles(join(folder, "index", of))) {
    const file = wholeFile(path);
    for (const row of await parquetReadObjects({ file, utf8: false })) {
      const { key, scheme, cid } = row;
      if (scheme !== SCHEMES.isbn || !(key instanceof Uint8Array) || !(cid instanceof Uint8Array))
        continue;
      const isbn = wanted.get(recordKey(key));
      if (isbn === undefined || cid.length !== 16) continue;
      const list = editions.get(isbn);
      // An ISBN on a great many editions says nothing about any one of them.
      if (list === undefined) editions.set(isbn, [cid]);
      else if (list.length < MAX_ISBN_EDITIONS) list.push(cid);
      reach.add(recordKey(cid));
    }
  }
  const works = new Map<string, Uint8Array>();
  for (const path of parquetFiles(join(folder, "records", of))) {
    const file = wholeFile(path);
    for (const row of await parquetReadObjects({ file, utf8: false })) {
      const { key, name, kind } = row;
      if (kind !== RECORD_KINDS.edition || typeof key !== "string" || !reach.has(key)) continue;
      if (typeof name !== "string") continue;
      const named = (JSON.parse(name) as { work?: unknown }).work;
      const work = typeof named === "string" ? parseId(named) : undefined;
      if (work?.kind === "work") works.set(key, work.bytes);
    }
  }
  console.log(
    `${wanted.size} ISBNs, ${editions.size} in the catalog, ${reach.size} editions, ${works.size} with a work`,
  );
  return { editionsOf: (isbn) => editions.get(isbn) ?? [], workOf: (key) => works.get(key) };
}

if (catalog !== undefined && catalogGeneration === undefined)
  throw new Error("a catalog folder needs its generation");
const joins =
  catalog === undefined || catalogGeneration === undefined
    ? {}
    : await catalogJoins(catalog, catalogGeneration);

const runFolder = join(outFolder, "runs");
mkdirSync(runFolder, { recursive: true });

/** One sorted set being packed: its pending entries and spilled runs. */
interface Packing {
  /** Name of the set in run file names. */
  readonly name: string;
  /** Paths of the runs spilled so far. */
  readonly runs: string[];
  /** Entries not yet spilled. */
  pending: NameEntry[];
}

/** The facts keyed by identifier. */
const byIdentifier: Packing = { name: "facts", runs: [], pending: [] };
/** Wikidata's rows of the catalog's records, keyed by catalog id. */
const byId: Packing = { name: "records", runs: [], pending: [] };
let count = 0;

/**
 * Sorts a set's pending entries and spills them as one run.
 *
 * @param set - The set.
 */
function spill(set: Packing): void {
  if (set.pending.length === 0) return;
  const path = join(runFolder, `${set.name}-${String(set.runs.length).padStart(5, "0")}.run`);
  writeFileSync(path, buildNameRun(set.pending));
  set.runs.push(path);
  set.pending = [];
}

/**
 * Adds one entity's entries to both sets, spilling a run of each every
 * RUN_ENTITIES entities.
 *
 * @param entity - The entity.
 * @param role - Whether it is filed as a book or as a person.
 */
async function add(entity: WikidataEntity, role: "book" | "person"): Promise<void> {
  for (const e of await factEntries(entity, role, linked, plots)) byIdentifier.pending.push(e);
  for (const e of await recordEntries(entity, role, linked, plots, joins, bios))
    byId.pending.push(e);
  if (++count % RUN_ENTITIES === 0) {
    spill(byIdentifier);
    spill(byId);
  }
}

for await (const book of entities(books)) await add(book, "book");
for (const entity of linked.values()) await add(entity, "person");
spill(byIdentifier);
spill(byId);

/**
 * A spilled run, read in pieces.
 *
 * @param path - The run's file.
 * @returns Its pieces.
 */
function pieces(path: string): RunPieces {
  let handle: Awaited<ReturnType<typeof open>> | undefined;
  return async () => {
    handle ??= await open(path);
    const buffer = new Uint8Array(PIECE);
    const { bytesRead } = await handle.read(buffer, 0, PIECE);
    if (bytesRead > 0) return buffer.subarray(0, bytesRead);
    await handle.close();
    return undefined;
  };
}

/**
 * Merges a set's runs into its files.
 *
 * @param set - The set.
 * @param pathOf - Path of the set's n-th file.
 * @param cap - Whether a key's links are capped (the record files).
 * @returns The files written, in key order.
 */
async function writeFiles(
  set: Packing,
  pathOf: (generation: string, index: number) => string,
  cap: boolean,
): Promise<NameFile[]> {
  const files: NameFile[] = [];
  const merged = mergeNameStreams(set.runs.map(pieces));
  for await (const file of streamNameFiles(
    cap ? capLinks(merged) : merged,
    undefined,
    undefined,
    RECORD_LAYOUT,
  )) {
    const path = pathOf(generation as string, files.length);
    const target = join(outFolder as string, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, file.bytes);
    files.push({ path, first: file.first, size: file.bytes.length });
  }
  return files;
}

const files = await writeFiles(byIdentifier, factFilePath, false);
const records = await writeFiles(byId, factRecordPath, true);
rmSync(runFolder, { recursive: true });
mkdirSync(join(outFolder, dirname(FACTS_MANIFEST_KEY)), { recursive: true });
writeFileSync(
  join(outFolder, FACTS_MANIFEST_KEY),
  JSON.stringify({ version: 1, generation, files, records }, null, 2) + "\n",
);
console.log(
  `${count} entities, ${plots.size} plots, ${bios.size} bios, ${files.length} facts files, ${records.length} record files`,
);
