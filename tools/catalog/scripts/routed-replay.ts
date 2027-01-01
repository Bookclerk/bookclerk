/** Replay the public book benchmark against a staged local routing selection. */
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { bookQuery } from "../book-query.ts";
import { routedSearch } from "../routed-search.ts";
import { parseSearchManifest, rowBytes } from "../search-files.ts";
import { routingKey } from "../search-routing.ts";
import { routedFolder } from "./routed-folder.ts";
import { verifyGeneration } from "./routed-pack.ts";

const [out, pin, reference, destination, ...rest] = process.argv.slice(2);
if (!out || !pin || !reference || rest.length)
  throw new Error(
    "usage: routed-replay.ts <bucket-folder> <pin> <queries-folder> [new-reference.json]",
  );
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
const comparison: [string, string[]][] = [];
const labels = new Map<string, "selection" | "lexical" | "centers" | "rows">();
for (const layer of manifest.layers) {
  for (const item of layer.rows) labels.set(routingKey(item.id), "rows");
  for (const item of layer.terms) labels.set(routingKey(item.id), "lexical");
  if (layer.router)
    for (const item of [layer.router.root, layer.router.leaves])
      labels.set(routingKey(item.id), "centers");
}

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
  const phases = {
    selection: [] as number[],
    lexical: [] as number[],
    centers: [] as number[],
    rows: [] as number[],
    other: [] as number[],
  };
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
    const time = { selection: 0, lexical: 0, centers: 0, rows: 0 };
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
        // The local adapter does its file I/O synchronously. Exclude the subsequent
        // microtask wait so simultaneous reads never charge the same time twice.
        const opened = performance.now();
        const pending = bucket.get(key, { offset, length });
        time[labels.get(key) ?? "selection"] += performance.now() - opened;
        const data = await pending;
        if (!data) throw new Error("missing staged range");
        return data;
      },
    );
    if (found.meaning !== meaning) throw new Error("incompatible search model");
    const elapsed = performance.now() - start;
    timings.push(elapsed);
    for (const label of ["selection", "lexical", "centers", "rows"] as const)
      phases[label].push(time[label]);
    phases.other.push(elapsed - Object.values(time).reduce((total, ms) => total + ms, 0));
    const spent = process.cpuUsage(before);
    cpu.push((spent.user + spent.system) / 1000);
    replies.push(Buffer.byteLength(JSON.stringify(found)));
    reads.push(ranges);
    transferred.push(size);
    const ids = found.books.map((book) => book.id);
    // The live planner resolves numeric titles lexically even when a model is available.
    if (meaning === Boolean(bookQuery(text).meaning)) comparison[i] = [text, ids];
    const rank = ids.indexOf(expected[0]!) + 1;
    if (rank === 1) same++;
    if (rank > 0) retained++;
    console.log(JSON.stringify({ i, meaning, ids, ranges, size, rank, elapsed, readMs: time }));
  }
  console.log(
    JSON.stringify({
      meaning,
      same,
      retained,
      n: samples.length,
      ms: latency(timings),
      processMs: latency(cpu),
      phaseMs: Object.fromEntries(
        Object.entries(phases).map(([label, results]) => [label, latency(results)]),
      ),
      responseBytes: latency(replies),
      ranges: latency(reads),
      bytes: latency(transferred),
    }),
  );
}

if (destination) {
  if (
    !samples.length ||
    samples.some(([text], i) => comparison[i]?.[0] !== text || !comparison[i]?.[1].length)
  )
    throw new Error("incomplete book replay");
  writeFileSync(destination, JSON.stringify({ pin, release: comparison }, null, 2) + "\n", {
    flag: "wx",
    mode: 0o600,
  });
}
