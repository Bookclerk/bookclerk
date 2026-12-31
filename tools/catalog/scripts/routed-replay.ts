/** Replay the public book benchmark against a staged local routing selection. */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { routedSearch } from "../routed-search.ts";
import { parseSearchManifest, rowBytes } from "../search-files.ts";
import { routedFolder } from "./routed-folder.ts";
import { verifyGeneration } from "./routed-pack.ts";

const [out, pin, reference, ...rest] = process.argv.slice(2);
if (!out || !pin || !reference || rest.length)
  throw new Error("usage: routed-replay.ts <bucket-folder> <pin> <queries-folder>");
const bucket = routedFolder(out);
const { manifest, bytes } = await verifyGeneration(bucket, pin);
const { dims, revision } = manifest;
const saved = parseSearchManifest(
  JSON.parse(readFileSync(join(reference, "search/manifest.json"), "utf8")),
);
if (!saved || saved.revision !== revision || saved.dims !== dims || manifest.model !== saved.model)
  throw new Error("incompatible reference model");
const samples = JSON.parse(readFileSync(join(import.meta.dirname, "book-replay.json"), "utf8")) as [
  string,
  string[],
][];
const queries = JSON.parse(readFileSync(join(reference, "queries.json"), "utf8")) as string[];
const raw = readFileSync(join(reference, "queries.f32"));
if (raw.length !== queries.length * dims * 4) throw new Error("query width or count mismatch");
const vectors = new Float32Array(raw.buffer, raw.byteOffset, raw.length / 4);

/** Nearest-rank quantiles over successful public requests. */
function latency(values: number[]) {
  const sorted = [...values].sort((a, b) => a - b);
  return [50, 95, 99].map(
    (p) => Math.round(sorted[Math.ceil((p * values.length) / 100) - 1]! * 100) / 100,
  );
}

const rows = manifest.layers.reduce(
  (n, layer) => n + layer.rows.reduce((m, b) => m + b.bytes / rowBytes(dims), 0),
  0,
);
console.log(JSON.stringify({ pin, rows, bytes, revision, dims }));
for (const meaning of [false, true]) {
  const timings: number[] = [],
    cpu: number[] = [],
    reads: number[] = [],
    transferred: number[] = [],
    replies: number[] = [];
  let same = 0,
    retained = 0;
  for (const [i, [text, expected]] of samples.entries()) {
    const slot = queries.indexOf(text);
    if (slot < 0) throw new Error("missing public reference query");
    const vector = meaning
      ? { vector: vectors.slice(slot * dims, (slot + 1) * dims), revision }
      : undefined;
    let ranges = 0,
      size = 0;
    const before = process.cpuUsage();
    const start = performance.now();
    const found = await routedSearch(
      text,
      10,
      Promise.resolve(vector),
      pin,
      async (key, offset, length) => {
        ranges++;
        size += length;
        const data = await bucket.get(key, { offset, length });
        if (!data) throw new Error("missing staged range");
        return data;
      },
    );
    if (found.meaning !== meaning) throw new Error("incompatible search model");
    timings.push(performance.now() - start);
    const spent = process.cpuUsage(before);
    cpu.push((spent.user + spent.system) / 1000);
    replies.push(Buffer.byteLength(JSON.stringify(found)));
    reads.push(ranges);
    transferred.push(size);
    const ids = found.books.map((book) => book.id);
    const rank = ids.indexOf(expected[0]!) + 1;
    if (rank === 1) same++;
    if (rank > 0) retained++;
    console.log(JSON.stringify({ i, meaning, ids, ranges, size, rank }));
  }
  console.log(
    JSON.stringify({
      meaning,
      same,
      retained,
      n: samples.length,
      ms: latency(timings),
      processMs: latency(cpu),
      responseBytes: latency(replies),
      ranges: latency(reads),
      bytes: latency(transferred),
    }),
  );
}
