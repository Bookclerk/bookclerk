/** Build a separately pinned optional retrieval channel. See README.md for inputs. */
import { createReadStream, readFileSync, openSync, writeSync, closeSync } from "node:fs";
import { createHash } from "node:crypto";
import { linesOf } from "./lines.ts";
import { groupVectors } from "../search-build.ts";
import { rowBytes, writeCenters, writeSearchRow } from "../search-files.ts";
import { plotDocument, plotReach } from "./plot-pack.ts";
import { quantize } from "../vector-files.ts";

const [source, prefix, activity, out] = process.argv.slice(2);
if (!source || !prefix || !activity || !out)
  throw Error("Usage: build-plots.ts <search.jsonl> <vectors prefix> <counts.tsv> <output.bin>");
const dims = 384;
const ids = readFileSync(prefix + ".ids", "utf8")
  .trimEnd()
  .split("\n");
const works = ids.length;
const bytes = new Int8Array(works * dims);
{
  const raw = readFileSync(prefix + ".f16");
  if (raw.length !== works * dims * 2) throw Error("Unexpected vector file size");
  // Node 22 has no Float16Array. Decode the finite binary16 values once.
  const half = Float32Array.from({ length: 65536 }, (_, code) => {
    const exponent = (code >> 10) & 31;
    const fraction = code & 1023;
    if (exponent === 31) return NaN;
    return (
      (code < 32768 ? 1 : -1) *
      (exponent ? (1 + fraction / 1024) * 2 ** (exponent - 15) : fraction * 2 ** -24)
    );
  });
  const values: number[] = [];
  for (let i = 0; i < works; i++) {
    for (let j = 0; j < dims; j++) values[j] = half[raw.readUInt16LE(2 * (i * dims + j))]!;
    bytes.set(quantize(values).vector, i * dims);
  }
}
console.log("Grouping", works, "synopses");
const { centers, order } = groupVectors({ bytes, dims }, { sample: 0 });
const first = writeCenters(centers);
const rows = new Uint8Array(rowBytes(dims) * works);
const place = new Uint32Array(works);
order.forEach((row, i) => (place[row] = i));
const signal = new Map<string, number>();
let column = -1;
for await (const line of linesOf(createReadStream(activity))) {
  const fields = line.split("\t");
  if (column < 0) {
    column = fields.indexOf("catalogHex");
    if (column < 5 || fields.slice(1, 5).join(" ") !== "want reading read ratings")
      throw Error("Expected aggregate header");
    continue;
  }
  const key = fields[column]!;
  if (!/^[a-f0-9]{32}$/.test(key)) throw Error("Bad aggregate key");
  const value = plotReach(fields.slice(1, 5).map(Number));
  if (value) signal.set(key, value);
}
const reach = new Uint8Array(works);
let n = 0;
for await (const line of linesOf(createReadStream(source))) {
  const doc = plotDocument(line);
  if (!doc) continue;
  if (doc.id !== ids[n] || (n > 0 && doc.id <= ids[n - 1]!))
    throw Error("Wrong vector ID or order at " + n);
  const i = place[n]!;
  reach[i] = signal.get(doc.id) ?? 0;
  const offset = i * rowBytes(dims);
  writeSearchRow(
    {
      id: Buffer.from(doc.id, "hex"),
      title: doc.title,
      authors: doc.authors,
      vector: bytes.subarray(n * dims, (n + 1) * dims),
      recommended: reach[i]!,
    },
    rows.subarray(offset, offset + rowBytes(dims)),
  );
  n++;
}
if (n !== works) throw Error("Trailing vectors");
const popular = Uint32Array.from({ length: works }, (_, i) => i)
  .sort((a, b) => reach[b]! - reach[a]!)
  .slice(0, 4096);
if (!reach[popular.at(-1)!]) throw Error("Missing activity");
const head = new Uint8Array(popular.length * rowBytes(dims));
popular.forEach((at, i) =>
  head.set(rows.subarray(at * rowBytes(dims), (at + 1) * rowBytes(dims)), i * rowBytes(dims)),
);
const digest = createHash("sha256");
const fd = openSync(out, "wx");
for (const piece of [first, head, rows]) {
  digest.update(piece);
  for (let off = 0; off < piece.length;) off += writeSync(fd, piece, off);
}
closeSync(fd);
console.log({
  works,
  clusters: centers.centerUnits.length,
  head: popular.length,
  digest: digest.digest("hex"),
});
