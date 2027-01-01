/** Resolve reverse links without retaining the entire catalog or joining on names. */
import type { CatalogBucket } from "../bucket.ts";
import type { RecordAnswer } from "../records.ts";
import { recordDocument } from "./field-documents.ts";
import { Partitions, Scratch } from "./title-scratch.ts";
import { parseId } from "../ids.ts";

/** A role on a person, or a position asserted about a series. */
type Attribute = [id: string, value: string];

/** Only stable credits and explicit series IDs can yield reverse links.
 * @yields A public target and the attached value.
 */
function* attributes(row: RecordAnswer, kind: "person" | "series"): Generator<Attribute> {
  if (kind === "series") {
    for (const { value } of row.resolved?.series ?? [])
      if (value.id && value.place) yield [value.id, value.place];
    if (row.wikidata && "series" in row.wikidata)
      for (const value of row.wikidata.series)
        if (value.id && value.ordinal) yield [value.id, value.ordinal];
    return;
  }
  const data = row.data;
  if (!data || !("authors" in data)) return;
  for (const author of data.authors) yield [author, "author"];
  if ("subjects" in data) return;
  for (const translator of data.translators ?? []) yield [translator, "translator"];
  for (const narrator of data.recording?.narrators ?? []) yield [narrator.id, "narrator"];
}

/** A partition holds 1/256 of the identifier space, independent of the catalog size. */
function partition(id: string, kind: "person" | "series") {
  const parsed = parseId(id);
  if (parsed?.kind !== kind) throw new Error("invalid public credit");
  return parsed.bytes[0]!;
}

/** Collect roles and positions from all public records, including editions with no linked work.
 * @yields Projected people or series in catalog order.
 */
export async function* reverseLinks(
  kind: "person" | "series",
  sources: AsyncIterable<RecordAnswer>,
  records: AsyncIterable<RecordAnswer>,
  bucket: CatalogBucket,
) {
  const scratch = new Scratch(bucket, "fields/scratch/links/");
  const parts = new Partitions<Attribute>(scratch);
  try {
    for await (const record of sources)
      for (const pair of attributes(record, kind)) await parts.add(partition(pair[0], kind), pair);
    await parts.finish();
    let current = -1;
    const grouped = new Map<string, Set<string>>();
    for await (const record of records) {
      const next = partition(record.id, kind);
      if (current !== next) {
        if (current > next) throw new Error("unordered linked records");
        grouped.clear();
        for await (const [id, attribute] of parts.rows(next)) {
          const values = grouped.get(id) ?? new Set<string>();
          values.add(attribute);
          grouped.set(id, values);
        }
        current = next;
      }
      const doc = recordDocument(record);
      for (const value of grouped.get(record.id) ?? [])
        doc.add(kind === "person" ? "role" : "position", value);
      yield doc;
    }
  } finally {
    if (scratch.keys.length) await bucket.delete(scratch.keys);
  }
}
