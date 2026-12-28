// Filters a Wikidata JSON dump to the entities the catalog keeps
// (docs/adr/global-catalog.md#wikidata-import), for measuring the filter
// and inspecting its output before the import runs in a Container.
//
// Usage: node scripts/filter-wikidata.ts <latest-all.json.gz or https URL> <out folder>
//
// Two passes over the dump: the first writes books.jsonl (items with an
// ISBN, an Open Library edition or work id or a Project Gutenberg number)
// and collects the people and series they link to; the second writes
// linked.jsonl with those and with everyone LibriVox numbers. Each line is one
// entity as parseEntityLine yields it. The linked ids are held in memory.
// Given an https URL, each pass streams the dump from it, so nothing of
// the dump is stored (the Wikidata import job, scripts/wikidata-job.ts).

import { createReadStream, createWriteStream, mkdirSync, type WriteStream } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";
import type { ReadableStream as NodeWebStream } from "node:stream/web";
import { createGunzip } from "node:zlib";

import {
  entityIdHint,
  linkedIds,
  mayBeLibrivoxPerson,
  parseBookLine,
  parseEntityLine,
} from "../wikidata-dump.ts";

const [dump, outFolder] = process.argv.slice(2);
if (dump === undefined || outFolder === undefined)
  throw new Error("usage: filter-wikidata.ts <dump.json.gz> <out folder>");
mkdirSync(outFolder, { recursive: true });

/**
 * The dump's compressed bytes: a local file, or a streamed download.
 *
 * @returns The stream.
 * @throws Error when the download is refused.
 */
async function source(): Promise<Readable> {
  const from = dump as string;
  if (!from.startsWith("https://")) return createReadStream(from);
  const response = await fetch(from, {
    headers: { "user-agent": "bookclerk-catalog-import (https://bookclerk.app)" },
  });
  if (!response.ok || response.body === null)
    throw new Error(`dump download failed: HTTP ${response.status}`);
  return Readable.fromWeb(response.body as unknown as NodeWebStream<Uint8Array>);
}

/**
 * The dump's lines, decompressed.
 *
 * @returns An async iterator over lines.
 */
async function lines(): Promise<AsyncIterable<string>> {
  return createInterface({ input: (await source()).pipe(createGunzip()), crlfDelay: Infinity });
}

/**
 * Writes one line, waiting while the stream's buffer is full.
 *
 * @param sink - The output.
 * @param line - The line, newline included.
 */
async function write(sink: WriteStream, line: string): Promise<void> {
  if (!sink.write(line)) await new Promise((resolve) => sink.once("drain", resolve));
}

const linked = new Set<string>();
const books = createWriteStream(join(outFolder, "books.jsonl"));
let read = 0;
let kept = 0;
let started = Date.now();
for await (const line of await lines()) {
  read++;
  const book = parseBookLine(line);
  if (book === undefined) continue;
  kept++;
  await write(books, `${JSON.stringify(book)}\n`);
  for (const id of linkedIds(book)) linked.add(id);
}
books.end();
console.log(
  JSON.stringify({
    pass: 1,
    lines: read,
    books: kept,
    linked: linked.size,
    ms: Date.now() - started,
  }),
);

const out = createWriteStream(join(outFolder, "linked.jsonl"));
read = 0;
kept = 0;
started = Date.now();
for await (const line of await lines()) {
  read++;
  const hint = entityIdHint(line);
  const librivox = mayBeLibrivoxPerson(line);
  if (hint !== undefined && !linked.has(hint) && !librivox) continue;
  const parsed = parseEntityLine(line);
  if (!parsed.ok || !(librivox || linked.has(parsed.entity.qid))) continue;
  kept++;
  await write(out, `${JSON.stringify(parsed.entity)}\n`);
}
out.end();
console.log(JSON.stringify({ pass: 2, lines: read, linked: kept, ms: Date.now() - started }));
