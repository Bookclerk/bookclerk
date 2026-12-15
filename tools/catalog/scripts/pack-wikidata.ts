// Packs filter-wikidata.ts's output into Wikidata facts files and writes
// their manifest (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/pack-wikidata.ts <books.jsonl> <linked.jsonl> <out folder> <generation> [plots.jsonl]
//
// Each book is filed under its ISBNs and Open Library edition and work
// ids, with the labels of its authors, series, genres and awards from
// linked.jsonl and, when fetch-plots.ts found one, its article's plot; each linked person with an Open Library author id is
// filed under it. Entries are sorted in runs of RUN_ENTITIES entities,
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
import type { WikidataEntity } from "../wikidata-dump.ts";
import {
  FACTS_GENERATION_PATTERN,
  FACTS_MANIFEST_KEY,
  factEntries,
  factFilePath,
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
const runs: string[] = [];
let pending: NameEntry[] = [];
let count = 0;

/** Sorts the pending entries and spills them as one run. */
function spill(): void {
  if (pending.length === 0) return;
  const path = join(runFolder, `${String(runs.length).padStart(5, "0")}.run`);
  writeFileSync(path, buildNameRun(pending));
  runs.push(path);
  pending = [];
}

/**
 * Adds one entity's entries, spilling a run every RUN_ENTITIES entities.
 *
 * @param entries - The entity's entries.
 */
function add(entries: readonly NameEntry[]): void {
  for (const e of entries) pending.push(e);
  if (++count % RUN_ENTITIES === 0) spill();
}

for await (const book of entities(books)) add(await factEntries(book, "book", linked, plots));
for (const entity of linked.values()) add(await factEntries(entity, "person", linked));
spill();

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

const files: NameFile[] = [];
for await (const file of streamNameFiles(
  mergeNameStreams(runs.map(pieces)),
  undefined,
  undefined,
  RECORD_LAYOUT,
)) {
  const path = factFilePath(generation, files.length);
  const target = join(outFolder, path);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, file.bytes);
  files.push({ path, first: file.first, size: file.bytes.length });
}
rmSync(runFolder, { recursive: true });
mkdirSync(join(outFolder, dirname(FACTS_MANIFEST_KEY)), { recursive: true });
writeFileSync(
  join(outFolder, FACTS_MANIFEST_KEY),
  JSON.stringify({ version: 1, generation, files }, null, 2) + "\n",
);
console.log(`${count} entities, ${plots.size} plots, ${files.length} files`);
