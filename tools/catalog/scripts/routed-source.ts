/** Resolve public names and reuse the packed vectors directly, without float JSON expansion. */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { hash } from "node:crypto";
import { EditionNames } from "../edition-names.ts";
import { parseId } from "../ids.ts";
import { recordKey } from "../records.ts";
import { parseVectorManifest, VECTOR_MANIFEST_KEY } from "../vector-files.ts";
import { EMBED_TEXT_FORMAT, workFields, workText } from "../work-texts.ts";
import { rowsOf } from "./catalog-source.ts";
import type { JoinedBook } from "./search-source.ts";
import type { Input } from "./routed-pack.ts";

/** A catalog work's id in the encoding of the vector files. */
export function workKey(id: string) {
  const parsed = parseId(id);
  if (parsed?.kind !== "work") throw new Error("expected published work id");
  return recordKey(parsed.bytes);
}

/** Reverse dependencies of a projected row, including definitively linked editions. */
export function dependencies({ work, editions }: JoinedBook) {
  const ids = new Set<string>();
  for (const { id, data, resolved } of [work, ...editions]) {
    ids.add(id);
    if (data && "authors" in data) {
      for (const person of data.authors) ids.add(person);
      if ("translators" in data) for (const person of data.translators ?? []) ids.add(person);
      if ("recording" in data)
        for (const person of data.recording?.narrators ?? []) ids.add(person.id);
    }
    for (const { value } of resolved?.series ?? []) if (value.id) ids.add(value.id);
  }
  return ids;
}

/** A vector as read, with the exact text hash when its publisher provided one. */
interface Packed {
  /** Work key as 32 hex digits. */
  key: string;
  /** Signed int8 dimensions. */
  vector: Int8Array;
  /** Present for incremental embeddings. */
  text?: string;
}

/** Match exactly the model and text format recorded by the seed. */
export function packedSource(folder: string, model: string, slot?: number) {
  const manifest = parseVectorManifest(
    JSON.parse(readFileSync(join(folder, VECTOR_MANIFEST_KEY), "utf8")),
  );
  const entry = manifest?.models[model];
  if (!manifest || !entry?.revision || entry.textFormat !== EMBED_TEXT_FORMAT || entry.dims > 512)
    throw new Error("missing or incompatible vector model");
  const { dims, revision, files, changes } = entry;
  /** Read base or incremental files in order.
   * @yields The next checked vector.
   */
  async function* rows(parts: typeof files): AsyncGenerator<Packed> {
    let last = "";
    for (const [index, part] of parts.entries()) {
      if (slot !== undefined) {
        const next = parts[index + 1]?.first;
        if (Number.parseInt(part.first.slice(0, 3), 16) >>> 2 > slot) break;
        if (next && Number.parseInt(next.slice(0, 3), 16) >>> 2 < slot) continue;
      }
      const bytes = readFileSync(join(folder, part.path));
      if (bytes.length !== part.size) throw new Error("wrong packed vector file length");
      for (const { key, vector, text, scale } of await rowsOf(bytes)) {
        if (
          typeof key !== "string" ||
          !/^[0-9a-f]{32}$/.test(key) ||
          key <= last ||
          !(vector instanceof Uint8Array) ||
          vector.length !== dims ||
          typeof scale !== "number" ||
          !Number.isFinite(scale) ||
          scale < 0 ||
          (parts !== files && text === undefined) ||
          (text !== undefined && (typeof text !== "string" || !/^[0-9a-f]{16}$/.test(text)))
        )
          throw new Error("invalid packed vector row");
        last = key;
        yield {
          key,
          vector: new Int8Array(vector.buffer, vector.byteOffset, dims),
          ...(text ? { text } : {}),
        };
      }
    }
  }
  /** Overlay fresher embeddings on the stable seed.
   * @yields One vector per work, in key order.
   */
  async function* vectors() {
    const latest = rows(changes?.files ?? []);
    let next = await latest.next();
    for await (const base of rows(files)) {
      while (!next.done && next.value.key < base.key) {
        yield next.value;
        next = await latest.next();
      }
      if (next.done || next.value.key !== base.key) yield base;
    }
    while (!next.done) {
      yield next.value;
      next = await latest.next();
    }
  }
  return {
    space: { model, revision, dims },
    vectors,
    entry,
    seed: hash("sha256", JSON.stringify([manifest.generation, files])),
  };
}

/** Existing format-4 text hash used by embed-changes.ts. */
export function fingerprint(text: string) {
  return hash("sha256", text, "hex").slice(0, 16);
}

/** A missing or stale embedding is reported separately. No implicit GPU or service call. */
export interface Reembed {
  /** Work id as 32 hex digits. */
  id: string;
  /** Canonical text in the same format as the seed. */
  text: string;
}

/** Project only work and title metadata from the same published snapshot.
 * A base without text hashes may be reused for its own pinned snapshot.
 * On updates, compare with the original seed text digest, even after several updates.
 * @yields Live searchable rows in work id order.
 */
export async function* inputs(
  books: AsyncIterable<JoinedBook>,
  source: AsyncGenerator<Packed>,
  missing: (item: Reembed) => void,
  previous?: (id: string) => Promise<string | undefined>,
): AsyncGenerator<Input> {
  let current = await source.next();
  for await (const { work, editions, names } of books) {
    const fields = workFields(work, names);
    if (!fields) continue;
    const key = workKey(work.id);
    const tally = new EditionNames();
    tally.want(work.id);
    for (const { data } of editions)
      if (data && "work" in data && data.work === work.id) tally.add(data);
    const row = { ...fields, key, names: tally.of(work.id) };
    while (!current.done && current.value.key < key) current = await source.next();
    const match = !current.done && current.value.key === key ? current.value : undefined;
    if (match && !match.text && !previous) {
      yield { work: row, vector: match.vector };
      continue;
    }
    const text = workText(fields);
    if (
      match &&
      (match.text
        ? match.text === fingerprint(text)
        : (await previous?.(work.id)) === fingerprint(text))
    )
      yield { work: row, vector: match.vector };
    else {
      missing({ id: key, text });
      yield { work: row };
    }
  }
}
