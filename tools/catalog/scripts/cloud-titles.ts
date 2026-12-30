/** Measure a private B2 build or publish only new immutable shards and their map. */
import { statfsSync, mkdtempSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { b2Bucket, bucketConfig } from "../bucket.ts";
import { titlePlan, buildTitles } from "./title-pack.ts";

const mode = process.argv[2];
if (mode !== "plan" && mode !== "build") throw new Error("choose plan or build");
const scratch = mkdtempSync(join(tmpdir(), "catalog-titles-"));
const { bavail, bsize } = statfsSync(scratch);
const disk = bavail * bsize;
const bucket = b2Bucket(
  bucketConfig({
    B2_BUCKET: "bookclerk-catalog",
    B2_KEY_ID: process.env["B2_KEY_ID"] ?? "",
    B2_APPLICATION_KEY: process.env["B2_APPLICATION_KEY"] ?? "",
  }),
);
try {
  const { root, files, recordBytes, indexBytes } = await titlePlan(bucket);
  const published = !!(await bucket.get(root + "/shards.bin"));
  console.log(JSON.stringify({ root, files, recordBytes, indexBytes, disk, published }));
  if (mode === "build") {
    if (!published && disk < recordBytes + 2 * 1024 ** 3)
      throw new RangeError("insufficient space");
    console.log(JSON.stringify(await buildTitles(bucket, scratch, root)));
  }
} catch (error) {
  if (error instanceof RangeError && error.message === "insufficient space")
    throw new Error("Use a runner with more scratch space for the join");
  throw new Error("Unable to read or publish the title snapshot. No live root was selected.");
}
