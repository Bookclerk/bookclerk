/** Measure a private B2 build or publish only new immutable shards and their map. */
import { b2Bucket, bucketConfig } from "../bucket.ts";
import { titlePlan, buildTitles } from "./title-pack.ts";

const mode = process.argv[2];
if (mode !== "plan" && mode !== "build") throw new Error("choose plan or build");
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
  console.log(JSON.stringify({ root, files, recordBytes, indexBytes, published }));
  if (mode === "build") {
    const result = await buildTitles(bucket, undefined, root);
    console.log(JSON.stringify({ ...result, peakKiB: process.resourceUsage().maxRSS }));
  }
} catch {
  throw new Error("Unable to read or publish the title snapshot. No live root was selected.");
}
