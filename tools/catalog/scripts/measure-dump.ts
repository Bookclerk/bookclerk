// Measures the Open Library import on a dump sample: decode and parse
// speed, identifiers per edition, and the identifier index's Parquet size
// and lookup cost. The figures in docs/adr/global-catalog.md come from this
// script.
//
// Usage: npm run measure -- <ol_dump_editions_*.txt.gz> [max MB of input]

import { openSync, readSync, closeSync } from "node:fs";

import { indexKey, SCHEMES } from "../identifiers.ts";
import { gzipHeader, inflateRange, startCheckpoint } from "../inflate.ts";
import { parseDumpLine } from "../ol-dump.ts";
import {
  INDEX_ROW_GROUP,
  lookupIndex,
  readIndexFooter,
  writeIndexFile,
  type IndexRow,
} from "../parquet-index.ts";

const [path, maxMbText = "40"] = process.argv.slice(2);
if (path === undefined) throw new Error("usage: measure-dump.ts <dump.txt.gz> [max MB]");
// Read only the sample's prefix: a full dump is larger than readFileSync allows.
const gz = readPrefix(path, Number(maxMbText) * 1_000_000);

/**
 * Reads at most `limit` bytes from the start of a file.
 *
 * @param file - The file to read.
 * @param limit - The most bytes to read.
 * @returns The bytes read, fewer than `limit` when the file is shorter.
 */
function readPrefix(file: string, limit: number): Uint8Array {
  const buffer = new Uint8Array(limit);
  const fd = openSync(file, "r");
  try {
    let filled = 0;
    while (filled < limit) {
      const read = readSync(fd, buffer, filled, limit - filled, filled);
      if (read === 0) break;
      filled += read;
    }
    return buffer.subarray(0, filled);
  } finally {
    closeSync(fd);
  }
}

// Decode in 4 MiB ranges, as an import step would.
const decodeStart = performance.now();
const start = gzipHeader(gz);
if (start === undefined) throw new Error("not a gzip file");
let checkpoint = startCheckpoint(start * 8);
const chunks: Uint8Array[] = [];
for (;;) {
  const from = Math.floor(checkpoint.bit / 8);
  if (checkpoint.done || from >= gz.length) break;
  const step = inflateRange(gz.subarray(from, from + (4 << 20)), checkpoint, 16 << 20);
  if (step.checkpoint.bit === checkpoint.bit) break; // the sample ends mid-block
  chunks.push(step.output);
  checkpoint = step.checkpoint;
}
const text = new TextDecoder().decode(Buffer.concat(chunks));
const decodeMs = performance.now() - decodeStart;

// Parse and build index rows.
const parseStart = performance.now();
const rows: IndexRow[] = [];
let editions = 0;
const lines = text.split("\n");
lines.pop(); // possibly cut
const pending: Promise<IndexRow>[] = [];
for (const line of lines) {
  const result = parseDumpLine(line);
  if (!result.ok || result.record.type !== "edition") continue;
  editions++;
  const cid = crypto.getRandomValues(new Uint8Array(16));
  for (const id of result.record.identifiers)
    pending.push(indexKey(id).then((key) => ({ key, scheme: SCHEMES[id.scheme], cid })));
}
const parseMs = performance.now() - parseStart;
const hashStart = performance.now();
for (const row of await Promise.all(pending)) rows.push(row);
const hashMs = performance.now() - hashStart;

// Write the index and look one key up.
const writeStart = performance.now();
const file = writeIndexFile(rows);
const writeMs = performance.now() - writeStart;
let read = 0;
const buffer = {
  byteLength: file.byteLength,
  slice(s: number, e?: number): ArrayBuffer {
    read += (e ?? file.byteLength) - s;
    return file.slice(s, e);
  },
};
const metadata = await readIndexFooter(buffer);
read = 0;
const probe = rows[Math.floor(rows.length / 2)];
if (probe === undefined) throw new Error("no rows");
const found = await lookupIndex(buffer, metadata, probe.key);

const mb = (n: number): string => (n / 1e6).toFixed(1);
console.log(
  `decoded ${mb(text.length)} MB in ${decodeMs.toFixed(0)} ms (${mb(text.length / (decodeMs / 1000))} MB/s)`,
);
console.log(
  `parsed ${editions} editions in ${parseMs.toFixed(0)} ms; ${(rows.length / editions).toFixed(2)} identifiers each`,
);
console.log(`hashed ${rows.length} identifiers in ${hashMs.toFixed(0)} ms`);
console.log(
  `index: ${rows.length} rows, ${(file.byteLength / rows.length).toFixed(1)} B/row, row groups of ${INDEX_ROW_GROUP}, written in ${writeMs.toFixed(0)} ms`,
);
console.log(`lookup: ${found.length} hit(s), ${read} bytes read after the footer`);
