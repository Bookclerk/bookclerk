/** Offline builder. Upload only the immutable file whose digest it prints. */
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { writeFile } from "node:fs/promises";
import { createGunzip } from "node:zlib";
import { linesOf } from "./lines.ts";
import { packCovers } from "./cover-pack.ts";

const [source, destination] = process.argv.slice(2);
if (!source || !destination)
  throw new Error("Usage: node scripts/build-covers.ts <works.txt.gz> <output.bin>");
const input = createReadStream(source);
const gunzip = createGunzip({ chunkSize: 256 * 1024 });
input.on("error", (error) => gunzip.destroy(error));
const { bytes, count, largest } = await packCovers(linesOf(input.pipe(gunzip)));
const digest = createHash("sha256").update(bytes).digest("hex");
await writeFile(destination, bytes, { flag: "wx" });
console.log({ count, largest, size: bytes.length, path: "covers/v1/" + digest + ".bin" });
