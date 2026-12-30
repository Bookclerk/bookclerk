// Packs LibriVox's catalog into record files and writes their manifest
// (docs/adr/global-catalog.md#librivox-import).
//
// Usage: node scripts/pack-librivox.ts <pages folder> <out folder> <generation> [catalog folder] [catalog generation] [Wikidata filter folder]
//
// The pages are fetch-librivox.ts's. Given a catalog, either a folder laid
// out like the bucket or an http URL that serves the bucket's keys (which
// needs no generation: pass an empty one), recordings are tied to works through the identifier index
// (LibriVox and Project Gutenberg numbers), and to works that only share
// their authors and title as look-alikes. Given filter-wikidata.ts's output
// folder as well, its books' Gutenberg numbers add to those ties and its
// people's LibriVox numbers tie authors and readers to Open Library's.
//
// Files go under <out folder>/librivox/<generation>/ and the manifest to
// <out folder>/librivox/manifest.json. Copy librivox/ to the bucket,
// generation files first and the manifest last.

import {
  createReadStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { gunzipSync } from "node:zlib";

import type { Identifier } from "../identifiers.ts";
import { formatId, openLibraryEditionId, openLibraryPersonId, openLibraryWorkId } from "../ids.ts";
import { COMPLETE_FILE, parseLibrivoxPage, type LibrivoxBook } from "../librivox-feed.ts";
import {
  LIBRIVOX_MANIFEST_KEY,
  librivoxEntries,
  librivoxFilePath,
  parseLibrivoxManifest,
  workTitleKey,
  type LibrivoxJoins,
  type WorkEvidence,
} from "../librivox-records.ts";
import { RECORD_KINDS, recordKey } from "../records.ts";
import type { WikidataEntity } from "../wikidata-dump.ts";
import { FACTS_GENERATION_PATTERN } from "../wikidata-facts.ts";
import { openCatalog } from "./catalog-source.ts";
import {
  editionSummaries,
  identifierText,
  idsByIdentifier,
  Packing,
  type IdentifierText,
} from "./pack-support.ts";

const [pagesFolder, outFolder, generation, catalog, catalogGeneration, wikidata] =
  process.argv.slice(2);
if (pagesFolder === undefined || outFolder === undefined || generation === undefined)
  throw new Error(
    "usage: pack-librivox.ts <pages> <out> <generation> [catalog] [catalog generation] [Wikidata filter folder]",
  );
if (!FACTS_GENERATION_PATTERN.test(generation))
  throw new Error("generation must be 1 to 40 lowercase letters, digits and dashes");
// The Worker caches files by path for a year, so a changed pack needs new paths.
if (existsSync(join(outFolder, dirname(librivoxFilePath(generation, 0)))))
  throw new Error(
    "the output folder already holds this generation; use a new one, or delete it if it was never uploaded",
  );
if (!existsSync(join(pagesFolder, COMPLETE_FILE)))
  throw new Error(
    "the pages folder does not hold a whole catalog; run fetch-librivox.ts to its end",
  );
// Opened first: a mistake in it should not cost the reading of the pages.
const source = await openCatalog(catalog, catalogGeneration);

// A book can move between pages while they are fetched, so it may be seen twice.
const books = new Map<string, LibrivoxBook>();
let skipped = 0;
for (const name of readdirSync(pagesFolder)
  .filter((n) => n.endsWith(".json.gz"))
  .sort()) {
  const page = parseLibrivoxPage(
    gunzipSync(readFileSync(join(pagesFolder, name))).toString("utf8"),
  );
  if (page === undefined) throw new Error(`${name} is not a page of books`);
  for (const book of page.books) books.set(book.id, book);
  skipped += page.skipped;
}

/**
 * The entities of one of filter-wikidata.ts's files.
 *
 * @param name - The file's name.
 * @yields Each entity; none without a filter folder.
 */
async function* entities(name: string): AsyncGenerator<WikidataEntity> {
  if (wikidata === undefined) return;
  const input = createReadStream(join(wikidata, name));
  for await (const line of createInterface({ input, crlfDelay: Infinity }))
    if (line.trim() !== "") yield JSON.parse(line) as WikidataEntity;
}

/**
 * The number in an Open Library id, for picking the oldest of several.
 *
 * @param olid - Such as `OL26320A`.
 * @returns Its number.
 */
function olidNumber(olid: string): number {
  return Number(/\d+/.exec(olid)?.[0] ?? "0");
}

/** Open Library authors of each LibriVox person, by `role:number`, oldest id first. */
const people = new Map<string, string[]>();
/** Open Library ids and titles of Wikidata's works, by qid. */
const linkedWorks = new Map<string, { olids: string[]; title: string }>();
for await (const entity of entities("linked.jsonl")) {
  const olids = entity.identifiers
    .filter((id) => id.scheme === "olid")
    .map((id) => id.value)
    .sort((a, b) => olidNumber(a) - olidNumber(b));
  const works = olids.filter((id) => id.endsWith("W"));
  if (works.length > 0) linkedWorks.set(entity.qid, { olids: works, title: entity.label ?? "" });
  const authors = olids.filter((id) => id.endsWith("A"));
  if (authors.length === 0) continue;
  for (const [scheme, id] of entity.external ?? []) {
    if (scheme === "librivoxAuthor") people.set(`author:${id}`, authors);
    else if (scheme === "librivoxReader") people.set(`reader:${id}`, authors);
  }
}

/** Gutenberg numbers some recording was read from. */
const texts = new Set([...books.values()].flatMap((b) => b.gutenberg ?? []));
/** Works each number leads to. */
const evidence = new Map<IdentifierText, WorkEvidence[]>();
/** Editions whose work must be read before they lead to one, by the number that names them. */
const viaEdition = new Map<string, Set<IdentifierText>>();

/**
 * Notes that a number leads to a work.
 *
 * @param id - The number.
 * @param work - The work's id bytes.
 * @param title - The title of what carries the number.
 */
function addEvidence(id: IdentifierText, work: Uint8Array, title: string): void {
  const list = evidence.get(id);
  if (list === undefined) evidence.set(id, [{ work, title }]);
  else list.push({ work, title });
}

/**
 * Notes that a number names an edition.
 *
 * @param id - The number.
 * @param edition - The edition's id bytes.
 */
function addEdition(id: IdentifierText, edition: Uint8Array): void {
  const key = recordKey(edition);
  const ids = viaEdition.get(key);
  if (ids === undefined) viaEdition.set(key, new Set([id]));
  else ids.add(id);
}

for await (const entity of entities("books.jsonl"))
  for (const [scheme, value] of entity.external ?? []) {
    if (scheme !== "gutenberg" || !texts.has(value)) continue;
    const id = identifierText({ scheme, value });
    for (const { scheme: kind, value: olid } of entity.identifiers) {
      if (kind !== "olid") continue;
      if (olid.endsWith("W"))
        addEvidence(id, (await openLibraryWorkId(olid)).bytes, entity.label ?? "");
      else if (olid.endsWith("M")) addEdition(id, (await openLibraryEditionId(olid)).bytes);
    }
    // Either title may agree: a translation has one of its own, while many
    // editions are labelled like "Anne of Green Gables (1908)".
    const parent = linkedWorks.get(entity.editionOf ?? "");
    for (const olid of parent?.olids ?? []) {
      const { bytes } = await openLibraryWorkId(olid);
      addEvidence(id, bytes, entity.label ?? "");
      addEvidence(id, bytes, parent?.title ?? "");
    }
  }

/** Every catalog id of an author, by the one their recordings name. */
const aliases = new Map<string, string>();
/** Titles wanted of each author, by the id their recordings name. */
const wantedTitles = new Map<string, Set<string>>();
for (const book of books.values()) {
  const title = workTitleKey(book.title);
  if (title === undefined) continue;
  for (const author of book.authors) {
    const olids = people.get(`author:${author.id}`);
    const [first] = olids ?? [];
    if (olids === undefined || first === undefined) continue;
    const named = formatId(await openLibraryPersonId(first));
    for (const olid of olids) aliases.set(formatId(await openLibraryPersonId(olid)), named);
    const titles = wantedTitles.get(named);
    if (titles === undefined) wantedTitles.set(named, new Set([title]));
    else titles.add(title);
  }
}

/** Works found under an author and title, by `author id, tab, title key`. */
const titled = new Map<string, Uint8Array[]>();

/**
 * Keeps a work when one of its authors has a recording under its title.
 *
 * @param cid - The work's id.
 * @param json - Its record.
 */
function noteWork(cid: Uint8Array, json: string): void {
  // Most works have none of the authors: tell before parsing.
  const ids = json.match(/P[0-9A-HJKMNP-TV-Z]{26}/g);
  if (ids === null || !ids.some((id) => aliases.has(id))) return;
  const { title, authors } = JSON.parse(json) as { title: string; authors: string[] };
  const key = workTitleKey(title);
  if (key === undefined) return;
  for (const author of new Set(authors.map((a) => aliases.get(a)))) {
    if (author === undefined || wantedTitles.get(author)?.has(key) !== true) continue;
    const slot = `${author}\t${key}`;
    const list = titled.get(slot);
    if (list === undefined) titled.set(slot, [cid]);
    else list.push(cid);
  }
}

if (source !== undefined) {
  const wanted: Identifier[] = [
    ...[...books.keys()].map((value): Identifier => ({ scheme: "librivox", value })),
    ...[...texts].map((value): Identifier => ({ scheme: "gutenberg", value })),
  ];
  // Every edition counts: one left out could be the one that shows a number
  // leads to a second work.
  const named = await idsByIdentifier(source, wanted, Infinity);
  for (const [id, cids] of named) for (const cid of cids) addEdition(id, cid);
  const editions = await editionSummaries(source, new Set(viaEdition.keys()), noteWork);
  for (const [key, { title, work }] of editions)
    if (work !== undefined)
      for (const id of viaEdition.get(key) ?? []) addEvidence(id, work, title);
}

const joins: LibrivoxJoins = {
  evidence: (scheme, value) => evidence.get(`${scheme}:${value}`) ?? [],
  personOf: (role, id) => people.get(`${role}:${id}`)?.[0],
  worksTitled: (author, title) => titled.get(`${author}\t${title}`) ?? [],
};

mkdirSync(outFolder, { recursive: true });
const runFolder = mkdtempSync(join(outFolder, "librivox-runs-"));
const set = new Packing(runFolder, "librivox");
const counts = { linked: 0, lookAlike: 0, chapters: 0, authorTied: 0 };
for (const book of books.values()) {
  const entries = await librivoxEntries(book, joins);
  const has = (kind: number): boolean => entries.some((e) => e.kind === kind);
  if (has(RECORD_KINDS.librivoxEditionOf)) counts.linked++;
  if (has(RECORD_KINDS.librivoxMaybeOf)) counts.lookAlike++;
  if (has(RECORD_KINDS.librivoxChapters)) counts.chapters++;
  if (book.authors.some((a) => people.has(`author:${a.id}`))) counts.authorTied++;
  set.add(entries);
}
const records = await set.write(outFolder, (n) => librivoxFilePath(generation, n), true);
rmSync(runFolder, { recursive: true });
const manifest = { version: 1, generation, records };
if (parseLibrivoxManifest(manifest) === undefined)
  throw new Error("the manifest written would not be read back");
mkdirSync(join(outFolder, dirname(LIBRIVOX_MANIFEST_KEY)), { recursive: true });
writeFileSync(join(outFolder, LIBRIVOX_MANIFEST_KEY), JSON.stringify(manifest, null, 2) + "\n");
console.log(JSON.stringify({ books: books.size, skipped, ...counts, files: records.length }));
