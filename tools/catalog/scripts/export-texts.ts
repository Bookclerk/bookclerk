// Writes the text each catalog work is embedded from, one JSON line per
// work in id order, for an embedding job outside Cloudflare
// (docs/adr/global-catalog.md#vectors).
//
// Usage: node scripts/export-texts.ts <folder of record files> <out.jsonl> [more record folders…]
//
// The first folder holds a generation's record files
// (records/<generation>/); each further folder holds another source's
// record files keyed by catalog id (wikidata/<generation>/records/). The
// sources' entries are joined on the id and folded as the records route
// does (recordAnswers), and each work's text is built the way a library
// builds its own (work-texts.ts, recordText), so the vectors made from
// these lines sit in a library's vector space. Each line is
// {"id", "text"}; the text may hold CHUNK_MARK and KIND_MARK, which the
// embedding job splits at. Person names are held in memory: about a
// gigabyte for the full Open Library authors dump.

import { createWriteStream, openSync, readdirSync, readSync, closeSync, statSync } from "node:fs";
import { join } from "node:path";

import { parquetMetadataAsync, parquetReadObjects, type AsyncBuffer } from "hyparquet";

import { formatId } from "../ids.ts";
import { keyBytes, RECORD_KINDS, recordAnswers, type PersonData } from "../records.ts";
import { personName, recordText } from "../work-texts.ts";

const [folder, out, ...layers] = process.argv.slice(2);
if (folder === undefined || out === undefined)
  throw new Error("usage: export-texts.ts <record folder> <out.jsonl> [more record folders…]");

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

/** One record entry as the files hold it. */
interface Entry {
  /** The record's id, 32 hex digits. */
  key: string;
  /** The entry's JSON, or a link's mark. */
  name: string;
  /** The entry's kind code. */
  kind: number;
  /** The id column: the record's own id, or a link's target. */
  cid: Uint8Array;
}

/**
 * Every record entry of every file of a folder, in file (so id) order.
 *
 * @param from - The folder.
 * @yields Each row.
 */
async function* entries(from: string): AsyncGenerator<Entry> {
  const paths = readdirSync(from)
    .filter((name) => name.endsWith(".parquet"))
    .sort()
    .map((name) => join(from, name));
  for (const path of paths) {
    const file = localFile(path);
    const metadata = await parquetMetadataAsync(file);
    for (const row of await parquetReadObjects({ file, metadata, utf8: false })) {
      const { key, name, kind, cid } = row;
      if (
        typeof key === "string" &&
        typeof name === "string" &&
        typeof kind === "number" &&
        cid instanceof Uint8Array
      )
        yield { key, name, kind, cid };
    }
  }
}

/**
 * The entries of several folders, grouped by id: every folder's entries
 * under one id together, ids in order.
 *
 * @param folders - The folders, each in id order.
 * @yields Each id's entries.
 */
async function* joined(folders: readonly string[]): AsyncGenerator<Entry[]> {
  const streams = folders.map((from) => entries(from));
  const heads = await Promise.all(streams.map((stream) => stream.next()));
  for (;;) {
    let key: string | undefined;
    for (const head of heads)
      if (head.done !== true && (key === undefined || head.value.key < key)) key = head.value.key;
    if (key === undefined) return;
    const group: Entry[] = [];
    for (const [i, stream] of streams.entries()) {
      let head = heads[i];
      while (head !== undefined && head.done !== true && head.value.key === key) {
        group.push(head.value);
        head = await stream.next();
      }
      if (head !== undefined) heads[i] = head;
    }
    yield group;
  }
}

const names = new Map<string, string>();
for await (const e of entries(folder)) {
  if (e.kind !== RECORD_KINDS.person) continue;
  const name = personName(JSON.parse(e.name) as PersonData);
  if (name !== undefined) names.set(formatId({ kind: "person", bytes: keyBytes(e.key) }), name);
}
const sink = createWriteStream(out);
let works = 0;
let enriched = 0;
for await (const group of joined([folder, ...layers])) {
  for (const record of recordAnswers(group)) {
    const text = recordText(record, names);
    if (text === undefined) continue;
    const id = group[0]?.key ?? "";
    if (!sink.write(JSON.stringify({ id, text }) + "\n"))
      await new Promise((resolve) => sink.once("drain", resolve));
    works++;
    if (record.wikidata !== undefined) enriched++;
  }
}
sink.end();
console.log(`${works} work texts (${enriched} with Wikidata facts), ${names.size} person names`);
