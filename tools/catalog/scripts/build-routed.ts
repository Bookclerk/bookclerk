/** Offline only. Build from a published snapshot, verify, or stage a complete immutable selection. */
import { closeSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { b2Bucket } from "../bucket.ts";
import { Dependencies, dependencyIndex } from "./routed-deps.ts";
import { deltaSource, snapshot } from "./routed-delta.ts";
import { joinedBooks } from "./search-source.ts";
import { publishedChanges } from "./title-pack.ts";
import { routedFolder, stagingConfig } from "./routed-folder.ts";
import { packRouted, stageRouted, verifyGeneration } from "./routed-pack.ts";
import { inputs, packedSource, workKey } from "./routed-source.ts";

/** Existing catalog credentials, looked up only for explicitly requested private B2 operations. */
function cloud() {
  return b2Bucket(stagingConfig(process.env));
}

/** Report aggregate progress without logging credentials, internal paths or query material. */
function progress(objects: number, total: number, bytes: number) {
  if (objects % 32 === 0 || objects === total)
    console.error(JSON.stringify({ objects, total, bytes, seconds: Math.round(process.uptime()) }));
}

/** Build one complete layer or one dependency-closed update. Nothing activates it. */
async function main() {
  const [mode, output, source, model, queue, old, pin, changed, ...rest] = process.argv.slice(2);
  if (!output || !source || rest.length) throw new Error("arguments");
  if (mode === "stage" && !model && output !== "--b2")
    return stageRouted(routedFolder(output), cloud(), source, progress);
  const bucket = output === "--b2" ? cloud() : routedFolder(output);
  if (mode === "verify" && !model) {
    const { bytes, manifest } = await verifyGeneration(bucket, source, progress);
    return { bytes, layers: manifest.layers.length, verified: source };
  }
  if (
    !model ||
    !queue ||
    !(
      (mode === "base" && !old) ||
      ((mode === "claims" || mode === "compact") && old && pin && !changed) ||
      (mode === "delta" && old && pin && changed)
    )
  )
    throw new Error("arguments");
  const before = snapshot(source),
    previous = old ? snapshot(old) : undefined;
  const vectors = packedSource(source, model);
  const index = pin ? await dependencyIndex(bucket, pin, vectors.seed) : undefined;
  if (index?.source !== previous) throw new Error("previous source mismatch");
  const check = () => {
    if (snapshot(source) !== before || (old && snapshot(old) !== previous))
      throw new Error("snapshot changed");
  };
  if (mode === "claims" && old && snapshot(old, true) !== snapshot(source, true))
    throw new Error("other sources changed");
  const changes =
    mode === "claims" && old
      ? await publishedChanges(old, source)
      : changed
        ? new Set(readFileSync(changed, "utf8").split(/\r?\n/).filter(Boolean))
        : undefined;
  const updates =
    changes && index ? await deltaSource(source, vectors.entry, changes, index) : undefined;
  if (updates && !updates.ids.length && (mode !== "claims" || !changes?.size)) {
    check();
    return { unchanged: true };
  }
  const deps = new Dependencies(bucket);
  const sink = openSync(queue, "wx", 0o600);
  let works: number | undefined, editions: number | undefined;
  let missing = 0;
  try {
    // Reuse the confirmed projection for metadata updates. Open fresh, private
    // files only. A caller must discard all outputs from a failed build.
    if (mode === "claims" && changes && updates && index) {
      editions = openSync(queue + ".edition.jsonl", "wx", 0o600);
      for (const id of [...changes].sort())
        if (id.startsWith("E"))
          writeFileSync(editions, JSON.stringify(await updates.edition(id)) + "\n");
      if (!updates.ids.length) {
        check();
        return {
          pin: await index.advance(before),
          source: before,
          count: 0,
          missing: 0,
          metadata: true,
        };
      }
      works = openSync(queue + ".work.jsonl", "wx", 0o600);
    }
    const orphan = (work: string, edition: string) =>
      deps.orphan(work, edition, updates ? undefined : index?.original);
    const records = updates
      ? updates.books(works !== undefined, orphan)
      : joinedBooks(source, bucket, undefined, orphan);
    /** Stream matched records once, then append tombstones for vanished owners.
     * @yields Each work and its confirmed public edition links.
     */
    async function* project() {
      const removed = new Set(updates?.ids);
      for await (const book of records) {
        if (works !== undefined) {
          removed.delete(book.work.id);
          writeFileSync(
            works,
            JSON.stringify({
              record: book.work,
              editions: book.editions,
              people: Object.fromEntries(book.names),
            }) + "\n",
          );
        }
        yield book;
      }
      if (works !== undefined)
        for (const id of removed) writeFileSync(works, JSON.stringify({ remove: id }) + "\n");
    }
    const rows = inputs(
      deps.track(works === undefined ? records : project(), !updates, index?.original),
      updates ? updates.vectors() : vectors.vectors(),
      (item) => {
        writeFileSync(sink, JSON.stringify(item) + "\n");
        missing++;
      },
      index?.original,
    );
    const result = await packRouted(
      bucket,
      vectors.space,
      rows,
      updates && pin ? { previous: pin, replaces: updates.ids.map(workKey) } : undefined,
      async () => {
        check();
        return deps.finish(before, vectors.seed);
      },
    );
    return { ...result, missing, source: before };
  } finally {
    closeSync(sink);
    if (works !== undefined) closeSync(works);
    if (editions !== undefined) closeSync(editions);
  }
}

try {
  console.log(JSON.stringify(await main()));
} catch (error) {
  // Private B2 messages, changed ids and pending embedding texts do not belong in CI logs.
  const message = error instanceof Error ? error.message : "";
  const reason =
    message === "arguments"
      ? "usage: build-routed.ts base <out|--b2> <snapshot> <model> <new-queue> | delta <out|--b2> <snapshot> <model> <new-queue> <old-snapshot> <pin> <changed-ids> | claims <out|--b2> <snapshot> <model> <new-queue> <old-snapshot> <pin> | compact <out|--b2> <snapshot> <model> <new-queue> <old-snapshot> <pin> | verify <out|--b2> <pin> | stage <out> <pin>"
      : message.startsWith("compact")
        ? "Compact from a complete, freshly matched snapshot."
        : "Search staging failed. Check source consistency, scratch, model and credentials.";
  throw new Error(reason);
}
