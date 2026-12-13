// Filters a Wikidata JSON dump to the entities the catalog keeps
// (docs/adr/global-catalog.md#wikidata-import), for measuring the filter
// and inspecting its output before the import runs in a Container.
//
// Usage: node scripts/filter-wikidata.ts <latest-all.json.gz> <out folder>
//
// Two passes over the dump: the first writes books.jsonl (items with an
// ISBN or an Open Library edition or work id) and collects the people and
// series they link to; the second writes linked.jsonl with those. Each line is one
// entity as parseEntityLine yields it. The linked ids are held in memory.

import { createReadStream, createWriteStream, mkdirSync, type WriteStream } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { createGunzip } from "node:zlib";

import { entityIdHint, linkedIds, parseBookLine, parseEntityLine } from "../wikidata-dump.ts";

const [dump, outFolder] = process.argv.slice(2);
if (dump === undefined || outFolder === undefined)
  throw new Error("usage: filter-wikidata.ts <dump.json.gz> <out folder>");
mkdirSync(outFolder, { recursive: true });

/**
 * The dump's lines, decompressed.
 *
 * @returns An async iterator over lines.
 */
function lines(): AsyncIterable<string> {
  return createInterface({
    input: createReadStream(dump as string).pipe(createGunzip()),
    crlfDelay: Infinity,
  });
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
for await (const line of lines()) {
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
for await (const line of lines()) {
  read++;
  const hint = entityIdHint(line);
  if (hint !== undefined && !linked.has(hint)) continue;
  const parsed = parseEntityLine(line);
  if (!parsed.ok || !linked.has(parsed.entity.qid)) continue;
  kept++;
  await write(out, `${JSON.stringify(parsed.entity)}\n`);
}
out.end();
console.log(JSON.stringify({ pass: 2, lines: read, linked: kept, ms: Date.now() - started }));
