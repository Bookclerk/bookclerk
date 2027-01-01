/** External join for the lexical, semantic and structured book indexes. */
import type { CatalogBucket } from "../bucket.ts";
import { parseId } from "../ids.ts";
import type { RecordAnswer } from "../records.ts";
import { personName } from "../work-texts.ts";
import { snapshotRecords } from "./title-pack.ts";
import { Partitions, Scratch } from "./title-scratch.ts";

/** A published work with only definite edition links. */
export interface JoinedBook {
  /** Every source folded the same way as in the public records API. */
  readonly work: RecordAnswer;
  /** Directly linked editions, in id order. Never include maybeWorks. */
  readonly editions: readonly RecordAnswer[];
  /** Public names by person id. Shared across all yielded records. */
  readonly names: ReadonlyMap<string, string>;
}

/** Save a direct edition link without producing a row for its missing owner. */
export type OrphanLink = (work: string, edition: string) => Promise<void>;

/** The same byte orders the snapshot and partitions its edition join. */
function partition(id: string) {
  const key = parseId(id);
  if (key?.kind !== "work") throw new Error("invalid edition link");
  return key.bytes[0]!;
}

/**
 * Resolve credits once. Spill editions to a private, per-run namespace and
 * load only those in the current work partition. A compact subset builder
 * may skip unneeded works and their editions before touching scratch.
 *
 * @yields Each selected work in ascending id order with all its dependencies.
 */
export async function* joinedBooks(
  folder: string,
  bucket: CatalogBucket,
  keep: (id: string) => boolean = () => true,
  orphan?: OrphanLink,
): AsyncGenerator<JoinedBook> {
  const names = new Map<string, string>();
  for await (const { id, data } of snapshotRecords(folder, "person")) {
    if (!data || !("alternateNames" in data)) continue;
    const name = personName(data);
    if (name) names.set(id, name);
  }

  const scratch = new Scratch(bucket, "search/scratch/editions/");
  const parts = new Partitions<[string, RecordAnswer]>(scratch);
  try {
    for await (const edition of snapshotRecords(folder, "edition")) {
      const data = edition.data;
      if (data && "work" in data && data.work && keep(data.work))
        await parts.add(partition(data.work), [data.work, edition]);
    }
    await parts.finish();
    let current = -1;
    const grouped = new Map<string, RecordAnswer[]>();
    const untouched = new Set(parts.files.keys());
    const saveMissing = async () => {
      if (orphan)
        for (const [id, list] of grouped) for (const edition of list) await orphan(id, edition.id);
    };
    for await (const work of snapshotRecords(folder, "work")) {
      if (!keep(work.id)) continue;
      const part = partition(work.id);
      if (current !== part) {
        if (current > part) throw new Error("unsorted work snapshot");
        await saveMissing();
        grouped.clear();
        untouched.delete(part);
        for await (const [id, edition] of parts.rows(part)) {
          const list = grouped.get(id) ?? [];
          list.push(edition);
          grouped.set(id, list);
        }
        current = part;
      }
      const editions = grouped.get(work.id);
      if (orphan && editions) grouped.delete(work.id);
      yield { work, editions: editions ?? [], names };
    }
    await saveMissing();
    // An entire partition can lack a work, particularly after compaction.
    if (orphan)
      for (const part of untouched)
        for await (const [id, edition] of parts.rows(part)) await orphan(id, edition.id);
  } finally {
    if (scratch.keys.length) await bucket.delete(scratch.keys);
  }
}
