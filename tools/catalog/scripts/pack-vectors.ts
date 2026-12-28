// Packs an embedding job's output into vector files and prints the
// model's entry for the vector manifest (docs/adr/global-catalog.md#vectors).
//
// Usage: node scripts/pack-vectors.ts <model> <dims> <vectors.jsonl> <out folder> <generation> <revision>
//
// The input has one {"id", "vector"} line per work in id order, as
// export-texts.ts wrote the texts. Files go under
// <out folder>/vectors/<generation>/<model>/, ready to copy to the bucket;
// the printed entry goes under "models" in vectors/manifest.json. The
// revision is the one a library's plugin reports for the model's pack; the
// text format is this checkout's, so pack with the version that exported.

import { createReadStream, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

import type { NameFile } from "../name-files.ts";
import {
  GENERATION_PATTERN,
  MAX_DIMS,
  MIN_DIMS,
  MODEL_PATTERN,
  REVISION_PATTERN,
  vectorFilePath,
} from "../vector-files.ts";
import { parseVectorLine, VectorPacker } from "../vector-pack.ts";
import { EMBED_TEXT_FORMAT } from "../work-texts.ts";

const [model, dimsText, input, outFolder, generation, revision] = process.argv.slice(2);
if (
  model === undefined ||
  dimsText === undefined ||
  input === undefined ||
  outFolder === undefined ||
  generation === undefined ||
  revision === undefined
)
  throw new Error(
    "usage: pack-vectors.ts <model> <dims> <vectors.jsonl> <out> <generation> <revision>",
  );
const dims = Number(dimsText);
if (!MODEL_PATTERN.test(model)) throw new Error(`bad model name ${model}`);
if (!GENERATION_PATTERN.test(generation))
  throw new Error("generation must be 1 to 40 lowercase letters, digits and dashes");
if (!REVISION_PATTERN.test(revision)) throw new Error("revision must be 32 lowercase hex digits");
if (!Number.isInteger(dims) || dims < MIN_DIMS || dims > MAX_DIMS)
  throw new Error(`dims must be ${MIN_DIMS} to ${MAX_DIMS}`);

const packer = new VectorPacker(dims);
const files: NameFile[] = [];

/**
 * Writes one finished file.
 *
 * @param file - Its first key and bytes.
 */
function save(file: { first: string; bytes: Uint8Array }): void {
  const path = vectorFilePath(generation as string, model as string, files.length);
  const target = join(outFolder as string, path);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, file.bytes);
  files.push({ path, first: file.first, size: file.bytes.length });
}

let line = 0;
for await (const text of createInterface({ input: createReadStream(input) })) {
  line++;
  if (text.trim() === "") continue;
  const parsed = parseVectorLine(text, dims);
  if (!parsed.ok) throw new Error(`line ${line}: ${parsed.reason}`);
  const file = packer.add(parsed.key, parsed.values);
  if (file !== undefined) save(file);
}
const last = packer.flush();
if (last !== undefined) save(last);
console.log(
  JSON.stringify({ [model]: { dims, text_format: EMBED_TEXT_FORMAT, revision, files } }, null, 2),
);
