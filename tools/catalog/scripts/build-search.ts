// Builds the files a search over the catalog reads
// (docs/adr/global-catalog.md#search).
//
// Usage: node --max-old-space-size=16000 scripts/build-search.ts \
//          <search.jsonl> <vectors.jsonl> <model> <revision> <out folder> <generation>
//
// search.jsonl is what `export-texts.ts --search` wrote, vectors.jsonl the
// embedding job's output (the input of pack-vectors.ts), both in id order.
// A work is searchable when both have it. The four files and the manifest
// go under <out folder>/search/, ready to copy to the bucket: the files
// first, the manifest last, since it puts them live.

import {
  closeSync,
  createReadStream,
  mkdirSync,
  openSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

import {
  parseSearchLine,
  WordIndex,
  wordText,
  writeSearchSet,
  type SearchWork,
} from "../search-build.ts";
import {
  parseSearchManifest,
  SEARCH_MANIFEST_KEY,
  searchFilePath,
  type SearchFile,
} from "../search-files.ts";
import { searchTerms } from "../search-terms.ts";
import { quantize } from "../vector-files.ts";
import { parseVectorLine } from "../vector-pack.ts";

const [worksIn, vectorsIn, model, revision, out, generation] = process.argv.slice(2);
if (
  worksIn === undefined ||
  vectorsIn === undefined ||
  model === undefined ||
  revision === undefined ||
  out === undefined ||
  generation === undefined
)
  throw new Error(
    "usage: build-search.ts <search.jsonl> <vectors.jsonl> <model> <revision> <out> <generation>",
  );

/**
 * A file's lines.
 *
 * @param path - The file.
 * @yields Each line that is not empty.
 */
async function* lines(path: string): AsyncGenerator<string> {
  for await (const line of createInterface({ input: createReadStream(path) }))
    if (line.trim() !== "") yield line;
}

/** A line of the vector file with nothing but its id, read before the rest is parsed. */
const LINE_ID = /"id":\s*"([0-9a-f]{32})"/;

const words = new WordIndex();
const works: Pick<SearchWork, "key" | "title" | "authors">[] = [];
const vectors: Int8Array[] = [];
let dims = 0;
const vectorLines = lines(vectorsIn);
let vector = await vectorLines.next();
let last = "";
for await (const line of lines(worksIn)) {
  const work = parseSearchLine(line);
  if (work.key <= last) throw new Error(`work ${work.key} is out of order`);
  last = work.key;
  let id: string | undefined;
  while (vector.done !== true) {
    id = LINE_ID.exec(vector.value)?.[1];
    if (id === undefined) throw new Error("a vector line has no id");
    if (id >= work.key) break;
    vector = await vectorLines.next();
  }
  if (vector.done === true) break;
  if (id !== work.key) continue;
  if (dims === 0) dims = (JSON.parse(vector.value) as { vector: unknown[] }).vector.length;
  const parsed = parseVectorLine(vector.value, dims);
  if (!parsed.ok) throw new Error(`vector ${work.key}: ${parsed.reason}`);
  vectors.push(quantize(parsed.values).vector);
  words.add({ terms: searchTerms(wordText(work)) });
  works.push({ key: work.key, title: work.title, authors: work.authors });
}
if (works.length === 0) throw new Error("no work has both a line and a vector");
console.log(`${works.length} works read`);

const bytes = new Int8Array(works.length * dims);
vectors.forEach((v, i) => bytes.set(v, i * dims));
vectors.length = 0;
const open = new Map<SearchFile, number>();
const pieces = writeSearchSet({
  works,
  vectors: { bytes, dims },
  words,
  generation,
  model,
  revision,
});
let piece = pieces.next();
for (; piece.done !== true; piece = pieces.next()) {
  const { file, bytes: part } = piece.value;
  let to = open.get(file);
  if (to === undefined) {
    const path = join(out, searchFilePath(generation, file));
    mkdirSync(dirname(path), { recursive: true });
    to = openSync(path, "w");
    open.set(file, to);
  }
  for (let at = 0; at < part.length;) at += writeSync(to, part, at);
}
for (const file of open.values()) closeSync(file);
const manifest = piece.value;
if (parseSearchManifest(manifest) === undefined)
  throw new Error("the Worker would refuse this set");
writeFileSync(join(out, SEARCH_MANIFEST_KEY), JSON.stringify(manifest));
console.log(JSON.stringify(manifest, null, 2));
