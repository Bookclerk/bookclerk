/** Measure a private B2 build or publish only new immutable shards and their map. */
import { setTimeout as delay } from "node:timers/promises";
import { b2Bucket, bucketConfig, isPassing, type CatalogBucket } from "../bucket.ts";
import { createHash } from "node:crypto";
import { restoreJoin } from "./title-scratch.ts";
import { titlePlan, buildTitles } from "./title-pack.ts";

const mode = process.argv[2];
if (mode !== "plan" && mode !== "build") throw new Error("choose plan or build");
const storage = b2Bucket(
  bucketConfig({
    B2_BUCKET: "bookclerk-catalog",
    B2_KEY_ID: process.env["B2_KEY_ID"] ?? "",
    B2_APPLICATION_KEY: process.env["B2_APPLICATION_KEY"] ?? "",
  }),
);
/** Allow longer cooldowns offline than in interactive Worker requests.
 * Writes use immutable keys and retry only the same bytes.
 */
async function run<T>(operation: keyof CatalogBucket, call: () => Promise<T>) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await call();
    } catch (error) {
      const status =
        error instanceof Error && "status" in error && typeof error.status === "number"
          ? error.status
          : error instanceof Error
            ? Number(/failed: HTTP ([1-5][0-9]{2})$/.exec(error.message)?.[1]) || undefined
            : undefined;
      const pause = isPassing(error) ? [5000, 20000][attempt] : undefined;
      console.error({ operation, attempt, status, retry: pause !== undefined });
      if (pause === undefined) throw error;
      await delay(pause);
    }
  }
}
const bucket: CatalogBucket = {
  get: (key, range) => run("get", () => storage.get(key, range)),
  put: (key, value) => run("put", () => storage.put(key, value)),
  list: (prefix, cursor) => run("list", () => storage.list(prefix, cursor)),
  delete: async (keys) => {
    for (let i = 0; i < keys.length; i += 64) {
      const batch = keys.slice(i, i + 64);
      await run("delete", () => storage.delete(batch));
    }
  },
};
try {
  const { root, files, recordBytes, indexBytes } = await titlePlan(bucket);
  const published = !!(await bucket.get(root + "/shards.bin"));
  const scope = "titles/scratch/v2/" + createHash("sha256").update(root).digest("hex") + "/";
  const checkpoint =
    !published && mode === "plan" ? await bucket.get(scope + "joined.bin") : undefined;
  const partitions = checkpoint ? restoreJoin(scope, checkpoint)?.size : undefined;
  console.log(
    JSON.stringify({
      root,
      files,
      recordBytes,
      indexBytes,
      published,
      partitions: mode === "plan" ? (partitions ?? 0) : undefined,
    }),
  );
  if (mode === "build") {
    const result = await buildTitles(bucket, undefined, root);
    console.log(JSON.stringify({ ...result, peakKiB: process.resourceUsage().maxRSS }));
  }
} catch (error) {
  // Keep data, object paths, SDK messages and credentials out of public logs.
  const location =
    error instanceof Error
      ? error.stack
          ?.split("\n")
          .slice(1)
          .flatMap(
            (line) =>
              line.match(/(?:cloud-titles|title-pack|title-scratch|bucket|client)\.ts:\d+/g) ?? [],
          )
      : [];
  console.error({ location });
  throw new Error("Unable to read or publish the title snapshot. No live root was selected.");
}
