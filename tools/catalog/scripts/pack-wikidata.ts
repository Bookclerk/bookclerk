// Packs filter-wikidata.ts's output into Wikidata facts files and writes
// their manifest (docs/adr/global-catalog.md#wikidata-import).
//
// Usage: node scripts/pack-wikidata.ts <books.jsonl> <linked.jsonl> <out folder> <generation> [plots.jsonl] [catalog] [catalog generation] [bios.jsonl]
//
// Each book is filed under its ISBNs and Open Library edition and work
// ids, with the labels of its authors, series, genres and awards from
// linked.jsonl and, when fetch-plots.ts found one, its article's plot; each linked person with an Open Library author id is
// filed under it. A second set holds Wikidata's rows of the catalog's
// records, keyed by catalog id (wikidata-facts.ts recordEntries), under
// <out folder>/wikidata/<generation>/records/. Given a catalog, either a
// folder laid out like the bucket (index/<catalog generation>/,
// records/<catalog generation>/) or an http URL that serves the bucket's
// keys, whose live generation is read, a book's ISBNs are joined to the catalog's editions
// through the identifier index, and each edition's facts are carried to
// its work, read from the edition's record; works that are translations of
// one another are linked (translations.ts). bios.jsonl is fetch-plots.ts's
// output in its `bios` mode: a person's bio is filed with their record. Entries are sorted in runs of RUN_ENTITIES entities,
// spilled to <out folder>/runs/, then merged into files under
// <out folder>/wikidata/<generation>/; the manifest goes to
// <out folder>/wikidata/manifest.json. Copy wikidata/ to the bucket,
// generation files first and the manifest last.

import { createReadStream, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

import type { Identifier } from "../identifiers.ts";
import { openLibraryEditionId } from "../ids.ts";
import { recordKey } from "../records.ts";
import type { WikidataEntity } from "../wikidata-dump.ts";
import {
  catalogIdsOf,
  FACTS_GENERATION_PATTERN,
  FACTS_MANIFEST_KEY,
  factEntries,
  factFilePath,
  factRecordPath,
  recordEntries,
  type CatalogJoins,
} from "../wikidata-facts.ts";
import { parseBioFact, parsePlotFact, type PlotFact } from "../wikipedia-plot.ts";
import {
  translationClaim,
  translationDoubt,
  translationEntries,
  Translations,
} from "../translations.ts";
import { folderSource, liveSource, type CatalogSource } from "./catalog-source.ts";
import { editionSummaries, idsByIdentifier, Packing, workEditions } from "./pack-support.ts";

/** Entities sorted together before a run is spilled to disk. */
const RUN_ENTITIES = 200_000;

/** Most catalog editions one ISBN's facts are filed under. */
const MAX_ISBN_EDITIONS = 8;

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
 * Reads what the pack joins from a catalog generation: the
 * editions each of the books' ISBNs belongs to, from the identifier
 * index, and the work of each edition the books reach, from its record.
 *
 * @param source - The catalog generation.
 * @returns The lookups recordEntries takes, whose ISBNs lead to at most
 *   MAX_ISBN_EDITIONS editions each, and the same with every edition: what
 *   items say of translations must reach each work it is about.
 * @throws Error when books have ISBNs and the catalog holds none of them:
 *   facts packed without the join would replace better ones.
 */
async function catalogJoins(
  source: CatalogSource,
): Promise<{ joins: CatalogJoins; complete: CatalogJoins }> {
  const isbns: Identifier[] = [];
  const reach = new Set<string>();
  for await (const book of entities(books as string))
    for (const id of book.identifiers) {
      if (id.scheme === "isbn") isbns.push(id);
      else if (id.scheme === "olid" && id.value.endsWith("M"))
        reach.add(recordKey((await openLibraryEditionId(id.value)).bytes));
    }
  const editions = await idsByIdentifier(source, isbns, Infinity);
  if (isbns.length > 0 && editions.size === 0)
    throw new Error(
      `catalog generation ${source.generation} holds none of the ${isbns.length} ISBNs`,
    );
  for (const list of editions.values()) for (const cid of list) reach.add(recordKey(cid));
  const found = await editionSummaries(source, reach);
  console.log(
    `${isbns.length} ISBNs, ${editions.size} in the catalog, ${reach.size} editions, ${found.size} read`,
  );
  const editionsOf = (isbn: string): readonly Uint8Array[] => editions.get(`isbn:${isbn}`) ?? [];
  const workOf = (key: string): Uint8Array | undefined => found.get(key)?.work;
  return {
    joins: { editionsOf: (isbn) => editionsOf(isbn).slice(0, MAX_ISBN_EDITIONS), workOf },
    complete: { editionsOf, workOf },
  };
}

/**
 * Opens the catalog named on the command line.
 *
 * @returns The generation, or undefined when none was named.
 * @throws Error when a folder comes without its generation, or a URL's
 *   catalog cannot be read.
 */
async function openCatalog(): Promise<CatalogSource | undefined> {
  if (catalog === undefined || catalog === "") return undefined;
  if (/^https?:\/\//.test(catalog)) return liveSource(catalog);
  if (catalogGeneration === undefined || catalogGeneration === "")
    throw new Error("a catalog folder needs its generation");
  return folderSource(catalog, catalogGeneration);
}

const source = await openCatalog();
const { joins, complete } =
  source === undefined ? { joins: {}, complete: {} } : await catalogJoins(source);

const runFolder = join(outFolder, "runs");
mkdirSync(runFolder, { recursive: true });

/** The facts keyed by identifier. */
const byIdentifier = new Packing(runFolder, "facts");
/** Wikidata's rows of the catalog's records, keyed by catalog id. */
const byId = new Packing(runFolder, "records");
let count = 0;
/** What the books say about which works are translations. */
const translations = new Translations();

/**
 * Adds one entity's entries to both sets, spilling a run of each every
 * RUN_ENTITIES entities.
 *
 * @param entity - The entity.
 * @param role - Whether it is filed as a book or as a person.
 */
async function add(entity: WikidataEntity, role: "book" | "person"): Promise<void> {
  byIdentifier.add(await factEntries(entity, role, linked, plots));
  byId.add(await recordEntries(entity, role, linked, plots, joins, bios));
  if (++count % RUN_ENTITIES === 0) {
    byIdentifier.spill();
    byId.spill();
  }
}

for await (const book of entities(books)) {
  await add(book, "book");
  const claim = translationClaim(book, linked);
  const doubt = claim === undefined ? translationDoubt(book, linked) : undefined;
  if (claim === undefined && doubt === undefined) continue;
  const { works, editions } = await catalogIdsOf(book, complete);
  const reached = [...editions.keys()].flatMap((key) => complete.workOf?.(key) ?? []);
  const about = [...works.values(), ...reached];
  if (claim !== undefined) translations.add(claim, about, editions.keys());
  if (doubt !== undefined) translations.doubt(doubt, about);
}
for (const entity of linked.values()) await add(entity, "person");
if (source !== undefined) {
  const claimed = translations.works();
  const wanted = new Set([...claimed, ...(await translations.originals())]);
  const { editions, recorded } = await workEditions(source, wanted, translations.stated);
  const links = await translations.links(
    (key) => editions.get(key)?.languages,
    (key) => recorded.has(key),
  );
  for (const link of links) byId.add(translationEntries(link));
  const audio = links.filter((l) => editions.get(recordKey(l.work))?.audio === true).length;
  const originals = new Set(links.map((l) => recordKey(l.original))).size;
  console.log(
    `${claimed.size} works claimed as translations, ${links.length} linked to ${originals} originals, ${audio} of them with an audiobook ISBN or ASIN`,
  );
}

const files = await byIdentifier.write(outFolder, (n) => factFilePath(generation, n), false);
const records = await byId.write(outFolder, (n) => factRecordPath(generation, n), true);
rmSync(runFolder, { recursive: true });
mkdirSync(join(outFolder, dirname(FACTS_MANIFEST_KEY)), { recursive: true });
writeFileSync(
  join(outFolder, FACTS_MANIFEST_KEY),
  JSON.stringify({ version: 1, generation, files, records }, null, 2) + "\n",
);
console.log(
  `${count} entities, ${plots.size} plots, ${bios.size} bios, ${files.length} facts files, ${records.length} record files`,
);
