// Packs filter-wikidata.ts's output into Wikidata facts files and writes
// their manifest (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/pack-wikidata.ts <books.jsonl> <linked.jsonl> <out folder> <generation> [plots.jsonl]
//
// Each book is filed under its ISBNs and Open Library edition and work
// ids, with the labels of its authors, series, genres and awards from
// linked.jsonl and, when fetch-plots.ts found one, its article's plot; each linked person with an Open Library author id is
// filed under it. A second set holds Wikidata's rows of the catalog's
// records, keyed by catalog id (wikidata-facts.ts recordEntries), under
// <out folder>/wikidata/<generation>/records/. Entries are sorted in runs of RUN_ENTITIES entities,
// spilled to <out folder>/runs/, then merged into files under
// <out folder>/wikidata/<generation>/; the manifest goes to
// <out folder>/wikidata/manifest.json. Copy wikidata/ to the bucket,
// generation files first and the manifest last.

import { createReadStream, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { open } from "node:fs/promises";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

import { RECORD_LAYOUT, streamNameFiles, type NameFile } from "../name-files.ts";
import { buildNameRun, mergeNameStreams, type NameEntry, type RunPieces } from "../name-runs.ts";
import { capLinks } from "../records.ts";
import type { WikidataEntity } from "../wikidata-dump.ts";
import {
  FACTS_GENERATION_PATTERN,
  FACTS_MANIFEST_KEY,
  factEntries,
  factFilePath,
  factRecordPath,
  recordEntries,
} from "../wikidata-facts.ts";
import { parsePlotFact, type PlotFact } from "../wikipedia-plot.ts";

/** Entities sorted together before a run is spilled to disk. */
const RUN_ENTITIES = 200_000;

/** Bytes read from a spilled run at a time while merging. */
const PIECE = 1024 * 1024;

const [books, linkedPath, outFolder, generation, plotsPath] = process.argv.slice(2);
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

// Plots by sitelink title; a line that does not hold a valid plot is skipped.
const plots = new Map<string, PlotFact>();
if (plotsPath !== undefined && existsSync(plotsPath))
  for await (const line of createInterface({
    input: createReadStream(plotsPath),
    crlfDelay: Infinity,
  })) {
    if (line.trim() === "") continue;
    const { title, plot } = JSON.parse(line) as { title?: unknown; plot?: unknown };
    const fact = parsePlotFact(plot);
    if (typeof title === "string" && fact !== undefined) plots.set(title, fact);
  }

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
  for (const e of await recordEntries(entity, role, linked, plots)) byId.pending.push(e);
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
  `${count} entities, ${plots.size} plots, ${files.length} facts files, ${records.length} record files`,
);
