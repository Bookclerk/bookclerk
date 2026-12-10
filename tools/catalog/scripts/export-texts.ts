// Writes the text each catalog work is embedded from, one JSON line per
// work in id order, for an embedding job outside Cloudflare
// (docs/adr/global-catalog.md#vectors).
//
// Usage: node scripts/export-texts.ts <folder of record files> <out.jsonl>
//
// The folder holds a generation's record files (records/<generation>/,
// copied out of the bucket). Person names are held in memory: about a
// gigabyte for the full Open Library authors dump.

import { createWriteStream, openSync, readdirSync, readSync, closeSync, statSync } from "node:fs";
import { join } from "node:path";

import { parquetMetadataAsync, parquetReadObjects, type AsyncBuffer } from "hyparquet";

import { formatId } from "../ids.ts";
import { keyBytes, RECORD_KINDS, type PersonData, type WorkData } from "../records.ts";
import { personName, workText } from "../work-texts.ts";

const [folder, out] = process.argv.slice(2);
if (folder === undefined || out === undefined)
  throw new Error("usage: export-texts.ts <record folder> <out.jsonl>");

/**
 * A local file read by ranges.
 *
 * @param path - The file.
 * @returns The file as hyparquet reads it.
 */
function localFile(path: string): AsyncBuffer {
  const byteLength = statSync(path).size;
  return {
    byteLength,
    slice(start: number, end: number = byteLength): ArrayBuffer {
      const buffer = new Uint8Array(end - start);
      const fd = openSync(path, "r");
      try {
        readSync(fd, buffer, 0, buffer.length, start);
      } finally {
        closeSync(fd);
      }
      return buffer.buffer;
    },
  };
}

/**
 * Every record entry of every file, in file (so id) order.
 *
 * @yields Each row's key, record JSON and kind.
 */
async function* entries(): AsyncGenerator<{ key: string; name: string; kind: number }> {
  const paths = readdirSync(folder as string)
    .filter((name) => name.endsWith(".parquet"))
    .sort()
    .map((name) => join(folder as string, name));
  for (const path of paths) {
    const file = localFile(path);
    const metadata = await parquetMetadataAsync(file);
    for (const row of await parquetReadObjects({ file, metadata, utf8: false })) {
      const { key, name, kind } = row;
      if (typeof key === "string" && typeof name === "string" && typeof kind === "number")
        yield { key, name, kind };
    }
  }
}

const names = new Map<string, string>();
for await (const e of entries()) {
  if (e.kind !== RECORD_KINDS.person) continue;
  const name = personName(JSON.parse(e.name) as PersonData);
  if (name !== undefined) names.set(formatId({ kind: "person", bytes: keyBytes(e.key) }), name);
}
const sink = createWriteStream(out);
let works = 0;
for await (const e of entries()) {
  if (e.kind !== RECORD_KINDS.work) continue;
  const text = workText(JSON.parse(e.name) as WorkData, names);
  if (text === undefined) continue;
  if (!sink.write(JSON.stringify({ id: e.key, text }) + "\n"))
    await new Promise((resolve) => sink.once("drain", resolve));
  works++;
}
sink.end();
console.log(`${works} work texts, ${names.size} person names`);
