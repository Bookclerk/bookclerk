/** Reproject just a published change set, using pinned dependency links and bounded Parquet ranges. */
import { closeSync, existsSync, fstatSync, openSync, readFileSync, readSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { createHash } from "node:crypto";
import { CLAIMS_MANIFEST_KEY, parseClaimManifest } from "../claim-files.ts";
import { LIBRIVOX_MANIFEST_KEY } from "../librivox-records.ts";
import { FACTS_MANIFEST_KEY } from "../wikidata-facts.ts";
import {
  BLOCK,
  FooterCache,
  MANIFEST_KEY,
  readPrefixEntries,
  readPrefixVectors,
  type BlockReader,
} from "../storage.ts";
import { VECTOR_MANIFEST_KEY, type VectorModel } from "../vector-files.ts";
import { recordKey, recordAnswers, type RecordAnswer } from "../records.ts";
import { parseId } from "../ids.ts";
import { personName } from "../work-texts.ts";
import { overlayRecords } from "../changes.ts";
import { titlePlan } from "./title-pack.ts";
import { credits, workSeries } from "./field-documents.ts";
import { affected } from "./routed-deps.ts";
import { workKey } from "./routed-source.ts";
import type { JoinedBook, OrphanLink } from "./search-source.ts";

/** Bind a layer to immutable source manifests, including absent optional layers. */
export function snapshot(folder: string, omitClaims = false) {
  const fingerprint = createHash("sha256");
  for (const key of [
    MANIFEST_KEY,
    VECTOR_MANIFEST_KEY,
    CLAIMS_MANIFEST_KEY,
    LIBRIVOX_MANIFEST_KEY,
    FACTS_MANIFEST_KEY,
  ]) {
    if (omitClaims && key === CLAIMS_MANIFEST_KEY) continue;
    const path = join(folder, key);
    fingerprint
      .update(key)
      .update(
        existsSync(path) ? createHash("sha256").update(readFileSync(path)).digest("hex") : "-",
      );
  }
  return fingerprint.digest("hex");
}

/** Require the exact size from the manifest and never step outside the immutable snapshot. */
function localBlocks(folder: string): BlockReader {
  return async (path, index, size, count) => {
    const file = resolve(folder, path);
    if (!file.startsWith(resolve(folder) + sep)) throw new Error("bad snapshot path");
    const fd = openSync(file, "r");
    try {
      if (fstatSync(fd).size !== size) throw new Error("bad snapshot file size");
      const offset = index * BLOCK;
      const bytes = Buffer.alloc(Math.min(count * BLOCK, size - offset));
      if (readSync(fd, bytes, 0, bytes.length, offset) !== bytes.length)
        throw new Error("short snapshot read");
      return bytes;
    } finally {
      closeSync(fd);
    }
  };
}

/** One update, in precisely the same source precedence as a complete import. */
export async function deltaSource(
  folder: string,
  model: VectorModel,
  records: ReadonlySet<string>,
  index: Parameters<typeof affected>[1],
) {
  const { base, facts, audio } = await titlePlan(folder);
  const claimsPath = join(folder, CLAIMS_MANIFEST_KEY);
  const claims = existsSync(claimsPath)
    ? parseClaimManifest(JSON.parse(readFileSync(claimsPath, "utf8")))
    : undefined;
  if (!claims && existsSync(claimsPath)) throw new Error("invalid claim manifest");
  const layers = [base.changes, base, facts, audio, claims].map((layer) => layer?.records ?? []);
  const read = localBlocks(folder),
    footers = new FooterCache();
  const record = async (id: string) => {
    const parsed = parseId(id);
    if (!parsed) throw new Error("invalid published id");
    const key = recordKey(parsed.bytes);
    const rows = await Promise.all(
      layers.map(async (files) => {
        const { entries, truncated } = await readPrefixEntries(
          files,
          key,
          128,
          32000,
          read,
          footers,
        );
        if (truncated) throw new Error("incomplete search input");
        return entries;
      }),
    );
    const [changed, ...others] = rows;
    return recordAnswers(overlayRecords(others.flat(), changed ?? [])).find((row) => row.id === id);
  };
  const { ids, editions } = await affected(records, index, async (id) => {
    const data = (await record(id))?.data;
    return data && "work" in data ? data.work : undefined;
  });
  /** Resolve just the credited people of one projected row. */
  const people = async (rows: readonly RecordAnswer[]) => {
    const wanted = new Set<string>();
    for (const { data } of rows) {
      if (!data || !("authors" in data)) continue;
      for (const id of data.authors) wanted.add(id);
      if ("translators" in data) for (const id of data.translators ?? []) wanted.add(id);
    }
    const names = new Map<string, string>();
    for (const id of wanted) {
      const person = (await record(id))?.data;
      const name = person && "alternateNames" in person && personName(person);
      if (name) names.set(id, name);
    }
    return names;
  };
  /** Replace all fields of a changed edition, including its resolved credits and work series. */
  const edition = async (id: string) => {
    const row = await record(id);
    if (!row) return { remove: id };
    const owner = row.data && "work" in row.data ? row.data.work : undefined;
    const work = owner ? await record(owner) : undefined;
    return {
      record: row,
      names: { ...credits(row, await people([row])), series: work ? workSeries(work) : [] },
    };
  };
  /** Re-read current editions so an old owner cannot retain aliases after relinking.
   * @yields A work and only its current direct links.
   */
  async function* books(
    includeEditionCredits: boolean,
    orphan: OrphanLink,
  ): AsyncGenerator<JoinedBook> {
    for (const id of ids) {
      const work = await record(id);
      const linked: RecordAnswer[] = [];
      for (const key of [...(editions.get(id) ?? [])].sort()) {
        const edition = await record(key);
        if (!edition?.data || !("work" in edition.data) || edition.data.work !== id) continue;
        if (work) linked.push(edition);
        else await orphan(id, key);
      }
      if (!work) continue;
      const names = await people(includeEditionCredits ? [work, ...linked] : [work]);
      yield { work, editions: linked, names };
    }
  }
  /** A newer vector wins only if it has an embedding text digest.
   * @yields The available vector for each affected work in key order.
   */
  async function* vectors() {
    for (const id of ids) {
      const key = workKey(id);
      for (const files of [model.changes?.files, model.files]) {
        if (!files) continue;
        const { vectors, truncated } = await readPrefixVectors(
          files,
          key,
          2,
          model.dims,
          read,
          footers,
        );
        if (truncated || vectors.length > 1) throw new Error("incomplete vector read");
        const match = vectors[0];
        if (!match) continue;
        if (files !== model.files && !match.text) throw new Error("unversioned changed vector");
        yield match;
        break;
      }
    }
  }
  return { ids, books, vectors, edition };
}
